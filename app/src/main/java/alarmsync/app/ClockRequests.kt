package alarmsync.app

import alarmsync.core.ClockRequest
import alarmsync.core.SeenTimer
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.AlarmClock
import android.provider.Settings

/**
 * Makes the node's requests to Google Clock, one at a time, and reports each with `clockDone`.
 * A request is taken once what it changes changes, and not taken if it hasn't after 3 s:
 * - for an alarm, Android's next alarm, which changes within 0.5 s of any change to Clock's
 *   alarms (LESSONS.md);
 * - for a timer, Clock's timers, on its notification or, while Clock is open, its screen, once
 *   they show what the request did ([ClockTimers.took]);
 * - for a snooze ended, the "Snoozed alarm" notification, which goes within 0.2 s;
 * - for an upcoming alarm dismissed on its notification, Android's next alarm too, which moved
 *   0.5 s after the press (LESSONS.md).
 *
 * Once a request is done, Clock's timers are told to the node again: it passes over what Clock
 * shows while a request is under way.
 *
 * Android lets the app start Clock's activities from the background under "Display over other
 * apps" (LESSONS.md): the accessibility service would also do, but it stays off while other apps
 * are in front ([ClockAccess]).
 *
 * Every intent names Google Clock, since Samsung Clock answers them too. What only Clock's screen
 * can do, [ClockScreen] does, and says when it is done; [ClockWatcher] presses the buttons on
 * Clock's notifications.
 */
object ClockRequests {
    /** Clock's activity for SET_ALARM and SET_TIMER. */
    private const val SET = "com.android.deskclock.HandleSetApiCalls"

    /** Clock's activity for DISMISS_ALARM. */
    private const val API = "com.android.deskclock.HandleApiCalls"

    /** Clock's activities the requests start: they show nothing, and finish at once. */
    val ACTIVITIES = setOf(SET, API)

    /** How long Clock has to take a request. */
    private const val WAIT_MS = 3_000L

    /** How long to leave Clock after it took one, before the next: it drops a request while busy. */
    private const val SETTLE_MS = 300L

    /** The longest the device is kept awake for one request. */
    private const val LOCK_MS = 20_000L

    private val handler = Handler(Looper.getMainLooper())

    /** What a request waits on to change. */
    private enum class Signal { NEXT_ALARM, TIMERS, SNOOZES }

    /**
     * A request waiting for its change.
     *
     * @property timeout What reports it not taken.
     * @property signal The change it waits for.
     * @property took Checks whether Clock shows what it did, once that change comes.
     */
    private class Waiting(val timeout: Runnable, val signal: Signal, val took: () -> Boolean)

    /** The request waiting for its change, if any. */
    private var waiting: Waiting? = null
    @Volatile private var lock: PowerManager.WakeLock? = null

    /**
     * Makes a request to Clock. Called by the node, which sends the next only after `clockDone`. The device stays
     * awake from this call on, so that it can't sleep before the request starts on the main thread.
     */
    fun run(c: Context, req: ClockRequest) {
        hold(c.applicationContext)
        handler.post { start(c.applicationContext, req) }
    }

    /** Called when Android's next alarm changes: an alarm request waiting, if any, took effect. */
    fun nextAlarmChanged() = changed(Signal.NEXT_ALARM)

    /** Called when Clock's timers change, on its notifications or its screen: a timer request waiting, if any, took effect. */
    fun timersChanged() = changed(Signal.TIMERS)

    /** Called when a "Snoozed alarm" notification goes: a request to end a snooze, if one waits, took effect. */
    fun snoozesChanged() = changed(Signal.SNOOZES)

    private fun changed(what: Signal) {
        handler.post {
            val w = waiting ?: return@post
            if (w.signal != what || !w.took()) return@post
            handler.removeCallbacks(w.timeout)
            waiting = null
            handler.postDelayed({ done(true) }, SETTLE_MS)
        }
    }

    private fun start(c: Context, req: ClockRequest) {
        val onScreen = { ok: Boolean ->
            Core.info("clock: ${describe(req)}: ${if (ok) "done" else "not done"}")
            done(ok)
        }
        when (req) {
            is ClockRequest.SwitchOff -> return ClockScreen.switchOff(req, onScreen)
            is ClockRequest.SetDays -> return ClockScreen.setDays(req, onScreen)
            is ClockRequest.TimerCard -> return ClockScreen.timerCard(req, onScreen)
            is ClockRequest.PressTimer -> {
                val before = timersNow()
                if (!ClockWatcher.pressTimer(req.label, req.button)) return onScreen(false)
                return wait(req, Signal.TIMERS, took(req, before))
            }
            is ClockRequest.EndSnooze -> {
                if (!ClockWatcher.endSnooze(req.label)) return onScreen(false)
                return wait(req, Signal.SNOOZES)
            }
            is ClockRequest.DismissUpcoming -> {
                if (!ClockWatcher.dismissUpcoming(req.label, req.at)) return onScreen(false)
                return wait(req, Signal.NEXT_ALARM)
            }
            else -> {}
        }
        if (!Settings.canDrawOverlays(c)) {
            // Without it, Android blocks the request from the background.
            Core.warn("clock: can't send requests: Display over other apps is off")
            return done(false)
        }
        val i = intent(req).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val before = timersNow()
        try {
            c.startActivity(i)
        } catch (e: RuntimeException) {
            Core.warn("clock: ${i.action} refused", e)
            return done(false)
        }
        if (req is ClockRequest.StartTimer) wait(req, Signal.TIMERS, took(req, before)) else wait(req, Signal.NEXT_ALARM)
        Core.info("clock: ${describe(req)}")
    }

    /**
     * Waits for the change a request makes, for up to [WAIT_MS].
     *
     * @param took Checks whether Clock shows what it did, once the change comes; any change
     *   does by default.
     */
    private fun wait(req: ClockRequest, signal: Signal, took: () -> Boolean = { true }) {
        val timeout = Runnable {
            waiting = null
            Core.info("clock: no change after ${describe(req)}")
            done(false)
        }
        waiting = Waiting(timeout, signal, took)
        handler.postDelayed(timeout, WAIT_MS)
    }

    /**
     * Gets what checks that a timer request took effect: Clock's timers now against [before].
     * Without timers to compare, it never did.
     */
    private fun took(req: ClockRequest, before: List<SeenTimer>?): () -> Boolean = {
        val now = timersNow()
        before != null && now != null && ClockTimers.took(req, before, now)
    }

    /**
     * Gets Clock's timers as the app sees them now: the cards on its screen while it is open,
     * otherwise its notifications; null if it can't see them.
     */
    private fun timersNow(): List<SeenTimer>? =
        if (ClockScreen.showing) ClockScreen.cardsNow() else ClockWatcher.timersNow()

    private fun done(ok: Boolean) {
        lock?.takeIf { it.isHeld }?.release()
        Core.node?.clockDone(ok)
        ClockWatcher.reportAgain()
        ClockScreen.reportAgain()
    }

    /** Keeps the device awake until the request is done, even in Doze. */
    @Synchronized
    private fun hold(c: Context) {
        val l = lock ?: c.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "alarm-sync:clock")
            .apply { setReferenceCounted(false) }
            .also { lock = it }
        l.acquire(LOCK_MS)
    }

    private fun intent(req: ClockRequest): Intent = when (req) {
        is ClockRequest.SetAlarm -> Intent(AlarmClock.ACTION_SET_ALARM).setClassName(ClockWatcher.CLOCK, SET)
            .putExtra(AlarmClock.EXTRA_HOUR, req.hour.toInt())
            .putExtra(AlarmClock.EXTRA_MINUTES, req.minutes.toInt())
            // Always sent, even empty, so that Clock matches only an alarm with this label.
            .putExtra(AlarmClock.EXTRA_MESSAGE, req.label)
            .putExtra(AlarmClock.EXTRA_SKIP_UI, true)
            .apply { if (req.days.toInt() != 0) putIntegerArrayListExtra(AlarmClock.EXTRA_DAYS, calendarDays(req.days.toInt())) }
        is ClockRequest.Dismiss -> Intent(AlarmClock.ACTION_DISMISS_ALARM).setClassName(ClockWatcher.CLOCK, API).apply {
            if (req.label.isNotEmpty()) {
                putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_LABEL)
                putExtra(AlarmClock.EXTRA_MESSAGE, req.label)
            } else {
                putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_TIME)
                putExtra(AlarmClock.EXTRA_HOUR, req.hour.toInt())
                putExtra(AlarmClock.EXTRA_MINUTES, req.minutes.toInt())
            }
        }
        is ClockRequest.StartTimer -> Intent(AlarmClock.ACTION_SET_TIMER).setClassName(ClockWatcher.CLOCK, SET)
            .putExtra(AlarmClock.EXTRA_LENGTH, req.seconds.toInt())
            .putExtra(AlarmClock.EXTRA_MESSAGE, req.label)
            // A timer started without its screen deletes itself once stopped after ringing (LESSONS.md).
            .putExtra(AlarmClock.EXTRA_SKIP_UI, true)
        is ClockRequest.SwitchOff, is ClockRequest.SetDays, is ClockRequest.TimerCard -> error("made on Clock's screen")
        is ClockRequest.PressTimer, is ClockRequest.EndSnooze, is ClockRequest.DismissUpcoming ->
            error("made on Clock's notifications")
    }

    /** Gets [java.util.Calendar]'s day numbers (Sunday 1 to Saturday 7) for days as bits, bit 0 Monday to bit 6 Sunday. */
    private fun calendarDays(days: Int): ArrayList<Int> =
        ArrayList((0..6).filter { days and (1 shl it) != 0 }.map { if (it == 6) 1 else it + 2 })

    private fun describe(req: ClockRequest): String = when (req) {
        is ClockRequest.SetAlarm -> "set ${hm(req.hour, req.minutes)} \"${req.label}\" days ${req.days}"
        is ClockRequest.Dismiss -> "dismiss ${if (req.label.isEmpty()) hm(req.hour, req.minutes) else "\"${req.label}\""}"
        is ClockRequest.SwitchOff -> "switch ${hm(req.hour, req.minutes)} off"
        is ClockRequest.SetDays -> "days of ${hm(req.hour, req.minutes)} \"${req.label}\" ${req.from} to ${req.days}"
        is ClockRequest.StartTimer -> "start a ${req.seconds} s timer \"${req.label}\""
        is ClockRequest.PressTimer -> "press ${req.button} on the timer \"${req.label}\""
        is ClockRequest.TimerCard -> "press ${req.button} on the ${req.state} timer card \"${req.label}\""
        is ClockRequest.EndSnooze -> "end the snooze of \"${req.label}\""
        is ClockRequest.DismissUpcoming -> "dismiss the upcoming alarm \"${req.label}\" at ${req.at}"
    }

    private fun hm(h: UByte, m: UByte) = "%02d:%02d".format(h.toInt(), m.toInt())
}
