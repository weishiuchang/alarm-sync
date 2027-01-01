package alarmsync.app

import alarmsync.core.ClockRequest
import alarmsync.core.RingKind
import alarmsync.core.SeenTimer
import alarmsync.core.TimerButton
import alarmsync.core.TimerState
import android.app.Notification
import android.content.Context
import android.os.SystemClock
import android.service.notification.StatusBarNotification

/**
 * Reads Google Clock's timers as the app sees them (LESSONS.md):
 *
 * - while Clock is off screen, on its notifications. Running and paused timers share one, on
 *   channel `Timers v2`, in `Notification.MetricStyle`, with one metric per timer: its label, and
 *   when it reaches zero or, paused, what is left, with the label "Timer paused" instead of its
 *   own. A ringing timer has a notification of its own, with no title and its label only in its
 *   metric. Reset timers aren't shown;
 * - while Clock is open, on its screen: every timer's card, with its label, time left and buttons.
 *
 * It also finds a timer's buttons on the notification, which has them for one timer only while
 * it is the only one running or paused.
 */
object ClockTimers {
    /** The channel of Clock's running and paused timers. */
    const val TIMERS = "Timers v2"

    /** The label Clock's notification gives a paused timer in place of its own. */
    private const val PAUSED = "Timer paused"

    /**
     * One timer in a notification's metrics.
     *
     * @property label The timer's label, or "Timer paused".
     * @property zero When it reaches zero, by [SystemClock.elapsedRealtime]; null if paused.
     * @property paused What is left while it is paused, in ms; null if it runs or rings.
     */
    data class Metric(val label: String, val zero: Long?, val paused: Long?)

    /**
     * Gets the timers a notification's metrics list; empty if it has none.
     *
     * @param c The context to read the notification's style in.
     * @param n The notification.
     */
    fun metrics(c: Context, n: Notification): List<Metric> {
        val style = Notification.Builder.recoverBuilder(c, n).style as? Notification.MetricStyle ?: return emptyList()
        return style.metrics.mapNotNull { m ->
            val label = m.label?.toString() ?: return@mapNotNull null
            val t = m.value as? Notification.Metric.TimeDifference
            // A zero given as a wall-clock time instead is moved to device uptime.
            val zero = t?.zeroElapsedRealtime
                ?: t?.zeroTime?.let { SystemClock.elapsedRealtime() + (it.toEpochMilli() - System.currentTimeMillis()) }
            Metric(label, zero, t?.pausedDuration?.toMillis())
        }
    }

    /**
     * Checks whether a notification is Clock's running and paused timers. The Tab has shown a
     * ringing timer on the same channel (LESSONS.md), so a ring is never taken for it.
     */
    fun isTimers(s: StatusBarNotification): Boolean =
        s.packageName == ClockWatcher.CLOCK && s.notification.channelId == TIMERS &&
            s.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0 && !ClockWatcher.isRinging(s)

    /**
     * Gets a ringing timer's label, from its notification's metrics; empty if it has none.
     *
     * @param c The context to read the notification's style in.
     * @param n The ringing timer's notification.
     */
    fun ringLabel(c: Context, n: Notification): String = metrics(c, n).firstOrNull()?.label ?: ""

    /**
     * Gets every timer that runs, is paused or rings, from Clock's notifications. A paused timer
     * comes without its label, as Clock hides it.
     *
     * @param c The context to read the notifications' styles in.
     * @param all The notifications the app can see.
     */
    fun fromNotifications(c: Context, all: Array<StatusBarNotification>): List<SeenTimer> {
        val wall = System.currentTimeMillis()
        val up = SystemClock.elapsedRealtime()
        val seen = ArrayList<SeenTimer>()
        for (s in all) {
            if (isTimers(s)) {
                for (m in metrics(c, s.notification)) {
                    seen += when {
                        m.paused != null -> SeenTimer(if (m.label == PAUSED) "" else m.label, TimerState.PAUSED, 0, m.paused)
                        m.zero != null -> SeenTimer(m.label, TimerState.RUNNING, wall + (m.zero - up), 0)
                        else -> continue
                    }
                }
            } else if (ClockWatcher.isRinging(s) && ClockWatcher.kind(s.notification) == RingKind.TIMER) {
                val m = metrics(c, s.notification).firstOrNull() ?: continue
                seen += SeenTimer(m.label, TimerState.RINGING, m.zero?.let { wall + (it - up) } ?: wall, 0)
            }
        }
        return seen
    }

    /**
     * One timer card on Clock's screen, as read.
     *
     * @property label What its `timer_label` shows.
     * @property time What its `timer_text` shows: "09:58", or "−00:01" once it rings.
     * @property playPause Its play button's description, "Pause …" or "Start …"; null if none.
     * @property reset True if it shows a Reset or Stop button; false otherwise.
     */
    data class Card(
        val label: String,
        val time: String,
        val playPause: String?,
        val reset: Boolean,
    )

    /**
     * Gets a timer from its card on Clock's screen, or null if the card can't be read:
     * - no Reset button: reset;
     * - its time below zero ("−00:01"): ringing;
     * - its play button reading "Pause …": running, otherwise paused.
     */
    fun fromCard(c: Card): SeenTimer? {
        val ms = ClockText.timerTime(c.time) ?: return null
        val wall = System.currentTimeMillis()
        return when {
            !c.reset -> SeenTimer(c.label, TimerState.RESET, 0, ms.coerceAtLeast(0))
            ms < 0 -> SeenTimer(c.label, TimerState.RINGING, wall + ms, 0)
            c.playPause?.startsWith("Pause") == true -> SeenTimer(c.label, TimerState.RUNNING, wall + ms, 0)
            c.playPause?.startsWith("Start") == true -> SeenTimer(c.label, TimerState.PAUSED, 0, ms.coerceAtLeast(1))
            else -> null
        }
    }

    /**
     * Checks whether a timer card shows what pressing this button on it did.
     *
     * @param before The card before the press.
     * @param after The card now.
     */
    fun pressedTo(button: TimerButton, before: SeenTimer, after: SeenTimer): Boolean = when (button) {
        TimerButton.PAUSE -> after.state == TimerState.PAUSED
        TimerButton.RESUME -> after.state == TimerState.RUNNING
        TimerButton.RESET -> after.state == TimerState.RESET
        TimerButton.ADD_MINUTE -> after.state == TimerState.RUNNING &&
            (before.state == TimerState.RINGING || after.end - before.end > MINUTE_MS / 2)
        TimerButton.RESET_ALL, TimerButton.DELETE -> false
    }

    private const val MINUTE_MS = 60_000L

    /**
     * Checks whether Clock's timers show what a request to them did, from the timers before it
     * and now, as its notifications or its screen show them:
     * - a timer started: one more running with its label;
     * - Pause: one more paused; Resume: one fewer;
     * - Add 1 min: its end later by over half a minute;
     * - Reset, pressed on the one timer, which is paused: one fewer running or paused;
     * - "Reset all": none left running or paused.
     *
     * Any other change, as Clock can make to its notification before the request shows there,
     * is no answer: the node would go on to read the timers from before the request as Clock's
     * since, and a copy just started, missing from them, as one a person reset (LESSONS.md).
     */
    fun took(req: ClockRequest, before: List<SeenTimer>, now: List<SeenTimer>): Boolean {
        fun List<SeenTimer>.running(label: String) = filter { it.state == TimerState.RUNNING && it.label == label }
        fun List<SeenTimer>.paused() = count { it.state == TimerState.PAUSED }
        fun List<SeenTimer>.unexpired() = count { it.state == TimerState.RUNNING || it.state == TimerState.PAUSED }
        return when (req) {
            is ClockRequest.StartTimer -> now.running(req.label).size > before.running(req.label).size
            is ClockRequest.PressTimer -> when (req.button) {
                TimerButton.PAUSE -> now.paused() > before.paused()
                TimerButton.RESUME -> now.paused() < before.paused()
                TimerButton.ADD_MINUTE -> {
                    val was = before.running(req.label).maxOfOrNull { it.end }
                    was != null && now.running(req.label).any { it.end - was > MINUTE_MS / 2 }
                }
                TimerButton.RESET -> now.unexpired() < before.unexpired()
                TimerButton.RESET_ALL -> now.unexpired() == 0
                TimerButton.DELETE -> false
            }
            else -> false
        }
    }

    /**
     * Which timer cards on Clock's screen show their time as it is. As Clock comes back on
     * screen, a running or ringing card can show the time it had when Clock last left, until it
     * next ticks: read then, the Tab's timers seemed moved by as long as Clock had been away, and
     * were shared as changed by a person (LESSONS.md). So a counting card is read once its time
     * has changed since it was first seen on this showing of Clock; a paused or reset one at
     * once, as its time stands still.
     */
    class Ticks {
        /** The time each counting card showed when first seen, by its key. */
        private val first = HashMap<String, String>()

        /** The counting cards seen to tick, by key. */
        private val ticking = HashSet<String>()

        /**
         * Gets, for each card shown now, in order, whether its time can be read; forgets the
         * cards no longer shown, as one shown again can show an old time again.
         */
        fun live(cards: List<Card>): List<Boolean> {
            val keys = keys(cards)
            first.keys.retainAll(keys.toSet())
            ticking.retainAll(keys.toSet())
            return cards.zip(keys).map { (c, k) ->
                if (!counting(c) || k in ticking) return@map true
                val was = first.getOrPut(k) { c.time }
                (was != c.time).also { if (it) ticking += k }
            }
        }

        /** Forgets every card, as Clock left the screen. */
        fun clear() {
            first.clear()
            ticking.clear()
        }

        /** Gets each card's key: its label, and its place among the cards with that label. */
        private fun keys(cards: List<Card>): List<String> {
            val seen = HashMap<String, Int>()
            return cards.map { c -> "${c.label}\u0000${seen.merge(c.label, 1, Int::plus)}" }
        }

        /** Checks whether a card's time counts: it runs or rings. */
        private fun counting(c: Card): Boolean =
            fromCard(c)?.state.let { it == TimerState.RUNNING || it == TimerState.RINGING }
    }

    /**
     * Gets the button on Clock's timers notification for a request, or null if the notification
     * doesn't offer it: one timer's buttons only while it is the only one, and the one checked by
     * its label unless Clock hides that (paused); "Reset all" only while several run.
     *
     * @param c The context to read the notification's style in.
     * @param s Clock's timers notification.
     * @param label The label of the timer the request is for.
     * @param button The button the request presses.
     */
    fun button(c: Context, s: StatusBarNotification, label: String, button: TimerButton): Notification.Action? {
        val n = s.notification
        val actions = n.actions ?: return null
        val m = metrics(c, n)
        if (button == TimerButton.RESET_ALL) {
            return if (m.size > 1) actions.firstOrNull { title(it).startsWith("reset") } ?: actions.firstOrNull() else null
        }
        val one = m.singleOrNull() ?: return null
        val paused = one.paused != null
        if (!paused && one.label != label) return null
        val (want, index) = when (button) {
            TimerButton.PAUSE -> if (paused) return null else "pause" to 0
            TimerButton.ADD_MINUTE -> if (paused) return null else "add 1 min" to 1
            TimerButton.RESUME -> if (!paused) return null else "resume" to 0
            TimerButton.RESET -> if (!paused) return null else "reset" to 1
            else -> return null
        }
        return actions.firstOrNull { title(it) == want } ?: actions.getOrNull(index)
    }

    private fun title(a: Notification.Action): String = a.title?.toString()?.lowercase() ?: ""
}
