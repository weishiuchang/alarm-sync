package alarmsync.app

import alarmsync.core.App
import alarmsync.core.ClockRequest
import alarmsync.core.Platform
import alarmsync.core.Snapshot
import alarmsync.core.SyncCore
import alarmsync.core.deviceId
import android.content.Context
import android.os.Build
import android.provider.Settings
import android.util.Log
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * The app's one node of the group, shared by the service, the Clock watchers and the screen. The
 * rules live in the Rust core; this object only starts it and does what it asks.
 */
object Core : Platform {
    /** The tag of every log line the app writes. */
    const val TAG = "alarm-sync"

    @Volatile private var core: SyncCore? = null
    private lateinit var app: Context
    private lateinit var stateFile: File
    private val state = MutableStateFlow<Snapshot?>(null)

    /** What the screen shows; null until the node starts. */
    val snapshot: StateFlow<Snapshot?> = state

    /** The running node, or null before [start]. */
    val node: SyncCore?
        get() = core

    /** Starts the node, if it isn't running yet. */
    @Synchronized
    fun start(context: Context) {
        if (core != null) return
        app = context.applicationContext
        stateFile = File(app.filesDir, "state.json")
        // Kept when the app is reinstalled, so the device stays itself to the group (LESSONS.md).
        val androidId = checkNotNull(Settings.Secure.getString(app.contentResolver, Settings.Secure.ANDROID_ID)) {
            "Android gave no ANDROID_ID"
        }
        val id = deviceId(androidId)
        val saved = if (stateFile.exists()) stateFile.readText() else ""
        Updater.started(app)
        val build = Updater.build(app)
        val files = App(build, File(app.cacheDir, "updates").path)
        val c = SyncCore(id, deviceName(app), saved, Timing.zone(), files, this)
        core = c
        state.value = c.snapshot()
        info("node $id started, build $build")
    }

    override fun press(keys: List<String>) = guard("press") { ClockWatcher.press(keys) }

    override fun silence(by: Long) = guard("silence") { ClockWatcher.silence(by) }

    override fun clock(req: ClockRequest) = guard("clock") { ClockRequests.run(app, req) }

    override fun wakeAt(at: Long) = guard("wakeAt") { Timing.wakeAt(app, at) }

    override fun install(build: UInt, path: String) = guard("install") { Updater.install(app, build, path) }

    override fun fetching(on: Boolean) = guard("fetching") { Updater.fetching(app, on) }

    /** The save waiting for [saver], if any: a newer one replaces it. */
    private val unsaved = AtomicReference<String?>(null)

    /** Writes the node's saves on a thread of its own, so that the node never waits on storage. */
    private val saver = Executors.newSingleThreadExecutor { Thread(it, "alarm-sync-save") }

    override fun save(state: String) = guard("save") {
        if (unsaved.getAndSet(state) == null) saver.execute(::write)
    }

    /** Writes the latest save to the state file. */
    private fun write() = guard("write") {
        val s = unsaved.getAndSet(null) ?: return@guard
        val tmp = File(stateFile.path + ".tmp")
        tmp.writeText(s)
        if (!tmp.renameTo(stateFile)) warn("couldn't save state")
    }

    override fun status(snapshot: Snapshot) = guard("status") {
        state.value = snapshot
    }

    override fun log(line: String) = info(line)

    /** Logs a line to logcat, which Android keeps in memory only; kaylee's journal is the one log kept. */
    fun info(line: String) {
        Log.i(TAG, line)
    }

    /** Logs a warning, with its exception if any, to logcat. */
    fun warn(line: String, e: Throwable? = null) {
        Log.w(TAG, line, e)
    }

    /** Runs a callback from the core, keeping any exception on this side: one there would end the app. */
    private inline fun guard(what: String, f: () -> Unit) {
        try {
            f()
        } catch (e: Exception) {
            Log.e(TAG, what, e)
        }
    }

    /** Gets the name the device's owner gave it in Settings, for example "Pixel 7 Pro". */
    private fun deviceName(c: Context): String =
        Settings.Global.getString(c.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: Build.MODEL
}
