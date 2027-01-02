package alarmsync.app

import android.Manifest
import android.app.AppOpsManager
import android.app.KeyguardManager
import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.provider.Settings

/**
 * Turns the app's Clock-only accessibility service ([ClockScreen]) on only while Google Clock is
 * in front on an unlocked screen, and off the rest of the time. Some apps refuse to run while an
 * accessibility service from outside an app store is on, and watch for one while they are open,
 * a banking app's among them (LESSONS.md); Clock is never in front with them. Requests to Clock
 * from the background go under "Display over other apps" instead ([ClockRequests]).
 *
 * It sees which app is in front from Android's usage events ("Usage access"), read every
 * [IDLE_MS] while the screen is on and every [FRONT_MS] while Clock is in front, and switches the
 * service in Android's secure settings, which only adb can allow:
 * `adb shell pm grant alarmsync.app android.permission.WRITE_SECURE_SETTINGS`. It leaves every
 * other accessibility service as it is, and writes the settings only when the service should
 * change. Everything runs on the main thread.
 */
object ClockAccess {
    /** How often to look for Clock coming to the front, while the screen is on. */
    private const val IDLE_MS = 1_000L

    /** How often to look for Clock leaving the front, while it is there: soon enough that an app opened next finds the service off. */
    private const val FRONT_MS = 100L

    /** How long to look for Clock as often as while it is in front, once the app has brought it forward. */
    private const val EXPECT_MS = 3_000L

    /** How far back the first read of usage events looks for the app in front. */
    private const val FIRST_LOOK_MS = 10 * 60_000L

    /** How far back each read looks, for an event Android makes readable late. */
    private const val SLACK_MS = 2_000L

    private val handler = Handler(Looper.getMainLooper())
    private val poller = Runnable { poll() }

    private var app: Context? = null

    /** The package whose activity resumed last and hasn't paused since; null if none is known. */
    private var front: String? = null

    /** The time of the latest usage event read, by [System.currentTimeMillis]; 0 before the first read. */
    private var readTo = 0L

    /** True if Android refused the last switch, so that a refusal is logged once. */
    private var refused = false

    /** True if the app may read usage events, as Android last said; kept current by [usageWatch]. */
    private var usage = false

    /** Whether the service was last switched on; null to check the settings again at the next poll. */
    private var switched: Boolean? = null

    /** Until when, by [SystemClock.uptimeMillis], to look for Clock every [FRONT_MS]. */
    private var expectUntil = 0L

    /** Called by Android when the app's usage access is granted or taken back. */
    private val usageWatch = AppOpsManager.OnOpChangedListener { _, pkg ->
        if (pkg == app?.packageName) handler.post { recheck() }
    }

    /** When Clock last left the front, by [SystemClock.uptimeMillis]; 0 if it hasn't. */
    @Volatile var leftAt = 0L
        private set

    private val screen = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) = recheck()
    }

    /** Starts watching which app is in front, and switches the service as it should be now. Called by [SyncService]. */
    fun start(c: Context) {
        if (app != null) return
        val a = c.applicationContext
        app = a
        val f = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_USER_PRESENT)
        }
        a.registerReceiver(screen, f)
        a.getSystemService(AppOpsManager::class.java)
            .startWatchingMode(AppOpsManager.OPSTR_GET_USAGE_STATS, a.packageName, usageWatch)
        recheck()
    }

    /** Stops watching, and turns the service off. Called by [SyncService]. */
    fun stop() {
        val a = app ?: return
        a.unregisterReceiver(screen)
        a.getSystemService(AppOpsManager::class.java).stopWatchingMode(usageWatch)
        handler.removeCallbacks(poller)
        switch(a, false)
        app = null
    }

    /** Looks again at once. Called when the app's permissions may have changed. */
    fun permissionsChanged() {
        if (app != null) handler.post { recheck() }
    }

    /** Reads usage access and the service's setting afresh, then polls: as the screen turns on or off, or a permission changes. */
    private fun recheck() {
        val c = app ?: return
        usage = seesUsage(c)
        switched = null
        poll()
    }

    /**
     * Looks for Clock coming to the front every [FRONT_MS] for [EXPECT_MS]: called once the app
     * has brought Clock forward, so that the service comes on, and Clock goes back, sooner.
     */
    fun expect() {
        handler.post {
            expectUntil = SystemClock.uptimeMillis() + EXPECT_MS
            poll()
        }
    }

    /** Checks whether Android lets the app switch the service. */
    fun canSwitch(c: Context): Boolean =
        c.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS) == PackageManager.PERMISSION_GRANTED

    /** Checks whether the app may read Android's usage events ("Usage access"). */
    fun seesUsage(c: Context): Boolean = c.getSystemService(AppOpsManager::class.java)
        .checkOpNoThrow(AppOpsManager.OPSTR_GET_USAGE_STATS, Process.myUid(), c.packageName) == AppOpsManager.MODE_ALLOWED

    /** Checks whether Google Clock is in front on an unlocked screen now, from a fresh read; false without usage access. */
    fun clockInFront(): Boolean {
        val c = app ?: return false
        read(c)
        return shows(c, c.getSystemService(PowerManager::class.java).isInteractive)
    }

    /** Reads what came to the front, switches the service, and looks again soon while the screen is on. */
    private fun poll() {
        val c = app ?: return
        handler.removeCallbacks(poller)
        read(c)
        val interactive = c.getSystemService(PowerManager::class.java).isInteractive
        val on = shows(c, interactive)
        if (on != switched) {
            switch(c, on)
            switched = on
        }
        if (usage && interactive) {
            val soon = front == ClockWatcher.CLOCK || SystemClock.uptimeMillis() < expectUntil
            handler.postDelayed(poller, if (soon) FRONT_MS else IDLE_MS)
        }
    }

    /** Reads the usage events since the last read, for the app in front; tells [ClockWatcher] when Clock leaves. */
    private fun read(c: Context) {
        if (!usage) {
            front = null
            return
        }
        val now = System.currentTimeMillis()
        val from = if (readTo == 0L) now - FIRST_LOOK_MS else readTo
        val events = c.getSystemService(UsageStatsManager::class.java).queryEvents(from, now) ?: return
        val had = front == ClockWatcher.CLOCK
        val e = UsageEvents.Event()
        var last = readTo
        while (events.hasNextEvent()) {
            events.getNextEvent(e)
            if (e.timeStamp <= readTo) continue
            // A request the app sends from the background starts one of these: Clock isn't on screen for it.
            if (e.packageName == ClockWatcher.CLOCK && e.className in ClockRequests.ACTIVITIES) continue
            when (e.eventType) {
                UsageEvents.Event.ACTIVITY_RESUMED -> front = e.packageName
                UsageEvents.Event.ACTIVITY_PAUSED -> if (e.packageName == front) front = null
            }
            last = maxOf(last, e.timeStamp)
        }
        readTo = maxOf(last, now - SLACK_MS)
        if (had && front != ClockWatcher.CLOCK) {
            leftAt = SystemClock.uptimeMillis()
            ClockWatcher.clockLeft()
        }
    }

    /**
     * Checks whether Clock is in front on an unlocked screen, by the last read.
     *
     * @param interactive True if the screen is on; false otherwise.
     */
    private fun shows(c: Context, interactive: Boolean): Boolean =
        front == ClockWatcher.CLOCK && interactive &&
            !c.getSystemService(KeyguardManager::class.java).isKeyguardLocked

    /** Turns the service on or off in Android's secure settings, unless it already is. */
    private fun switch(c: Context, on: Boolean) {
        val r = c.contentResolver
        val me = ComponentName(c, ClockScreen::class.java)
        val all = (Settings.Secure.getString(r, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES) ?: "")
            .split(':').filter { it.isNotEmpty() }
        val others = all.filter { ComponentName.unflattenFromString(it) != me }
        if ((others.size < all.size) == on) return
        val want = if (on) others + me.flattenToString() else others
        try {
            Settings.Secure.putString(r, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES, want.joinToString(":"))
            Settings.Secure.putInt(r, Settings.Secure.ACCESSIBILITY_ENABLED, if (want.isEmpty()) 0 else 1)
            refused = false
            Core.info("clock access ${if (on) "on" else "off"}")
        } catch (e: SecurityException) {
            if (!refused) Core.warn("clock access: Android doesn't let the app switch it", e)
            refused = true
        }
    }
}
