package alarmsync.app

import alarmsync.core.Zone
import alarmsync.core.ZoneChange
import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.PowerManager
import java.time.Instant
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import kotlin.concurrent.thread

/** The node's sense of time: the local zone's offsets, and waking the device when the ledger needs it. */
object Timing {
    /** How far ahead the zone's changes are given: past the year the node needs. */
    private const val ZONE_DAYS = 400L

    /** The longest the device is kept awake after a wake, until the node has acted on it. */
    private const val WAKE_MS = 10_000L

    private var lock: PowerManager.WakeLock? = null

    /** Gets the local time zone now, with its offset changes over the coming year, from Android's zone rules. */
    fun zone(): Zone {
        val rules = ZoneId.systemDefault().rules
        val now = Instant.now()
        val end = now.plus(ZONE_DAYS, ChronoUnit.DAYS)
        val changes = generateSequence(rules.nextTransition(now)) { rules.nextTransition(it.instant) }
            .takeWhile { it.instant < end }
            .map { ZoneChange(it.instant.toEpochMilli(), it.offsetAfter.totalSeconds / 60) }
            .toList()
        return Zone(rules.getOffset(now).totalSeconds / 60, changes)
    }

    /**
     * Wakes the device at this time, even in Doze, replacing the time set before; [Long.MAX_VALUE]
     * for never. Exact, as the app is granted exact alarms at install (LESSONS.md); an inexact
     * alarm may come hours late, after the ring it was for.
     */
    fun wakeAt(c: Context, at: Long) {
        val am = c.getSystemService(AlarmManager::class.java)
        val pi = PendingIntent.getBroadcast(
            c, 0, Intent(c, WakeReceiver::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        when {
            at == Long.MAX_VALUE -> am.cancel(pi)
            am.canScheduleExactAlarms() -> am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi)
            else -> {
                Core.warn("exact alarms not allowed: the ledger's wakes may come late")
                am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi)
            }
        }
    }

    /** Keeps the device awake after a wake, for up to [WAKE_MS], until [letSleep]. */
    @Synchronized
    fun stayAwake(c: Context) {
        val l = lock ?: c.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "alarm-sync:woke")
            .apply { setReferenceCounted(false) }
            .also { lock = it }
        l.acquire(WAKE_MS)
    }

    /** Lets the device sleep again once the node has acted on a wake: a request to Clock holds a lock of its own. */
    @Synchronized
    fun letSleep() {
        lock?.takeIf { it.isHeld }?.release()
    }
}

/** Tells the node the device woke at the time it asked for, and keeps the device awake until the node has acted on it. */
class WakeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Timing.stayAwake(context)
        Core.start(context)
        val node = Core.node ?: return Timing.letSleep()
        node.setZone(Timing.zone())
        node.woke()
        val done = goAsync()
        thread(name = "alarm-sync-woke") {
            node.settle()
            Timing.letSleep()
            done.finish()
        }
    }
}
