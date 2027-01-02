package alarmsync.app

import alarmsync.core.Card
import alarmsync.core.CardDay
import alarmsync.core.ClockRequest
import alarmsync.core.PauseLine
import alarmsync.core.SeenTimer
import alarmsync.core.TimerButton
import alarmsync.core.TimerState
import android.accessibilityservice.AccessibilityService
import android.app.KeyguardManager
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import java.time.LocalTime
import java.time.ZonedDateTime

/**
 * Reads Google Clock's screen, and acts on it, as an accessibility service that sees no other app
 * (`res/xml/clock_screen.xml`). While Clock is open and the device unlocked, it tells the node
 * what a person does to alarms there:
 *
 * - the alarm list's cards, each one's time, label, days and switch, whenever they change: alarms
 *   switched on or off, or made;
 * - an alarm's editor as it opens, for its pause, which the list doesn't show;
 * - an alarm changed and saved in its editor, or deleted there. Clock reports no click on Save or
 *   Delete, since the editor closes with it, so the service goes by what Clock says once the list
 *   shows again: "Alarm set for …" or "Alarm deleted" (LESSONS.md);
 * - the timer cards it holds, whenever one changes: while Clock is open, it posts no notification
 *   for its timers;
 * - what the screen shows, whenever that changes: the alarm list, with no editor over it, and
 *   timer cards. The node acts on cards only while they show.
 *
 * It also acts on Clock's screen when the node asks, as no request can: it switches an alarm off,
 * gives it other days or deletes it in its editor, or presses a timer card's button; and once the
 * app brought Clock forward, it goes back from Clock, unless a person has tapped it since it came.
 * [ClockAccess] turns it on only while Clock is in front, and off the rest of the time.
 */
class ClockScreen : AccessibilityService() {
    private val handler = Handler(Looper.getMainLooper())
    private val reader = Runnable { read() }
    private val watcher = Runnable { watch() }
    private var open = false
    private var cards: List<Card> = emptyList()

    /** How many cards Clock's screen last held without showing them, so that a change is logged once. */
    private var hidden = 0

    /** The timer cards last told to the node. */
    private var timers: List<SeenTimer> = emptyList()

    /** The timer cards as last read, while Clock is open: those whose time shows as it is. */
    private var shown: List<SeenTimer> = emptyList()

    /** Every timer card as last read, with its buttons, to know the card a person's tap was on. */
    private var onScreen: List<TimerSeen> = emptyList()

    /** A timer card whose Delete a person tapped, until the screen shows it gone or it expires. */
    private var deleting: Deleting? = null

    /** Which counting timer cards have ticked since Clock came on screen. */
    private val ticks = ClockTimers.Ticks()

    /** The card last tapped on the alarm list: the alarm whose editor opens next. */
    private var tapped: Card? = null

    /** The editor open now, or closed and waiting for Clock to say what it did; null if none. */
    private var editing: Editing? = null

    /** True while the service itself works Clock's screen: what Clock shows meanwhile is its own doing. */
    private var acting = false
        set(v) {
            if (field && !v) actedAt = SystemClock.uptimeMillis()
            field = v
        }

    /** When the service last stopped working Clock's screen, by [SystemClock.uptimeMillis]. */
    private var actedAt = 0L

    /** True once a person has tapped Clock since it came on screen: it is theirs, and stays. */
    private var used = false

    /** What to report once Clock has gone back, while the service presses Back for the node. */
    private var leaving: ((Boolean) -> Unit)? = null

    /** What the screen showed as last told to the node: the alarm list, and timer cards; null until told. */
    private var view: Pair<Boolean, Boolean>? = null

    override fun onServiceConnected() {
        instance = this
        Core.start(this)
        SyncService.start(this)
        later()
    }

    override fun onAccessibilityEvent(e: AccessibilityEvent) {
        if (e.packageName?.toString() != ClockWatcher.CLOCK) return
        // The service's own press can be reported after it is done with it.
        if (e.eventType == AccessibilityEvent.TYPE_VIEW_CLICKED && !acting && SystemClock.uptimeMillis() - actedAt > ACTED_MS) {
            used = true
            // A card's tap carries the card's description; a tap on its switch doesn't read as one.
            e.contentDescription?.let { ClockText.card(it.toString()) }?.let { tapped = it }
            if (onScreen.isNotEmpty()) timerTapped(e)
        }
        later()
    }

    override fun onInterrupt() {}

    /**
     * Takes note of a person's tap on Clock's timers, and of the card if it was on its Delete. A
     * read can't show that a card went, as the screen may show only some; so the card is known
     * by the button, among the cards read last, or by the tap's description ("Delete 10 minutes
     * timer"), as the button can be gone by the time its tap is reported. The node hears of it
     * once the screen shows one card fewer with that label.
     */
    private fun timerTapped(e: AccessibilityEvent) {
        val said = e.contentDescription?.toString()
        val source = e.source
        val t = onScreen.firstOrNull { source != null && it.nodes["delete_button"] == source }
            ?: onScreen.firstOrNull { said != null && it.nodes["delete_button"]?.contentDescription?.toString() == said }
        Core.info(
            "clock: a person tapped \"${said ?: e.text.joinToString()}\" on Clock's timers" +
                (if (source == null) ", its button gone" else "") + (if (t != null) ": a card's Delete" else ""),
        )
        val s = t?.let { ClockTimers.fromCard(it.card) } ?: return
        deleting = Deleting(s, onScreen.count { it.card.label == s.label }, SystemClock.uptimeMillis() + DELETED_MS)
    }

    /** Tells the node of a card a person deleted, once the screen shows it gone. */
    private fun deletedSeen(seen: Seen) {
        val d = deleting ?: return
        if (SystemClock.uptimeMillis() > d.until) {
            deleting = null
            Core.info("clock: the timer card \"${d.card.label}\" stayed after its Delete was tapped")
        } else if (seen.timers.count { it.card.label == d.card.label } < d.had) {
            deleting = null
            Core.node?.timerDeleted(d.card)
        }
    }

    override fun onUnbind(intent: Intent?): Boolean {
        instance = null
        left()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        instance = null
        handler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }

    /** Reads the screen once Clock's events settle: it sends many for one change. */
    private fun later() {
        handler.removeCallbacks(reader)
        handler.postDelayed(reader, SETTLE_MS)
    }

    /** Reads Clock's screen and tells the node what changed. */
    private fun read() {
        val root = clockRoot() ?: return left()
        if (!open) {
            open = true
            Core.node?.clockShown(true)
            handler.postDelayed(watcher, WATCH_MS)
        }
        if (acting) return
        val seen = Seen().also { walk(root, it, 0) }
        deletedSeen(seen)
        onScreen = seen.timers
        report(seen)
        viewSeen(seen)
        ClockRequests.screenRead()
    }

    /** Tells the node what changed on Clock's screen, as [seen] shows it. */
    private fun report(seen: Seen) {
        if (seen.hidden != hidden) {
            hidden = seen.hidden
            if (hidden > 0) Core.info("Clock's screen holds $hidden alarm or timer cards that it doesn't show: left out")
        }
        timersSeen(seen)
        if (seen.days.isNotEmpty()) return editorSeen(seen)
        // A picker over the editor, or another of Clock's tabs.
        if (seen.cards.isEmpty()) return
        editing?.let { if (!closed(it, seen)) return }
        val read = seen.cards.mapNotNull { ClockText.card(it) }
        if (read.size < seen.cards.size) {
            val bad = seen.cards.first { ClockText.card(it) == null }
            ClockTrouble.screen("an alarm card reads \"$bad\"")
        }
        if (read.isNotEmpty() && read != cards) {
            cards = read
            Core.node?.clockCards(read)
        }
    }

    /**
     * Tells the node what the screen shows, if that changed: the alarm list, with no editor over
     * it or waiting for what it did, and the Timers tab, by its cards, or by its keypad when it
     * holds no timers (`#timer_setup_digit_0`…, LESSONS.md).
     */
    private fun viewSeen(seen: Seen) {
        val v = (seen.days.isEmpty() && seen.cards.isNotEmpty() && editing == null) to (seen.timers.isNotEmpty() || seen.keypad)
        if (v == view) return
        view = v
        Core.node?.clockView(v.first, v.second)
    }

    /**
     * Tells the node the timer cards Clock holds, if they changed: a list that scrolls holds only
     * some, so they aren't all of Clock's timers. A countdown changes nothing, and a counting
     * card is left out until it ticks ([ClockTimers.Ticks]).
     */
    private fun timersSeen(seen: Seen) {
        val live = ticks.live(seen.timers.map { it.card })
        if (seen.timers.isEmpty()) {
            shown = emptyList()
            return
        }
        if (seen.timers.any { ClockTimers.fromCard(it.card) == null }) {
            val bad = seen.timers.first { ClockTimers.fromCard(it.card) == null }.card
            ClockTrouble.screen("a timer card reads \"${bad.label}\" \"${bad.time}\" \"${bad.playPause}\"")
        }
        val read = seen.timers.zip(live).filter { it.second }.mapNotNull { ClockTimers.fromCard(it.first.card) }
        shown = read
        if (read.isEmpty() || sameTimers(read, timers)) return
        timers = read
        ClockRequests.timersChanged()
        Core.node?.timersSeen(read, false)
    }

    /**
     * Takes note of the editor as it shows now: the alarm it opened for, and what it holds. The
     * first time its "Pause alarm" line shows, tells the node: a pause set before the app could
     * see it is shared.
     */
    private fun editorSeen(seen: Seen) {
        val ed = editing ?: Editing(tapped).also {
            editing = it
            tapped = null
        }
        ed.closedAt = 0L
        val e = editor(seen, ed.from) ?: return
        val from = ed.from
        if (ed.last == null && from != null && (from.hour.toInt() to from.minutes.toInt()) != (e.hour to e.minutes)) {
            // The tap was another card's: this editor is for an alarm being made.
            ed.from = null
        }
        ed.last = e
        if (ed.opened == null && e.pause != PauseLine.Absent) {
            ed.opened = e.pause
            Core.node?.clockEditor(e.card(ZonedDateTime.now()), e.pause)
        }
    }

    /**
     * Tells the node what the editor did, once the list shows again and Clock says so: "Alarm
     * deleted" for the alarm it opened for, unless that alarm's card is still there; "Alarm set
     * for …" for a change saved. Neither within [SAID_MS] means it closed unsaved.
     *
     * @return False while still waiting; true once done.
     */
    private fun closed(ed: Editing, seen: Seen): Boolean {
        val now = SystemClock.uptimeMillis()
        if (ed.closedAt == 0L) ed.closedAt = now
        val said = seen.snackbar
        val from = ed.from
        when {
            said == DELETED -> if (from != null && seen.cards.none { ClockText.card(it) == from }) {
                Core.info("deleted in Clock: ${from.hour}:${"%02d".format(from.minutes.toInt())}")
                Core.node?.clockDeleted(from)
            }
            said?.startsWith(SET) == true -> {
                val last = ed.last
                val to = last?.card(ZonedDateTime.now())
                val paused = last != null && last.pause != PauseLine.Absent && last.pause != ed.opened
                if (from != null && to != null && (to != from || paused)) Core.node?.clockEdited(from, to, last.pause)
            }
            now - ed.closedAt < SAID_MS -> {
                handler.postDelayed(reader, SAID_MS)
                return false
            }
        }
        editing = null
        return true
    }

    /** Watches, every few seconds while Clock is open, that it still is: its leaving sends this service no event. */
    private fun watch() {
        if (!open) return
        if (clockRoot() == null) left() else handler.postDelayed(watcher, WATCH_MS)
    }

    /**
     * Tells the node Clock left the screen, the device locked or the service was turned off: an
     * editor left open saved nothing.
     */
    private fun left() {
        handler.removeCallbacks(watcher)
        gone(true)
        cards = emptyList()
        timers = emptyList()
        ticks.clear()
        tapped = null
        editing = null
        used = false
        view = null
        if (open) {
            open = false
            shown = emptyList()
            onScreen = emptyList()
            deleting = null
            Core.node?.clockShown(false)
        }
    }

    /** Gets the alarm an editor shows, or null if it can't be read. */
    private fun editor(seen: Seen, from: Card?): Editor? {
        val time = seen.clock.firstNotNullOfOrNull { ClockText.time(it) }
        if (time == null) {
            ClockTrouble.screen("an alarm's editor shows its time as \"${seen.clock.joinToString(" / ")}\"")
            return null
        }
        val days = ClockText.days(seen.days)
        if (days == null) {
            ClockTrouble.screen("an alarm's editor names its days ${seen.days.map { it.first }}")
            return null
        }
        val pause = ClockText.pause(seen.pause)
        if (pause == null) {
            ClockTrouble.screen("an alarm's editor reads \"${seen.pause}\" for its pause")
            return null
        }
        // Clock names an alarm without a label "Alarm" (LESSONS.md).
        val label = if (seen.label == NO_LABEL && from?.label.isNullOrEmpty()) "" else seen.label
        val day = if (days != 0) CardDay.Days(days.toUByte()) else ClockText.editorDay(seen.first, seen.second)
        return Editor(time.first, time.second, label, day, pause)
    }

    /** Switches an alarm off on the alarm list, for the node's request, and reports with [done]. */
    private fun switchOff(r: ClockRequest.SwitchOff, done: (Boolean) -> Unit) {
        seek({ same(it, r.hour, r.minutes, r.label, r.days) }, missing = { done(false) }) { card ->
            val switch = find(card) { id(it) == "onoff" } ?: return@seek done(false)
            if (ticked(switch)) {
                if (!switch.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return@seek done(false)
                switch.refresh()
            }
            // Reported before the cards are read again, so the node knows the change for its own.
            done(!ticked(switch))
        }
    }

    /**
     * Gives an alarm other days on Clock's screen, for the node's request, and reports with
     * [done]: opens its editor from its card, ticks the days named and no others, and saves. Only
     * from the alarm list, so as not to take over an editor a person has open; anything
     * unexpected leaves the editor unsaved.
     */
    private fun setDays(r: ClockRequest.SetDays, done: (Boolean) -> Unit) {
        val root = clockRoot() ?: return done(false)
        val seen = Seen().also { walk(root, it, 0) }
        if (seen.days.isNotEmpty() || seen.cards.isEmpty()) return done(false)
        acting = true
        val finish = { ok: Boolean ->
            acting = false
            later()
            // Reported before the cards are read again, so the node knows the change for its own.
            done(ok)
        }
        seek({ same(it, r.hour, r.minutes, r.label, r.from) }, missing = { finish(false) }) { card ->
            if (!card.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return@seek finish(false)
            handler.postDelayed({ tick(r, finish) }, STEP_MS)
        }
    }

    /**
     * Deletes an alarm on Clock's screen, for the node's request, and reports with [done]: opens
     * its editor from its card, checks that it is that alarm's, presses Delete, and reports it
     * done once the list no longer shows its card. Only from the alarm list, as [setDays];
     * anything unexpected leaves the editor unsaved.
     */
    private fun deleteAlarm(r: ClockRequest.DeleteAlarm, done: (Boolean) -> Unit) {
        val root = clockRoot() ?: return done(false)
        val seen = Seen().also { walk(root, it, 0) }
        if (seen.days.isNotEmpty() || seen.cards.isEmpty()) return done(false)
        acting = true
        val finish = { ok: Boolean ->
            acting = false
            later()
            // Reported before the cards are read again, so the node knows the change for its own.
            done(ok)
        }
        val shows = { card: AccessibilityNodeInfo -> same(card, r.hour, r.minutes, r.label, r.days) }
        seek(shows, missing = { finish(false) }) { card ->
            if (!card.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return@seek finish(false)
            handler.postDelayed({ delete(r, shows, finish) }, STEP_MS)
        }
    }

    /** Presses Delete in the editor once it shows, if it is the request's alarm's. */
    private fun delete(r: ClockRequest.DeleteAlarm, shows: (AccessibilityNodeInfo) -> Boolean, finish: (Boolean) -> Unit, waited: Int = 0) {
        val root = clockRoot() ?: return finish(false)
        val button = find(root) { id(it) == "delete_button" }
        if (button == null || find(root) { id(it).startsWith("day_button_") } == null) {
            if (waited >= STEP_TRIES) return finish(false)
            handler.postDelayed({ delete(r, shows, finish, waited + 1) }, STEP_MS)
            return
        }
        val seen = Seen().also { walk(root, it, 0) }
        val e = editor(seen, null) ?: return back(finish)
        // The editor shows "Alarm" for an alarm without a label, which [editor] reads as none.
        val labels = if (e.label.isEmpty()) setOf("", NO_LABEL) else setOf(e.label)
        if ((e.hour to e.minutes) != (r.hour.toInt() to r.minutes.toInt()) || r.label !in labels ||
            ClockText.days(seen.days) != r.days.toInt()
        ) {
            // Another alarm's editor.
            return back(finish)
        }
        if (!button.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return back(finish)
        handler.postDelayed({ deleted(shows, finish) }, STEP_MS)
    }

    /**
     * Waits for the list to show again without the alarm's card: only then is it done, as the
     * node forgets the alarm, and a card still there would read as one a person made.
     */
    private fun deleted(shows: (AccessibilityNodeInfo) -> Boolean, finish: (Boolean) -> Unit, waited: Int = 0) {
        val root = clockRoot() ?: return finish(false)
        val editorOpen = find(root) { id(it).startsWith("day_button_") } != null
        val listed = find(root) { id(it) == "alarm_recycler_view" } != null
        if (!editorOpen && listed && find(root) { id(it) == "alarm_card" && shows(it) } == null) return finish(true)
        if (waited >= STEP_TRIES) return if (editorOpen) back(finish) else finish(false)
        handler.postDelayed({ deleted(shows, finish, waited + 1) }, STEP_MS)
    }

    /** Ticks the request's days in the editor once it shows, then saves. */
    private fun tick(r: ClockRequest.SetDays, finish: (Boolean) -> Unit, waited: Int = 0) {
        val root = clockRoot() ?: return finish(false)
        val buttons = (0..6).mapNotNull { i -> find(root) { id(it) == "day_button_$i" } }
        if (buttons.size < 7) {
            if (waited >= STEP_TRIES) return finish(false)
            handler.postDelayed({ tick(r, finish, waited + 1) }, STEP_MS)
            return
        }
        val seen = Seen().also { walk(root, it, 0) }
        val e = editor(seen, null) ?: return back(finish)
        // The editor shows "Alarm" for an alarm without a label, which [editor] reads as none.
        val labels = if (e.label.isEmpty()) setOf("", NO_LABEL) else setOf(e.label)
        val time = r.hour.toInt() to r.minutes.toInt()
        if ((e.hour to e.minutes) != time || r.label !in labels || ClockText.days(seen.days) != r.from.toInt()) {
            // Another alarm's editor.
            return back(finish)
        }
        for (b in buttons) {
            val bit = ClockText.dayBit(b.contentDescription?.toString()) ?: return back(finish)
            val want = r.days.toInt() and bit != 0
            if (ticked(b) != want && !b.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return back(finish)
        }
        handler.postDelayed({ save(r, finish) }, STEP_MS)
    }

    /** Confirms that the editor shows the request's days, presses Save, and waits for the editor to close. */
    private fun save(r: ClockRequest.SetDays, finish: (Boolean) -> Unit) {
        val root = clockRoot() ?: return finish(false)
        val seen = Seen().also { walk(root, it, 0) }
        if (ClockText.days(seen.days) != r.days.toInt()) return back(finish)
        val save = find(root) { id(it) == "save_button" } ?: return back(finish)
        if (!save.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return back(finish)
        closing(finish)
    }

    /** Waits for the editor to close after Save. */
    private fun closing(finish: (Boolean) -> Unit, waited: Int = 0) {
        val root = clockRoot() ?: return finish(false)
        if (find(root) { id(it).startsWith("day_button_") } == null) return finish(true)
        if (waited >= STEP_TRIES) return back(finish)
        handler.postDelayed({ closing(finish, waited + 1) }, STEP_MS)
    }

    /** Leaves the editor without saving: Back discards a change, with no dialog (LESSONS.md). */
    private fun back(finish: (Boolean) -> Unit) {
        performGlobalAction(GLOBAL_ACTION_BACK)
        finish(false)
    }

    /**
     * Presses a timer card's button on Clock's screen, for the node's request, and reports with
     * [done] once the card shows what the press did. A counting card is pressed once its time
     * shows as it is ([ClockTimers.Ticks]), as the press is checked against it.
     *
     * @param waited How many times it waited for the card to tick.
     */
    private fun timerCard(r: ClockRequest.TimerCard, done: (Boolean) -> Unit, waited: Int = 0) {
        acting = true
        val finish = { ok: Boolean ->
            acting = false
            later()
            // Reported before the cards are read again, so the node knows the change for its own.
            done(ok)
        }
        seekTimer(r.label, r.state, missing = { finish(false) }) { t, live ->
            if (!live) {
                if (waited >= TICK_TRIES) return@seekTimer finish(false)
                handler.postDelayed({ timerCard(r, done, waited + 1) }, TICK_MS)
                return@seekTimer
            }
            val id = when (r.button) {
                TimerButton.PAUSE, TimerButton.RESUME -> "play_pause_button"
                TimerButton.ADD_MINUTE -> "add_one_min_button"
                TimerButton.RESET -> "reset_button"
                TimerButton.DELETE -> "delete_button"
                TimerButton.RESET_ALL -> return@seekTimer finish(false)
            }
            val b = t.nodes[id] ?: return@seekTimer finish(false)
            val before = ClockTimers.fromCard(t.card) ?: return@seekTimer finish(false)
            val had = cardsOf(r.label).count { it.state == r.state }
            if (!b.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return@seekTimer finish(false)
            pressed(r, before, had, finish)
        }
    }

    /**
     * Goes back from Clock for the node's request, once the app brought it forward, and reports
     * with [done] once Clock is gone. Clock stays if a person has tapped it since it came on
     * screen.
     */
    private fun leave(done: (Boolean) -> Unit) {
        if (used) {
            Core.info("clock: a person is using Clock: it stays")
            return done(true)
        }
        leaving = done
        goBack(0)
    }

    /**
     * Presses Back while Clock is still in front [BACK_MS] after the last press, up to
     * [BACK_TRIES] times: Clock may take one to change tabs. Stops if a person taps Clock.
     *
     * @param pressed How many times it pressed Back.
     */
    private fun goBack(pressed: Int) {
        if (leaving == null) return
        if (clockRoot() == null) return gone(true)
        if (used || pressed >= BACK_TRIES) return gone(false)
        performGlobalAction(GLOBAL_ACTION_BACK)
        handler.postDelayed({ goBack(pressed + 1) }, BACK_MS)
    }

    /** Reports the going back under way, if any: [ok] is true if Clock has gone. */
    private fun gone(ok: Boolean) {
        val done = leaving ?: return
        leaving = null
        done(ok)
    }

    /** Gets the timer cards with this label that Clock's screen holds now. */
    private fun cardsOf(label: String): List<SeenTimer> {
        val root = clockRoot() ?: return emptyList()
        val seen = Seen().also { walk(root, it, 0) }
        return seen.timers.filter { it.card.label == label }.mapNotNull { ClockTimers.fromCard(it.card) }
    }

    /**
     * Waits for Clock's screen to show what a press on a timer card did: one card fewer once
     * deleted, otherwise the card changed as the button says.
     *
     * @param before The card as it was.
     * @param had How many cards had its label and state.
     */
    private fun pressed(r: ClockRequest.TimerCard, before: SeenTimer, had: Int, finish: (Boolean) -> Unit, waited: Int = 0) {
        val now = cardsOf(r.label)
        val shows = if (r.button == TimerButton.DELETE) {
            now.count { it.state == r.state } < had
        } else {
            now.any { ClockTimers.pressedTo(r.button, before, it) }
        }
        if (shows) return finish(true)
        if (waited >= STEP_TRIES) return finish(false)
        handler.postDelayed({ pressed(r, before, had, finish, waited + 1) }, STEP_MS)
    }

    /**
     * Finds the timer card with this label and state and hands it to [found], with whether its
     * time shows as it is. If it isn't on screen, scrolls Clock's timer list to find it, first
     * down, then back up, and calls [missing] if it isn't there.
     */
    private fun seekTimer(
        label: String,
        state: TimerState,
        missing: () -> Unit,
        tries: Int = 0,
        down: Boolean = true,
        found: (TimerSeen, Boolean) -> Unit,
    ) {
        val root = clockRoot() ?: return missing()
        val seen = Seen().also { walk(root, it, 0) }
        val live = ticks.live(seen.timers.map { it.card })
        val at = seen.timers.indexOfFirst { it.card.label == label && ClockTimers.fromCard(it.card)?.state == state }
        if (at >= 0) return found(seen.timers[at], live[at])
        if (tries >= MAX_SCROLLS) return missing()
        val list = seen.timers.firstNotNullOfOrNull { scroller(it.nodes["timer_label"]) } ?: return missing()
        val moved = list.performAction(
            if (down) AccessibilityNodeInfo.ACTION_SCROLL_FORWARD else AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD,
        )
        if (!moved && !down) return missing()
        handler.postDelayed({ seekTimer(label, state, missing, tries + 1, down && moved, found) }, SCROLL_MS)
    }

    /**
     * Finds the alarm card that [what] accepts and hands it to [found]. If it isn't on screen,
     * scrolls the alarm list to find it, first down, then back up, and calls [missing] if it isn't
     * there.
     */
    private fun seek(
        what: (AccessibilityNodeInfo) -> Boolean,
        missing: () -> Unit,
        tries: Int = 0,
        down: Boolean = true,
        found: (AccessibilityNodeInfo) -> Unit,
    ) {
        val root = clockRoot() ?: return missing()
        val card = find(root) { id(it) == "alarm_card" && what(it) }
        if (card != null) return found(card)
        if (tries >= MAX_SCROLLS) return missing()
        val list = find(root) { id(it) == "alarm_recycler_view" } ?: return missing()
        val moved = list.performAction(
            if (down) AccessibilityNodeInfo.ACTION_SCROLL_FORWARD else AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD,
        )
        if (!moved && !down) return missing()
        handler.postDelayed({ seek(what, missing, tries + 1, down && moved, found) }, SCROLL_MS)
    }

    /** Checks whether a card shows the alarm a request names: its time and label, and its days unless it is off. */
    private fun same(card: AccessibilityNodeInfo, hour: UByte, minutes: UByte, label: String, days: UByte): Boolean {
        val c = card.contentDescription?.let { ClockText.card(it.toString()) } ?: return false
        val shown = ClockText.days(c.day)
        return c.hour == hour && c.minutes == minutes && c.label == label && (shown == null || shown == days.toInt())
    }

    /** Gets Clock's window, if Clock is in front and the device unlocked; null otherwise. */
    private fun clockRoot(): AccessibilityNodeInfo? {
        if (getSystemService(KeyguardManager::class.java).isKeyguardLocked) return null
        if (!getSystemService(PowerManager::class.java).isInteractive) return null
        val root = rootInActiveWindow ?: return null
        return root.takeIf { it.packageName?.toString() == ClockWatcher.CLOCK }
    }

    /** What one read of the screen found. */
    private class Seen {
        /** The alarm cards' descriptions. */
        val cards = ArrayList<String>()

        /** How many alarm and timer cards are in Clock's view tree without being shown, and so are left out. */
        var hidden = 0

        /** The editor's time, as its text and its description. */
        val clock = ArrayList<String>()

        /** The editor's label: what its name field shows, or empty for its hint. */
        var label = ""

        /** The editor's day buttons: each one's description and whether it is ticked. */
        val days = ArrayList<Pair<String, Boolean>>()

        /** The first part of the editor's day line: "Upcoming alarm", or "Scheduled for Wed, Dec 30". */
        var first = ""

        /** The second part of the editor's day line: "Today", "Tomorrow", "Tue, Dec 29" or "Edit". */
        var second = ""

        /** What Clock says at the foot of the list, such as "Alarm deleted"; null if nothing. */
        var snackbar: String? = null

        /** The editor's "Pause alarm" line, as its description says it; null if it shows none. */
        var pause: String? = null

        /** The timer cards, in the order Clock holds them. */
        val timers = ArrayList<TimerSeen>()

        /** True if the Timers tab's keypad shows: the tab holds no timers, or one is being made. */
        var keypad = false
    }

    /**
     * One timer card: what it shows, and its nodes by id. A card is the nodes from one
     * `timer_label` to the next, in the tree's order (LESSONS.md).
     */
    /**
     * A timer card whose Delete a person tapped.
     *
     * @property card The card, as read last before the tap.
     * @property had How many cards with its label the screen showed then.
     * @property until When to stop waiting for it to go, in uptime milliseconds.
     */
    private class Deleting(val card: SeenTimer, val had: Int, val until: Long)

    private class TimerSeen(label: String) {
        var card = ClockTimers.Card(label, "", null, false)
        val nodes = HashMap<String, AccessibilityNodeInfo>()
    }

    /** An editor: the alarm it opened for, if a card was tapped for it, and what it shows last. */
    private class Editing(var from: Card?) {
        var last: Editor? = null

        /** The "Pause alarm" line as the editor first showed it; null until it does. */
        var opened: PauseLine? = null

        /** When the list showed again, by [SystemClock.uptimeMillis]; 0 while the editor is open. */
        var closedAt = 0L
    }

    /** An alarm as its editor shows it; [day] is null for a one-time alarm whose day line can't be read. */
    private data class Editor(val hour: Int, val minutes: Int, val label: String, val day: CardDay?, val pause: PauseLine) {
        /** Gets its card once saved, which switches it on; without a day line, it rings next at its time. */
        fun card(now: ZonedDateTime): Card {
            val d = day ?: if (now.toLocalTime() < LocalTime.of(hour, minutes)) CardDay.Today else CardDay.Tomorrow
            return Card(hour.toUByte(), minutes.toUByte(), label, true, d)
        }
    }

    companion object {
        /** How long Clock's events must pause before the screen is read. */
        private const val SETTLE_MS = 250L

        /** How often to check, while Clock is open, that it still is. */
        private const val WATCH_MS = 2_000L

        /** How long a scroll of the alarm list takes to show its new cards. */
        private const val SCROLL_MS = 400L

        /** How long to give Clock's screen between steps of an action on it. */
        private const val STEP_MS = 300L

        /** The most steps to wait for the editor to open or close during an action. */
        private const val STEP_TRIES = 8

        /** How long Clock has to say what the editor did, once the list shows again. */
        private const val SAID_MS = 2_000L

        /** How long to wait for a timer card to tick before pressing it: it ticks each second. */
        private const val TICK_MS = 500L

        /** The most waits for a timer card to tick. */
        private const val TICK_TRIES = 6

        /** How long Clock has to leave the front after Back. */
        private const val BACK_MS = 700L

        /** The most presses of Back to leave Clock: one may only change tabs, as Clock's Timers go back to its alarms. */
        private const val BACK_TRIES = 3

        /** How long after the service's own presses a click on Clock is still taken for theirs. */
        private const val ACTED_MS = 1_000L

        /** How long a timer card whose Delete a person tapped may take to go. */
        private const val DELETED_MS = 2_000L

        /** The most scrolls to find a card: the Pixel's 100 cards took 21 (LESSONS.md). */
        private const val MAX_SCROLLS = 30

        /** What Clock says once the editor's Delete is pressed. */
        private const val DELETED = "Alarm deleted"

        /** How Clock's word begins once the editor's Save is pressed: "Alarm set for 2 days, … from now." */
        private const val SET = "Alarm set for "

        /** The name Clock's editor shows for an alarm without a label. */
        private const val NO_LABEL = "Alarm"

        private const val ID_PREFIX = "${ClockWatcher.CLOCK}:id/"

        @Volatile private var instance: ClockScreen? = null

        /** Switches an alarm off on Clock's screen, then reports with [done]; false if Clock isn't open. */
        fun switchOff(r: ClockRequest.SwitchOff, done: (Boolean) -> Unit) {
            val s = instance ?: return done(false)
            s.handler.post { s.switchOff(r, done) }
        }

        /** Deletes an alarm on Clock's screen, then reports with [done]; false if Clock isn't open. */
        fun deleteAlarm(r: ClockRequest.DeleteAlarm, done: (Boolean) -> Unit) {
            val s = instance ?: return done(false)
            s.handler.post { s.deleteAlarm(r, done) }
        }

        /**
         * Checks whether Clock's screen, as last told to the node, shows the alarm list, or timer
         * cards. Called on the main thread.
         *
         * @param alarms True for the alarm list; false for timer cards.
         */
        fun shows(alarms: Boolean): Boolean = instance?.view?.let { if (alarms) it.first else it.second } ?: false

        /** Gives an alarm other days on Clock's screen, then reports with [done]; false if Clock isn't open. */
        fun setDays(r: ClockRequest.SetDays, done: (Boolean) -> Unit) {
            val s = instance ?: return done(false)
            s.handler.post { s.setDays(r, done) }
        }

        /** Presses a timer card's button on Clock's screen, then reports with [done]; false if Clock isn't open. */
        fun timerCard(r: ClockRequest.TimerCard, done: (Boolean) -> Unit) {
            val s = instance ?: return done(false)
            s.handler.post { s.timerCard(r, done) }
        }

        /** Goes back from Clock once the app brought it forward, then reports with [done]; true if Clock is gone already. */
        fun leave(done: (Boolean) -> Unit) {
            val s = instance ?: return done(true)
            s.handler.post { s.leave(done) }
        }

        /**
         * Gets the timer cards Clock's screen last showed with their time as it is; null if the
         * service is off. Called on the main thread.
         */
        fun cardsNow(): List<SeenTimer>? = instance?.shown

        /**
         * Tells the node the timer cards again at the next read, changed or not: called once a
         * request to Clock is done, as the node passes over what Clock shows while one is under
         * way.
         */
        fun reportAgain() {
            val s = instance ?: return
            s.handler.post {
                s.timers = emptyList()
                s.later()
            }
        }

        /**
         * Checks whether Clock is on screen, unlocked, now. Called on the main thread: Clock
         * hides its timers' notification meanwhile.
         */
        val showing: Boolean
            get() = instance?.let { it.open || it.clockRoot() != null } ?: false

        private fun id(n: AccessibilityNodeInfo?): String =
            n?.viewIdResourceName?.removePrefix(ID_PREFIX) ?: ""

        /**
         * Walks the part of Clock's view tree that is shown, keeping what [read] needs. Clock can
         * keep a deleted alarm's card in its tree, unshown, for as long as its process lives
         * (LESSONS.md), so a node not visible to the user is passed over with all it holds.
         */
        private fun walk(n: AccessibilityNodeInfo, seen: Seen, depth: Int) {
            if (depth > MAX_DEPTH) return
            if (!n.isVisibleToUser) {
                if (id(n) in CARDS) seen.hidden++
                return
            }
            when (val id = id(n)) {
                "alarm_card" -> n.contentDescription?.let { seen.cards += it.toString() }
                "clock" -> listOfNotNull(n.contentDescription, n.text).forEach { seen.clock += it.toString() }
                "alarm_label" -> seen.label = if (n.isShowingHintText) "" else n.text?.toString() ?: ""
                "schedule_alarm_detail_1" -> seen.first = n.text?.toString() ?: ""
                "schedule_alarm_detail_2" -> seen.second = n.text?.toString() ?: ""
                "snackbar_text" -> seen.snackbar = n.text?.toString()
                "pause_alarm_detail_1" -> seen.pause = (n.contentDescription ?: n.text)?.toString()
                "timer_label" -> seen.timers += TimerSeen(n.text?.toString() ?: "").also { it.nodes[id] = n }
                "delete_button", "add_one_min_button" -> seen.timers.lastOrNull()?.nodes?.set(id, n)
                "timer_text" -> seen.timers.lastOrNull()?.let {
                    it.nodes[id] = n
                    it.card = it.card.copy(time = n.text?.toString() ?: "")
                }
                "play_pause_button" -> seen.timers.lastOrNull()?.let {
                    it.nodes[id] = n
                    it.card = it.card.copy(playPause = n.contentDescription?.toString())
                }
                "reset_button" -> seen.timers.lastOrNull()?.let {
                    it.nodes[id] = n
                    it.card = it.card.copy(reset = true)
                }
                else -> if (id.startsWith("day_button_")) {
                    seen.days += (n.contentDescription?.toString() ?: "") to ticked(n)
                } else if (id.startsWith("timer_setup_digit_")) {
                    seen.keypad = true
                }
            }
            for (i in 0 until n.childCount) n.getChild(i)?.let { walk(it, seen, depth + 1) }
        }

        /** Checks whether a switch or day button is ticked. */
        private fun ticked(n: AccessibilityNodeInfo): Boolean = n.checked == AccessibilityNodeInfo.CHECKED_STATE_TRUE

        /** Gets the nearest node above [n] that scrolls, or null. */
        private fun scroller(n: AccessibilityNodeInfo?): AccessibilityNodeInfo? {
            var p = n?.parent
            while (p != null) {
                if (p.isScrollable) return p
                p = p.parent
            }
            return null
        }

        /**
         * Checks whether two reads of the timer cards show the same timers: the same labels and
         * states, and ends within [TIMER_SLACK_MS]. A card shows whole seconds, so a running
         * timer's end, read from it, moves by up to one.
         */
        private fun sameTimers(a: List<SeenTimer>, b: List<SeenTimer>): Boolean =
            a.size == b.size && a.zip(b).all { (x, y) ->
                x.label == y.label && x.state == y.state &&
                    kotlin.math.abs(x.end - y.end) < TIMER_SLACK_MS && kotlin.math.abs(x.left - y.left) < TIMER_SLACK_MS
            }

        /** How far apart two reads of a timer's end may be and still be one end. */
        private const val TIMER_SLACK_MS = 1_500L

        /** Gets the first shown node under [n], itself included, that [what] accepts; null if there is none. */
        private fun find(n: AccessibilityNodeInfo, what: (AccessibilityNodeInfo) -> Boolean): AccessibilityNodeInfo? {
            if (!n.isVisibleToUser) return null
            if (what(n)) return n
            for (i in 0 until n.childCount) {
                val c = n.getChild(i) ?: continue
                find(c, what)?.let { return it }
            }
            return null
        }

        /** Deeper than any of Clock's screens, as a guard. */
        private const val MAX_DEPTH = 40

        /** The ids of the nodes that stand for an alarm or a timer, counted when left out. */
        private val CARDS = setOf("alarm_card", "timer_label")
    }
}
