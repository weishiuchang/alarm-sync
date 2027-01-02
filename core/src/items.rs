//! The group's shared alarms, and what Google Clock should hold for them on each device.
//!
//! Every device holds every item. An item is one alarm, made in Clock on its origin device. A
//! device holds it in Clock in one of two ways, or both:
//! - **its own alarm**, one a person made in Clock: on the origin, and on any device that had an
//!   alarm with the same time and label already;
//! - **a copy**, a one-time alarm for the item's next ring, which the app makes under a day before
//!   that ring, only while the device is together with the item's origin. A device whose own
//!   alarm doesn't make one of the item's rings (its days changed elsewhere, or its pause
//!   differs) makes a copy for that ring too.
//!
//! A [`Book`] holds the items and this device's ledger of what Clock holds for each. It turns what
//! the app sees in Clock into item changes, and works out the next request to Clock.
//!
//! A change a person makes (arming, disarming, an edit, a skip) gets a new stamp, and the larger
//! stamp wins. Clock's list shows each alarm's time, label and days (or date, for a one-time
//! alarm), so an item is whole from the moment its card is seen. Only a pause isn't on the card:
//! it is read in the alarm's editor.
//!
//! An item's key is made from its name, or from its time when it has none ([`alarm_key`]), so
//! that only one alarm has a name, two alarms with no name never share a time, and every device
//! makes the same key for the same alarm. A person's own alarm in Clock that takes a key already
//! in use updates that item.
//!
//! Illustrative, an item as it travels: the Pixel's "Wake up", Monday to Friday at 06:45:
//!
//! ```json
//! {"id":"n2f1a46d2713ec102","o":"5pix9x","h":6,"mi":45,"dy":31,"l":"Wake up","on":true,"s":[1798400100000,0,"5pix9x"]}
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hlc::Hlc;
use crate::msg::{self, Goes, Stamp};
use crate::timers::{TimerButton, TimerState};

/// `Item::dy` for an alarm that rings once.
pub const ONCE: u8 = 0;

/// `Item::dy` for an alarm that rings every day.
pub const EVERY_DAY: u8 = 0x7f;

/// How long a disarmed or deleted item, or a one-time alarm that has rung, is kept, so that a
/// device coming back can't bring it back.
pub const KEEP_ITEM_MS: i64 = 30 * DAY_MS;

/// What marks a copy's label: the item's name, then this, then for an alarm with no name its
/// time ([`Item::copy_label`]).
pub const TAG: &str = " ·";

/// The label a copy of an alarm with no name carries before its tag, as Clock names such alarms.
pub const NO_LABEL: &str = "Alarm";

/// What ends a snooze's copy's label.
pub const SNOOZED: &str = "snoozed";

/// How far ahead `DISMISS_ALARM` reaches: Clock refuses an alarm further away.
pub const DISMISS_REACH_MS: i64 = DAY_MS;

/// How long before an alarm's ring Clock posts its "Upcoming alarm" notification, whose
/// "Dismiss alarm" removes the alarm, or skips that ring, without showing anything.
pub const UPCOMING_MS: i64 = 2 * 60 * MIN_MS;

/// How long before its ring an alarm to be removed, with no "Upcoming alarm" notification to
/// press, gets `DISMISS_ALARM`, which brings Clock's alarm list over whatever is on screen: a
/// banking app may then refuse to go on (LESSONS.md). Long enough for a late wake from sleep
/// and a request tried again.
pub const LAST_RESORT_MS: i64 = 15 * MIN_MS;

/// How close to its minute a snooze's "Snoozed alarm" notification going is its ring, not a
/// person ending it.
pub const SNOOZE_RING_MS: i64 = 5_000;

/// How long after a person ends an alarm's ring Clock's "Snoozed alarm" may follow, for it to
/// be that ring's snooze: 0.25 s on the devices (LESSONS.md), with room for a slow wake.
pub const SNOOZE_FOLLOWS_MS: i64 = 5_000;

const MIN_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
const DAY_MIN: i64 = 1_440;

/// One shared alarm, as every device holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Its key, made from its name, its time or what it snoozes ([`Item::key`]). Never shown.
    pub id: String,
    /// The device it belongs to: where it was made.
    pub o: String,
    /// The hour, 0–23, in local time.
    pub h: u8,
    /// The minute.
    pub mi: u8,
    /// The repeat days, bit 0 Monday to bit 6 Sunday; [`ONCE`] for a one-time alarm.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dy: u8,
    /// When a one-time alarm rings, in whole minutes since 1970 (UTC); 0 for a repeating one.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub nx: i64,
    /// A ring to skip, in whole minutes since 1970 (UTC); 0 if none.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub sk: i64,
    /// The days a repeating alarm is paused for ("Pause alarm" in Clock); none if not paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pz: Option<Pause>,
    /// The label, as [`msg::label`] cuts it; empty if none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub l: String,
    /// True while armed; false once disarmed or deleted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on: bool,
    /// True once deleted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rm: bool,
    /// True for a snooze: a one-time alarm that a person's Snooze made, for the minute the
    /// alarm rings again.
    #[serde(default, skip_serializing_if = "is_false")]
    pub z: bool,
    /// For a snooze, the key of the item it snoozes: disarming that item ends the snooze, as
    /// switching an alarm off does in Clock. Empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub of: String,
    /// When a person last changed it: the larger stamp wins.
    pub s: Stamp,
}

impl Item {
    /// Checks whether it is armed and not deleted.
    pub fn active(&self) -> bool {
        self.on && !self.rm
    }

    /// Checks whether it should ring again: armed, and not a one-time alarm that has rung.
    pub fn live(&self, now: i64) -> bool {
        self.active() && !(self.dy == ONCE && self.nx * MIN_MS <= now)
    }

    /// Checks whether every device may forget it: disarmed or deleted more than
    /// [`KEEP_ITEM_MS`] ago, or a one-time alarm, a snooze among them, whose ring and last change
    /// are both that long ago. A one-time alarm that rang stays armed ("simply done"), so it
    /// would otherwise be kept for good.
    ///
    /// * `now` - Now, in milliseconds since 1970.
    pub fn old(&self, now: i64) -> bool {
        let since = if !self.active() {
            self.s.0
        } else if self.dy == ONCE {
            self.s.0.max(self.nx * MIN_MS)
        } else {
            return false;
        };
        now - since >= KEEP_ITEM_MS
    }

    /// Gets its next ring after `now` that isn't skipped or paused, if any.
    pub fn next_ring(&self, now: i64, z: &Zone) -> Option<i64> {
        let next = |after| z.ring_after(after, self.h, self.mi, self.dy, self.nx * MIN_MS, self.pz);
        let r = next(now)?;
        if r == self.sk * MIN_MS {
            return next(r);
        }
        Some(r)
    }

    /// Sets its days and its one-time ring: for a repeating alarm, `nx` is 0; a one-time alarm
    /// has no pause.
    fn set_days(&mut self, dy: u8, nx: i64) {
        self.dy = dy;
        self.nx = if dy == ONCE { nx } else { 0 };
        if dy == ONCE {
            self.pz = None;
        }
    }

    /// Checks whether it rings at `r`: live, and `r` is one of its rings.
    fn rings_at(&self, r: i64, z: &Zone) -> bool {
        self.live(r - 1) && self.next_ring(r - 1, z) == Some(r)
    }

    /// Gets the key it must have: [`alarm_key`] of its name and time, or for a snooze
    /// [`snooze_key`] of the alarm it snoozes.
    pub fn key(&self) -> String {
        if self.z {
            snooze_key(&self.of)
        } else {
            alarm_key(&self.l, self.h, self.mi)
        }
    }

    /// Checks whether it is under the key it must have, and a snooze snoozes the alarm its name
    /// gives: so that its copies' labels name it.
    pub fn fits(&self) -> bool {
        let of = !self.z
            || if self.named() {
                self.of == alarm_key(&self.l, 0, 0)
            } else {
                self.of.strip_prefix('t').and_then(hm).is_some()
            };
        of && self.id == self.key()
    }

    /// Checks whether it has a name.
    pub fn named(&self) -> bool {
        !msg::name_of(&self.l).is_empty()
    }

    /// Gets the label its copies carry, one of a kind on a device: `Wake up ·` for "Wake up",
    /// `Alarm ·07:00` for the alarm with no name at 07:00, and for their snoozes
    /// `Wake up ·snoozed` and `Alarm ·07:00 snoozed`.
    pub fn copy_label(&self) -> String {
        match (self.z, self.named()) {
            (false, true) => format!("{}{TAG}", self.l),
            (false, false) => format!("{NO_LABEL}{TAG}{:02}:{:02}", self.h, self.mi),
            (true, true) => format!("{}{TAG}{SNOOZED}", self.l),
            (true, false) => {
                let of = self.of.strip_prefix('t').filter(|t| hm(t).is_some());
                let at = of.map_or_else(|| format!("{:02}:{:02}", self.h, self.mi), str::to_string);
                format!("{NO_LABEL}{TAG}{at} {SNOOZED}")
            }
        }
    }
}

/// Gets the key of the alarm with this name, or, for an alarm with no name, of the one at this
/// time: `n` and [`msg::name_key`], or `t` and the time, as `t07:00`.
///
/// * `label` - Its label; empty, or nothing but spaces, for none.
/// * `h`, `mi` - Its time.
pub fn alarm_key(label: &str, h: u8, mi: u8) -> String {
    let n = msg::name_key(label);
    if n.is_empty() {
        format!("t{h:02}:{mi:02}")
    } else {
        format!("n{n}")
    }
}

/// Gets the key of the snooze of the alarm with key `of`: one snooze for each alarm.
pub fn snooze_key(of: &str) -> String {
    format!("z{of}")
}

/// Gets an hour and minute from "07:00", as copies' labels and keys give them.
fn hm(s: &str) -> Option<(u8, u8)> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u8, u8) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// What a copy's label says of the item it stands for: its key, and the name a person sees
/// (empty for an alarm with no name). None for a label that isn't a copy's.
///
/// * `label` - The label, as Clock shows it.
pub fn copy_key(label: &str) -> Option<(String, &str)> {
    let (base, mark) = label.rsplit_once(TAG)?;
    let named = |base: &str| (!msg::name_key(base).is_empty()).then(|| alarm_key(base, 0, 0));
    if mark.is_empty() {
        return named(base).map(|k| (k, base));
    }
    if mark == SNOOZED {
        return named(base).map(|k| (snooze_key(&k), base));
    }
    if base != NO_LABEL {
        return None;
    }
    if let Some((h, mi)) = hm(mark) {
        return Some((alarm_key("", h, mi), ""));
    }
    let (h, mi) = hm(mark.strip_suffix(SNOOZED)?.strip_suffix(' ')?)?;
    Some((snooze_key(&alarm_key("", h, mi)), ""))
}

/// An alarm as Clock holds it: what `SET_ALARM` matches on. The label is Clock's own, uncut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alarm {
    /// The hour.
    pub h: u8,
    /// The minute.
    pub mi: u8,
    /// The days, as [`Item::dy`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dy: u8,
    /// The label.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub l: String,
}

impl Alarm {
    fn is(&self, h: u8, mi: u8, label: &str) -> bool {
        (self.h, self.mi) == (h, mi) && self.l == label
    }

    /// Checks whether a card shows this alarm: the same time and label, and the same days when
    /// the card shows them.
    fn shown_by(&self, c: &Card) -> bool {
        self.is(c.hour, c.minutes, &c.label) && c.day.days().is_none_or(|dy| dy == self.dy)
    }
}

/// The days a repeating alarm is paused for, as Clock's "Pause alarm" sets them: the first and
/// the last, both local days counted from 1970. Its rings on those days are skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause(pub i64, pub i64);

impl Pause {
    /// Checks whether a local day (days since 1970) is in it.
    fn covers(&self, day: i64) -> bool {
        self.0 <= day && day <= self.1
    }
}

/// What Clock holds for an item on this device, as far as this device knows: its own alarm, a
/// copy, or both, while a copy makes a ring its own alarm doesn't.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// This device's own alarm for the item, one a person made in Clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<OwnAlarm>,
    /// A copy this device made for the item's next ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<CopyAlarm>,
    /// For a snooze made here, the alarm in Clock that a person snoozed: Clock rings it again
    /// at the snooze's minute, so it needs no copy. Until then it is left alone, since a
    /// `SET_ALARM` or `DISMISS_ALARM` that matched it would end the snooze (LESSONS.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sn: Option<Alarm>,
}

impl Held {
    fn is_empty(&self) -> bool {
        self.own.is_none() && self.copy.is_none() && self.sn.is_none()
    }
}

/// An own alarm, one a person made in Clock, as this device last saw or set it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnAlarm {
    /// The alarm. Its days are Clock's: after a change made elsewhere they differ from the item's
    /// until Clock's screen can change them.
    #[serde(flatten)]
    pub a: Alarm,
    /// True if it is on in Clock; false otherwise.
    pub on: bool,
    /// The latest ring already skipped, in milliseconds since 1970; 0 if none.
    #[serde(default)]
    pub skipped: i64,
    /// Its pause in Clock, as last seen in its editor; none if none was seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pz: Option<Pause>,
}

/// A copy this device made in Clock for an item's next ring.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyAlarm {
    /// Its label in Clock.
    pub l: String,
    /// The hour.
    pub h: u8,
    /// The minute.
    pub mi: u8,
    /// The ring it is for, in milliseconds since 1970.
    pub r: i64,
    /// Its days in Clock: [`ONCE`], unless a person ticked days in its editor.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dy: u8,
}

impl CopyAlarm {
    /// Gets it as the alarm Clock shows.
    fn alarm(&self) -> Alarm {
        Alarm {
            h: self.h,
            mi: self.mi,
            dy: self.dy,
            l: self.l.clone(),
        }
    }
}

/// The local time zone: its offset from UTC now, and when that changes over the coming year.
/// The app gives it from Android's zone rules, so that a ring after a change to or from summer
/// time is worked out right.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Zone {
    /// The offset before the first change, in minutes east of UTC.
    pub base: i32,
    /// The changes, in order.
    pub changes: Vec<ZoneChange>,
}

/// A change of a time zone's offset.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ZoneChange {
    /// When it changes, in milliseconds since 1970.
    pub at: i64,
    /// The offset from then on, in minutes east of UTC.
    pub offset: i32,
}

impl Zone {
    /// Creates a zone that never changes, for tests.
    ///
    /// * `offset` - The offset, in minutes east of UTC.
    #[cfg(test)]
    pub fn fixed(offset: i32) -> Zone {
        Zone {
            base: offset,
            changes: vec![],
        }
    }

    /// Gets the offset in effect at a moment, in minutes.
    pub fn offset_at(&self, t: i64) -> i32 {
        self.changes
            .iter()
            .rev()
            .find(|c| c.at <= t)
            .map_or(self.base, |c| c.offset)
    }

    /// Gets the local time at a moment, in whole minutes since 1970.
    pub fn local_min(&self, t: i64) -> i64 {
        t.div_euclid(MIN_MS) + self.offset_at(t) as i64
    }

    /// Gets the moment the local clock reads `lm` (whole minutes since 1970). When the clocks go
    /// back and it reads that twice, the first; when they go forward past it, the moment as far
    /// past the change as `lm` was past the old time, as Clock's calendar does.
    pub fn at_local(&self, lm: i64) -> i64 {
        let offsets = std::iter::once(self.base).chain(self.changes.iter().map(|c| c.offset));
        if let Some(t) = offsets
            .map(|o| (lm - o as i64) * MIN_MS)
            .filter(|&t| self.local_min(t) == lm)
            .min()
        {
            return t;
        }
        let mut before = self.base;
        for c in &self.changes {
            let from = c.at.div_euclid(MIN_MS);
            if from + before as i64 <= lm && lm < from + c.offset as i64 {
                return (lm - before as i64) * MIN_MS;
            }
            before = c.offset;
        }
        (lm - self.base as i64) * MIN_MS
    }

    /// Gets the local day (days since 1970) of a moment.
    pub fn day(&self, t: i64) -> i64 {
        self.local_min(t).div_euclid(DAY_MIN)
    }

    /// Gets the moment the local clock reads `h`:`mi` on a local day (days since 1970).
    pub fn at(&self, day: i64, h: u8, mi: u8) -> i64 {
        self.at_local(day * DAY_MIN + h as i64 * 60 + mi as i64)
    }

    /// Gets the first moment after `now` when the local clock reads `h`:`mi`.
    pub fn next_hm(&self, now: i64, h: u8, mi: u8) -> i64 {
        let d = self.day(now);
        (d..d + 3)
            .map(|d| self.at(d, h, mi))
            .find(|&t| t > now)
            .expect("one of three days is ahead")
    }

    /// Gets the first moment after `now` when the local clock reads `h`:`mi` on one of `days`
    /// (bit 0 Monday to bit 6 Sunday).
    pub fn next_on_days(&self, now: i64, h: u8, mi: u8, days: u8) -> i64 {
        let d = self.day(now);
        (d..d + 9)
            .filter(|&d| days & 0x7f & (1 << weekday(d)) != 0)
            .map(|d| self.at(d, h, mi))
            .find(|&t| t > now)
            .unwrap_or_else(|| self.next_hm(now, h, mi))
    }

    /// Gets an alarm's next ring after `now`, if any: a one-time alarm's at `once`, a repeating
    /// one's on the next of its days that isn't paused.
    ///
    /// * `now` - Now, in milliseconds since 1970.
    /// * `h` - The alarm's hour, 0–23, in local time.
    /// * `mi` - Its minute.
    /// * `dy` - Its days, as [`Item::dy`].
    /// * `once` - A one-time alarm's ring, in milliseconds since 1970.
    /// * `pz` - The days it is paused for, if any.
    pub fn ring_after(
        &self,
        now: i64,
        h: u8,
        mi: u8,
        dy: u8,
        once: i64,
        pz: Option<Pause>,
    ) -> Option<i64> {
        if dy == ONCE {
            return (once > now).then_some(once);
        }
        let r = self.next_on_days(now, h, mi, dy);
        match pz {
            Some(p) if p.covers(self.day(r)) => {
                Some(self.next_on_days(self.at(p.1 + 1, 0, 0) - 1, h, mi, dy))
            }
            _ => Some(r),
        }
    }

    /// Gets the days an editor's "Pause alarm" line names. A date without a year is taken as the
    /// nearest such date for the last day, and as the latest one up to the last day for the
    /// first.
    pub fn pause_of(&self, now: i64, from: Date, to: Date) -> Pause {
        let today = self.day(now);
        let last = match to.year {
            0 => (year_of(today) - 1..=year_of(today) + 1)
                .map(|y| day_of(y, to.month, to.day))
                .min_by_key(|d| (d - today).abs())
                .expect("three years"),
            y => day_of(y as i64, to.month, to.day),
        };
        let first = match from.year {
            0 => {
                let d = day_of(year_of(last), from.month, from.day);
                if d <= last {
                    d
                } else {
                    day_of(year_of(last) - 1, from.month, from.day)
                }
            }
            y => day_of(y as i64, from.month, from.day),
        };
        Pause(first, last)
    }

    /// Gets the next ring a card in Clock's list names: a one-time alarm's on its day, a
    /// repeating one's on its next day; none for an alarm that is off.
    pub fn card_ring(&self, now: i64, c: &Card) -> Option<i64> {
        let today = self.day(now);
        let day = match c.day {
            CardDay::Today => today,
            CardDay::Tomorrow => today + 1,
            CardDay::On { date } => {
                let on = |y: i64| day_of(y, date.month, date.day);
                match date.year {
                    0 if on(year_of(today)) >= today => on(year_of(today)),
                    0 => on(year_of(today) + 1),
                    y => on(y as i64),
                }
            }
            CardDay::Days { days } => {
                return Some(self.next_on_days(now, c.hour, c.minutes, days));
            }
            CardDay::NotScheduled => return None,
        };
        Some(self.at(day, c.hour, c.minutes))
    }
}

/// Gets the day (days since 1970) of a date in the Gregorian calendar.
///
/// * `month` - The month, 1–12.
/// * `day` - The day of the month.
fn day_of(year: i64, month: u8, day: u8) -> i64 {
    // Howard Hinnant's days_from_civil: a year counted from March, so that February is last.
    let (m, d) = (month as i64, day as i64);
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Gets the year of a day (days since 1970), in the Gregorian calendar.
fn year_of(day: i64) -> i64 {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let march_based = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(march_based >= 10)
}

/// Gets the day of the week of a local day (days since 1970), 0 for Monday to 6 for Sunday.
///
/// * `day` - The local day, in days since 1970.
pub fn weekday(day: i64) -> u8 {
    // 1 January 1970 was a Thursday.
    (day + 3).rem_euclid(7) as u8
}

/// When an alarm card in Clock's list says the alarm rings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CardDay {
    /// "Today": a one-time alarm.
    Today,
    /// "Tomorrow": a one-time alarm.
    Tomorrow,
    /// "Scheduled for December 30": a one-time alarm set for a date; with no year, the next
    /// such date.
    On {
        /// The date.
        date: Date,
    },
    /// The days a repeating alarm rings on: "Monday to Friday", "Sunday, Saturday", "every day".
    Days {
        /// Bit 0 Monday to bit 6 Sunday.
        days: u8,
    },
    /// "Not scheduled": an alarm that is off, whatever its days.
    NotScheduled,
}

impl CardDay {
    /// Gets the days the card shows, as [`Item::dy`]: [`ONCE`] for a one-time alarm; none for an
    /// alarm that is off, whose card doesn't show them.
    pub fn days(&self) -> Option<u8> {
        match self {
            CardDay::Days { days } => Some(days & EVERY_DAY),
            CardDay::NotScheduled => None,
            CardDay::Today | CardDay::Tomorrow | CardDay::On { .. } => Some(ONCE),
        }
    }
}

/// A date as Clock's screens write it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Date {
    /// The year, if shown; 0 if not.
    pub year: u16,
    /// The month, 1–12.
    pub month: u8,
    /// The day of the month.
    pub day: u8,
}

/// What an alarm's editor in Clock shows on its "Pause alarm" line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PauseLine {
    /// No such line in view: a one-time alarm has none.
    Absent,
    /// "Pause alarm": not paused.
    Off,
    /// "Pause alarm Dec 27 – 28": paused from one day to another, both included.
    On {
        /// The first day.
        from: Date,
        /// The last day.
        to: Date,
    },
}

/// One alarm card as Clock's list shows it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Card {
    /// The hour, 0–23.
    pub hour: u8,
    /// The minute.
    pub minutes: u8,
    /// The label; empty if none.
    pub label: String,
    /// True if its switch is on; false otherwise.
    pub on: bool,
    /// The day it names.
    pub day: CardDay,
}

/// A request to Google Clock. The app sends one at a time and reports when it took effect.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ClockRequest {
    /// `SET_ALARM`, without showing Clock: makes the alarm, or switches back on the one with the
    /// same time, days and label. The label is always sent, even empty, so that it matches only
    /// an alarm with that label.
    SetAlarm {
        /// The hour.
        hour: u8,
        /// The minute.
        minutes: u8,
        /// The days, bit 0 Monday to bit 6 Sunday; 0 for once.
        days: u8,
        /// The label; empty for none.
        label: String,
    },
    /// `DISMISS_ALARM`, by label when one is given, otherwise by time; it reaches only rings under
    /// 24 h away. A one-time alarm made by a request is deleted, one made by hand switched off;
    /// a repeating one skips its next ring. It brings Clock's alarm list to the front, so it is
    /// made only while Clock is open anyway, or as a last resort ([`LAST_RESORT_MS`]).
    Dismiss {
        /// The label to search for; empty to search by time.
        label: String,
        /// The hour.
        hour: u8,
        /// The minute.
        minutes: u8,
    },
    /// On Clock's screen, while it is open: switch this alarm off with its card's switch, which
    /// no request can do for a repeating alarm.
    SwitchOff {
        /// The hour.
        hour: u8,
        /// The minute.
        minutes: u8,
        /// The days, bit 0 Monday to bit 6 Sunday; 0 for once: two alarms with the same time
        /// and label differ by them.
        days: u8,
        /// The label; empty if none.
        label: String,
    },
    /// On Clock's screen, while it is open: open this alarm's editor, tick the days given and
    /// no others, and save. No request changes an alarm's days.
    SetDays {
        /// The hour.
        hour: u8,
        /// The minute.
        minutes: u8,
        /// The label; empty if none.
        label: String,
        /// Its days now, bit 0 Monday to bit 6 Sunday; 0 for once.
        from: u8,
        /// The days to give it; 0 for once.
        days: u8,
    },
    /// `SET_TIMER`, without showing Clock: starts a timer that reaches zero in whole seconds.
    StartTimer {
        /// How long it runs, 1 s to a day.
        seconds: u32,
        /// Its label.
        label: String,
    },
    /// Presses a button on Clock's timers notification. It has buttons for one timer only while
    /// that timer is the only one running or paused; with several, only "Reset all".
    PressTimer {
        /// The label of the one timer it shows; empty for "Reset all".
        label: String,
        /// The button.
        button: TimerButton,
    },
    /// On Clock's screen, while it is open: presses a button on a timer's card.
    TimerCard {
        /// The timer's label.
        label: String,
        /// What the timer is doing, which tells two cards with one label apart.
        state: TimerState,
        /// The button.
        button: TimerButton,
    },
    /// On Clock's screen, while its alarm list shows: opens this alarm's editor and presses
    /// Delete. No request deletes an alarm set by hand.
    DeleteAlarm {
        /// The hour.
        hour: u8,
        /// The minute.
        minutes: u8,
        /// The days, bit 0 Monday to bit 6 Sunday; 0 for once: two alarms with the same time
        /// and label differ by them.
        days: u8,
        /// The label; empty if none.
        label: String,
    },
    /// `SHOW_ALARMS`: brings Clock's alarm list to the front, for work only its screen can do.
    /// Made only on an unlocked device, or to change tabs while Clock is in front for the app.
    ShowAlarms,
    /// `SHOW_TIMERS`: brings Clock's Timers tab to the front, for copies the app reset to be
    /// deleted on its screen. Made only as [`Self::ShowAlarms`] is.
    ShowTimers,
    /// On Clock's screen: goes back to the app that was in front before the app brought Clock
    /// forward, unless a person has tapped Clock since.
    LeaveClock,
    /// Presses "Dismiss alarm" on Clock's "Upcoming alarm" notification for the alarm with this
    /// label that rings at `at`: the same as `DISMISS_ALARM`, without showing anything.
    DismissUpcoming {
        /// The alarm's label in Clock; empty if none.
        label: String,
        /// Its ring, in milliseconds since 1970.
        at: i64,
    },
    /// Presses "Dismiss alarm" on Clock's "Snoozed alarm" notification for this alarm: its
    /// snooze ends, and it doesn't ring again.
    EndSnooze {
        /// The snoozed alarm's label in Clock.
        label: String,
    },
}

/// What a request changes in the ledger once it takes effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    /// The item's own alarm is now so.
    HoldOwn(OwnAlarm),
    /// The item's copy is now so.
    HoldCopy(CopyAlarm),
    /// The item's copy is gone.
    DropCopy,
    /// The item's own alarm is gone from Clock.
    DropOwn,
    /// The own alarm's ring at this time is skipped.
    Skip(i64),
    /// An old own alarm, one no item stands for any more, is off now.
    Unstale(Alarm),
    /// An old own alarm that repeats skipped its ring at this time; it stays on in Clock until
    /// Clock is open to switch it off.
    StaleSkip(Alarm, i64),
    /// A copy that no item is held by any more, with this label, is gone.
    Unorphan(String),
    /// The snooze held for the item ended.
    DropSnooze,
}

/// One request to Clock, for one item, and what it changes once it takes effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    /// The item's id; empty for tidying that no item is held by.
    pub item: String,
    /// The request.
    pub req: ClockRequest,
    /// What it changes in the ledger.
    pub then: After,
}

/// An "Upcoming alarm" notification Clock shows, from [`UPCOMING_MS`] before an alarm's ring.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Upcoming {
    /// The ring, in milliseconds since 1970.
    pub at: i64,
    /// The alarm's label in Clock; empty if none.
    pub label: String,
}

/// What the book needs to know about this device and the group.
pub struct Ctx<'a> {
    /// This device's id.
    pub me: &'a str,
    /// Now, in milliseconds since 1970.
    pub now: i64,
    /// The local time zone.
    pub zone: &'a Zone,
    /// True if this device's syncing is on; false otherwise.
    pub syncing: bool,
    /// True while Clock is on screen with the device unlocked, so the app can act on it.
    pub clock_open: bool,
    /// True while Clock's screen shows its alarm list, so the app can act on its cards.
    pub alarms_shown: bool,
    /// True while Clock's screen shows timer cards, so the app can act on them.
    pub timers_shown: bool,
    /// The "Upcoming alarm" notifications Clock shows; none if the app can't read them.
    pub upcoming: Option<&'a [Upcoming]>,
    /// Checks whether this device should share a device's items now: together with it, or apart
    /// for under 5 minutes.
    pub together: &'a dyn Fn(&str) -> bool,
}

/// The group's items, and this device's ledger of what Clock holds for them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    /// Every item, by id.
    #[serde(default)]
    pub items: BTreeMap<String, Item>,
    /// What Clock holds for each item on this device, by item id.
    #[serde(default)]
    pub held: BTreeMap<String, Held>,
    /// Own alarms that no item stands for any more but that are still on in Clock: ones whose
    /// time or label changed elsewhere, each deleted, and ones a person's change here replaced,
    /// each switched off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<OwnAlarm>,
    /// Alarms in Clock that go without Clock's screen deleting them: ones a person's change here
    /// replaced, switched off as a disarm does, and ones its screen didn't delete after every
    /// try, switched off or removed from the background. Each is kept only while the ledger
    /// holds it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spared: Vec<Alarm>,
    /// Copies still in Clock that no item is held by: ones replaced by an own alarm for the same
    /// item. Each is removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphans: Vec<CopyAlarm>,
    /// Alarm rings here that ended under [`SNOOZE_FOLLOWS_MS`] ago, for the "Snoozed alarm"
    /// that may follow each: Clock names the snooze only after the ring ends, and by then a
    /// one-time alarm's ring is done with.
    #[serde(skip)]
    rung: Vec<Rung>,
}

/// An alarm ring here that ended, as [`Book::snoozed`] needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rung {
    /// Its label in Clock.
    label: String,
    /// For a snooze that rang: its alarm in Clock, which a snooze snoozed again stays.
    again: Option<Alarm>,
    /// The alarm's days in Clock.
    dy: u8,
    /// The id of the item it rang for, or the item the snooze that rang snoozes; empty if none.
    of: String,
    /// When its ring ended.
    at: i64,
}

impl Book {
    /// Merges an item heard from another device and returns true if it changed anything.
    ///
    /// * `now` - Now, in milliseconds since 1970: an item that [`Item::old`] says may be
    ///   forgotten is not taken back, nor one whose key doesn't fit it.
    /// * `it` - The item heard.
    pub fn merge(&mut self, now: i64, it: Item) -> bool {
        if it.old(now) || !it.fits() {
            return false;
        }
        match self.items.get_mut(&it.id) {
            Some(o) if o.s >= it.s => false,
            _ => {
                self.items.insert(it.id.clone(), it);
                true
            }
        }
    }

    /// Updates this device's own alarm for an item that changed elsewhere. An own alarm whose
    /// time or label changed is replaced: the old one is switched off and the new one set. One
    /// whose days or pause changed stays: its rings the item doesn't have are skipped, copies
    /// make the item's rings it doesn't, and Clock's screen gives it the item's days once Clock
    /// is open.
    ///
    /// * `id` - The item's id.
    pub fn changed_elsewhere(&mut self, id: &str) {
        let Some(it) = self.items.get(id) else {
            return;
        };
        let Some(o) = self.held.get_mut(id).and_then(|h| h.own.as_mut()) else {
            return;
        };
        if (o.a.h, o.a.mi) == (it.h, it.mi) && msg::label(&o.a.l) == it.l {
            return;
        }
        if o.on {
            // Replaced by a change made elsewhere: it goes.
            self.stale.push(o.clone());
        }
        let l = if msg::label(&o.a.l) == it.l {
            o.a.l.clone()
        } else {
            it.l.clone()
        };
        *o = OwnAlarm {
            a: Alarm {
                h: it.h,
                mi: it.mi,
                dy: it.dy,
                l,
            },
            on: false,
            skipped: 0,
            pz: None,
        };
    }

    /// Drops the items whose key doesn't fit them, as [`Book::merge`] refuses them: for a book
    /// as it was saved. Their copies are removed, and a person's own alarm is taken in again
    /// when next seen.
    pub fn fit(&mut self) {
        self.items.retain(|k, it| *k == it.id && it.fits());
        let gone: Vec<String> = self
            .held
            .keys()
            .filter(|k| !self.items.contains_key(*k))
            .cloned()
            .collect();
        for k in gone {
            if let Some(k) = self.held.remove(&k).and_then(|h| h.copy) {
                self.orphans.push(k);
            }
        }
    }

    /// Takes over the items of a forgotten device: an armed one this device holds as its own
    /// alarm becomes this device's, with a new stamp, and every other one goes. Returns the
    /// items taken over.
    ///
    /// * `gone` - The forgotten device's id.
    pub fn take_over(&mut self, ctx: &Ctx, hlc: &mut Hlc, gone: &str) -> Vec<Item> {
        let mut taken = Vec::new();
        for (id, it) in self.items.iter_mut() {
            let own = self.held.get(id).is_some_and(|h| h.own.is_some());
            if it.o == gone && it.active() && own {
                it.o = ctx.me.to_string();
                it.s = hlc.stamp(ctx.now, ctx.me);
                taken.push(it.clone());
            }
        }
        self.items.retain(|_, it| it.o != gone);
        taken
    }

    /// Gets the key of the item whose copy has this label in Clock: the item held with it, else
    /// the one the label names ([`copy_key`]).
    fn copy_of(&self, label: &str) -> Option<String> {
        self.held
            .iter()
            .find(|(_, h)| h.copy.as_ref().is_some_and(|k| k.l == label))
            .map(|(id, _)| id.clone())
            .or_else(|| copy_key(label).map(|(k, _)| k))
    }

    /// Gets the id of the item an own alarm's card stands for: the one held with its time, label
    /// and days, else the only one held with its time and label.
    fn own_for(&self, c: &Card) -> Option<String> {
        let mut alike = Vec::new();
        for (id, h) in &self.held {
            let Some(o) = &h.own else {
                continue;
            };
            if o.a.shown_by(c) {
                return Some(id.clone());
            }
            if o.a.is(c.hour, c.minutes, &c.label) {
                alike.push(id);
            }
        }
        match alike.as_slice() {
            [id] => Some((*id).clone()),
            _ => None,
        }
    }

    /// Takes note of the alarm cards Clock shows now, and returns the items that changed: alarms
    /// switched on or off by hand, new ones, and alarms and copies changed by hand.
    ///
    /// A card out of view says nothing, so only the cards shown count.
    pub fn cards_seen(&mut self, ctx: &Ctx, hlc: &mut Hlc, cards: &[Card]) -> Vec<Item> {
        let mut changed = Vec::new();
        for c in cards {
            if c.on && self.snoozes().any(|a| a.shown_by(c)) {
                // Clock shows a snoozed alarm as it pleases until it rings again. Switched off,
                // it was a person's doing, and Clock ends its snooze.
                continue;
            }
            let ring = ctx.zone.card_ring(ctx.now, c);
            let got = match self.copy_of(&c.label) {
                Some(id) => self.copy_seen(ctx, hlc, &id, c, ring),
                None => self.own_seen(ctx, hlc, c, ring),
            };
            changed.extend(got);
        }
        changed
    }

    fn copy_seen(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        id: &str,
        c: &Card,
        ring: Option<i64>,
    ) -> Vec<Item> {
        let held = self.held.get(id);
        if let Some(k) = held.and_then(|h| h.copy.as_ref()) {
            if !c.on {
                // Clock deletes a copy once it rings, so one switched off was a person's doing.
                self.drop_copy(id);
                let Some(it) = self.items.get_mut(id).filter(|it| it.active()) else {
                    return Vec::new();
                };
                it.on = false;
                it.s = hlc.stamp(ctx.now, ctx.me);
                return vec![it.clone()];
            }
            let dy = c.day.days().unwrap_or(k.dy);
            let moved = dy == ONCE && k.r > ctx.now && ring.is_some_and(|r| r != k.r);
            if (c.hour, c.minutes, dy, c.label.as_str()) == (k.h, k.mi, k.dy, k.l.as_str())
                && !moved
            {
                return Vec::new();
            }
            return self.copy_changed(ctx, hlc, id, c, ring);
        }
        if !c.on {
            return Vec::new();
        }
        let own = held.is_some_and(|h| h.own.is_some());
        let wanted = self
            .items
            .get(id)
            .and_then(|it| self.copy_wanted(ctx, it))
            .is_some_and(|k| k.l == c.label);
        if own && !wanted {
            // A copy left from before this device's own alarm stood for the item.
            if !self.orphans.iter().any(|k| k.l == c.label) {
                self.orphans.push(CopyAlarm {
                    l: c.label.clone(),
                    h: c.hour,
                    mi: c.minutes,
                    r: ring.unwrap_or_else(|| ctx.zone.next_hm(ctx.now, c.hour, c.minutes)),
                    dy: c.day.days().unwrap_or(ONCE),
                });
            }
        } else {
            // A copy this device made and lost track of: held again, for the reconciler to keep
            // or remove.
            self.held.entry(id.to_string()).or_default().copy = Some(CopyAlarm {
                l: c.label.clone(),
                h: c.hour,
                mi: c.minutes,
                r: ring.unwrap_or(0),
                dy: c.day.days().unwrap_or(ONCE),
            });
        }
        Vec::new()
    }

    /// Takes note of a copy a person changed in Clock (its time, date, days or label), which
    /// changes the item, and returns the items changed ([`Book::rekey`]). Ticked days make the
    /// item repeat on them; the copy itself is made one-time again on Clock's screen.
    fn copy_changed(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        id: &str,
        c: &Card,
        ring: Option<i64>,
    ) -> Vec<Item> {
        let Some(dy) = c.day.days() else {
            return Vec::new();
        };
        let r = ring.unwrap_or(0);
        self.held.entry(id.to_string()).or_default().copy = Some(CopyAlarm {
            l: c.label.clone(),
            h: c.hour,
            mi: c.minutes,
            r,
            dy,
        });
        let Some(mut it) = self.items.get(id).cloned() else {
            return Vec::new();
        };
        it.l = msg::label(untagged(&c.label));
        it.h = c.hour;
        it.mi = c.minutes;
        it.set_days(if dy == ONCE { it.dy } else { dy }, r / MIN_MS);
        it.sk = 0;
        self.rekey(ctx, hlc, id, it)
    }

    /// Records an item a person changed here, with a new stamp, under the key its name and time
    /// now give, and returns the items changed. If that key isn't `old` (a new name, or a new
    /// time for an alarm with no name), the item under `old` is deleted, and what this device
    /// holds for it moves to the new key. An alarm the new key had here goes ([`Book::let_go`]),
    /// and the item it had keeps its origin: it is the one updated.
    fn rekey(&mut self, ctx: &Ctx, hlc: &mut Hlc, old: &str, mut it: Item) -> Vec<Item> {
        let key = it.key();
        let mut changed = Vec::new();
        if key != old {
            if let Some(gone) = self.items.get_mut(old).filter(|g| !g.rm) {
                gone.rm = true;
                gone.on = false;
                gone.s = hlc.stamp(ctx.now, ctx.me);
                changed.push(gone.clone());
            }
            let moved = self.held.remove(old);
            if let Some(was) = self.held.remove(&key) {
                self.let_go(was);
            }
            if let Some(h) = moved {
                self.held.insert(key.clone(), h);
            }
            if let Some(was) = self.items.get(&key).filter(|w| w.active()) {
                it.o = was.o.clone();
            }
            it.id = key.clone();
        }
        it.s = hlc.stamp(ctx.now, ctx.me);
        self.items.insert(key, it.clone());
        changed.push(it);
        changed
    }

    /// Lets go of what this device held in Clock for an item that another alarm here now
    /// stands for: its own alarm is switched off, and its copy removed.
    fn let_go(&mut self, h: Held) {
        if let Some(o) = h.own.filter(|o| o.on) {
            // Replaced by a change of the person's here: switched off, as a disarm does.
            self.spared.push(o.a.clone());
            self.stale.push(o);
        }
        if let Some(k) = h.copy {
            self.orphans.push(k);
        }
    }

    fn own_seen(&mut self, ctx: &Ctx, hlc: &mut Hlc, c: &Card, ring: Option<i64>) -> Vec<Item> {
        if self.stale.iter().any(|st| st.a.shown_by(c)) {
            // An own alarm replaced after a change made elsewhere, on its way out. A card that
            // is off, with its time and label, may be either: it can't be told.
            return Vec::new();
        }
        let Some(id) = self.own_for(c) else {
            return match c.day.days() {
                Some(dy) if c.on => self.new_own(ctx, hlc, c, ring, dy),
                _ => Vec::new(),
            };
        };
        let Some(o) = self.held.get_mut(&id).and_then(|h| h.own.as_mut()) else {
            return Vec::new();
        };
        let was_on = o.on;
        o.on = c.on;
        // Days are changed in the editor, which the app reports as an edit; a card showing other
        // days means that report was missed.
        let redone = !o.a.shown_by(c);
        if let Some(dy) = c.day.days() {
            o.a.dy = dy;
        }
        let dy = o.a.dy;
        let Some(it) = self.items.get_mut(&id) else {
            return Vec::new();
        };
        if c.on && (!was_on && !it.live(ctx.now) || redone) {
            // Switched on by hand, a one-time alarm that rang among them, or changed.
            it.on = true;
            it.rm = false;
            it.set_days(dy, ring_of(ctx, c, ring, dy));
            it.sk = 0;
            it.s = hlc.stamp(ctx.now, ctx.me);
            return vec![it.clone()];
        }
        if !c.on && was_on && it.active() && !(it.dy == ONCE && it.nx * MIN_MS <= ctx.now) {
            // Switched off by hand. A one-time alarm Clock switched off once it rang is simply
            // done, and nobody needs telling.
            it.on = false;
            it.s = hlc.stamp(ctx.now, ctx.me);
            return vec![it.clone()];
        }
        Vec::new()
    }

    /// Takes in an alarm a person switched on or made in Clock that no item held here stands for,
    /// and returns the items changed. It stands for the item its name, or its time if it has no
    /// name, gives ([`alarm_key`]). An item already so (the same alarm set by hand on another
    /// device, or this device's own from before the app was reinstalled, which lost what it
    /// held) is only held. Otherwise the alarm is the latest change: a new item, or the item
    /// updated to it, as when a second "Pills" is made by hand. What stood for the item here
    /// goes ([`Book::let_go`]).
    fn new_own(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        c: &Card,
        ring: Option<i64>,
        dy: u8,
    ) -> Vec<Item> {
        let l = msg::label(&c.label);
        let key = alarm_key(&l, c.hour, c.minutes);
        if let Some(was) = self.held.remove(&key) {
            self.let_go(was);
        }
        self.held.insert(
            key.clone(),
            Held {
                own: Some(OwnAlarm {
                    a: Alarm {
                        h: c.hour,
                        mi: c.minutes,
                        dy,
                        l: c.label.clone(),
                    },
                    on: true,
                    skipped: 0,
                    pz: None,
                }),
                ..Held::default()
            },
        );
        let was = self.items.get(&key).filter(|w| w.active());
        let same = was.is_some_and(|w| {
            (w.h, w.mi, w.dy, w.l.as_str()) == (c.hour, c.minutes, dy, l.as_str())
                && (dy != ONCE || ring.is_none() || w.next_ring(ctx.now - 1, ctx.zone) == ring)
        });
        if same {
            return Vec::new();
        }
        let it = Item {
            id: key.clone(),
            o: was.map_or(ctx.me, |w| w.o.as_str()).to_string(),
            h: c.hour,
            mi: c.minutes,
            dy,
            nx: ring_of(ctx, c, ring, dy),
            sk: 0,
            pz: None,
            l,
            on: true,
            rm: false,
            z: false,
            of: String::new(),
            s: hlc.stamp(ctx.now, ctx.me),
        };
        self.items.insert(key, it.clone());
        vec![it]
    }

    /// Takes note of the pause an alarm's editor shows as it opens, and returns the item that
    /// changed, if any. A pause other than the one this device last saw in its Clock was set or
    /// cancelled there before the app could see it: the item takes it.
    ///
    /// * `c` - The alarm, as its editor shows it.
    /// * `pause` - What its "Pause alarm" line says.
    pub fn editor_seen(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        c: &Card,
        pause: PauseLine,
    ) -> Option<Item> {
        let id = self.own_for(c)?;
        if !self.pause_seen(ctx, &id, pause) {
            return None;
        }
        let it = self.items.get_mut(&id)?;
        it.s = hlc.stamp(ctx.now, ctx.me);
        Some(it.clone())
    }

    /// Notes the pause this device's Clock shows for an own alarm. Returns true if it differs
    /// from the one last seen there: then the item takes it.
    fn pause_seen(&mut self, ctx: &Ctx, id: &str, pause: PauseLine) -> bool {
        let pz = match pause {
            PauseLine::Absent => return false,
            PauseLine::Off => None,
            PauseLine::On { from, to } => Some(ctx.zone.pause_of(ctx.now, from, to)),
        };
        let Some(o) = self.held.get_mut(id).and_then(|h| h.own.as_mut()) else {
            return false;
        };
        if o.pz == pz {
            return false;
        }
        o.pz = pz;
        if let Some(it) = self.items.get_mut(id) {
            it.pz = pz;
        }
        true
    }

    /// Takes note of an alarm a person changed and saved in Clock's editor (its time, label, days,
    /// date or pause), and returns the items that changed: with a new name, or a new time for an
    /// alarm with no name, the item under its old key is deleted ([`Book::rekey`]).
    ///
    /// * `from` - The card before the change.
    /// * `to` - The card after it.
    /// * `pause` - What the editor's "Pause alarm" line said as it was saved.
    pub fn edited(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        from: &Card,
        to: &Card,
        pause: PauseLine,
    ) -> Vec<Item> {
        let ring = ctx.zone.card_ring(ctx.now, to);
        let copy = self
            .copy_of(&from.label)
            .filter(|id| self.held.get(id).is_some_and(|h| h.copy.is_some()));
        if let Some(id) = copy {
            return self.copy_changed(ctx, hlc, &id, to, ring);
        }
        let Some(id) = self.own_for(from) else {
            return self.cards_seen(ctx, hlc, std::slice::from_ref(to));
        };
        let Some(o) = self.held.get_mut(&id).and_then(|h| h.own.as_mut()) else {
            return Vec::new();
        };
        o.a.h = to.hour;
        o.a.mi = to.minutes;
        o.a.l = to.label.clone();
        if let Some(dy) = to.day.days() {
            o.a.dy = dy;
        }
        o.on = to.on;
        let dy = o.a.dy;
        self.pause_seen(ctx, &id, pause);
        let Some(mut it) = self.items.get(&id).cloned() else {
            return Vec::new();
        };
        it.h = to.hour;
        it.mi = to.minutes;
        it.l = msg::label(&to.label);
        it.set_days(dy, ring_of(ctx, to, ring, dy));
        it.on = to.on;
        it.rm = false;
        it.sk = 0;
        self.rekey(ctx, hlc, &id, it)
    }

    /// Takes note of an alarm deleted in Clock by hand, and returns the item that changed, if
    /// any. Deleting a copy deletes the item; deleting an old own alarm on its way out ends it.
    ///
    /// * `c` - The alarm's card before it was deleted.
    pub fn deleted(&mut self, ctx: &Ctx, hlc: &mut Hlc, c: &Card) -> Option<Item> {
        if let Some(i) = self.stale.iter().position(|st| st.a.shown_by(c)) {
            self.stale.remove(i);
            return None;
        }
        let id = match self.copy_of(&c.label) {
            Some(id) => {
                self.drop_copy(&id);
                id
            }
            None => {
                let id = self.own_for(c)?;
                if let Some(h) = self.held.get_mut(&id) {
                    h.own = None;
                }
                self.held.retain(|_, h| !h.is_empty());
                id
            }
        };
        let it = self.items.get_mut(&id)?;
        if it.rm {
            return None;
        }
        it.rm = true;
        it.on = false;
        it.s = hlc.stamp(ctx.now, ctx.me);
        Some(it.clone())
    }

    /// Takes note of a ring a person dismissed ahead of time, with "Dismiss alarm" on Clock's
    /// "Upcoming alarm" notification, and returns the item that changed, if any. For a one-time
    /// alarm that disarms it; for a repeating one it skips that ring everywhere.
    ///
    /// The app calls it when that notification goes before its ring for no reason the app knows
    /// of: no request of its own, and no change seen on Clock's screen.
    pub fn dismissed(&mut self, ctx: &Ctx, hlc: &mut Hlc, at: i64, label: &str) -> Option<Item> {
        let lm = ctx.zone.local_min(at).rem_euclid(DAY_MIN);
        let (h, mi) = ((lm / 60) as u8, (lm % 60) as u8);
        let id = match self.copy_of(label) {
            Some(id) => {
                if self.copy(&id).is_some_and(|k| k.r == at) {
                    self.drop_copy(&id);
                }
                id
            }
            None => {
                let id = self.only_own_at(h, mi, Some(label))?;
                if let Some(o) = self.held.get_mut(&id).and_then(|h| h.own.as_mut()) {
                    if o.a.dy == ONCE {
                        o.on = false;
                    } else {
                        o.skipped = at;
                    }
                }
                id
            }
        };
        let it = self.items.get_mut(&id)?;
        if !it.active() {
            return None;
        }
        if it.dy == ONCE {
            it.on = false;
        } else if it.sk * MIN_MS != at {
            it.sk = at / MIN_MS;
        } else {
            return None;
        }
        it.s = hlc.stamp(ctx.now, ctx.me);
        Some(it.clone())
    }

    /// Takes note of a ring that ended. Clock has deleted a one-time copy that rang, and switched
    /// off a one-time own alarm.
    ///
    /// * `ctx` - What the ledger knows of this device now.
    /// * `label` - The ring's label.
    /// * `at` - When it started ringing.
    pub fn rang(&mut self, ctx: &Ctx, label: &str, at: i64) {
        self.rung.retain(|r| ctx.now - r.at < SNOOZE_FOLLOWS_MS);
        let mut rung = Rung {
            label: label.to_string(),
            again: None,
            dy: ONCE,
            of: String::new(),
            at: ctx.now,
        };
        let items = &self.items;
        let snoozes: Vec<String> = self
            .held
            .iter()
            .filter(|(id, h)| {
                h.sn.as_ref().is_some_and(|a| a.l == label)
                    && items
                        .get(*id)
                        .is_none_or(|it| it.nx * MIN_MS <= at + SNOOZE_RING_MS)
            })
            .map(|(id, _)| id.clone())
            .collect();
        if let Some(id) = snoozes.first() {
            let a = self.held.get(id).and_then(|h| h.sn.clone());
            rung.dy = a.as_ref().map_or(ONCE, |a| a.dy);
            rung.again = a;
            rung.of = self.items.get(id).map(|z| z.of.clone()).unwrap_or_default();
            for id in &snoozes {
                self.drop_snooze(id);
            }
        } else if let Some(id) = self.copy_of(label) {
            rung.of = self.of(&id);
            if let Some(k) = self.copy(&id) {
                rung.dy = k.dy;
                if k.dy == ONCE {
                    self.drop_copy(&id);
                }
            }
        } else {
            let lm = ctx.zone.local_min(at).rem_euclid(DAY_MIN);
            if let Some(id) = self.only_own_at((lm / 60) as u8, (lm % 60) as u8, Some(label)) {
                rung.of = self.of(&id);
                if let Some(o) = self.held.get_mut(&id).and_then(|h| h.own.as_mut()) {
                    rung.dy = o.a.dy;
                    if o.a.dy == ONCE {
                        o.on = false;
                    }
                }
            }
        }
        self.rung.push(rung);
    }

    /// Gets the id of the item a ring for item `id` snoozes: its own, or for a snooze the item
    /// that snooze snoozes; empty if it is unknown.
    fn of(&self, id: &str) -> String {
        match self.items.get(id) {
            Some(z) if z.z => z.of.clone(),
            Some(_) => id.to_string(),
            None => String::new(),
        }
    }

    /// Takes note of a snooze a person pressed here, and returns the item made for it: a
    /// one-time alarm for the minute Clock rings again, labelled as the alarm, so that every
    /// device together with this one rings then too. None if the snooze is already known.
    ///
    /// * `label` - The snoozed alarm's label in Clock, as "Snoozed alarm" names it.
    /// * `at` - When the snoozed ring started.
    /// * `h`, `mi` - The minute it rings again, as "Snoozed alarm" names it.
    pub fn snoozed(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        label: &str,
        at: i64,
        h: u8,
        mi: u8,
    ) -> Option<Item> {
        let ring = ctx.zone.next_hm(ctx.now - SNOOZE_RING_MS, h, mi);
        let known = self.held.iter().any(|(id, held)| {
            held.sn.as_ref().is_some_and(|a| a.l == label)
                && self.items.get(id).is_some_and(|it| it.nx * MIN_MS == ring)
        });
        if known {
            return None;
        }
        // The ring that ended just before: a snooze rung and snoozed again is the same alarm in
        // Clock, of the same item; otherwise the alarm is the one that rang at the start of the
        // ring, a copy or an own alarm.
        self.rung.retain(|r| ctx.now - r.at < SNOOZE_FOLLOWS_MS);
        let unnamed = |l: &str| l.is_empty() || l == NO_LABEL;
        let rung = self
            .rung
            .iter()
            .rposition(|r| r.label == label || (unnamed(&r.label) && unnamed(label)))
            .map(|i| self.rung.remove(i));
        let lm = ctx.zone.local_min(at).rem_euclid(DAY_MIN);
        let fresh = |dy| Alarm {
            h: (lm / 60) as u8,
            mi: (lm % 60) as u8,
            dy,
            l: label.to_string(),
        };
        let (alarm, of) = match rung {
            Some(Rung {
                again: Some(a), of, ..
            }) => (a, of),
            Some(r) => (fresh(r.dy), r.of),
            None => (fresh(ONCE), String::new()),
        };
        // An alarm not known here is the one its label names, or the one with no name at the
        // start of the ring.
        let of = if of.is_empty() {
            match copy_key(label) {
                Some((k, _)) => k.strip_prefix('z').map_or(k.clone(), str::to_string),
                None if unnamed(label) => alarm_key("", alarm.h, alarm.mi),
                None => alarm_key(label, 0, 0),
            }
        } else {
            of
        };
        let l = if of.starts_with('t') {
            String::new()
        } else {
            msg::label(untagged(label))
        };
        let it = Item {
            id: snooze_key(&of),
            o: ctx.me.to_string(),
            h,
            mi,
            dy: ONCE,
            nx: ring / MIN_MS,
            sk: 0,
            pz: None,
            l,
            on: true,
            rm: false,
            z: true,
            of,
            s: hlc.stamp(ctx.now, ctx.me),
        };
        if !it.fits() {
            return None;
        }
        if let Some(was) = self.held.remove(&it.id) {
            // An older snooze of the same alarm, as when a snooze made elsewhere rang here too.
            self.let_go(Held { sn: None, ..was });
        }
        self.held.entry(it.id.clone()).or_default().sn = Some(alarm);
        self.items.insert(it.id.clone(), it.clone());
        Some(it)
    }

    /// Takes note that Clock's "Snoozed alarm" notification for this label went, and returns
    /// the snooze's item if that disarmed it: a person ended the snooze ahead of its minute.
    /// At its minute the notification goes as it rings again, which changes nothing.
    pub fn snooze_gone(&mut self, ctx: &Ctx, hlc: &mut Hlc, label: &str) -> Option<Item> {
        let id = self.held.iter().find_map(|(id, held)| {
            held.sn
                .as_ref()
                .is_some_and(|a| a.l == label)
                .then(|| id.clone())
        })?;
        let ring = self.items.get(&id).map_or(0, |it| it.nx * MIN_MS);
        if ctx.now >= ring - SNOOZE_RING_MS {
            return None;
        }
        self.drop_snooze(&id);
        let it = self.items.get_mut(&id)?;
        if !it.active() {
            return None;
        }
        it.on = false;
        it.s = hlc.stamp(ctx.now, ctx.me);
        Some(it.clone())
    }

    /// Disarms this device's snoozes yet to ring whose item was disarmed or deleted, as Clock
    /// ends an alarm's snooze when it is switched off, and returns them.
    pub fn end_snoozes(&mut self, ctx: &Ctx, hlc: &mut Hlc) -> Vec<Item> {
        let items = &self.items;
        let ended: Vec<String> = items
            .values()
            .filter(|z| z.z && z.o == ctx.me && z.active() && z.nx * MIN_MS > ctx.now)
            .filter(|z| items.get(&z.of).is_some_and(|it| !it.active()))
            .map(|z| z.id.clone())
            .collect();
        ended
            .iter()
            .filter_map(|id| {
                let z = self.items.get_mut(id)?;
                z.on = false;
                z.s = hlc.stamp(ctx.now, ctx.me);
                Some(z.clone())
            })
            .collect()
    }

    /// Gets every alarm snoozed here.
    fn snoozes(&self) -> impl Iterator<Item = &Alarm> {
        self.held.values().filter_map(|h| h.sn.as_ref())
    }

    /// Checks whether a request would touch an alarm snoozed here, and so end its snooze:
    /// `SET_ALARM` deletes a matching alarm's instances, a snoozed one included, and
    /// `DISMISS_ALARM` dismisses its next, the snoozed one ([HandleApiCalls.kt]).
    ///
    /// [HandleApiCalls.kt]: https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/HandleApiCalls.kt
    fn ends_a_snooze(&self, req: &ClockRequest) -> bool {
        self.snoozes().any(|a| match req {
            ClockRequest::SetAlarm {
                hour,
                minutes,
                label,
                ..
            }
            | ClockRequest::SwitchOff {
                hour,
                minutes,
                label,
                ..
            }
            | ClockRequest::SetDays {
                hour,
                minutes,
                label,
                ..
            }
            | ClockRequest::DeleteAlarm {
                hour,
                minutes,
                label,
                ..
            } => a.is(*hour, *minutes, label),
            ClockRequest::Dismiss {
                label,
                hour,
                minutes,
            } => {
                if label.is_empty() {
                    (a.h, a.mi) == (*hour, *minutes)
                } else {
                    *label == a.l
                }
            }
            _ => false,
        })
    }

    /// Forgets the snooze held for an item.
    fn drop_snooze(&mut self, id: &str) {
        if let Some(h) = self.held.get_mut(id) {
            h.sn = None;
            if h.is_empty() {
                self.held.remove(id);
            }
        }
    }

    /// Sets an alarm, as kaylee's command and MCP tools do: a new item, or the one with this name
    /// (for no name, at this time) updated and armed. Returns it, and the item as it was, if
    /// there was one.
    ///
    /// * `o` - The device a new item belongs to: the one that makes it. An item updated keeps
    ///   its own.
    /// * `h`, `mi` - Its time.
    /// * `dy` - Its days: [`ONCE`] for the next time the clock reads `h`:`mi`; None to keep the
    ///   days it has ([`ONCE`] for a new item).
    /// * `on` - For a one-time alarm, the day it rings, in whole days since 1970, if not the
    ///   next time the clock reads its time.
    /// * `label` - Its name; empty for none.
    pub fn make(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        o: &str,
        (h, mi, dy): (u8, u8, Option<u8>),
        on: Option<i64>,
        label: &str,
    ) -> (Item, Option<Item>) {
        let key = alarm_key(label, h, mi);
        let was = self.items.get(&key).filter(|w| w.active()).cloned();
        let dy = dy.or(was.as_ref().map(|w| w.dy)).unwrap_or(ONCE);
        let next = match on {
            Some(day) if dy == ONCE => ctx.zone.at(day, h, mi),
            _ => ctx.zone.next_hm(ctx.now, h, mi),
        };
        let mut it = Item {
            id: key.clone(),
            o: was.as_ref().map_or(o, |w| w.o.as_str()).to_string(),
            h,
            mi,
            dy: ONCE,
            nx: 0,
            sk: 0,
            pz: None,
            l: msg::label(label),
            on: true,
            rm: false,
            z: false,
            of: String::new(),
            s: hlc.stamp(ctx.now, ctx.me),
        };
        it.set_days(dy, next / MIN_MS);
        self.items.insert(key, it.clone());
        (it, was)
    }

    /// Arms, disarms or deletes an item, as kaylee's command and MCP tools do, and returns it if
    /// that changed it.
    /// A one-time alarm armed again after its ring rings the next time the clock reads its time.
    ///
    /// * `on` - If true, arms it. If false, disarms it.
    /// * `rm` - If true, deletes it.
    pub fn set(&mut self, ctx: &Ctx, hlc: &mut Hlc, id: &str, on: bool, rm: bool) -> Option<Item> {
        let it = self.items.get_mut(id)?;
        if it.rm || (it.on == on && !rm && it.live(ctx.now) == on) {
            return None;
        }
        if rm {
            it.rm = true;
            it.on = false;
        } else {
            it.on = on;
            if on && it.dy == ONCE && it.nx * MIN_MS <= ctx.now {
                it.nx = ctx.zone.next_hm(ctx.now, it.h, it.mi) / MIN_MS;
            }
        }
        it.s = hlc.stamp(ctx.now, ctx.me);
        Some(it.clone())
    }

    /// Gets the one own alarm on at this time of day, with this label when one is given; none if
    /// there are several.
    fn only_own_at(&self, h: u8, mi: u8, label: Option<&str>) -> Option<String> {
        let mut found = self.held.iter().filter(|(_, held)| {
            held.own.as_ref().is_some_and(|o| {
                o.on && (o.a.h, o.a.mi) == (h, mi)
                    && label.is_none_or(|l| o.a.l == l || l.is_empty())
            })
        });
        let (id, _) = found.next()?;
        found.next().is_none().then(|| id.clone())
    }

    /// Gets the copy held for an item, if any.
    fn copy(&self, id: &str) -> Option<&CopyAlarm> {
        self.held.get(id).and_then(|h| h.copy.as_ref())
    }

    /// Forgets the copy held for an item.
    fn drop_copy(&mut self, id: &str) {
        if let Some(h) = self.held.get_mut(id) {
            h.copy = None;
            if h.is_empty() {
                self.held.remove(id);
            }
        }
    }

    /// Applies what a request changed, once it took effect.
    ///
    /// * `op` - The request.
    pub fn done(&mut self, op: &Op) {
        match &op.then {
            After::HoldOwn(o) => {
                self.held.entry(op.item.clone()).or_default().own = Some(o.clone());
            }
            After::HoldCopy(k) => {
                self.held.entry(op.item.clone()).or_default().copy = Some(k.clone());
            }
            After::DropCopy => self.drop_copy(&op.item),
            After::DropOwn => {
                if let Some(h) = self.held.get_mut(&op.item) {
                    h.own = None;
                    if h.is_empty() {
                        self.held.remove(&op.item);
                    }
                }
            }
            After::Skip(r) => {
                if let Some(o) = self.held.get_mut(&op.item).and_then(|h| h.own.as_mut()) {
                    o.skipped = *r;
                }
            }
            After::Unstale(a) => self.stale.retain(|st| st.a != *a),
            After::StaleSkip(a, r) => {
                if let Some(st) = self.stale.iter_mut().find(|st| st.a == *a) {
                    st.skipped = *r;
                }
            }
            After::Unorphan(l) => self.orphans.retain(|k| k.l != *l),
            After::DropSnooze => self.drop_snooze(&op.item),
        }
        self.forget_spared();
    }

    /// Takes note that Clock's screen didn't delete an alarm, after every try: it goes as the
    /// ledger let alarms go before its screen could delete them, switched off or removed from
    /// the background.
    ///
    /// * `op` - The request that deleted it.
    pub fn spare(&mut self, op: &Op) {
        if let ClockRequest::DeleteAlarm {
            hour,
            minutes,
            days,
            label,
        } = &op.req
        {
            self.spared.push(Alarm {
                h: *hour,
                mi: *minutes,
                dy: *days,
                l: label.clone(),
            });
        }
    }

    /// Checks whether Clock's screen can delete this alarm now: its alarm list shows, and the
    /// alarm isn't spared that.
    fn deletes(&self, ctx: &Ctx, a: &Alarm) -> bool {
        ctx.alarms_shown && !self.spared.contains(a)
    }

    /// Forgets the spared alarms the ledger no longer holds.
    fn forget_spared(&mut self) {
        if self.spared.is_empty() {
            return;
        }
        let held: Vec<Alarm> = self
            .held
            .values()
            .flat_map(|h| {
                let own = h.own.as_ref().map(|o| o.a.clone());
                own.into_iter().chain(h.copy.as_ref().map(CopyAlarm::alarm))
            })
            .chain(self.stale.iter().map(|st| st.a.clone()))
            .chain(self.orphans.iter().map(CopyAlarm::alarm))
            .collect();
        self.spared.retain(|a| held.contains(a));
    }

    /// Forgets the items [`Item::old`] says may go, and one-time copies whose ring passed an hour
    /// ago (Clock deletes such a copy once it rings), and returns true if anything went.
    ///
    /// * `now` - Now, in milliseconds since 1970.
    pub fn expire(&mut self, now: i64) -> bool {
        let count = |b: &Book| {
            b.items.len()
                + b.held
                    .values()
                    .map(|h| usize::from(h.own.is_some()) + usize::from(h.copy.is_some()))
                    .sum::<usize>()
        };
        let before = count(self) + self.held.values().filter(|h| h.sn.is_some()).count();
        self.items.retain(|_, it| !it.old(now));
        let items = &self.items;
        for (id, h) in self.held.iter_mut() {
            if h.copy
                .as_ref()
                .is_some_and(|k| k.dy == ONCE && now >= k.r + 3_600_000)
            {
                h.copy = None;
            }
            if !items.contains_key(id) {
                h.own = None;
            }
            if items
                .get(id)
                .is_none_or(|it| now >= it.nx * MIN_MS + 3_600_000)
            {
                h.sn = None;
            }
        }
        self.held.retain(|_, h| !h.is_empty());
        // Clock deletes a copy once it has rung.
        let orphans = self.orphans.len();
        self.orphans
            .retain(|k| k.dy != ONCE || now < k.r + 3_600_000);
        orphans != self.orphans.len()
            || before != count(self) + self.held.values().filter(|h| h.sn.is_some()).count()
    }

    /// Gets every request Clock needs now, in the order to make them: snoozes ended elsewhere
    /// and removals first, then copies to add, then this device's own alarms that changed
    /// elsewhere. None touches an alarm snoozed here. The app makes one at a time; after each,
    /// the list is worked out again.
    pub fn ops(&self, ctx: &Ctx) -> Vec<Op> {
        let mut ops: Vec<Op> = self
            .held
            .iter()
            .filter_map(|(id, h)| {
                let a = h.sn.as_ref()?;
                let it = self.items.get(id)?;
                (!it.active() && it.nx * MIN_MS > ctx.now).then(|| Op {
                    item: id.clone(),
                    req: ClockRequest::EndSnooze { label: a.l.clone() },
                    then: After::DropSnooze,
                })
            })
            .collect();
        ops.extend(self.orphans.iter().filter_map(|k| {
            let req = if k.r > ctx.now && self.deletes(ctx, &k.alarm()) {
                delete_req(&k.alarm())
            } else {
                self.removal(ctx, &k.l, k.h, k.mi, k.r)?
            };
            Some(Op {
                item: String::new(),
                req,
                then: After::Unorphan(k.l.clone()),
            })
        }));
        for (id, h) in &self.held {
            let Some(k) = &h.copy else {
                continue;
            };
            if k.dy != ONCE {
                // A person ticked days in its editor: it is made one-time again on Clock's
                // screen, as copies are, and only then can a request remove it.
                if ctx.alarms_shown {
                    ops.push(Op {
                        item: id.clone(),
                        req: ClockRequest::SetDays {
                            hour: k.h,
                            minutes: k.mi,
                            label: k.l.clone(),
                            from: k.dy,
                            days: ONCE,
                        },
                        then: After::HoldCopy(CopyAlarm {
                            r: ctx.zone.next_hm(ctx.now, k.h, k.mi),
                            dy: ONCE,
                            ..k.clone()
                        }),
                    });
                }
                continue;
            }
            let it = self.items.get(id);
            let want = it.and_then(|it| self.copy_wanted(ctx, it));
            if want.as_ref() == Some(k) || k.r <= ctx.now {
                continue;
            }
            // A copy that goes only because its device is away, this one stopped syncing, or the
            // item is unknown here for now, as while a forgotten install's items move to the new
            // one, is removed from the background: no change to the alarm brings Clock forward.
            let away =
                it.is_none_or(|it| it.active() && h.own.is_none() && !self.holds_copy(ctx, it));
            let req = if !away && self.deletes(ctx, &k.alarm()) {
                Some(delete_req(&k.alarm()))
            } else {
                self.removal(ctx, &k.l, k.h, k.mi, k.r)
            };
            if let Some(req) = req {
                ops.push(Op {
                    item: id.clone(),
                    req,
                    then: After::DropCopy,
                });
            }
        }
        for it in self.items.values() {
            let days_due = self
                .held
                .get(&it.id)
                .and_then(|h| h.own.as_ref())
                .is_some_and(|o| o.on && it.live(ctx.now) && o.a.dy != it.dy && ctx.alarms_shown);
            if self.copy(&it.id).is_some() || days_due {
                // Clock's screen can give its own alarm the item's days instead.
                continue;
            }
            if let Some(k) = self.copy_wanted(ctx, it) {
                ops.push(Op {
                    item: it.id.clone(),
                    req: ClockRequest::SetAlarm {
                        hour: k.h,
                        minutes: k.mi,
                        days: ONCE,
                        label: k.l.clone(),
                    },
                    then: After::HoldCopy(k),
                });
            }
        }
        for (id, h) in &self.held {
            let (Some(o), Some(it)) = (&h.own, self.items.get(id)) else {
                continue;
            };
            let op = if it.rm {
                self.delete(ctx, id, o)
            } else if it.live(ctx.now) && !o.on {
                Self::switch_on(ctx, id, it, o)
            } else if !it.active() && o.on {
                self.switch_off(ctx, id, o)
            } else if !it.live(ctx.now) || !o.on {
                None
            } else if o.a.dy != it.dy && ctx.alarms_shown {
                Some(set_days(id, o, it.dy))
            } else {
                self.skip(ctx, id, it, o)
            };
            ops.extend(op);
        }
        ops.extend(self.stale.iter().filter_map(|st| {
            if self.deletes(ctx, &st.a) {
                // Replaced by the alarm its new time or label made: it goes.
                return Some(Op {
                    item: String::new(),
                    req: delete_req(&st.a),
                    then: After::Unstale(st.a.clone()),
                });
            }
            self.switch_off(ctx, "", st).map(|op| Op {
                then: match op.then {
                    After::Skip(r) => After::StaleSkip(st.a.clone(), r),
                    _ => After::Unstale(st.a.clone()),
                },
                ..op
            })
        }));
        ops.retain(|op| !self.ends_a_snooze(&op.req));
        ops
    }

    /// Gets the earliest time this device must wake by itself for Clock, if any: when the day
    /// before a ring begins, for a copy or for a one-time own alarm to switch on; or
    /// [`LAST_RESORT_MS`] before the ring of an alarm to remove or skip, in case Clock posts no
    /// "Upcoming alarm" notification for it. When it does, the app hears of it and needs no wake.
    pub fn next_wake(&self, ctx: &Ctx) -> Option<i64> {
        let ahead = self.items.values().filter_map(|it| {
            let h = self.held.get(&it.id);
            if h.is_some_and(|h| h.copy.is_some()) {
                return None;
            }
            let r = it.next_ring(ctx.now, ctx.zone)?;
            let waits = match h.and_then(|h| h.own.as_ref()) {
                None => self.holds_copy(ctx, it),
                Some(o) if o.on => it.live(ctx.now) && Self::own_next(ctx, o, Some(it)) != Some(r),
                Some(o) => o.a.dy == ONCE && it.live(ctx.now),
            };
            (waits && r != ctx.zone.next_hm(ctx.now, it.h, it.mi))
                .then(|| ctx.zone.at_local(ctx.zone.local_min(r) - DAY_MIN))
        });
        let skips = self.held.iter().filter_map(|(id, h)| {
            let o = h.own.as_ref().filter(|o| o.on)?;
            let it = self.items.get(id)?;
            let r = Self::own_next(ctx, o, Some(it))?;
            let due = !it.active() || (it.live(ctx.now) && !it.rings_at(r, ctx.zone));
            due.then_some(r)
        });
        let stale = self
            .stale
            .iter()
            .filter_map(|st| Self::own_next(ctx, st, None));
        let copies = self.held.iter().filter_map(|(id, h)| {
            let k = h.copy.as_ref().filter(|k| k.dy == ONCE)?;
            let want = self.items.get(id).and_then(|it| self.copy_wanted(ctx, it));
            (want.as_ref() != Some(k)).then_some(k.r)
        });
        let orphans = self.orphans.iter().map(|k| k.r);
        let last_resorts = skips
            .chain(stale)
            .chain(copies)
            .chain(orphans)
            .map(|r| r - LAST_RESORT_MS)
            .filter(|&t| t > ctx.now);
        ahead.chain(last_resorts).min()
    }

    /// Gets when this device lets go of an alarm its Clock still has armed for an item that
    /// should no longer ring here (deleted, disarmed, or no longer shared with it), while no
    /// request to Clock for it is due yet.
    ///
    /// Returns none if Clock has nothing armed for the item that should go, or if the request
    /// that lets go of it is due now: its answer then says what Clock holds.
    pub fn goes(&self, ctx: &Ctx, id: &str) -> Option<Goes> {
        let h = self.held.get(id)?;
        let it = self.items.get(id);
        if let Some(k) = &h.copy {
            if it.and_then(|it| self.copy_wanted(ctx, it)).is_some() {
                return None;
            }
            if k.dy != ONCE {
                // A copy a person gave days to goes once Clock's screen makes it one-time again.
                return (!ctx.alarms_shown).then_some(Goes::Open);
            }
            if k.r <= ctx.now || self.removal(ctx, &k.l, k.h, k.mi, k.r).is_some() {
                return None;
            }
            return Some(match self.dismiss_one(&k.l, k.h, k.mi) {
                Some(_) => Goes::Before(k.r),
                None => Goes::Open,
            });
        }
        let (o, it) = (h.own.as_ref().filter(|o| o.on)?, it?);
        if it.active() || ctx.alarms_shown {
            // Kept, or switched off or deleted on Clock's screen now.
            return None;
        }
        let Some(r) = Self::own_next(ctx, o, Some(it)) else {
            return Some(Goes::Open);
        };
        if self.removal(ctx, &o.a.l, o.a.h, o.a.mi, r).is_some() {
            return None;
        }
        Some(match self.dismiss_one(&o.a.l, o.a.h, o.a.mi) {
            Some(_) => Goes::Before(r),
            None => Goes::Open,
        })
    }

    /// Checks whether an item should be shared with this device now: armed, made elsewhere, and
    /// its origin together with this one.
    fn shares(ctx: &Ctx, it: &Item) -> bool {
        it.active() && it.o != ctx.me && ctx.syncing && (ctx.together)(&it.o)
    }

    /// Checks whether this device should hold a copy of an item, unless it holds its own alarm
    /// for it: one shared with it, or its own, armed, unless Clock rings it here as a snooze of
    /// its own.
    fn holds_copy(&self, ctx: &Ctx, it: &Item) -> bool {
        let snoozed = self.held.get(&it.id).is_some_and(|h| h.sn.is_some());
        !snoozed && (Self::shares(ctx, it) || (it.o == ctx.me && it.active()))
    }

    /// Gets the copy this device should hold for an item now: one for its next ring, once that
    /// ring is the next time Clock would ring a one-time alarm set for that time of day. A device
    /// with its own alarm for the item holds one only for a ring its own alarm won't make; one
    /// that owns an item without an alarm of its own (one made on kaylee for it) holds a copy
    /// as any other device does, wherever it is.
    fn copy_wanted(&self, ctx: &Ctx, it: &Item) -> Option<CopyAlarm> {
        let own = self.held.get(&it.id).and_then(|h| h.own.as_ref());
        match own {
            None if !self.holds_copy(ctx, it) => return None,
            Some(o) if !it.live(ctx.now) || !o.on => return None,
            _ => {}
        }
        let r = it.next_ring(ctx.now, ctx.zone)?;
        if own.is_some_and(|o| Self::own_next(ctx, o, Some(it)) == Some(r)) {
            return None;
        }
        (r == ctx.zone.next_hm(ctx.now, it.h, it.mi)).then(|| CopyAlarm {
            l: it.copy_label(),
            h: it.h,
            mi: it.mi,
            r,
            dy: ONCE,
        })
    }

    /// Gets the next ring Clock makes for an own alarm that is on, after any already skipped: a
    /// one-time alarm rings at its item's ring, or else the next time the clock reads its time; a
    /// repeating one on its days in Clock, past its pause there.
    fn own_next(ctx: &Ctx, o: &OwnAlarm, it: Option<&Item>) -> Option<i64> {
        let a = &o.a;
        let after = ctx.now.max(o.skipped);
        let once = it
            .map(|it| it.nx * MIN_MS)
            .filter(|&r| r > after)
            .unwrap_or_else(|| ctx.zone.next_hm(after, a.h, a.mi));
        ctx.zone.ring_after(after, a.h, a.mi, a.dy, once, o.pz)
    }

    /// Gets the request that switches an own alarm back on: `SET_ALARM`. For a one-time alarm that
    /// sets the next time the clock reads its time, so it waits until the item rings then.
    fn switch_on(ctx: &Ctx, id: &str, it: &Item, o: &OwnAlarm) -> Option<Op> {
        let a = &o.a;
        if a.dy == ONCE && !it.rings_at(ctx.zone.next_hm(ctx.now, a.h, a.mi), ctx.zone) {
            return None;
        }
        Some(Op {
            item: id.to_string(),
            req: ClockRequest::SetAlarm {
                hour: a.h,
                minutes: a.mi,
                days: a.dy,
                label: a.l.clone(),
            },
            then: After::HoldOwn(OwnAlarm {
                on: true,
                skipped: 0,
                ..o.clone()
            }),
        })
    }

    /// Gets the request that takes an own alarm out of Clock, its item deleted: Delete in its
    /// editor while Clock's alarm list shows. Until then an alarm still on is switched off, or
    /// its rings skipped, from the background, as [`Self::switch_off`] does.
    fn delete(&self, ctx: &Ctx, id: &str, o: &OwnAlarm) -> Option<Op> {
        if self.deletes(ctx, &o.a) {
            return Some(Op {
                item: id.to_string(),
                req: delete_req(&o.a),
                then: After::DropOwn,
            });
        }
        if !o.on {
            return None;
        }
        self.switch_off(ctx, id, o)
    }

    /// Gets the request that switches an own alarm off, if one can be made now: its switch on
    /// Clock's screen while Clock's alarm list shows; otherwise `DISMISS_ALARM` under 24 h before
    /// its ring, which switches off a one-time alarm and skips a repeating one's next ring, again
    /// for each ring until the list shows.
    fn switch_off(&self, ctx: &Ctx, id: &str, o: &OwnAlarm) -> Option<Op> {
        let a = &o.a;
        let off = After::HoldOwn(OwnAlarm {
            on: false,
            skipped: 0,
            ..o.clone()
        });
        if ctx.alarms_shown {
            return Some(Op {
                item: id.to_string(),
                req: ClockRequest::SwitchOff {
                    hour: a.h,
                    minutes: a.mi,
                    days: a.dy,
                    label: a.l.clone(),
                },
                then: off,
            });
        }
        let r = Self::own_next(ctx, o, self.items.get(id))?;
        Some(Op {
            item: id.to_string(),
            req: self.removal(ctx, &a.l, a.h, a.mi, r)?,
            then: if a.dy == ONCE { off } else { After::Skip(r) },
        })
    }

    /// Gets the request that skips the next ring of an own alarm when the item has no ring
    /// then, once it is within `DISMISS_ALARM`'s reach: a skipped one, a paused one, or one on a
    /// day the item no longer rings on. A one-time alarm is switched off by it.
    fn skip(&self, ctx: &Ctx, id: &str, it: &Item, o: &OwnAlarm) -> Option<Op> {
        let r = Self::own_next(ctx, o, Some(it))?;
        if it.rings_at(r, ctx.zone) {
            return None;
        }
        Some(Op {
            item: id.to_string(),
            req: self.removal(ctx, &o.a.l, o.a.h, o.a.mi, r)?,
            then: if o.a.dy == ONCE {
                After::HoldOwn(OwnAlarm {
                    on: false,
                    ..o.clone()
                })
            } else {
                After::Skip(r)
            },
        })
    }

    /// Gets the request that removes an alarm, or skips its ring at `r`, showing nothing where it
    /// can: "Dismiss alarm" on its "Upcoming alarm" notification, which Clock posts
    /// [`UPCOMING_MS`] before the ring. Failing that, `DISMISS_ALARM`, which shows Clock's alarm
    /// list: while Clock is open anyway, or once the ring is under [`LAST_RESORT_MS`] away. None
    /// until then, and none if no request can match only this alarm.
    fn removal(&self, ctx: &Ctx, l: &str, h: u8, mi: u8, r: i64) -> Option<ClockRequest> {
        let shown = ctx
            .upcoming
            .is_some_and(|u| u.iter().any(|u| u.at == r && u.label == l));
        let reach = if ctx.clock_open {
            DISMISS_REACH_MS
        } else {
            LAST_RESORT_MS
        };
        // The time first: finding the one alarm a request can match looks at every alarm.
        if !shown && r - ctx.now > reach {
            return None;
        }
        let dismiss = self.dismiss_one(l, h, mi)?;
        if shown {
            return Some(ClockRequest::DismissUpcoming {
                label: l.to_string(),
                at: r,
            });
        }
        Some(dismiss)
    }

    /// Gets a `DISMISS_ALARM` that can match only the one alarm on here with this label and time:
    /// by its label if no other alarm on here has it, else by its time if no other has that.
    /// Otherwise none: a request that matched two alarms would open Clock's picker.
    fn dismiss_one(&self, l: &str, h: u8, mi: u8) -> Option<ClockRequest> {
        let mut on: Vec<(&str, u8, u8)> = self
            .held
            .values()
            .flat_map(|held| {
                let own = held
                    .own
                    .as_ref()
                    .filter(|o| o.on)
                    .map(|o| (o.a.l.as_str(), o.a.h, o.a.mi));
                let copy = held.copy.as_ref().map(|k| (k.l.as_str(), k.h, k.mi));
                own.into_iter().chain(copy)
            })
            .chain(
                self.stale
                    .iter()
                    .map(|st| (st.a.l.as_str(), st.a.h, st.a.mi)),
            )
            .chain(self.snoozes().map(|a| (a.l.as_str(), a.h, a.mi)))
            .collect();
        if let Some(i) = on.iter().position(|&x| x == (l, h, mi)) {
            on.remove(i);
        }
        if !l.is_empty() && !on.iter().any(|o| o.0 == l) {
            return Some(dismiss(l, h, mi));
        }
        (!on.iter().any(|o| (o.1, o.2) == (h, mi))).then(|| dismiss("", h, mi))
    }
}

/// Gets the request that gives an own alarm the item's days, on Clock's screen.
fn set_days(id: &str, o: &OwnAlarm, days: u8) -> Op {
    Op {
        item: id.to_string(),
        req: ClockRequest::SetDays {
            hour: o.a.h,
            minutes: o.a.mi,
            label: o.a.l.clone(),
            from: o.a.dy,
            days,
        },
        then: After::HoldOwn(OwnAlarm {
            a: Alarm {
                dy: days,
                ..o.a.clone()
            },
            ..o.clone()
        }),
    }
}

/// Gets the name a label gives: a copy's, without its mark; empty for a copy of an alarm with no
/// name.
fn untagged(label: &str) -> &str {
    copy_key(label).map_or(label, |(_, name)| name)
}

/// Gets an item's `nx` for an alarm a card shows: a one-time alarm's ring, in whole minutes since
/// 1970; 0 for a repeating one.
///
/// * `ring` - The ring the card names, if any.
/// * `dy` - The alarm's days.
fn ring_of(ctx: &Ctx, c: &Card, ring: Option<i64>, dy: u8) -> i64 {
    if dy != ONCE {
        return 0;
    }
    ring.unwrap_or_else(|| ctx.zone.next_hm(ctx.now, c.hour, c.minutes)) / MIN_MS
}

fn dismiss(label: &str, hour: u8, minutes: u8) -> ClockRequest {
    ClockRequest::Dismiss {
        label: label.to_string(),
        hour,
        minutes,
    }
}

/// Gets the request that deletes this alarm on Clock's screen.
fn delete_req(a: &Alarm) -> ClockRequest {
    ClockRequest::DeleteAlarm {
        hour: a.h,
        minutes: a.mi,
        days: a.dy,
        label: a.l.clone(),
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sunday 27 December 2026, 08:00 UTC, which is London's time in winter.
    const SUN_0800: i64 = 1_798_358_400_000;
    /// London's clocks go forward at 01:00 UTC on Sunday 28 March 2027, and back at 01:00 UTC on
    /// Sunday 31 October 2027.
    const FORWARD: i64 = 1_806_195_600_000;
    const BACK: i64 = 1_824_944_400_000;

    fn london() -> Zone {
        Zone {
            base: 0,
            changes: vec![
                ZoneChange {
                    at: FORWARD,
                    offset: 60,
                },
                ZoneChange {
                    at: BACK,
                    offset: 0,
                },
            ],
        }
    }

    struct T {
        zone: Zone,
        all: fn(&str) -> bool,
    }

    impl T {
        fn new() -> T {
            T {
                zone: Zone::fixed(0),
                all: |_| true,
            }
        }

        fn ctx<'a>(&'a self, me: &'a str, now: i64) -> Ctx<'a> {
            Ctx {
                me,
                now,
                zone: &self.zone,
                syncing: true,
                clock_open: false,
                alarms_shown: false,
                timers_shown: false,
                upcoming: Some(&[]),
                together: &self.all,
            }
        }

        /// Gets a ledger context with Clock open.
        fn open<'a>(&'a self, me: &'a str, now: i64) -> Ctx<'a> {
            Ctx {
                clock_open: true,
                alarms_shown: true,
                timers_shown: true,
                ..self.ctx(me, now)
            }
        }
    }

    const WEEKDAYS: u8 = 0b001_1111;

    fn next(b: &Book, c: &Ctx) -> Option<Op> {
        b.ops(c).into_iter().next()
    }

    fn date(year: u16, month: u8, day: u8) -> Date {
        Date { year, month, day }
    }

    fn card(h: u8, mi: u8, label: &str, on: bool, day: CardDay) -> Card {
        Card {
            hour: h,
            minutes: mi,
            label: label.into(),
            on,
            day,
        }
    }

    #[test]
    fn local_time_counts_days_from_a_thursday_and_follows_summer_time() {
        let z = Zone::fixed(0);
        let lm = z.local_min(SUN_0800);
        assert_eq!(weekday(lm.div_euclid(DAY_MIN)), 6, "a Sunday");
        assert_eq!(lm.rem_euclid(DAY_MIN), 8 * 60);
        assert_eq!(
            z.next_hm(SUN_0800, 6, 45),
            SUN_0800 + (22 * 60 + 45) * MIN_MS
        );
        assert_eq!(z.next_hm(SUN_0800, 9, 0), SUN_0800 + 60 * MIN_MS);
        // Monday to Friday at 06:45, from a Sunday morning: tomorrow; Saturdays: six days on.
        assert_eq!(
            z.next_on_days(SUN_0800, 6, 45, 0b001_1111),
            z.next_hm(SUN_0800, 6, 45)
        );
        assert_eq!(
            z.next_on_days(SUN_0800, 6, 45, 0b010_0000),
            z.next_hm(SUN_0800, 6, 45) + 5 * DAY_MS
        );
        // 06:45 the morning after the clocks go forward is 05:45 UTC.
        let z = london();
        let sat = FORWARD - 12 * 3_600_000;
        assert_eq!(z.next_hm(sat, 6, 45), FORWARD + (4 * 60 + 45) * MIN_MS);
        // 01:30 that night doesn't exist: Clock rings at 02:30 summer time, 01:30 UTC.
        assert_eq!(z.next_hm(sat, 1, 30), FORWARD + 30 * MIN_MS);
        // 01:30 on the night they go back happens twice: the first is 00:30 UTC.
        assert_eq!(z.next_hm(BACK - 12 * 3_600_000, 1, 30), BACK - 30 * MIN_MS);
    }

    #[test]
    fn a_new_alarm_seen_in_clock_becomes_an_item_and_a_copy_follows_on_another_device() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let changed = pixel.cards_seen(
            &p,
            &mut hlc,
            &[card(6, 45, "Wake up", true, CardDay::Tomorrow)],
        );
        let [it] = changed.as_slice() else {
            panic!("one item: {changed:?}")
        };
        assert_eq!(
            (it.h, it.mi, it.dy, it.l.as_str(), it.on),
            (6, 45, ONCE, "Wake up", true)
        );
        assert_eq!(it.nx * MIN_MS, t.zone.next_hm(SUN_0800, 6, 45));
        assert_eq!(
            next(&pixel, &p),
            None,
            "the Pixel's own alarm stands for it"
        );
        let mut tab = Book::default();
        assert!(tab.merge(SUN_0800, it.clone()));
        let c = t.ctx("tab", SUN_0800);
        let op = next(&tab, &c).expect("a copy to make");
        let label = it.copy_label();
        assert_eq!(
            op.req,
            ClockRequest::SetAlarm {
                hour: 6,
                minutes: 45,
                days: ONCE,
                label: label.clone()
            }
        );
        tab.done(&op);
        assert_eq!(next(&tab, &c), None);
        // Apart: the copy goes, as Clock shows nothing doing it. Its ring is far off, so it
        // waits for its "Upcoming alarm" notification.
        let apart = |_: &str| false;
        let away = Ctx {
            together: &apart,
            ..t.ctx("tab", SUN_0800)
        };
        assert_eq!(
            next(&tab, &away),
            None,
            "DISMISS_ALARM now would show Clock"
        );
        let r = t.zone.next_hm(SUN_0800, 6, 45);
        assert_eq!(tab.next_wake(&away), Some(r - LAST_RESORT_MS));
        let shown = [Upcoming {
            at: r,
            label: label.clone(),
        }];
        let soon = Ctx {
            together: &apart,
            upcoming: Some(&shown),
            ..t.ctx("tab", r - UPCOMING_MS)
        };
        let op = next(&tab, &soon).expect("the copy to remove");
        assert_eq!(
            op.req,
            ClockRequest::DismissUpcoming {
                label: label.clone(),
                at: r
            }
        );
        assert_eq!(op.then, After::DropCopy);
        // No notification: DISMISS_ALARM once the ring is close, or at once with Clock open.
        let unread = Ctx {
            together: &apart,
            upcoming: None,
            ..t.ctx("tab", r - UPCOMING_MS)
        };
        assert_eq!(next(&tab, &unread), None);
        let late = Ctx {
            together: &apart,
            ..t.ctx("tab", r - LAST_RESORT_MS)
        };
        assert_eq!(next(&tab, &late).unwrap().req, dismiss(&label, 6, 45));
        let open = Ctx {
            together: &apart,
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("tab", SUN_0800)
        };
        assert_eq!(next(&tab, &open).unwrap().req, dismiss(&label, 6, 45));
    }

    #[test]
    fn a_copy_waits_until_its_ring_is_the_next_at_that_time_of_day() {
        let t = T::new();
        let mut tab = Book::default();
        let mut it = Item {
            id: alarm_key("Run", 6, 45),
            o: "pix".into(),
            h: 6,
            mi: 45,
            dy: 0b010_0000,
            nx: 0,
            sk: 0,
            pz: None,
            l: "Run".into(),
            on: true,
            rm: false,
            z: false,
            of: String::new(),
            s: Stamp(1, 0, "pix".into()),
        };
        tab.merge(SUN_0800, it.clone());
        let c = t.ctx("tab", SUN_0800);
        assert_eq!(next(&tab, &c), None, "six days away");
        let sat = t.zone.next_on_days(SUN_0800, 6, 45, it.dy);
        assert_eq!(tab.next_wake(&c), Some(sat - DAY_MS));
        assert!(next(&tab, &t.ctx("tab", sat - DAY_MS)).is_some());
        it.dy = 0x7f;
        it.s = Stamp(2, 0, "pix".into());
        tab.merge(SUN_0800, it);
        assert!(next(&tab, &c).is_some(), "every day: tomorrow's at once");
    }

    #[test]
    fn a_one_time_alarm_or_snooze_is_forgotten_a_month_after_its_ring() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let it = pixel
            .cards_seen(
                &p,
                &mut hlc,
                &[card(6, 45, "Wake up", true, CardDay::Tomorrow)],
            )
            .remove(0);
        let rang = it.nx * MIN_MS;
        let snooze = Item {
            id: snooze_key(&it.id),
            z: true,
            of: it.id.clone(),
            ..it.clone()
        };
        assert!(pixel.merge(SUN_0800, snooze.clone()));
        // It rang and stays armed, "simply done": kept a month, as a disarmed item is.
        assert!(!pixel.expire(rang + KEEP_ITEM_MS - 1));
        assert_eq!(pixel.items.len(), 2);
        assert!(pixel.expire(rang + KEEP_ITEM_MS));
        assert!(pixel.items.is_empty(), "{:?}", pixel.items.keys());
        // A device that still has them can't bring them back.
        assert!(!pixel.merge(rang + KEEP_ITEM_MS, it.clone()));
        assert!(!pixel.merge(rang + KEEP_ITEM_MS, snooze));
        // A repeating alarm, armed, stays however old.
        let daily = Item {
            dy: EVERY_DAY,
            nx: 0,
            ..it
        };
        assert!(!daily.old(SUN_0800 + 10 * KEEP_ITEM_MS));
    }

    #[test]
    fn a_one_time_alarm_switched_back_on_after_its_ring_is_shared_again() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let it = pixel
            .cards_seen(
                &p,
                &mut hlc,
                &[card(6, 45, "Dentist", true, CardDay::Tomorrow)],
            )
            .remove(0);
        // It rings; Clock switches it off, and nobody needs telling.
        let after = t.ctx("pix", it.nx * MIN_MS + 60 * MIN_MS);
        let off = pixel.cards_seen(
            &after,
            &mut hlc,
            &[card(6, 45, "Dentist", false, CardDay::NotScheduled)],
        );
        assert!(off.is_empty(), "{off:?}");
        // The owner switches it on again by hand, for the next morning: shared, live.
        let on = pixel.cards_seen(
            &after,
            &mut hlc,
            &[card(6, 45, "Dentist", true, CardDay::Tomorrow)],
        );
        let [again] = on.as_slice() else {
            panic!("shared again: {on:?}")
        };
        assert_eq!(again.id, it.id);
        assert!(again.live(after.now));
        assert_eq!(again.nx * MIN_MS, it.nx * MIN_MS + DAY_MS);
    }

    #[test]
    fn switching_a_copy_off_disarms_the_item_and_its_origin_switches_its_own_off() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let (mut ph, mut th) = (Hlc::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800 + 1000);
        let it = pixel
            .cards_seen(&p, &mut ph, &[card(6, 45, "", true, CardDay::Tomorrow)])
            .remove(0);
        tab.merge(c.now, it.clone());
        tab.done(&next(&tab, &c).unwrap());
        let copy = it.copy_label();
        let off = tab.cards_seen(
            &c,
            &mut th,
            &[card(6, 45, &copy, false, CardDay::NotScheduled)],
        );
        assert!(!off[0].on);
        assert!(pixel.merge(p.now, off[0].clone()));
        let r = t.zone.next_hm(SUN_0800, 6, 45);
        assert_eq!(next(&pixel, &p), None, "it waits for its Upcoming alarm");
        // The only alarm on at 06:45, and unlabelled: as a last resort, dismissed by time.
        let late = t.ctx("pix", r - LAST_RESORT_MS);
        assert_eq!(next(&pixel, &late).unwrap().req, dismiss("", 6, 45));
        // The notification of an unlabelled alarm names no label.
        let shown = [Upcoming {
            at: r,
            label: String::new(),
        }];
        let soon = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("pix", r - UPCOMING_MS)
        };
        let op = next(&pixel, &soon).expect("switch the own alarm off");
        assert_eq!(
            op.req,
            ClockRequest::DismissUpcoming {
                label: String::new(),
                at: r
            }
        );
        pixel.done(&op);
        assert_eq!(next(&pixel, &soon), None);
        let seen = pixel.cards_seen(
            &p,
            &mut ph,
            &[card(6, 45, "", false, CardDay::NotScheduled)],
        );
        assert!(seen.is_empty(), "seen off afterwards: nothing new to tell");
    }

    #[test]
    fn a_repeating_own_alarm_turned_off_elsewhere_skips_each_ring_until_clock_opens() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let weekdays = CardDay::Days { days: 0b001_1111 };
        let it = pixel
            .cards_seen(&p, &mut hlc, &[card(6, 45, "Wake up", true, weekdays)])
            .remove(0);
        assert_eq!((it.dy, it.nx), (0b001_1111, 0), "the days, from the card");
        let mut off = it.clone();
        off.on = false;
        off.s = Stamp(it.s.0 + 1, 0, "tab".into());
        pixel.merge(p.now, off);
        let monday = t.zone.next_hm(SUN_0800, 6, 45);
        assert_eq!(
            next(&pixel, &p),
            None,
            "Monday's ring waits for its notification"
        );
        assert_eq!(pixel.next_wake(&p), Some(monday - LAST_RESORT_MS));
        let shown = [Upcoming {
            at: monday,
            label: "Wake up".into(),
        }];
        let soon = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("pix", monday - UPCOMING_MS)
        };
        let op = next(&pixel, &soon).expect("skip Monday's ring");
        assert_eq!(
            op.req,
            ClockRequest::DismissUpcoming {
                label: "Wake up".into(),
                at: monday
            }
        );
        assert_eq!(op.then, After::Skip(monday));
        pixel.done(&op);
        let after = t.ctx("pix", monday - UPCOMING_MS);
        assert_eq!(next(&pixel, &after), None);
        assert_eq!(
            pixel.next_wake(&after),
            Some(monday + DAY_MS - LAST_RESORT_MS),
            "for Tuesday's, should no notification come"
        );
        let open = Ctx {
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("pix", SUN_0800)
        };
        let op = next(&pixel, &open).unwrap();
        assert!(matches!(
            op.req,
            ClockRequest::SwitchOff {
                hour: 6,
                minutes: 45,
                days: 0b001_1111,
                ..
            }
        ));
    }

    #[test]
    fn an_alarm_already_on_both_devices_joins_the_item_instead_of_doubling() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let (mut ph, mut th) = (Hlc::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800);
        let it = pixel
            .cards_seen(&p, &mut ph, &[card(7, 0, "Gym", true, CardDay::Tomorrow)])
            .remove(0);
        tab.merge(c.now, it.clone());
        let changed = tab.cards_seen(&c, &mut th, &[card(7, 0, "Gym", true, CardDay::Tomorrow)]);
        assert!(changed.is_empty());
        assert!(tab.held[&it.id].own.is_some());
        assert_eq!(next(&tab, &c), None);
    }

    #[test]
    fn the_same_alarm_made_on_two_devices_is_one_item() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let (mut ph, mut th) = (Hlc::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800);
        let gym = [card(7, 0, "Gym", true, CardDay::Tomorrow)];
        let x = pixel.cards_seen(&p, &mut ph, &gym).remove(0);
        let y = tab.cards_seen(&c, &mut th, &gym).remove(0);
        assert_eq!(x.id, y.id, "one name, one key, on every device");
        // Each hears of the other's: the later change wins on both, and neither makes a copy,
        // as each has its own alarm.
        pixel.merge(p.now, y.clone());
        tab.merge(c.now, x.clone());
        assert_eq!(pixel.items[&x.id], tab.items[&x.id]);
        for (b, ctx) in [(&pixel, &p), (&tab, &c)] {
            assert!(b.held[&x.id].own.as_ref().is_some_and(|o| o.on));
            assert!(next(b, ctx).is_none(), "no request: each has its own alarm");
        }
    }

    #[test]
    fn a_second_alarm_of_a_name_made_by_hand_updates_it_and_the_first_goes() {
        let t = T::new();
        let (mut pixel, mut ph) = (Book::default(), Hlc::default());
        let p = t.open("pix", SUN_0800);
        let pills = card(8, 0, "Pills", true, CardDay::Days { days: EVERY_DAY });
        let it = pixel
            .cards_seen(&p, &mut ph, std::slice::from_ref(&pills))
            .remove(0);
        // A second "Pills", at 09:00, made by hand: the item moves to it.
        let later = card(9, 0, "pills", true, CardDay::Days { days: EVERY_DAY });
        let changed = pixel.cards_seen(&p, &mut ph, &[pills.clone(), later.clone()]);
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert_eq!(changed[0].id, it.id);
        assert_eq!((changed[0].h, changed[0].l.as_str()), (9, "pills"));
        assert!(pixel.held[&it.id].own.as_ref().is_some_and(|o| o.a.h == 9));
        // The first is let go as a disarm lets go: switched off, with Clock open.
        let op = next(&pixel, &p).expect("the 08:00 alarm switched off");
        assert!(
            matches!(
                op.req,
                ClockRequest::SwitchOff {
                    hour: 8,
                    minutes: 0,
                    ..
                }
            ),
            "{op:?}"
        );
        // Seen again, neither changes anything.
        assert!(pixel.cards_seen(&p, &mut ph, &[pills, later]).is_empty());
    }

    #[test]
    fn an_alarm_with_no_name_is_one_for_each_time() {
        let t = T::new();
        let (mut pixel, mut ph) = (Book::default(), Hlc::default());
        let p = t.open("pix", SUN_0800);
        let daily = card(7, 0, "", true, CardDay::Days { days: EVERY_DAY });
        let it = pixel
            .cards_seen(&p, &mut ph, std::slice::from_ref(&daily))
            .remove(0);
        assert_eq!(it.id, "t07:00");
        assert_eq!(it.copy_label(), "Alarm ·07:00");
        // Another with no name at 07:00, on weekdays: the same alarm, now on weekdays.
        let weekdays = card(7, 0, "", true, CardDay::Days { days: WEEKDAYS });
        let changed = pixel.cards_seen(&p, &mut ph, &[daily, weekdays]);
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert_eq!(
            (changed[0].id.as_str(), changed[0].dy),
            ("t07:00", WEEKDAYS)
        );
        // A named one at 07:00 is another alarm.
        let gym = card(7, 0, "Gym", true, CardDay::Days { days: WEEKDAYS });
        let g = pixel.cards_seen(&p, &mut ph, &[gym]).remove(0);
        assert_ne!(g.id, it.id);
    }

    #[test]
    fn renaming_an_alarm_moves_it_to_its_new_key() {
        let t = T::new();
        let (mut pixel, mut ph) = (Book::default(), Hlc::default());
        let p = t.open("pix", SUN_0800);
        let wake = card(7, 0, "Wake up", true, CardDay::Days { days: WEEKDAYS });
        let it = pixel
            .cards_seen(&p, &mut ph, std::slice::from_ref(&wake))
            .remove(0);
        let renamed = Card {
            label: "Get up".into(),
            ..wake.clone()
        };
        let changed = pixel.edited(&p, &mut ph, &wake, &renamed, PauseLine::Absent);
        assert_eq!(changed.len(), 2, "{changed:?}");
        assert!(
            changed[0].id == it.id && changed[0].rm,
            "the old name is deleted"
        );
        let new = &changed[1];
        assert_eq!(
            (new.id.clone(), new.l.as_str()),
            (alarm_key("Get up", 7, 0), "Get up")
        );
        assert!(!pixel.held.contains_key(&it.id));
        assert!(
            pixel.held[&new.id].own.is_some(),
            "its own alarm stands for the new one"
        );
        assert!(next(&pixel, &p).is_none(), "{:?}", next(&pixel, &p));
        // An alarm with no name moved to another time is the one at that time.
        let bare = card(6, 0, "", true, CardDay::Days { days: WEEKDAYS });
        pixel.cards_seen(&p, &mut ph, &[renamed, bare.clone()]);
        let moved = Card {
            minutes: 30,
            ..bare.clone()
        };
        let changed = pixel.edited(&p, &mut ph, &bare, &moved, PauseLine::Absent);
        let keys: Vec<(&str, bool)> = changed.iter().map(|i| (i.id.as_str(), i.rm)).collect();
        assert_eq!(keys, vec![("t06:00", true), ("t06:30", false)]);
    }

    #[test]
    fn setting_a_name_in_use_updates_that_alarm_and_keeps_what_is_not_given() {
        let t = T::new();
        let (mut kaylee, mut kh) = (Book::default(), Hlc::default());
        let k = t.ctx("kay", SUN_0800);
        let (pills, was) = kaylee.make(&k, &mut kh, "kay", (8, 0, Some(WEEKDAYS)), None, "Pills");
        assert!(was.is_none());
        let (moved, was) = kaylee.make(&k, &mut kh, "kay", (8, 30, None), None, "PILLS");
        assert_eq!(moved.id, pills.id);
        assert_eq!(
            (moved.h, moved.mi, moved.dy),
            (8, 30, WEEKDAYS),
            "its days kept"
        );
        assert_eq!(was.map(|w| (w.h, w.mi)), Some((8, 0)));
        // Disarmed, it is armed again by being set.
        kaylee.set(&k, &mut kh, &pills.id, false, false);
        let (on, _) = kaylee.make(&k, &mut kh, "kay", (8, 30, None), None, "Pills");
        assert!(on.on);
        // A one-time alarm for a given day rings then.
        let (once, _) = kaylee.make(
            &k,
            &mut kh,
            "kay",
            (7, 0, Some(ONCE)),
            Some(k.zone.day(k.now) + 2),
            "",
        );
        assert_eq!(once.id, "t07:00");
        assert_eq!(once.nx * MIN_MS, k.zone.at(k.zone.day(k.now) + 2, 7, 0));
    }

    #[test]
    fn items_whose_keys_do_not_fit_are_refused() {
        let t = T::new();
        let (mut tab, mut th) = (Book::default(), Hlc::default());
        let c = t.ctx("tab", SUN_0800);
        let mut kaylee = Book::default();
        let (it, _) = kaylee.make(&c, &mut th, "kay", (7, 0, Some(ONCE)), None, "Gym");
        assert!(tab.merge(c.now, it.clone()));
        let wrong = Item {
            id: "k7q".into(),
            ..it.clone()
        };
        assert!(!tab.merge(c.now, wrong.clone()));
        let renamed = Item {
            l: "Run".into(),
            s: th.stamp(c.now + 1, "kay"),
            ..it.clone()
        };
        assert!(!tab.merge(c.now, renamed), "a name its key doesn't give");
        // As saved: dropped, with its copy removed.
        tab.items.insert("k7q".into(), wrong);
        tab.held.entry("k7q".into()).or_default().copy = Some(CopyAlarm {
            l: "Gym ·k7q".into(),
            h: 7,
            mi: 0,
            r: c.zone.next_hm(c.now, 7, 0),
            dy: ONCE,
        });
        tab.fit();
        assert!(!tab.items.contains_key("k7q") && !tab.held.contains_key("k7q"));
        assert_eq!(tab.orphans.len(), 1);
    }

    #[test]
    fn a_card_gives_an_alarms_days_or_its_date() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let wednesdays = CardDay::Days { days: 1 << 2 };
        let bins = pixel
            .cards_seen(&p, &mut hlc, &[card(11, 11, "Bins", true, wednesdays)])
            .remove(0);
        assert_eq!((bins.dy, bins.nx), (1 << 2, 0));
        assert_eq!(
            bins.next_ring(SUN_0800, &t.zone),
            Some(SUN_0800 + 3 * DAY_MS + (3 * 60 + 11) * MIN_MS)
        );
        // "Scheduled for December 30": Wednesday, three days on.
        let trip = CardDay::On {
            date: date(0, 12, 30),
        };
        let trip = pixel
            .cards_seen(&p, &mut hlc, &[card(5, 0, "Trip", true, trip)])
            .remove(0);
        assert_eq!(trip.dy, ONCE);
        assert_eq!(trip.nx * MIN_MS, SUN_0800 + 3 * DAY_MS - 3 * 3_600_000);
        assert_eq!(next(&pixel, &p), None, "its own alarm stands for it");
        // 2 January without a year is next year's; 1 March 2027 is day 20,878.
        let jan2 = card(
            5,
            0,
            "",
            true,
            CardDay::On {
                date: date(0, 1, 2),
            },
        );
        assert_eq!(
            t.zone.card_ring(SUN_0800, &jan2),
            Some(SUN_0800 + 6 * DAY_MS - 3 * 3_600_000)
        );
        let mar1 = card(
            5,
            0,
            "",
            true,
            CardDay::On {
                date: date(2027, 3, 1),
            },
        );
        assert_eq!(
            t.zone.card_ring(SUN_0800, &mar1),
            Some(20_878 * DAY_MS + 5 * 3_600_000)
        );
        // Days changed in the editor, and the report of it missed: the card is a change.
        let more = CardDay::Days { days: 0b001_0101 };
        let more = pixel
            .cards_seen(&p, &mut hlc, &[card(11, 11, "Bins", true, more)])
            .remove(0);
        assert_eq!(more.dy, 0b001_0101);
        assert!(more.s > bins.s);
        // A card that is off doesn't show the days, which stay.
        let off = pixel
            .cards_seen(
                &p,
                &mut hlc,
                &[card(11, 11, "Bins", false, CardDay::NotScheduled)],
            )
            .remove(0);
        assert_eq!((off.on, off.dy), (false, 0b001_0101));
    }

    #[test]
    fn dates_count_days_from_1970_through_leap_years() {
        assert_eq!(day_of(1970, 1, 1), 0);
        assert_eq!(day_of(2026, 12, 27), SUN_0800 / DAY_MS);
        assert_eq!(
            day_of(2028, 3, 1) - day_of(2028, 2, 28),
            2,
            "29 February 2028"
        );
        assert_eq!(
            day_of(2100, 3, 1) - day_of(2100, 2, 28),
            1,
            "no 29 February 2100"
        );
        for d in -800..60_000 {
            let y = year_of(d);
            assert!(day_of(y, 1, 1) <= d && d < day_of(y + 1, 1, 1), "day {d}");
        }
    }

    #[test]
    fn a_dismissed_upcoming_ring_is_skipped_everywhere() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let mut hlc = Hlc::default();
        let p = t.ctx("pix", SUN_0800);
        let every_day = CardDay::Days { days: EVERY_DAY };
        let it = pixel
            .cards_seen(&p, &mut hlc, &[card(6, 45, "Wake up", true, every_day)])
            .remove(0);
        let c = t.ctx("tab", SUN_0800);
        tab.merge(c.now, it.clone());
        tab.done(&next(&tab, &c).unwrap());
        // 05:00 on Monday: the person dismisses the Pixel's upcoming ring.
        let monday = t.zone.next_hm(SUN_0800, 6, 45);
        let at5 = t.ctx("pix", monday - 105 * MIN_MS);
        let skip = pixel
            .dismissed(&at5, &mut hlc, monday, "Wake up")
            .expect("a skip");
        assert_eq!(skip.sk * MIN_MS, monday);
        assert_eq!(next(&pixel, &at5), None, "Clock already skipped it");
        // The Tab's copy, too, shows its "Upcoming alarm" by then.
        let shown = [Upcoming {
            at: monday,
            label: it.copy_label(),
        }];
        let c5 = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("tab", monday - 105 * MIN_MS)
        };
        tab.merge(c5.now, skip);
        let op = next(&tab, &c5).expect("Monday's copy goes");
        assert!(matches!(op.req, ClockRequest::DismissUpcoming { .. }));
        assert_eq!(op.then, After::DropCopy);
        tab.done(&op);
        assert_eq!(next(&tab, &c5), None, "Tuesday's is over 24 h away");
        assert_eq!(tab.next_wake(&c5), Some(monday));
    }

    #[test]
    fn an_edit_elsewhere_replaces_an_own_alarm() {
        let t = T::new();
        let (mut tab, mut hlc) = (Book::default(), Hlc::default());
        let c = t.ctx("tab", SUN_0800);
        let gym = card(7, 0, "Gym", true, CardDay::Tomorrow);
        let it = tab
            .cards_seen(&c, &mut hlc, std::slice::from_ref(&gym))
            .remove(0);
        let mut moved = it.clone();
        moved.mi = 30;
        moved.nx += 30;
        moved.s = Stamp(SUN_0800 + 9, 0, "pix".into());
        tab.merge(c.now, moved);
        tab.changed_elsewhere(&it.id);
        assert!(
            tab.cards_seen(&c, &mut hlc, &[gym]).is_empty(),
            "07:00 is the old alarm, not a new one"
        );
        let op = next(&tab, &c).expect("set 07:30");
        assert_eq!(
            op.req,
            ClockRequest::SetAlarm {
                hour: 7,
                minutes: 30,
                days: ONCE,
                label: "Gym".into()
            }
        );
        tab.done(&op);
        assert_eq!(next(&tab, &c), None, "07:00 waits until it is close");
        let seven = t.zone.next_hm(SUN_0800, 7, 0);
        assert_eq!(tab.next_wake(&c), Some(seven - LAST_RESORT_MS));
        let late = t.ctx("tab", seven - LAST_RESORT_MS);
        let op = next(&tab, &late).expect("07:00 goes");
        assert_eq!(
            op.req,
            dismiss("", 7, 0),
            "by time: 07:30 has the label too"
        );
        tab.done(&op);
        assert!(tab.stale.is_empty());
        // A repeating alarm moved elsewhere: the old one skips each ring until Clock is open.
        let wednesdays = CardDay::Days { days: 1 << 2 };
        let it = tab
            .cards_seen(&c, &mut hlc, &[card(8, 0, "Bins", true, wednesdays)])
            .remove(0);
        let mut moved = it.clone();
        moved.h = 9;
        moved.s = Stamp(SUN_0800 + 99, 0, "pix".into());
        tab.merge(c.now, moved);
        tab.changed_elsewhere(&it.id);
        let op = next(&tab, &c).expect("set 09:00");
        tab.done(&op);
        assert_eq!(next(&tab, &c), None, "Wednesday's ring is far off");
        let wed = t.zone.next_on_days(SUN_0800, 8, 0, 1 << 2);
        assert_eq!(tab.next_wake(&c), Some(wed - LAST_RESORT_MS));
        let shown = [Upcoming {
            at: wed,
            label: "Bins".into(),
        }];
        let early = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("tab", wed - UPCOMING_MS)
        };
        let op = next(&tab, &early).expect("skip Wednesday's");
        assert_eq!(
            op.req,
            ClockRequest::DismissUpcoming {
                label: "Bins".into(),
                at: wed
            },
            "its notification names it, though 09:00 has the label too"
        );
        tab.done(&op);
        assert_eq!(tab.stale.len(), 1, "still on in Clock");
        assert_eq!(
            tab.next_wake(&early),
            Some(wed + 7 * DAY_MS - LAST_RESORT_MS)
        );
        let open = Ctx {
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("tab", wed + DAY_MS)
        };
        let op = next(&tab, &open).expect("deleted on Clock's screen");
        assert!(matches!(
            op.req,
            ClockRequest::DeleteAlarm {
                hour: 8,
                days: 4,
                ..
            }
        ));
        tab.done(&op);
        assert!(tab.stale.is_empty());
    }

    #[test]
    fn a_pause_read_in_the_editor_skips_rings_on_every_device() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let mut ph = Hlc::default();
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800);
        let wake = card(6, 45, "Wake up", true, CardDay::Days { days: EVERY_DAY });
        let it = pixel
            .cards_seen(&p, &mut ph, std::slice::from_ref(&wake))
            .remove(0);
        tab.merge(c.now, it.clone());
        tab.done(&next(&tab, &c).expect("Monday's copy"));
        // The Pixel's editor shows a pause on Monday 28 and Tuesday 29 December, set before the
        // app could see it.
        let line = PauseLine::On {
            from: date(0, 12, 28),
            to: date(0, 12, 29),
        };
        let paused = pixel
            .editor_seen(&p, &mut ph, &wake, line)
            .expect("the pause is shared");
        let monday = SUN_0800 / DAY_MS + 1;
        assert_eq!(paused.pz, Some(Pause(monday, monday + 1)));
        assert!(paused.s > it.s);
        assert!(
            pixel.editor_seen(&p, &mut ph, &wake, line).is_none(),
            "seen again: nothing new"
        );
        assert_eq!(next(&pixel, &p), None, "Clock skips the paused days itself");
        let wed = t.zone.next_hm(SUN_0800, 6, 45) + 2 * DAY_MS;
        assert_eq!(paused.next_ring(SUN_0800, &t.zone), Some(wed));
        tab.merge(c.now, paused);
        assert_eq!(
            next(&tab, &c),
            None,
            "Monday's copy waits for its notification"
        );
        let monday_ring = t.zone.next_hm(SUN_0800, 6, 45);
        let shown = [Upcoming {
            at: monday_ring,
            label: it.copy_label(),
        }];
        let soon = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("tab", monday_ring - UPCOMING_MS)
        };
        let op = next(&tab, &soon).expect("Monday's copy goes");
        assert_eq!(op.then, After::DropCopy);
        tab.done(&op);
        assert_eq!(next(&tab, &c), None);
        assert_eq!(
            tab.next_wake(&c),
            Some(wed - DAY_MS),
            "Wednesday's copy, a day ahead"
        );
        // Cancelled in the editor, and saved.
        let back = pixel
            .edited(&p, &mut ph, &wake, &wake, PauseLine::Off)
            .pop()
            .expect("shared");
        assert_eq!(back.pz, None);
        assert!(
            pixel
                .editor_seen(&p, &mut ph, &wake, PauseLine::Off)
                .is_none()
        );
        // A one-time alarm's editor has no pause line, which says nothing.
        let gym = card(7, 0, "Gym", true, CardDay::Tomorrow);
        pixel.cards_seen(&p, &mut ph, std::slice::from_ref(&gym));
        assert!(
            pixel
                .editor_seen(&p, &mut ph, &gym, PauseLine::Absent)
                .is_none()
        );
    }

    #[test]
    fn a_pause_without_years_is_taken_as_the_nearest() {
        let z = Zone::fixed(0);
        // Sunday 27 December 2026.
        let p = |f: Date, t: Date| z.pause_of(SUN_0800, f, t);
        let on = |y, m, d| day_of(y, m, d);
        assert_eq!(
            p(date(0, 1, 2), date(0, 1, 5)),
            Pause(on(2027, 1, 2), on(2027, 1, 5)),
            "next week, in the new year"
        );
        assert_eq!(
            p(date(0, 12, 20), date(0, 1, 3)),
            Pause(on(2026, 12, 20), on(2027, 1, 3)),
            "under way"
        );
        assert_eq!(
            p(date(0, 12, 20), date(0, 12, 21)),
            Pause(on(2026, 12, 20), on(2026, 12, 21)),
            "just over"
        );
        assert_eq!(
            p(date(2027, 12, 30), date(2028, 1, 2)),
            Pause(on(2027, 12, 30), on(2028, 1, 2)),
            "with years"
        );
    }

    #[test]
    fn a_pause_elsewhere_skips_the_rings_of_the_same_alarm_here() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let (mut ph, mut th) = (Hlc::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800);
        let wake = card(6, 45, "Wake up", true, CardDay::Days { days: EVERY_DAY });
        let it = pixel
            .cards_seen(&p, &mut ph, std::slice::from_ref(&wake))
            .remove(0);
        tab.merge(c.now, it.clone());
        assert!(
            tab.cards_seen(&c, &mut th, std::slice::from_ref(&wake))
                .is_empty(),
            "the Tab's own alarm stands for it"
        );
        let line = PauseLine::On {
            from: date(0, 12, 28),
            to: date(0, 12, 29),
        };
        let paused = pixel.edited(&p, &mut ph, &wake, &wake, line).pop().unwrap();
        tab.merge(c.now, paused);
        tab.changed_elsewhere(&it.id);
        let monday = t.zone.next_hm(SUN_0800, 6, 45);
        assert_eq!(next(&tab, &c), None, "Monday's ring is far off");
        assert_eq!(tab.next_wake(&c), Some(monday - LAST_RESORT_MS));
        let shown = [Upcoming {
            at: monday,
            label: "Wake up".into(),
        }];
        let soon = Ctx {
            upcoming: Some(&shown),
            ..t.ctx("tab", monday - UPCOMING_MS)
        };
        let op = next(&tab, &soon).expect("skip Monday's");
        assert_eq!(
            op.req,
            ClockRequest::DismissUpcoming {
                label: "Wake up".into(),
                at: monday
            }
        );
        assert_eq!(op.then, After::Skip(monday));
        tab.done(&op);
        let tuesday = monday + DAY_MS;
        assert_eq!(tab.next_wake(&soon), Some(tuesday - LAST_RESORT_MS));
        // No notification for Tuesday's: the last resort.
        let late = t.ctx("tab", tuesday - LAST_RESORT_MS);
        let op = next(&tab, &late).expect("skip Tuesday's");
        assert_eq!(op.req, dismiss("Wake up", 6, 45));
        assert_eq!(op.then, After::Skip(tuesday));
        tab.done(&op);
        assert_eq!(next(&tab, &late), None, "Wednesday's rings");
    }

    #[test]
    fn days_changed_elsewhere_keep_the_own_alarm_until_clock_can_change_them() {
        let t = T::new();
        let (mut pixel, mut hlc) = (Book::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let weekdays = card(6, 45, "Wake up", true, CardDay::Days { days: 0b001_1111 });
        let it = pixel.cards_seen(&p, &mut hlc, &[weekdays]).remove(0);
        // Weekends instead, from the Tab.
        let weekends = 0b110_0000;
        let mut moved = it.clone();
        moved.dy = weekends;
        moved.s = Stamp(SUN_0800 + 9, 0, "tab".into());
        pixel.merge(p.now, moved);
        pixel.changed_elsewhere(&it.id);
        assert!(pixel.stale.is_empty(), "the same alarm, not a new one");
        // Clock closed: Monday's to Friday's rings are skipped, each a day ahead.
        let monday = t.zone.next_hm(SUN_0800, 6, 45);
        let (mut now, mut skips) = (SUN_0800, vec![]);
        let op = loop {
            let c = t.ctx("pix", now);
            let Some(op) = next(&pixel, &c) else {
                now = pixel.next_wake(&c).expect("a wake");
                continue;
            };
            let After::Skip(r) = op.then else {
                break op;
            };
            assert_eq!(op.req, dismiss("Wake up", 6, 45));
            skips.push(r);
            pixel.done(&op);
            assert!(skips.len() <= 5, "{skips:?}");
        };
        let skipped: Vec<i64> = (0..5).map(|d| monday + d * DAY_MS).collect();
        assert_eq!(skips, skipped);
        // Saturday's ring, which the own alarm won't make: a copy, under a day ahead.
        let sat = monday + 5 * DAY_MS;
        assert_eq!(
            op.req,
            ClockRequest::SetAlarm {
                hour: 6,
                minutes: 45,
                days: ONCE,
                label: it.copy_label()
            }
        );
        assert!(sat - DAY_MS <= now && now < sat);
        pixel.done(&op);
        // Clock open: the own alarm gets the days, and then the copy goes.
        let open = Ctx {
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("pix", now)
        };
        let op = next(&pixel, &open).expect("the days, on Clock's screen");
        assert_eq!(
            op.req,
            ClockRequest::SetDays {
                hour: 6,
                minutes: 45,
                label: "Wake up".into(),
                from: 0b001_1111,
                days: weekends
            }
        );
        pixel.done(&op);
        let op = next(&pixel, &open).expect("the copy goes");
        assert_eq!(op.then, After::DropCopy);
        pixel.done(&op);
        assert_eq!(next(&pixel, &open), None);
        let shown = card(6, 45, "Wake up", true, CardDay::Days { days: weekends });
        assert!(
            pixel.cards_seen(&open, &mut hlc, &[shown]).is_empty(),
            "its card says nothing new"
        );
    }

    #[test]
    fn days_ticked_on_a_copy_make_the_item_repeat_and_the_copy_one_time_again() {
        let t = T::new();
        let (mut pixel, mut tab) = (Book::default(), Book::default());
        let (mut ph, mut th) = (Hlc::default(), Hlc::default());
        let p = t.ctx("pix", SUN_0800);
        let c = t.ctx("tab", SUN_0800);
        let it = pixel
            .cards_seen(&p, &mut ph, &[card(7, 0, "Gym", true, CardDay::Tomorrow)])
            .remove(0);
        tab.merge(c.now, it.clone());
        tab.done(&next(&tab, &c).unwrap());
        let label = it.copy_label();
        let weekdays = 0b001_1111;
        let from = card(7, 0, &label, true, CardDay::Tomorrow);
        let to = card(7, 0, &label, true, CardDay::Days { days: weekdays });
        let ticked = tab
            .edited(&c, &mut th, &from, &to, PauseLine::Off)
            .pop()
            .expect("a change");
        assert_eq!((ticked.dy, ticked.nx), (weekdays, 0));
        let open = Ctx {
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("tab", SUN_0800)
        };
        let op = next(&tab, &open).expect("one-time again");
        assert_eq!(
            op.req,
            ClockRequest::SetDays {
                hour: 7,
                minutes: 0,
                label: label.clone(),
                from: weekdays,
                days: ONCE
            }
        );
        tab.done(&op);
        assert_eq!(next(&tab, &open), None, "Monday's copy, as wanted");
        // The Pixel's one-time alarm rings on Monday either way, and takes the days once Clock
        // is open there.
        pixel.merge(p.now, ticked);
        pixel.changed_elsewhere(&it.id);
        assert_eq!(next(&pixel, &p), None);
        let open = Ctx {
            clock_open: true,
            alarms_shown: true,
            timers_shown: true,
            ..t.ctx("pix", SUN_0800)
        };
        let op = next(&pixel, &open).expect("the days");
        assert_eq!(
            op.req,
            ClockRequest::SetDays {
                hour: 7,
                minutes: 0,
                label: "Gym".into(),
                from: ONCE,
                days: weekdays
            }
        );
        // A name given on the copy is the item's too, under its new key.
        let renamed = card(7, 0, "Gym and swim", true, CardDay::Tomorrow);
        let to = tab.edited(&c, &mut th, &from, &renamed, PauseLine::Absent);
        assert_eq!(to.len(), 2, "{to:?}");
        assert!(to[0].rm && to[0].id == it.id);
        assert_eq!(to[1].l, "Gym and swim");
        assert_eq!(to[1].id, alarm_key("Gym and swim", 7, 0));
    }

    #[test]
    fn copies_labels_name_their_items_and_nothing_else_does() {
        let wake = alarm_key("Wake up", 0, 0);
        assert_eq!(copy_key("Wake up ·"), Some((wake.clone(), "Wake up")));
        assert_eq!(
            copy_key("Wake up ·snoozed"),
            Some((snooze_key(&wake), "Wake up"))
        );
        assert_eq!(copy_key("Alarm ·07:05"), Some(("t07:05".into(), "")));
        assert_eq!(
            copy_key("Alarm ·07:05 snoozed"),
            Some(("zt07:05".into(), ""))
        );
        assert_eq!(copy_key("Wake up"), None);
        assert_eq!(copy_key("Pay ·Rent"), None);
        assert_eq!(copy_key("Alarm ·25:00"), None);
        assert_eq!(copy_key("Alarm ·7:05"), None);
        assert_eq!(copy_key(" ·"), None, "no name");
        // Each label a copy is given names its item again.
        let t = T::new();
        let mut b = Book::default();
        let c = t.ctx("kay", SUN_0800);
        let mut h = Hlc::default();
        for l in ["Wake up", "", "a ·b"] {
            let (it, _) = b.make(&c, &mut h, "kay", (7, 5, Some(ONCE)), None, l);
            assert_eq!(
                copy_key(&it.copy_label()).map(|k| k.0),
                Some(it.id.clone()),
                "{l:?}"
            );
            let z = Item {
                id: snooze_key(&it.id),
                z: true,
                of: it.id.clone(),
                h: 7,
                mi: 14,
                ..it
            };
            assert!(z.fits(), "{z:?}");
            assert_eq!(
                copy_key(&z.copy_label()).map(|k| k.0),
                Some(z.id.clone()),
                "{l:?}"
            );
        }
    }
}
