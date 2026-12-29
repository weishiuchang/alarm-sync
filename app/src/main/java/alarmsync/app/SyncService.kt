package alarmsync.app

import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.IBinder
import android.os.Looper

/**
 * Keeps the node running in the background as a foreground service, and tells it which networks
 * the app can use, as Android reports them. It passes on Android's next alarm, which also
 * confirms the node's requests to Clock, and the time zone.
 *
 * Android requires its notification, which says only that the app is running, silently, at the
 * bottom of the shade, on a channel the owner can turn off: Android raises a foreground service's
 * channel to at least `IMPORTANCE_LOW` (seen on both devices), so silent is as quiet as it goes.
 * It is the app's only notification.
 *
 * The node hears what is addressed to it, so the phone sleeps between alarms: no multicast
 * lock, which would wake it for every broadcast on the LAN (LESSONS.md).
 */
class SyncService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    private var network: ConnectivityManager.NetworkCallback? = null
    /** The networks the app can use now, each with its interface and addresses. */
    private val networks = HashMap<Network, Pair<String, Set<String>>>()
    private val settled = Runnable { changed() }
    private var told: List<String>? = null

    private val nextAlarm = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) = ClockRequests.nextAlarmChanged()
    }

    private val time = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            Core.node?.setZone(Timing.zone())
        }
    }

    override fun onCreate() {
        super.onCreate()
        Core.start(this)
        channels()
        startForeground(NOTIFICATION, running(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        instance = this
        ClockAccess.start(this)
        // Android's own broadcasts, which need no export flag.
        registerReceiver(nextAlarm, IntentFilter(AlarmManager.ACTION_NEXT_ALARM_CLOCK_CHANGED))
        registerReceiver(
            time,
            IntentFilter().apply {
                addAction(Intent.ACTION_TIMEZONE_CHANGED)
                addAction(Intent.ACTION_TIME_CHANGED)
            },
        )
        routes()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        instance = null
        ClockAccess.stop()
        unregisterReceiver(nextAlarm)
        unregisterReceiver(time)
        handler.removeCallbacks(settled)
        network?.let { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) }
        super.onDestroy()
    }

    /** Starts every route not yet running; called again once permissions are granted. */
    private fun routes() {
        if (network == null) {
            // Every network this app's traffic can use, with or without internet, Tailscale's VPN
            // included. A work profile's VPN serves only the work profile, so it isn't among them,
            // and the node leaves its tunnel out.
            val cb = object : ConnectivityManager.NetworkCallback() {
                override fun onLinkPropertiesChanged(n: Network, lp: LinkProperties) {
                    val iface = lp.interfaceName
                    val addrs = lp.linkAddresses.map { it.address.hostAddress ?: "" }.toSet()
                    handler.post { update(n, iface?.let { it to addrs }) }
                }

                override fun onLost(n: Network) {
                    handler.post { update(n, null) }
                }
            }
            val request = NetworkRequest.Builder()
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build()
            getSystemService(ConnectivityManager::class.java).registerNetworkCallback(request, cb)
            network = cb
        }
        // Tell the node again, as a permission may have just been granted.
        later()
    }

    /**
     * Records a network's interface and addresses, or its loss for null, and tells the node once
     * changes settle. A report that changes neither, as for a change of DNS servers or routes, is
     * left out.
     */
    private fun update(n: Network, now: Pair<String, Set<String>>?) {
        if (networks[n] == now) return
        if (now == null) networks.remove(n) else networks[n] = now
        later()
    }

    /**
     * Calls [changed] once Android's reports have settled: at the start it reports each network
     * separately, within milliseconds, and each change of addresses reopens the link to kaylee.
     */
    private fun later() {
        handler.removeCallbacks(settled)
        handler.postDelayed(settled, SETTLE_MS)
    }

    /**
     * Tells the node the network changed, with the interfaces its networks use. The node itself
     * sees whether its addresses moved.
     */
    private fun changed() {
        val names = networks.values.map { it.first }.distinct().sorted()
        if (names != told) {
            told = names
            Core.info("networks: ${names.joinToString(", ").ifEmpty { "none" }}")
        }
        Core.node?.networkChanged(names)
    }

    /** Creates the channel of the notification Android requires. */
    private fun channels() {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(RUNNING, "Running in the background", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Android needs it while the app works in the background. Turn it off to hide it."
                setShowBadge(false)
            },
        )
    }

    /** Creates the notification Android requires, "Running in the background", which opens the app's screen. */
    private fun running(): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, RUNNING)
            .setSmallIcon(R.drawable.ic_notification)
            .setOngoing(true)
            .setContentIntent(open)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setShowWhen(false)
            .setContentTitle("Running in the background")
            .build()
    }

    companion object {
        /** How long Android's network reports must be quiet before the node is told. */
        private const val SETTLE_MS = 500L
        private const val NOTIFICATION = 1
        private const val RUNNING = "running"

        @Volatile private var instance: SyncService? = null

        /** Starts the service, if Android allows it now. */
        fun start(c: Context) {
            try {
                c.startForegroundService(Intent(c, SyncService::class.java))
            } catch (e: RuntimeException) {
                Core.warn("can't start the service now", e)
            }
        }

        /** Starts the routes that were waiting for a permission. */
        fun permissionsChanged() {
            instance?.let { s -> s.mainExecutor.execute { s.routes() } }
            ClockAccess.permissionsChanged()
        }
    }
}

/** Starts the service after a restart of the device or an update of the app. */
class StartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        SyncService.start(context)
    }
}
