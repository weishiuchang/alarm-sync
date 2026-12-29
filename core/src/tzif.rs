//! Reads a time zone from a TZif file ([RFC 8536]), such as `/etc/localtime` on Linux and macOS,
//! for kaylee's peer and the `alarm-sync` command. The app gets its zone from Android's rules
//! instead.
//!
//! ```
//! # use alarm_sync_core::tzif;
//! if let Ok(data) = std::fs::read("/etc/localtime") {
//!     let now = 1_798_372_800_000;
//!     let zone = tzif::zone(&data, now, tzif::AHEAD_MS);
//!     assert!(zone.is_some());
//! }
//! ```
//!
//! A file lists the zone's changes up to some year (2037 in "fat" files), then a POSIX TZ rule
//! for the years after, such as `GMT0BST,M3.5.0/1,M10.5.0`. Both are read: a "slim" file lists
//! few changes and leaves the rest to the rule.
//!
//! [RFC 8536]: https://www.rfc-editor.org/rfc/rfc8536

use crate::items::{Zone, ZoneChange};

/// How far ahead the zone's changes are worth knowing: a year and a month, as the app gives.
pub const AHEAD_MS: i64 = 400 * DAY_S * 1000;

const DAY_S: i64 = 86_400;

/// Gets the zone a TZif file describes: its offset now, and its changes from now until `ahead`
/// later. None if the file can't be read as one.
///
/// * `data` - The file's bytes.
/// * `now` - Now, in milliseconds since 1970.
/// * `ahead` - How far ahead to list changes, in milliseconds.
pub fn zone(data: &[u8], now: i64, ahead: i64) -> Option<Zone> {
    let f = parse(data)?;
    let now_s = now.div_euclid(1000);
    let end_s = (now + ahead).div_euclid(1000);
    let last = f.times.last().map(|t| t.0);
    // Every change from the table, then those of the rule after the table's last.
    let mut all: Vec<(i64, i32)> = f.times.clone();
    if let Some(rule) = &f.rule {
        let from = last.unwrap_or(i64::MIN).max(now_s - 366 * DAY_S);
        all.extend(
            rule.changes(year_of(from), year_of(end_s))
                .into_iter()
                .filter(|c| c.0 > from),
        );
    }
    let before = |t: i64| -> i32 { all.iter().rev().find(|c| c.0 <= t).map_or(f.first, |c| c.1) };
    let base = if last.is_none_or(|l| now_s > l) {
        f.rule
            .as_ref()
            .map_or(before(now_s), |r| r.offset_at(now_s))
    } else {
        before(now_s)
    };
    let mut changes = Vec::new();
    let mut offset = base;
    for &(t, o) in all.iter().filter(|c| c.0 > now_s && c.0 <= end_s) {
        if o != offset {
            changes.push(ZoneChange {
                at: t * 1000,
                offset: o / 60,
            });
            offset = o;
        }
    }
    Some(Zone {
        base: base / 60,
        changes,
    })
}

/// What a TZif file holds: the offset before its first change, its changes (when, in seconds
/// since 1970, and the offset after, in seconds east of UTC), and its rule for later years.
struct File {
    first: i32,
    times: Vec<(i64, i32)>,
    rule: Option<Rule>,
}

fn parse(data: &[u8]) -> Option<File> {
    let head = |at: usize| -> Option<[usize; 6]> {
        let h = data.get(at..at + 44)?;
        if &h[..4] != b"TZif" {
            return None;
        }
        let n = |i: usize| u32::from_be_bytes(h[20 + 4 * i..24 + 4 * i].try_into().unwrap());
        Some([0, 1, 2, 3, 4, 5].map(|i| n(i) as usize))
    };
    let [isut, isstd, leap, timecnt, typecnt, charcnt] = head(0)?;
    let version = data[4];
    let v1_body = timecnt * 5 + typecnt * 6 + charcnt + leap * 8 + isstd + isut;
    // Version 2 and later repeat the data with 64-bit times, then add the rule.
    let (at, wide, counts) = if version >= b'2' {
        let at = 44 + v1_body;
        (at + 44, true, head(at)?)
    } else {
        (44, false, [isut, isstd, leap, timecnt, typecnt, charcnt])
    };
    let [isut, isstd, leap, timecnt, typecnt, charcnt] = counts;
    let tsize = if wide { 8 } else { 4 };
    let body = data.get(at..)?;
    let times_end = timecnt * tsize;
    let idx_end = times_end + timecnt;
    let types_end = idx_end + typecnt * 6;
    if typecnt == 0 || body.len() < types_end {
        return None;
    }
    let offset_of = |i: usize| -> Option<i32> {
        let t = body.get(idx_end + i * 6..idx_end + i * 6 + 4)?;
        Some(i32::from_be_bytes(t.try_into().ok()?))
    };
    let mut times = Vec::with_capacity(timecnt);
    for i in 0..timecnt {
        let raw = &body[i * tsize..(i + 1) * tsize];
        let t = if wide {
            i64::from_be_bytes(raw.try_into().ok()?)
        } else {
            i64::from(i32::from_be_bytes(raw.try_into().ok()?))
        };
        let ty = usize::from(body[times_end + i]);
        times.push((t, offset_of(ty)?));
    }
    let leap_size = if wide { 12 } else { 8 };
    let footer_at = types_end + charcnt + leap * leap_size + isstd + isut;
    let rule = if wide {
        body.get(footer_at..)
            .and_then(|f| f.strip_prefix(b"\n"))
            .and_then(|f| f.split(|&b| b == b'\n').next())
            .and_then(|f| std::str::from_utf8(f).ok())
            .and_then(Rule::parse)
    } else {
        None
    };
    Some(File {
        first: offset_of(0)?,
        times,
        rule,
    })
}

/// A POSIX TZ rule, as a TZif file ends with: a standard offset and, if the zone has summer
/// time, its offset and when it starts and ends each year.
#[derive(Debug, PartialEq)]
struct Rule {
    /// The standard offset, in seconds east of UTC.
    std: i32,
    /// Summer time: its offset, and its start and end.
    dst: Option<(i32, When, When)>,
}

/// When in the year summer time starts or ends: a day, and a local time on it in seconds.
#[derive(Debug, PartialEq)]
struct When {
    day: Day,
    time: i64,
}

#[derive(Debug, PartialEq)]
enum Day {
    /// `Jn`: day 1–365 of the year, never counting 29 February.
    Julian(i64),
    /// `n`: day 0–365 of the year, counting 29 February.
    Zero(i64),
    /// `Mm.w.d`: weekday `d` (0 Sunday) of week `w` (1–5, 5 the last) of month `m`.
    Month(u32, u32, u32),
}

impl Rule {
    /// Gets a rule from its text, such as `GMT0BST,M3.5.0/1,M10.5.0`; None if it isn't one, or
    /// if it is empty, as a file with no rule has.
    fn parse(s: &str) -> Option<Rule> {
        let mut p = Parser { s: s.as_bytes() };
        p.name()?;
        let std = -p.offset()?;
        if p.s.is_empty() {
            return Some(Rule { std, dst: None });
        }
        p.name()?;
        let dst_off = if p.s.first().is_some_and(|c| *c != b',') {
            -p.offset()?
        } else {
            std + 3600
        };
        // Without dates, POSIX leaves them to the implementation; tzcode takes the US rules.
        if p.s.is_empty() {
            return None;
        }
        p.eat(b',')?;
        let start = p.when()?;
        p.eat(b',')?;
        let end = p.when()?;
        p.s.is_empty().then_some(Rule {
            std,
            dst: Some((dst_off, start, end)),
        })
    }

    /// Gets the offset in effect at a moment, in seconds since 1970.
    fn offset_at(&self, t: i64) -> i32 {
        let y = year_of(t);
        self.changes(y - 1, y)
            .into_iter()
            .rev()
            .find(|c| c.0 <= t)
            .map_or(self.std, |c| c.1)
    }

    /// Gets the rule's changes in the years `from` to `to`, in order: when (seconds since 1970)
    /// and the offset after.
    fn changes(&self, from: i64, to: i64) -> Vec<(i64, i32)> {
        let Some((dst, start, end)) = &self.dst else {
            return vec![];
        };
        let mut out: Vec<(i64, i32)> = (from..=to)
            .flat_map(|y| {
                [
                    // Summer time starts by the standard clock, and ends by the summer one.
                    (start.at(y) - i64::from(self.std), *dst),
                    (end.at(y) - i64::from(*dst), self.std),
                ]
            })
            .collect();
        out.sort();
        out
    }
}

impl When {
    /// Gets the local moment it names in year `y`, in seconds since 1970 as if local were UTC.
    fn at(&self, y: i64) -> i64 {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let jan1 = days_from_civil(y, 1, 1);
        let day = match self.day {
            Day::Julian(n) => jan1 + n - 1 + i64::from(leap && n >= 60),
            Day::Zero(n) => jan1 + n,
            Day::Month(m, w, d) => {
                let first = days_from_civil(y, m, 1);
                // 1970-01-01 was a Thursday, weekday 4.
                let wd = (first + 4).rem_euclid(7);
                let mut day = first + (i64::from(d) - wd).rem_euclid(7) + 7 * (i64::from(w) - 1);
                let next = if m == 12 {
                    days_from_civil(y + 1, 1, 1)
                } else {
                    days_from_civil(y, m + 1, 1)
                };
                while day >= next {
                    day -= 7;
                }
                day
            }
        };
        day * DAY_S + self.time
    }
}

/// Reads a POSIX TZ rule's parts.
struct Parser<'a> {
    s: &'a [u8],
}

impl Parser<'_> {
    fn eat(&mut self, c: u8) -> Option<()> {
        let (first, rest) = self.s.split_first()?;
        (*first == c).then(|| self.s = rest)
    }

    /// Reads a zone's name: three or more letters, or anything in `<…>`.
    fn name(&mut self) -> Option<()> {
        if self.eat(b'<').is_some() {
            let end = self.s.iter().position(|c| *c == b'>')?;
            self.s = &self.s[end + 1..];
            return Some(());
        }
        let n = self
            .s
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        (n >= 3).then(|| self.s = &self.s[n..])
    }

    /// Reads `[+-]hh[:mm[:ss]]` as seconds: west of UTC for an offset, or a time of day.
    fn offset(&mut self) -> Option<i32> {
        let sign = match self.s.first() {
            Some(b'-') => {
                self.s = &self.s[1..];
                -1
            }
            Some(b'+') => {
                self.s = &self.s[1..];
                1
            }
            _ => 1,
        };
        let mut secs = 0;
        for (i, unit) in [3600, 60, 1].into_iter().enumerate() {
            if i > 0 && self.eat(b':').is_none() {
                break;
            }
            secs += self.number()? * unit;
        }
        Some(sign * secs)
    }

    fn number(&mut self) -> Option<i32> {
        let n = self.s.iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        let v = std::str::from_utf8(&self.s[..n]).ok()?.parse().ok()?;
        self.s = &self.s[n..];
        Some(v)
    }

    /// Reads a date, then `/time` if given (02:00 if not).
    fn when(&mut self) -> Option<When> {
        let day = match self.s.first()? {
            b'J' => {
                self.s = &self.s[1..];
                Day::Julian(i64::from(self.number()?))
            }
            b'M' => {
                self.s = &self.s[1..];
                let m = self.number()?;
                self.eat(b'.')?;
                let w = self.number()?;
                self.eat(b'.')?;
                let d = self.number()?;
                if !(1..=12).contains(&m) || !(1..=5).contains(&w) || !(0..=6).contains(&d) {
                    return None;
                }
                Day::Month(m as u32, w as u32, d as u32)
            }
            _ => Day::Zero(i64::from(self.number()?)),
        };
        let time = if self.eat(b'/').is_some() {
            i64::from(self.offset()?)
        } else {
            7200
        };
        Some(When { day, time })
    }
}

/// Gets the days since 1970 of a date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Gets the year of a moment, in seconds since 1970.
fn year_of(t: i64) -> i64 {
    let mut y = 1970 + t.div_euclid(DAY_S * 365);
    while days_from_civil(y, 1, 1) * DAY_S > t {
        y -= 1;
    }
    while days_from_civil(y + 1, 1, 1) * DAY_S <= t {
        y += 1;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a TZif file of version 2: its changes, and its rule.
    fn file(first: i32, times: &[(i64, i32)], rule: &str) -> Vec<u8> {
        let mut types = vec![first];
        for t in times {
            if !types.contains(&t.1) {
                types.push(t.1);
            }
        }
        let header = |n_times: usize| {
            let mut h = b"TZif2".to_vec();
            h.resize(20, 0);
            for n in [0, 0, 0, n_times, types.len(), 4] {
                h.extend((n as u32).to_be_bytes());
            }
            h
        };
        // A version 1 part with no changes, then the version 2 part.
        let mut f = header(0);
        for o in &types {
            f.extend(o.to_be_bytes());
            f.extend([0, 0]);
        }
        f.extend(b"UTC\0");
        f.extend(header(times.len()));
        for t in times {
            f.extend(t.0.to_be_bytes());
        }
        for t in times {
            f.push(types.iter().position(|o| *o == t.1).unwrap() as u8);
        }
        for o in &types {
            f.extend(o.to_be_bytes());
            f.extend([0, 0]);
        }
        f.extend(b"UTC\0");
        f.extend(format!("\n{rule}\n").as_bytes());
        f
    }

    /// 2026-12-27 00:00 UTC.
    const NOW: i64 = 1_798_329_600_000;

    #[test]
    fn a_rule_alone_gives_londons_changes_in_the_coming_year() {
        let data = file(0, &[], "GMT0BST,M3.5.0/1,M10.5.0");
        let z = zone(&data, NOW, AHEAD_MS).unwrap();
        assert_eq!(z.base, 0);
        assert_eq!(
            z.changes,
            vec![
                // Sunday 2027-03-28 01:00 UTC, and Sunday 2027-10-31 01:00 UTC.
                ZoneChange {
                    at: 1_806_195_600_000,
                    offset: 60
                },
                ZoneChange {
                    at: 1_824_944_400_000,
                    offset: 0
                },
            ]
        );
    }

    #[test]
    fn the_table_is_read_first_and_the_rule_after_it() {
        // The table ends with the change of 2027-03-28; the rule gives the one in October.
        let data = file(0, &[(1_806_195_600, 3600)], "GMT0BST,M3.5.0/1,M10.5.0");
        let z = zone(&data, NOW, AHEAD_MS).unwrap();
        assert_eq!(z.base, 0);
        assert_eq!(
            z.changes
                .iter()
                .map(|c| (c.at, c.offset))
                .collect::<Vec<_>>(),
            vec![(1_806_195_600_000, 60), (1_824_944_400_000, 0)]
        );
        // In summer, from the table's last change on.
        let summer = zone(&data, 1_815_000_000_000, 30 * DAY_S * 1000).unwrap();
        assert_eq!(summer.base, 60);
    }

    #[test]
    fn southern_and_fixed_zones() {
        // Sydney: summer time ends in April and starts in October.
        let data = file(36_000, &[], "AEST-10AEDT,M10.1.0,M4.1.0/3");
        let z = zone(&data, NOW, AHEAD_MS).unwrap();
        assert_eq!(z.base, 660);
        assert_eq!(
            z.changes.iter().map(|c| c.offset).collect::<Vec<_>>(),
            vec![600, 660]
        );
        let tokyo = zone(&file(32_400, &[], "JST-9"), NOW, AHEAD_MS).unwrap();
        assert_eq!(tokyo, Zone::fixed(540));
        let quoted = zone(&file(-10_800, &[], "<-03>3"), NOW, AHEAD_MS).unwrap();
        assert_eq!(quoted, Zone::fixed(-180));
    }

    #[test]
    fn what_isnt_a_tzif_file_is_refused() {
        assert!(zone(b"not a zone", NOW, AHEAD_MS).is_none());
        assert!(zone(&[], NOW, AHEAD_MS).is_none());
        assert_eq!(Rule::parse(""), None);
        assert_eq!(Rule::parse("EST5EDT"), None);
    }

    #[test]
    fn days_and_years_count_from_1970() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(year_of(NOW / 1000), 2026);
        assert_eq!(year_of(days_from_civil(2028, 1, 1) * DAY_S), 2028);
        assert_eq!(year_of(days_from_civil(2028, 1, 1) * DAY_S - 1), 2027);
    }
}
