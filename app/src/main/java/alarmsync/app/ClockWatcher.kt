package alarmsync.app

import alarmsync.core.RingKind
import alarmsync.core.SeenTimer
import alarmsync.core.TimerButton
import alarmsync.core.Upcoming
import android.app.Notification
import android.app.PendingIntent
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import java.time.ZoneId

/**
 * Watches Google Clock's notifications. It tells the node:
 * - when a ring starts or ends. A ring is a Clock notification flagged as a foreground service
 *   that isn't a group summary; the stopwatch never carries the flag (LESSONS.md);
 * - the "Upcoming alarm" notifications, each time they change;
 * - Clock's timers, once its notifications for them settle, while Clock is off screen: on screen
 *   Clock hides them, and [ClockScreen] reads its cards instead;
 * - when a "Snoozed alarm" notification comes or goes.
 *
 * It presses the buttons the node asks for: Stop on a ring, a timer's on its notification, and
 * "Dismiss alarm" on a snooze or an upcoming alarm. A notification that doesn't read as
 * LESSONS.md describes is reported to [ClockTrouble].
 */
class ClockWatcher : NotificationListenerService() {
    private val handler = Handler(Looper.getMainLooper())
    private val timersReport = Runnable { reportTimers() }

    private var ringing: Map<String, StatusBarNotification> = emptyMap()

    /** When each ring was first seen: Clock posts its notification again as it changes. */
    private var ringSince: Map<String, Long> = emptyMap()

    /** The "Upcoming alarm" notifications showing, by key; null until read. */
    private var upcoming: Map<String, Upcoming>? = null

    /** The "Snoozed alarm" notifications showing: each one's label, by key. */
    private var snoozed: Map<String, String> = emptyMap()

    /** Clock's timer notifications as last seen, to tell when they change. */
    private var timers: List<String> = emptyList()

    override fun onListenerConnected() {
        instance = this
        Core.start(this)
        SyncService.start(this)
        recompute()
    }

    override fun onListenerDisconnected() {
        instance = null
        handler.removeCallbacksAndMessages(null)
        upcoming = null
        Core.node?.upcomingShown(null)
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (sbn.packageName != CLOCK) return
        val n = sbn.notification
        if (n.channelId == MISSED && n.flags and Notification.FLAG_GROUP_SUMMARY == 0) {
            Core.node?.autoSilenced()
        }
        recompute()
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification, rankingMap: RankingMap, reason: Int) {
        if (sbn.packageName == CLOCK) recompute()
    }

    /** Compares Clock's notifications with the last known ones, and tells the node what changed. */
    @Synchronized
    private fun recompute() {
        val all = try {
            activeNotifications ?: return
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return
        }
        val now = all.filter(::isRinging).associateBy { it.key }
        val node = Core.node
        for ((key, s) in now) {
            if (key in ringing) continue
            if (stopButton(s.notification) == null) ClockTrouble.notification("a ring has no buttons ($key)")
            val kind = kind(s.notification)
            // A ringing timer has no title: its label is in its metrics.
            val label = if (kind == RingKind.TIMER) ClockTimers.ringLabel(this, s.notification) else label(s.notification)
            node?.ringStarted(key, kind, label)
        }
        for (key in ringing.keys) {
            if (key !in now) node?.ringEnded(key)
        }
        ringing = now
        ringSince = now.mapValues { (key, s) -> ringSince[key] ?: s.postTime }
        val zone = ZoneId.systemDefault()
        val soon = all.filter { it.packageName == CLOCK && it.notification.channelId == UPCOMING }
            .filter { it.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0 }
            .mapNotNull { s ->
                val n = s.notification
                val text = n.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString() ?: ""
                val ring = ClockText.upcoming(n.sortKey, text, zone)
                if (ring == null) ClockTrouble.notification("an upcoming alarm reads \"$text\" (${n.sortKey})")
                ring?.let { s.key to Upcoming(it.first, it.second) }
            }
            .toMap()
        if (soon != upcoming) {
            upcoming = soon
            node?.upcomingShown(soon.values.sortedWith(compareBy({ it.at }, { it.label })))
        }
        val snoozes = all.filter { it.packageName == CLOCK && it.notification.channelId == SNOOZED }
            .filter { it.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0 }
            .mapNotNull { s ->
                val text = s.notification.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString() ?: ""
                val read = ClockText.snoozed(text)
                if (read == null) ClockTrouble.notification("a snoozed alarm reads \"$text\"")
                read?.let { s.key to it }
            }
            .toMap()
        for ((key, z) in snoozes) {
            if (key !in snoozed) node?.snoozed(z.third, z.first.toUByte(), z.second.toUByte())
        }
        for ((key, label) in snoozed) {
            if (key in snoozes) continue
            ClockRequests.snoozesChanged()
            node?.snoozeGone(label)
        }
        snoozed = snoozes.mapValues { it.value.third }
        val timerMetrics = all.filter { ClockTimers.isTimers(it) || (isRinging(it) && kind(it.notification) == RingKind.TIMER) }
            .map { it to ClockTimers.metrics(this, it.notification) }
        if (timerMetrics.any { (s, m) -> ClockTimers.isTimers(s) && m.isEmpty() }) {
            ClockTrouble.notification("the timers notification lists no timers")
        }
        val shown = timerMetrics.map { (s, m) -> "${s.key} $m" }
        if (shown != timers) {
            timers = shown
            ClockRequests.timersChanged()
            timersLater(SETTLE_MS)
        }
    }

    /** Tells the node Clock's timers after [delay] ms, unless a later change comes first. */
    private fun timersLater(delay: Long) {
        handler.removeCallbacks(timersReport)
        handler.postDelayed(timersReport, delay)
    }

    /**
     * Tells the node Clock's timers as its notifications show them: every one that runs, is
     * paused or rings. Not while Clock is on screen, where it hides them, nor until they had time
     * to come back once it left; and not without usage access, which tells when Clock is on
     * screen ([ClockAccess]).
     */
    private fun reportTimers() {
        if (!ClockAccess.seesUsage(this) || ClockAccess.clockInFront() || ClockScreen.showing) return
        val since = SystemClock.uptimeMillis() - ClockAccess.leftAt
        if (since < BACK_MS) return timersLater(BACK_MS - since)
        val all = try {
            activeNotifications ?: return
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return
        }
        val seen = ClockTimers.fromNotifications(this, all)
        if (seen.isEmpty() && since < LATE_MS) {
            // Timers Clock showed as it left come back on a notification that can be late:
            // without it, they would all read as reset.
            return timersLater(SETTLE_MS)
        }
        Core.node?.timersSeen(seen, true)
    }

    /** Presses a button on Clock's timers notification; returns false if it doesn't offer it. */
    @Synchronized
    private fun pressTimerButton(label: String, button: TimerButton): Boolean {
        val all = try {
            activeNotifications ?: return false
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return false
        }
        val n = all.filter(ClockTimers::isTimers).singleOrNull() ?: return false
        val action = ClockTimers.button(this, n, label, button) ?: return false
        return try {
            action.actionIntent.send()
            Core.info("pressed ${action.title} on Clock's timers")
            true
        } catch (e: PendingIntent.CanceledException) {
            Core.warn("${action.title} button gone on Clock's timers", e)
            false
        }
    }

    /** Presses "Dismiss alarm" on the "Snoozed alarm" notification for this label; false if there is none. */
    @Synchronized
    private fun dismissSnooze(label: String): Boolean {
        val all = try {
            activeNotifications ?: return false
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return false
        }
        val s = all.filter { it.packageName == CLOCK && it.notification.channelId == SNOOZED }
            .filter { it.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0 }
            .firstOrNull { snoozed[it.key] == label } ?: return false
        val action = s.notification.actions?.singleOrNull() ?: return false
        return try {
            action.actionIntent.send()
            Core.info("pressed ${action.title} on the snooze of \"$label\"")
            true
        } catch (e: PendingIntent.CanceledException) {
            Core.warn("Dismiss alarm gone on the snooze of \"$label\"", e)
            false
        }
    }

    /**
     * Presses "Dismiss alarm" on the "Upcoming alarm" notification of the alarm with this label
     * that rings at this time; false if there is none. It shows nothing: Clock deletes the alarm
     * if it rings once, and else skips this ring.
     */
    @Synchronized
    private fun dismissUpcoming(label: String, at: Long): Boolean {
        val all = try {
            activeNotifications ?: return false
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return false
        }
        val want = Upcoming(at, label)
        val s = all.firstOrNull { upcoming?.get(it.key) == want } ?: return false
        val action = s.notification.actions?.singleOrNull() ?: return false
        return try {
            action.actionIntent.send()
            Core.info("pressed ${action.title} on the upcoming alarm \"$label\"")
            true
        } catch (e: PendingIntent.CanceledException) {
            Core.warn("Dismiss alarm gone on the upcoming alarm \"$label\"", e)
            false
        }
    }

    /**
     * Presses Stop on every ring Clock shows that it posted by this time, whether the node knows
     * of it or not, and tells the node which first. Nothing ringing presses nothing.
     *
     * @param by The latest time a ring may have started, in ms since 1970: a ring that starts
     *   later is a new one, which the stop doesn't cover.
     */
    @Synchronized
    private fun silenceRings(by: Long) {
        val all = try {
            activeNotifications ?: return
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return
        }
        val rings = all.filter { isRinging(it) && (ringSince[it.key] ?: it.postTime) <= by }
        if (rings.isEmpty()) return
        Core.node?.silencing(rings.map { it.key })
        rings.forEach(::pressStopOn)
    }

    /** Presses Stop on each ringing notification whose key is listed. */
    @Synchronized
    private fun pressStop(keys: List<String>) {
        val all = try {
            activeNotifications ?: return
        } catch (e: RuntimeException) {
            Core.warn("can't read notifications", e)
            return
        }
        all.filter { it.key in keys && isRinging(it) }.forEach(::pressStopOn)
    }

    /** Presses Stop on a ring's notification. */
    private fun pressStopOn(s: StatusBarNotification) {
        val stop = stopButton(s.notification)
        if (stop == null) {
            ClockTrouble.notification("no Stop button on ${s.key}")
            return
        }
        try {
            stop.actionIntent.send()
            Core.info("pressed Stop on ${s.key}")
        } catch (e: PendingIntent.CanceledException) {
            Core.warn("Stop button gone on ${s.key}", e)
        }
    }

    companion object {
        /** Google Clock's package. */
        const val CLOCK = "com.google.android.deskclock"

        /** The channel of Clock's "alarm automatically silenced" notice. */
        const val MISSED = "Missed Alarms v2"

        /** The channel of Clock's "Upcoming alarm" notification, posted under 2 h before a ring. */
        const val UPCOMING = "Upcoming Alarms v2"

        /** The channel of Clock's "Snoozed alarm" notification. */
        const val SNOOZED = "Snoozed Alarms v2"

        /** How long Clock's timer notifications must settle before the node is told of them. */
        private const val SETTLE_MS = 400L

        /** How long Clock takes to post its timers notification again once it leaves the screen: 1.5 s (LESSONS.md), and a margin. */
        private const val BACK_MS = 2_500L

        /** How long to wait for that notification, once Clock left the screen, before going without it. */
        private const val LATE_MS = 10_000L

        @Volatile private var instance: ClockWatcher? = null

        /** Presses Stop on the rings with these keys. Called by the node. */
        fun press(keys: List<String>) {
            val w = instance
            if (w == null) Core.warn("can't press Stop: notification access is off") else w.pressStop(keys)
        }

        /** Presses Stop on every ring posted by this time, in ms since 1970. Called by the node. */
        fun silence(by: Long) {
            val w = instance
            if (w == null) Core.warn("can't press Stop: notification access is off") else w.silenceRings(by)
        }

        /** Presses "Dismiss alarm" on the upcoming alarm with this label and ring time; returns false if it can't. */
        fun dismissUpcoming(label: String, at: Long): Boolean = instance?.dismissUpcoming(label, at) ?: false

        /** Presses a button on Clock's timers notification; returns false if it can't. */
        fun pressTimer(label: String, button: TimerButton): Boolean = instance?.pressTimerButton(label, button) ?: false

        /** Presses "Dismiss alarm" on the snooze of the alarm with this label; returns false if it can't. */
        fun endSnooze(label: String): Boolean = instance?.dismissSnooze(label) ?: false

        /** Tells the node Clock's timers once they come back on its notifications: called when Clock leaves the screen. */
        fun clockLeft() {
            val w = instance ?: return
            w.handler.post { w.timersLater(BACK_MS) }
        }

        /**
         * Tells the node Clock's timers again, changed or not: called once a request to Clock is
         * done, as the node passes over what Clock shows while one is under way.
         */
        fun reportAgain() {
            val w = instance ?: return
            w.handler.post { w.timersLater(0) }
        }

        /**
         * Gets every timer that runs, is paused or rings, from Clock's notifications now; null
         * without notification access.
         */
        fun timersNow(): List<SeenTimer>? {
            val w = instance ?: return null
            val all = try {
                w.activeNotifications
            } catch (e: RuntimeException) {
                Core.warn("can't read notifications", e)
                null
            } ?: return null
            return ClockTimers.fromNotifications(w, all)
        }

        /** Checks whether a notification is one of Clock's rings. */
        fun isRinging(s: StatusBarNotification): Boolean {
            val f = s.notification.flags
            return s.packageName == CLOCK &&
                f and Notification.FLAG_FOREGROUND_SERVICE != 0 &&
                f and Notification.FLAG_GROUP_SUMMARY == 0
        }

        private fun titles(n: Notification): List<String> =
            n.actions?.map { it.title?.toString()?.lowercase() ?: "" } ?: emptyList()

        /**
         * Gets whether a ring is an alarm or a timer: an alarm has Snooze, a timer Add 1 min.
         * Without either (another language), a timer's ring is flagged ongoing and an alarm's isn't.
         */
        fun kind(n: Notification): RingKind {
            val t = titles(n)
            return when {
                "snooze" in t -> RingKind.ALARM
                "add 1 min" in t -> RingKind.TIMER
                n.flags and Notification.FLAG_ONGOING_EVENT != 0 -> RingKind.TIMER
                else -> RingKind.ALARM
            }
        }

        /** Gets a ring's label: the title Clock gives it, or empty. */
        fun label(n: Notification): String = n.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString() ?: ""

        /**
         * Gets a ring's Stop button: the one titled "Stop", or else by position, last on an alarm
         * ([Snooze, Stop]) and first on a timer ([Stop, Add 1 min]).
         */
        fun stopButton(n: Notification): Notification.Action? {
            val actions = n.actions ?: return null
            actions.firstOrNull { it.title?.toString().equals("Stop", ignoreCase = true) }?.let { return it }
            return if (kind(n) == RingKind.ALARM) actions.lastOrNull() else actions.firstOrNull()
        }
    }
}
