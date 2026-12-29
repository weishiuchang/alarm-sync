package alarmsync.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.PowerManager
import java.io.File
import java.util.concurrent.Executors

/**
 * Installs the builds of the app the node fetches from kaylee when the owner taps the update
 * button, replacing the running app. An app updating itself needs no confirmation (Android 12 and
 * later, for an app targeting a recent Android, with "Install unknown apps" allowed); Android
 * installs it only if it is signed with the app's own key. If Android still wants the owner to
 * confirm, its prompt opens at once, in front of the owner who just tapped.
 *
 * The node chooses when: after the owner's tap, and never while anything rings or is about to.
 */
object Updater {
    /** How long a fetch keeps the device awake at most: the core gives up on one after 10 min. */
    private const val FETCH_LOCK_MS = 11 * 60_000L
    /** How long writing and committing a build keeps the device awake at most. */
    private const val INSTALL_LOCK_MS = 2 * 60_000L

    /** The extra of the install's report that names its build. */
    const val EXTRA_BUILD = "alarmsync.app.BUILD"

    /** Installs one build at a time, in order. */
    private val worker = Executors.newSingleThreadExecutor()
    private var fetchLock: PowerManager.WakeLock? = null
    private var installLock: PowerManager.WakeLock? = null

    /**
     * Called as the app starts: drops every install Android still holds for the app, such as one
     * left waiting on a prompt. One Play Protect held for an hour went through once its check
     * timed out, over a newer build (LESSONS.md).
     */
    fun started(c: Context) {
        val installer = c.packageManager.packageInstaller
        for (s in installer.mySessions) {
            Core.info("dropping an install Android still holds")
            runCatching { installer.abandonSession(s.sessionId) }
        }
    }

    /** Gets the build this app is: its version code, the minutes since 1970 when built. */
    fun build(c: Context): UInt = c.packageManager.getPackageInfo(c.packageName, 0).longVersionCode.toUInt()

    /**
     * Keeps the device awake while a fetch runs, as a sleeping phone would stall it.
     *
     * @param on If true, the fetch starts. If false, it ended and the node has acted on it.
     */
    @Synchronized
    fun fetching(c: Context, on: Boolean) {
        val l = fetchLock ?: lock(c, "alarm-sync:fetch").also { fetchLock = it }
        if (on) l.acquire(FETCH_LOCK_MS) else if (l.isHeld) l.release()
    }

    /**
     * Installs a build: writes it into an install session and commits it, and the app ends if
     * Android installs it. Android reports anything else to [UpdateReceiver].
     *
     * @param build The build, as the node names it.
     * @param path Its file, which the node fetched.
     */
    fun install(c: Context, build: UInt, path: String) {
        val app = c.applicationContext
        worker.execute { awake(app) { run(app, build, path) } }
    }

    private fun run(c: Context, build: UInt, path: String) {
        val installer = c.packageManager.packageInstaller
        try {
            val f = File(path)
            val info = c.packageManager.getPackageArchiveInfo(path, 0)
            if (info == null || info.packageName != c.packageName || info.longVersionCode != build.toLong()) {
                Core.node?.installFailed(build, "the file isn't build $build of the app")
                return
            }
            // One install at a time: any other the app has is dropped.
            installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
                setAppPackageName(c.packageName)
                setSize(f.length())
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                setInstallReason(PackageManager.INSTALL_REASON_USER)
            }
            val id = installer.createSession(params)
            installer.openSession(id).use { s ->
                s.openWrite("base.apk", 0, f.length()).use { out ->
                    f.inputStream().use { it.copyTo(out) }
                    s.fsync(out)
                }
                // Mutable, so that Android can add the outcome to it.
                val report = PendingIntent.getBroadcast(
                    c,
                    id,
                    Intent(c, UpdateReceiver::class.java).putExtra(EXTRA_BUILD, build.toInt()),
                    PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                Core.info("committing build $build")
                s.commit(report.intentSender)
            }
        } catch (e: Exception) {
            Core.warn("installing build $build", e)
            Core.node?.installFailed(build, e.toString())
        }
    }

    /** Runs [work] with the device kept awake, as a sleeping phone would stall the writing. */
    private fun awake(c: Context, work: () -> Unit) {
        val l = installLock ?: lock(c, "alarm-sync:install").also { installLock = it }
        l.acquire(INSTALL_LOCK_MS)
        try {
            work()
        } finally {
            if (l.isHeld) l.release()
        }
    }

    private fun lock(c: Context, tag: String): PowerManager.WakeLock =
        c.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, tag)
            .apply { setReferenceCounted(false) }
}

/** Takes Android's report on an install [Updater] committed. A good one ends the app, so it rarely arrives. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        Core.start(c)
        val build = i.getIntExtra(Updater.EXTRA_BUILD, 0).toUInt()
        val status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val message = i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE).orEmpty()
        when (status) {
            PackageInstaller.STATUS_SUCCESS -> Core.info("installed build $build")
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                // The owner just tapped update, so Android's prompt opens in front of them. Its
                // answer comes back here.
                val confirm = i.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                if (confirm == null) {
                    Core.node?.installFailed(build, "Android asked for a confirmation it didn't give")
                } else {
                    Core.info("build $build waits for you to confirm it")
                    c.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }
            }
            else -> Core.node?.installFailed(build, "status $status: $message")
        }
    }
}
