package alarmsync.app

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * What of Google Clock the app can't read as LESSONS.md describes, as when a Clock update changes
 * its screens or notifications. Each kind shows on the app's screen until the app restarts, and
 * each thing found is logged once.
 */
object ClockTrouble {
    /** The line for Clock's screen: its alarm cards, an alarm's editor, or its timer cards. */
    const val SCREEN = "Can't read Google Clock's alarms: has Clock changed?"

    /** The line for Clock's notifications: a ring, its timers, an upcoming alarm or a snooze. */
    const val NOTIFICATIONS = "Can't read Google Clock's notifications: has Clock changed?"

    /** The most things found that are logged; later ones still show their kind's line, unlogged. */
    private const val MAX_LOGGED = 50

    private val shown = MutableStateFlow<List<String>>(emptyList())
    private val logged = HashSet<String>()

    /** The lines to show, one per kind; empty while Clock reads as expected. */
    val lines: StateFlow<List<String>> = shown

    /** Notes that Clock's screen doesn't read as expected: [what] says what was found. */
    fun screen(what: String) = report(SCREEN, what)

    /** Notes that a Clock notification doesn't read as expected: [what] says what was found. */
    fun notification(what: String) = report(NOTIFICATIONS, what)

    @Synchronized
    private fun report(line: String, what: String) {
        if (logged.size < MAX_LOGGED && logged.add(what)) Core.warn("can't read Google Clock: $what")
        if (line in shown.value) return
        shown.value = shown.value + line
    }
}
