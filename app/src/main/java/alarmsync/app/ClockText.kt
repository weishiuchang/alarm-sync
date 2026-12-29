package alarmsync.app

import alarmsync.core.Card
import alarmsync.core.CardDay
import alarmsync.core.Date
import alarmsync.core.PauseLine
import java.time.DateTimeException
import java.time.DayOfWeek
import java.time.LocalDateTime
import java.time.Month
import java.time.MonthDay
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException
import java.time.format.TextStyle
import java.util.Locale

/**
 * Reads the words Google Clock 9.3 shows in English: its alarm cards' descriptions, an alarm's
 * time, its editor's day buttons, day line and "Pause alarm" line, and the "Upcoming alarm"
 * notification. Each pattern is one that LESSONS.md records, except where marked a guess. On a device set to another language nothing matches, and the
 * app says it can't read Clock.
 *
 * Plain Kotlin, without Android, so that the unit tests run on the build machine.
 */
object ClockText {
    /** A space as Clock may write one: before "PM", Android writes a narrow no-break space. */
    private const val SPACE = "[\\s\\u00a0\\u202f]"

    /** A time: "06:45", "6:45", "8:23 AM" or "8:23 p.m."; its groups are the hour, the minutes, and "a" or "p". */
    private const val TIME = "(\\d{1,2})[:.](\\d{2})(?:$SPACE*([AaPp])\\.?$SPACE?[Mm]\\.?)?"

    /** The days' names, Monday first. */
    private val DAYS = DayOfWeek.entries.map { it.getDisplayName(TextStyle.FULL, Locale.ENGLISH) }

    /** The months' names, January first. */
    private val MONTHS = Month.entries.map { it.getDisplayName(TextStyle.FULL, Locale.ENGLISH) }

    /** The months' short names, as the editor writes them: "Dec". */
    private val SHORT_MONTHS = Month.entries.map { it.getDisplayName(TextStyle.SHORT, Locale.ENGLISH) }

    /** A short month and day, perhaps with a year: "Dec 27", "Jan 2, 2027"; its groups are the three. */
    private const val SHORT_DATE = "(\\S+) (\\d{1,2})(?:, (\\d{4}))?"

    private val DAY = DAYS.joinToString("|")

    /**
     * When a card says an alarm rings: "Today", "Tomorrow", "Not scheduled", "Scheduled for
     * December 30" (perhaps with a year), "every day", or the days it repeats on: "Saturday",
     * "Sunday, Saturday", "Monday to Friday".
     */
    private val WHEN = "Today|Tomorrow|Not scheduled|every day" +
        "|Scheduled for (?:${MONTHS.joinToString("|")}) \\d{1,2}(?:, \\d{4})?" +
        "|(?:$DAY)(?: to (?:$DAY)|(?:, (?:$DAY))*)"

    /** A card: `Alarm Gym. Monday to Friday 07:05 Alarm is currently enabled. `; with no label, `Alarm Today 06:45 …`. */
    private val CARD = Regex(
        "^Alarm (?:(.*)\\. )?($WHEN) $TIME Alarm is currently (enabled|disabled)\\.\\s*$",
        RegexOption.DOT_MATCHES_ALL,
    )

    private val SCHEDULED = Regex("^Scheduled for (\\S+) (\\d{1,2})(?:, (\\d{4}))?$")

    /** A date in the editor's day line: "Tue, Dec 29", "Wed, Dec 30", perhaps with a year. */
    private val EDITOR_DATE = Regex("^(?:\\S+, )?$SHORT_DATE$")

    private val CLOCK = Regex("^$SPACE*$TIME$SPACE*$")

    /**
     * The editor's "Pause alarm" line, as its description says it: "Pause alarm" when not paused,
     * `Pause alarm Dec 27 to Dec 28` when paused (its text is `Pause alarm Dec 27 – 28`). The forms
     * with a year, or a single day, are guesses.
     */
    private val PAUSE = Regex("^Pause alarm(?: $SHORT_DATE(?: to $SHORT_DATE)?)?$")

    /** The "Upcoming alarm" notification's text: `Sun 08:21 - Gym` (the Tab: `Sun 8:23 PM - Gym`), or no label. */
    private val UPCOMING = Regex("^\\S+$SPACE+$TIME(?:$SPACE+-$SPACE+(.*))?$", RegexOption.DOT_MATCHES_ALL)

    /** The "Upcoming alarm" notification's sort key: the ring's local time, `2026-12-27 22:50:00.000`. */
    private val SORT_KEY = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss.SSS")

    /** A timer card's time: minutes and seconds, or hours, minutes and seconds; "−" once it rings. */
    private val TIMER_TIME = Regex("^([\u2212-]?)(\\d{1,3}):(\\d{2})(?::(\\d{2}))?$")

    /** Gets the card an alarm card's description describes, or null if it doesn't read as one. */
    fun card(description: String): Card? {
        val m = CARD.matchEntire(description) ?: return null
        val (label, said, h, mi, half, state) = m.destructured
        val hour = hour(h, half) ?: return null
        val day = cardDay(said) ?: return null
        return Card(hour.toUByte(), mi.toInt().toUByte(), label, state == "enabled", day)
    }

    /** Gets the hour and minutes of a time on its own, such as "11:11" or "8:23 PM", or null. */
    fun time(s: String): Pair<Int, Int>? {
        val m = CLOCK.matchEntire(s) ?: return null
        val (h, mi, half) = m.destructured
        return hour(h, half)?.let { it to mi.toInt() }
    }

    /**
     * Gets the days an alarm's editor has ticked, bit 0 Monday to bit 6 Sunday, from its seven day
     * buttons: each one's description (the day's name, "Sunday") and whether it is ticked. Null if
     * they don't read as the seven days.
     */
    fun days(buttons: List<Pair<String, Boolean>>): Int? {
        if (buttons.map { it.first }.toSet().size != 7) return null
        var bits = 0
        for ((name, on) in buttons) {
            val i = DAYS.indexOf(name)
            if (i < 0) return null
            if (on) bits = bits or (1 shl i)
        }
        return bits
    }

    /**
     * Gets when a one-time alarm rings from its editor's day line, or null if it doesn't read as
     * one.
     *
     * @param first The line's first part: "Upcoming alarm", or "Scheduled for Wed, Dec 30".
     * @param second Its second: "Today", "Tomorrow" or "Tue, Dec 29" after "Upcoming alarm".
     */
    fun editorDay(first: String, second: String): CardDay? {
        val date = when {
            first.startsWith("Scheduled for ") -> first.removePrefix("Scheduled for ")
            first != "Upcoming alarm" -> return null
            second == "Today" -> return CardDay.Today
            second == "Tomorrow" -> return CardDay.Tomorrow
            else -> second
        }
        val m = EDITOR_DATE.matchEntire(date) ?: return null
        val (month, day, year) = m.destructured
        return on(shortMonth(month), day.toInt(), year)
    }

    /**
     * Gets what an alarm's editor says on its "Pause alarm" line, or null if it doesn't read as
     * one.
     *
     * @param line The line's description, or null if the editor shows no such line: a one-time
     *   alarm has none.
     */
    fun pause(line: String?): PauseLine? {
        if (line == null) return PauseLine.Absent
        val m = PAUSE.matchEntire(line.trim()) ?: return null
        val g = m.groupValues
        if (g[1].isEmpty()) return PauseLine.Off
        val from = date(shortMonth(g[1]), g[2].toInt(), g[3]) ?: return null
        val to = if (g[4].isEmpty()) from else date(shortMonth(g[4]), g[5].toInt(), g[6]) ?: return null
        return PauseLine.On(from, to)
    }

    /** Gets a day's bit, bit 0 Monday, from its full name as a day button's description gives it; null if it isn't one. */
    fun dayBit(name: String?): Int? = DAYS.indexOf(name).takeIf { it >= 0 }?.let { 1 shl it }

    /** Gets the days a card shows as bits, bit 0 Monday; 0 for a one-time alarm; null for one that is off. */
    fun days(day: CardDay): Int? = when (day) {
        is CardDay.Days -> day.days.toInt()
        CardDay.NotScheduled -> null
        else -> 0
    }

    /**
     * Gets the ring an "Upcoming alarm" notification announces: its time in milliseconds since
     * 1970, and its label (empty if none). Null if it doesn't read as one.
     *
     * @param sortKey The notification's sort key, the ring's local time.
     * @param text The notification's text, which names the same time, then the label.
     * @param zone The local time zone.
     */
    fun upcoming(sortKey: String?, text: String, zone: ZoneId): Pair<Long, String>? {
        val at = try {
            LocalDateTime.parse(sortKey ?: return null, SORT_KEY).atZone(zone)
        } catch (e: DateTimeParseException) {
            return null
        }
        val m = UPCOMING.matchEntire(text.trim()) ?: return null
        val (h, mi, half, label) = m.destructured
        if (hour(h, half) != at.hour || mi.toInt() != at.minute) return null
        return at.toInstant().toEpochMilli() to label
    }

    /**
     * Gets the alarm a "Snoozed alarm" notification names: the hour and minute it rings again,
     * and its label (empty if none). Null if it doesn't read as one. Its text reads like an
     * "Upcoming alarm" one: `Sun 12:59 - probe-s1`.
     */
    fun snoozed(text: String): Triple<Int, Int, String>? {
        val m = UPCOMING.matchEntire(text.trim()) ?: return null
        val (h, mi, half, label) = m.destructured
        val hour = hour(h, half) ?: return null
        val minute = mi.toInt().takeIf { it in 0..59 } ?: return null
        return Triple(hour, minute, label)
    }

    /**
     * Gets the time a timer's card shows, in milliseconds: "09:58" or "1:02:03" left, or below
     * zero once it rings ("−00:01"). Null if it doesn't read as one.
     */
    fun timerTime(text: String): Long? {
        val m = TIMER_TIME.matchEntire(text.trim()) ?: return null
        val (sign, a, b, c) = m.destructured
        val secs = if (c.isEmpty()) a.toLong() * 60 + b.toLong() else (a.toLong() * 60 + b.toLong()) * 60 + c.toLong()
        return (if (sign.isEmpty()) 1 else -1) * secs * 1000
    }

    /** Gets what a card's "when" says: its day, date or days. */
    private fun cardDay(said: String): CardDay? = when (said) {
        "Today" -> CardDay.Today
        "Tomorrow" -> CardDay.Tomorrow
        "Not scheduled" -> CardDay.NotScheduled
        "every day" -> CardDay.Days(0x7fu)
        else -> SCHEDULED.matchEntire(said)?.let { m ->
            val (month, day, year) = m.destructured
            on(MONTHS.indexOf(month) + 1, day.toInt(), year)
        } ?: dayList(said)?.let { CardDay.Days(it.toUByte()) }
    }

    /**
     * Gets days as bits, bit 0 Monday, from "Saturday", "Sunday, Saturday" or "Monday to Friday";
     * null if it names something else. A range runs on through the end of the week.
     */
    private fun dayList(said: String): Int? {
        val range = said.split(" to ")
        if (range.size == 2) {
            val (first, last) = range.map { DAYS.indexOf(it) }
            if (first < 0 || last < 0) return null
            var bits = 0
            var d = first
            while (true) {
                bits = bits or (1 shl d)
                if (d == last) return bits
                d = (d + 1) % 7
            }
        }
        return said.split(", ").fold(0) { bits, name ->
            val d = DAYS.indexOf(name)
            if (d < 0) return null
            bits or (1 shl d)
        }
    }

    /** Gets a one-time alarm's date, as [date] reads it. */
    private fun on(month: Int, day: Int, year: String): CardDay? = date(month, day, year)?.let { CardDay.On(it) }

    /**
     * Gets a date, or null if it isn't one.
     *
     * @param month The month, 1–12.
     * @param year The year as written, or empty if none is.
     */
    private fun date(month: Int, day: Int, year: String): Date? {
        try {
            MonthDay.of(month, day)
        } catch (e: DateTimeException) {
            return null
        }
        return Date(year.toUShortOrNull() ?: 0u, month.toUByte(), day.toUByte())
    }

    /** Gets a month, 1–12, from its short name ("Dec"; "Sept" too, as some English locales write it), or 0. */
    private fun shortMonth(name: String): Int = if (name == "Sept") 9 else SHORT_MONTHS.indexOf(name) + 1

    /** Gets the hour 0–23 from a written hour and "a", "p" or nothing, or null if out of range. */
    private fun hour(h: String, half: String): Int? {
        val n = h.toInt()
        val hour = when (half.lowercase()) {
            "" -> n
            "a" -> if (n == 12) 0 else n
            else -> if (n == 12) 12 else n + 12
        }
        return hour.takeIf { it in 0..23 && (half.isEmpty() || n in 1..12) }
    }
}
