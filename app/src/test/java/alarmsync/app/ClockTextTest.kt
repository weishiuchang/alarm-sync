package alarmsync.app

import alarmsync.core.Card
import alarmsync.core.CardDay
import alarmsync.core.Date
import alarmsync.core.PauseLine
import alarmsync.core.SeenTimer
import alarmsync.core.TimerButton
import alarmsync.core.TimerState
import java.time.ZoneId
import java.time.ZonedDateTime
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Google Clock's words, as recorded in `probe/data/app-logs/` (the Pixel's `asp-pixel*.log`, the
 * Tab's `asp-tab*.log`) and `probe/data/clock-screens/`, unless a test says it is a guess.
 */
class ClockTextTest {
    private val london = ZoneId.of("Europe/London")

    /** Monday to Friday, as bits from bit 0 Monday. */
    private val weekdays = CardDay.Days(0b001_1111u)

    @Test
    fun readsOneTimeAndSwitchedOffCards() {
        assertEquals(
            Card(7u, 5u, "probe-arm3", true, CardDay.Tomorrow),
            ClockText.card("Alarm probe-arm3. Tomorrow 07:05 Alarm is currently enabled. "),
        )
        assertEquals(
            Card(23u, 50u, "", true, CardDay.Today),
            ClockText.card("Alarm Today 23:50 Alarm is currently enabled. "),
        )
        assertEquals(
            Card(8u, 0u, "", false, CardDay.NotScheduled),
            ClockText.card("Alarm Not scheduled 08:00 Alarm is currently disabled. "),
        )
        assertEquals(
            Card(23u, 22u, "probe-d2", true, CardDay.On(Date(0u, 12u, 30u))),
            ClockText.card("Alarm probe-d2. Scheduled for December 30 23:22 Alarm is currently enabled. "),
        )
        // A guess: a date in another year.
        assertEquals(
            Card(7u, 0u, "", true, CardDay.On(Date(2027u, 1u, 3u))),
            ClockText.card("Alarm Scheduled for January 3, 2027 07:00 Alarm is currently enabled. "),
        )
    }

    @Test
    fun readsTheDaysARepeatingCardShows() {
        val days = { said: String -> ClockText.card("Alarm probe. $said 23:21 Alarm is currently enabled. ")?.day }
        assertEquals(CardDay.Days(0x7fu), days("every day"))
        assertEquals(CardDay.Days(0b010_0000u), days("Saturday"))
        assertEquals(CardDay.Days(0b110_0000u), days("Sunday, Saturday"))
        assertEquals(CardDay.Days(0b000_0011u), days("Monday, Tuesday"))
        assertEquals(CardDay.Days(0b100_0001u), days("Sunday, Monday"))
        assertEquals(CardDay.Days(0b000_0111u), days("Monday to Wednesday"))
        assertEquals(CardDay.Days(0b100_1111u), days("Sunday to Thursday"))
        assertEquals(weekdays, days("Monday to Friday"))
        assertEquals(CardDay.Days(0b011_1111u), days("Monday to Saturday"))
        assertEquals(CardDay.Days(0b001_0101u), days("Monday, Wednesday, Friday"))
        assertEquals(CardDay.Days(0b111_0000u), days("Sunday, Friday, Saturday"))
        assertEquals(CardDay.Days(0b111_1011u), days("Sunday, Monday, Tuesday, Thursday, Friday, Saturday"))
        assertEquals(CardDay.Days(0b100_0100u), days("Sunday, Wednesday"))
        // A guess: a range across the week's end, were Clock's week to start on another day.
        assertEquals(CardDay.Days(0b111_0000u), days("Friday to Sunday"))
    }

    @Test
    fun aLabelMayHoldTimesFullStopsAndDayNames() {
        // A label like one of the owner's own: times, then a name.
        assertEquals(
            Card(15u, 50u, "17:28 17:30 Swim", false, CardDay.NotScheduled),
            ClockText.card("Alarm 17:28 17:30 Swim. Not scheduled 15:50 Alarm is currently disabled. "),
        )
        assertEquals(
            Card(7u, 0u, "Dr. Who ·k7q", true, CardDay.Tomorrow),
            ClockText.card("Alarm Dr. Who ·k7q. Tomorrow 07:00 Alarm is currently enabled. "),
        )
        assertEquals(
            Card(6u, 45u, "Gym. Monday", true, weekdays),
            ClockText.card("Alarm Gym. Monday. Monday to Friday 06:45 Alarm is currently enabled. "),
        )
    }

    @Test
    fun readsTheTabsTwelveHourCards() {
        assertEquals(
            Card(22u, 50u, "probe-up", true, CardDay.Today),
            ClockText.card("Alarm probe-up. Today 10:50\u202fPM Alarm is currently enabled. "),
        )
        assertEquals(
            Card(23u, 45u, "probe-multi", true, weekdays),
            ClockText.card("Alarm probe-multi. Monday to Friday 11:45\u202fPM Alarm is currently enabled. "),
        )
    }

    @Test
    fun refusesWhatIsNotACard() {
        assertNull(ClockText.card("Alarm is off"))
        assertNull(ClockText.card("Wecker Morgen 06:45 Wecker ist aktiviert."))
        assertNull(ClockText.card("Alarm Funday 06:45 Alarm is currently enabled. "))
        assertNull(ClockText.card("Alarm Scheduled for February 30 06:45 Alarm is currently enabled. "))
    }

    @Test
    fun readsTimes() {
        assertEquals(11 to 11, ClockText.time("11:11"))
        assertEquals(23 to 40, ClockText.time("11:40\u202fPM"))
        assertEquals(20 to 23, ClockText.time("8:23 PM"))
        assertEquals(0 to 5, ClockText.time("12:05\u202fAM"))
        assertEquals(12 to 5, ClockText.time("12:05 pm"))
        assertNull(ClockText.time("13:05 PM"))
        assertNull(ClockText.time("Edit"))
    }

    @Test
    fun readsTheEditorsDays() {
        val buttons = listOf("Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday")
        // probe-rep1: Monday only, its button the second of S M T W T F S.
        assertEquals(1, ClockText.days(buttons.map { it to (it == "Monday") }))
        assertEquals(0x60, ClockText.days(buttons.map { it to (it.startsWith("S")) }))
        assertNull(ClockText.days(buttons.take(6).map { it to true }))
        assertNull(ClockText.days(buttons.map { it.lowercase() to true }))
    }

    @Test
    fun readsTheEditorsDayLine() {
        assertEquals(CardDay.Today, ClockText.editorDay("Upcoming alarm", "Today"))
        assertEquals(CardDay.Tomorrow, ClockText.editorDay("Upcoming alarm", "Tomorrow"))
        assertEquals(CardDay.On(Date(0u, 12u, 29u)), ClockText.editorDay("Upcoming alarm", "Tue, Dec 29"))
        assertEquals(CardDay.On(Date(0u, 12u, 30u)), ClockText.editorDay("Scheduled for Wed, Dec 30", "Edit"))
        assertNull(ClockText.editorDay("Pause alarm", ""))
    }

    @Test
    fun readsTheEditorsPauseLine() {
        assertEquals(PauseLine.Off, ClockText.pause("Pause alarm"))
        assertEquals(
            PauseLine.On(Date(0u, 12u, 27u), Date(0u, 12u, 28u)),
            ClockText.pause("Pause alarm Dec 27 to Dec 28"),
        )
        assertEquals(PauseLine.Absent, ClockText.pause(null))
        // Guesses: across months, with years, and a single day.
        assertEquals(
            PauseLine.On(Date(0u, 12u, 30u), Date(0u, 1u, 2u)),
            ClockText.pause("Pause alarm Dec 30 to Jan 2"),
        )
        assertEquals(
            PauseLine.On(Date(2026u, 12u, 30u), Date(2027u, 1u, 2u)),
            ClockText.pause("Pause alarm Dec 30, 2026 to Jan 2, 2027"),
        )
        assertEquals(PauseLine.On(Date(0u, 9u, 1u), Date(0u, 9u, 1u)), ClockText.pause("Pause alarm Sept 1"))
        // The line's text, rather than its description, doesn't read.
        assertNull(ClockText.pause("Pause alarm Dec 27 – 28"))
        assertNull(ClockText.pause("Pause alarm Dez 27 to Dez 28"))
    }

    @Test
    fun readsDayButtonsAsBits() {
        assertEquals(1, ClockText.dayBit("Monday"))
        assertEquals(0x40, ClockText.dayBit("Sunday"))
        assertNull(ClockText.dayBit("S"))
        assertNull(ClockText.dayBit(null))
    }

    @Test
    fun readsUpcomingAlarms() {
        val at = { d: Int, h: Int, m: Int -> ZonedDateTime.of(2026, 12, d, h, m, 0, 0, london).toInstant().toEpochMilli() }
        assertEquals(
            at(27, 22, 50) to "probe-up",
            ClockText.upcoming("2026-12-27 22:50:00.000", "Sun 22:50 - probe-up", london),
        )
        // The Tab writes 12-hour times; its sort key is 24-hour.
        assertEquals(
            at(27, 22, 50) to "probe-up",
            ClockText.upcoming("2026-12-27 22:50:00.000", "Sun 10:50\u202fPM - probe-up", london),
        )
        // A guess: an alarm without a label.
        assertEquals(at(28, 0, 30) to "", ClockText.upcoming("2026-12-28 00:30:00.000", "Mon 00:30", london))
        assertNull(ClockText.upcoming("2026-12-27 22:51:00.000", "Sun 22:50 - probe-up", london))
        assertNull(ClockText.upcoming(null, "Sun 22:50 - probe-up", london))
        assertNull(ClockText.upcoming("2026-12-27 22:50:00.000", "Upcoming alarm", london))
    }

    @Test
    fun readsSnoozedAlarms() {
        assertEquals(Triple(12, 59, "probe-s1"), ClockText.snoozed("Sun 12:59 - probe-s1"))
        assertEquals(Triple(13, 2, "probe-s2"), ClockText.snoozed("Sun 13:02 - probe-s2"))
        // Guesses: the Tab's 12-hour "Upcoming alarm" reads "Sun 12:50 PM - probe-arm1", and an
        // alarm without a label has no " - ".
        assertEquals(Triple(12, 59, "probe-s1"), ClockText.snoozed("Sun 12:59\u202fPM - probe-s1"))
        assertEquals(Triple(0, 5, ""), ClockText.snoozed("Mon 12:05 AM"))
        assertNull(ClockText.snoozed("Snoozed alarm"))
    }

    @Test
    fun readsATimerCardsTime() {
        assertEquals(598_000L, ClockText.timerTime("09:58"))
        assertEquals(1_800_000L, ClockText.timerTime("30:00"))
        assertEquals(-1_000L, ClockText.timerTime("\u221200:01"))
        // A guess: over an hour, hours come first.
        assertEquals(3_723_000L, ClockText.timerTime("1:02:03"))
        assertNull(ClockText.timerTime("+1:00 min"))
    }

    @Test
    fun readsATimerCardsState() {
        val now = System.currentTimeMillis()
        val running = ClockTimers.fromCard(ClockTimers.Card("probe-m2", "29:47", "Pause probe-m2", true))!!
        assertEquals(TimerState.RUNNING, running.state)
        assertTrue(kotlin.math.abs(running.end - (now + 1_787_000)) < 2_000)
        val reset = ClockTimers.fromCard(ClockTimers.Card("probe-m3", "30:00", "Start probe-m3", false))!!
        assertEquals(SeenTimer("probe-m3", TimerState.RESET, 0, 1_800_000), reset)
        val paused = ClockTimers.fromCard(ClockTimers.Card("probe-m2", "29:41", "Start probe-m2", true))!!
        assertEquals(SeenTimer("probe-m2", TimerState.PAUSED, 0, 1_781_000), paused)
        val ringing = ClockTimers.fromCard(ClockTimers.Card("probe-e1", "\u221200:01", null, true))!!
        assertEquals(TimerState.RINGING, ringing.state)
        assertNull(ClockTimers.fromCard(ClockTimers.Card("probe-m2", "29:47", "Lap", true)))
    }

    @Test
    fun tellsWhatAPressOnATimerCardDid() {
        val running = SeenTimer("t", TimerState.RUNNING, 1_000_000, 0)
        val paused = SeenTimer("t", TimerState.PAUSED, 0, 5_000)
        assertTrue(ClockTimers.pressedTo(TimerButton.PAUSE, running, paused))
        assertFalse(ClockTimers.pressedTo(TimerButton.PAUSE, running, running))
        assertTrue(ClockTimers.pressedTo(TimerButton.ADD_MINUTE, running, running.copy(end = 1_060_000)))
        assertFalse(ClockTimers.pressedTo(TimerButton.ADD_MINUTE, running, running.copy(end = 1_001_000)))
        val ringing = SeenTimer("t", TimerState.RINGING, 1_000_000, 0)
        assertTrue(ClockTimers.pressedTo(TimerButton.ADD_MINUTE, ringing, running.copy(end = 1_060_000)))
        assertTrue(ClockTimers.pressedTo(TimerButton.RESUME, paused, running))
        assertTrue(ClockTimers.pressedTo(TimerButton.RESET, paused, SeenTimer("t", TimerState.RESET, 0, 600_000)))
    }
}
