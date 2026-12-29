package alarmsync.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** The words the screen shows, where they don't need Android to work out. */
class TextTest {
    @Test
    fun aGroupNameIsCutInWholeCharacters() {
        assertEquals("Home Alarms", Text.upTo("Home Alarms", 32))
        assertEquals("x".repeat(32), Text.upTo("x".repeat(33), 32))
        // Each emoji takes two UTF-16 units: 32 of them are 64 units, and none is split.
        val emoji = "\uD83D\uDE00"
        assertEquals(emoji.repeat(32), Text.upTo(emoji.repeat(33), 32))
        assertEquals("ab$emoji", Text.upTo("ab${emoji}c", 3))
    }
}
