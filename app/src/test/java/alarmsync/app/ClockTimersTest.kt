package alarmsync.app

import alarmsync.core.ClockRequest
import alarmsync.core.SeenTimer
import alarmsync.core.TimerButton
import alarmsync.core.TimerState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the app takes from Clock's timer cards, and what it takes as a timer request done. */
class ClockTimersTest {
    private fun running(label: String, time: String) = ClockTimers.Card(label, time, "Pause $label", true)

    private fun paused(label: String, time: String) = ClockTimers.Card(label, time, "Start $label", true)

    @Test
    fun aCountingCardIsReadOnceItTicks() {
        val t = ClockTimers.Ticks()
        // As Clock comes back on screen: the Tab's copy showed the time it had 8 s before.
        assertEquals(listOf(false, true), t.live(listOf(running("Timer ·3:00", "0:33"), paused("Rice ·", "4:00"))))
        assertEquals(listOf(false, true), t.live(listOf(running("Timer ·3:00", "0:33"), paused("Rice ·", "4:00"))))
        assertEquals(listOf(true, true), t.live(listOf(running("Timer ·3:00", "0:25"), paused("Rice ·", "4:00"))))
        assertEquals(listOf(true), t.live(listOf(running("Timer ·3:00", "0:24"))))
    }

    @Test
    fun aCardShownAgainMustTickAgain() {
        val t = ClockTimers.Ticks()
        t.live(listOf(running("Pasta ·", "9:58")))
        assertEquals(listOf(true), t.live(listOf(running("Pasta ·", "9:57"))))
        // Another of Clock's tabs, then the timers again.
        t.live(emptyList())
        assertEquals(listOf(false), t.live(listOf(running("Pasta ·", "9:20"))))
        t.live(listOf(running("Pasta ·", "9:12")))
        t.clear()
        assertEquals(listOf(false), t.live(listOf(running("Pasta ·", "9:10"))))
    }

    @Test
    fun cardsWithOneLabelTickOneByOne() {
        val t = ClockTimers.Ticks()
        t.live(listOf(running("5m Timer", "4:00"), running("5m Timer", "2:00")))
        assertEquals(
            listOf(true, false),
            t.live(listOf(running("5m Timer", "3:59"), running("5m Timer", "2:00"))),
        )
    }

    private fun seen(label: String, state: TimerState, end: Long = 0, left: Long = 0) = SeenTimer(label, state, end, left)

    @Test
    fun aStartIsDoneOnceItsTimerRuns() {
        val start = ClockRequest.StartTimer(2734u, "Timer ·55:00")
        val three = seen("Timer ·3:00", TimerState.RUNNING, 1_000_000)
        assertTrue(ClockTimers.took(start, emptyList(), listOf(seen("Timer ·55:00", TimerState.RUNNING, 3_000_000))))
        // The Pixel's notification changed first for the 3-minute copy alone (2027-01-01).
        assertFalse(ClockTimers.took(start, listOf(three), listOf(three.copy(end = 1_001_000))))
        val old = seen("Timer ·55:00", TimerState.RUNNING, 2_990_000)
        assertFalse(ClockTimers.took(start, listOf(old), listOf(old)))
        assertTrue(ClockTimers.took(start, listOf(old), listOf(old, old.copy(end = 3_000_000))))
    }

    @Test
    fun aPressIsDoneOnceItsTimerShowsIt() {
        fun press(b: TimerButton) = ClockRequest.PressTimer("Pasta ·", b)
        val run = seen("Pasta ·", TimerState.RUNNING, 600_000)
        val hold = seen("", TimerState.PAUSED, left = 300_000)
        assertTrue(ClockTimers.took(press(TimerButton.PAUSE), listOf(run), listOf(hold)))
        assertFalse(ClockTimers.took(press(TimerButton.PAUSE), listOf(run), listOf(run.copy(end = 600_500))))
        assertTrue(ClockTimers.took(press(TimerButton.RESUME), listOf(hold), listOf(run)))
        assertTrue(ClockTimers.took(press(TimerButton.ADD_MINUTE), listOf(run), listOf(run.copy(end = 660_000))))
        assertFalse(ClockTimers.took(press(TimerButton.ADD_MINUTE), listOf(run), listOf(run.copy(end = 601_000))))
        assertTrue(ClockTimers.took(press(TimerButton.RESET), listOf(hold), emptyList()))
        val rice = seen("Rice ·", TimerState.RUNNING, 900_000)
        val all = ClockRequest.PressTimer("", TimerButton.RESET_ALL)
        assertTrue(ClockTimers.took(all, listOf(run, rice), emptyList()))
        assertFalse(ClockTimers.took(all, listOf(run, rice), listOf(rice)))
    }
}
