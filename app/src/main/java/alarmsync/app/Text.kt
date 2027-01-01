package alarmsync.app

import alarmsync.core.ItemView
import alarmsync.core.RingKind
import alarmsync.core.RingView
import alarmsync.core.TimerView
import alarmsync.core.UnreachedView
import alarmsync.core.Why
import android.content.Context
import android.text.format.DateFormat
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.TextStyle
import java.util.Locale

/** The words and times the app's screen shows. */
object Text {
    /** "06:45". The patterns are read once; each use takes the locale of the moment. */
    private val H24 = DateTimeFormatter.ofPattern("HH:mm")

    /** "6:45 AM". */
    private val H12 = DateTimeFormatter.ofPattern("h:mm a")

    /** "3 Jan". */
    private val DAY = DateTimeFormatter.ofPattern("d MMM")

    /** "3 Jan 2027". */
    private val DATE = DateTimeFormatter.ofPattern("d MMM yyyy")

    /** Gets a formatter in the locale of the moment. */
    private fun local(f: DateTimeFormatter): DateTimeFormatter = f.withLocale(Locale.getDefault())

    /** Gets "Can't reach kaylee since 14:02". */
    fun unreached(c: Context, u: UnreachedView, now: Long): String =
        "Can't reach ${u.name} since ${clock(c, u.since, now)}"

    /** Gets at most [n] characters of a string, never splitting one that takes two UTF-16 units, as emoji do. */
    fun upTo(s: String, n: Int): String =
        if (s.codePointCount(0, s.length) <= n) s else s.substring(0, s.offsetByCodePoints(0, n))

    /** Gets "phone" or "tablet", for "this phone". */
    fun deviceNoun(c: Context): String =
        if (c.resources.configuration.smallestScreenWidthDp >= 600) "tablet" else "phone"

    /** Gets a ring's label, or "Alarm" or "Timer" when it has none. */
    fun ringLabel(r: RingView): String =
        r.label.ifBlank { if (r.kind == RingKind.ALARM) "Alarm" else "Timer" }

    /** Gets an alarm's time and days: "06:45 Mon–Fri", "06:45 every day", "06:45 tomorrow", "06:45 Wed", "06:45 3 Jan". */
    fun alarm(c: Context, it: ItemView, now: Long): String {
        val time = LocalTime.of(it.hour.toInt(), it.minutes.toInt()).format(local(if (DateFormat.is24HourFormat(c)) H24 else H12))
        val days = it.days.toInt()
        val day = when {
            days == 0x7f -> "every day"
            days != 0 -> days(days)
            it.next == 0L -> "once"
            else -> day(it.next, now)
        }
        return if (it.snooze) "$time snoozed" else "$time $day"
    }

    /** Gets the day of a time: "today", "tomorrow", "Thu" within the week, else "2 Jan". */
    fun day(at: Long, now: Long): String {
        val zone = ZoneId.systemDefault()
        val d = Instant.ofEpochMilli(at).atZone(zone).toLocalDate()
        val today = LocalDate.ofInstant(Instant.ofEpochMilli(now), zone)
        return when {
            d == today -> "today"
            d == today.plusDays(1) -> "tomorrow"
            d.isBefore(today.plusDays(7)) -> d.dayOfWeek.getDisplayName(TextStyle.SHORT, Locale.getDefault())
            else -> d.format(local(DAY))
        }
    }

    /** Gets when a timer rings: "rings 14:32", "4:12 left, paused", or "ringing". */
    fun timer(c: Context, t: TimerView, now: Long): String = when {
        t.end == 0L -> "${left(t.left)} left, paused"
        t.end <= now -> "ringing"
        else -> "rings ${DateFormat.getTimeFormat(c).format(java.util.Date(t.end))}"
    }

    /** Gets a length of time as "4:12" or "1:04:12". */
    private fun left(ms: Long): String {
        val s = (ms + 999) / 1000
        return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
    }

    /** Gets days as bits, bit 0 Monday, as "Mon–Fri", "Sat, Sun" or "Mon, Wed–Fri": a run of three or more as a range. */
    fun days(bits: Int): String {
        val name = { d: Int -> DayOfWeek.of(d + 1).getDisplayName(TextStyle.SHORT, Locale.getDefault()) }
        val runs = mutableListOf<IntRange>()
        for (d in 0..6) {
            if (bits and (1 shl d) == 0) continue
            val last = runs.lastOrNull()
            if (last != null && last.last == d - 1) runs[runs.size - 1] = last.first..d else runs += d..d
        }
        return runs.flatMap { r ->
            if (r.last - r.first >= 2) listOf("${name(r.first)}–${name(r.last)}") else r.map(name)
        }.joinToString(", ")
    }

    /** Gets why a device doesn't hold an alarm, to follow "not on Tab S9", or nothing. */
    fun why(w: Why?): String = when (w) {
        Why.NO_ANSWER -> ": Clock didn't take it"
        null -> ""
    }

    /** Gets how long ago a time was, for a device heard recently: "now", "12 s ago", "3 min ago". */
    fun ago(c: Context, at: Long, now: Long): String {
        val s = (now - at) / 1000
        return when {
            s < 5 -> "now"
            s < 60 -> "$s s ago"
            s < 3600 -> "${s / 60} min ago"
            else -> clock(c, at, now)
        }
    }

    /** Gets when a build of the app was made, from its version code (minutes since 1970): "28 Dec 2026, 09:40". */
    fun built(c: Context, build: UInt): String {
        val at = build.toLong() * 60_000
        val time = DateFormat.getTimeFormat(c).format(java.util.Date(at))
        val day = Instant.ofEpochMilli(at).atZone(ZoneId.systemDefault()).format(local(DATE))
        return "$day, $time"
    }

    /** Gets a time of day today ("14:02" or "2:02 PM"), or a date before today ("3 Dec"). */
    fun clock(c: Context, at: Long, now: Long): String {
        val zone = ZoneId.systemDefault()
        val day = Instant.ofEpochMilli(at).atZone(zone)
        return if (day.toLocalDate() == LocalDate.ofInstant(Instant.ofEpochMilli(now), zone)) {
            DateFormat.getTimeFormat(c).format(java.util.Date(at))
        } else {
            day.format(local(DAY))
        }
    }
}
