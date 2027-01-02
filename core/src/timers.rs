//! The group's shared timers, and what Google Clock should hold for them on each device.
//!
//! A timer is shared from the moment it starts until it is reset, deleted, or stopped after it
//! rang. Its origin holds it as its own timer, the one a person started in Clock. Every other
//! device together with the origin holds a copy: a timer the app starts with `SET_TIMER` for the
//! time left, labelled `Pasta ·` for "Pasta", or `Timer ·10:00` for a 10-minute timer with no
//! name. A copy started that way deletes itself once it has rung
//! and been stopped. An origin that has lost its own timer (stopped by a stop from elsewhere
//! while a person added a minute there, or a timer made on kaylee for it) holds a copy too.
//!
//! A [`TimerBook`] holds the timers and this device's ledger of the timers in its Clock. It turns
//! what the app sees of Clock's timers into timer changes, and works out the next request.
//!
//! Clock can change a timer in only a few ways, and only some of them from the background:
//! - `SET_TIMER` starts one, for whole seconds;
//! - its timers notification has buttons for one timer only while that timer is the only one
//!   running or paused (Pause and Add 1 min; Resume and Reset). With several it has only "Reset
//!   all", which resets paused ones too, and no request makes a paused timer;
//! - Clock's screen, while it is open, has every button on every timer's card.
//!
//! So a timer here that no longer matches its shared timer is changed in place when it can be:
//! on Clock's screen, or by its notification's buttons when it is the only one. Otherwise, if
//! every timer here is a copy, the app resets them all and starts again those still wanted; if
//! not, it leaves the person's own timers alone, starts a right copy beside the wrong one, and
//! presses Stop on the wrong one the moment it rings. Reset copies stay in Clock's list, and only
//! Clock's screen deletes them, while it shows timer cards. Once the app has reset copies, the
//! node has it bring Clock's Timers tab to the front to delete them, if the device is unlocked,
//! and then go back to the app that was in front ([`TimerBook::tidy`]); on a locked device they
//! wait for the next time Clock shows its timers (the owner, 2027-01-01). Copies a person reset
//! by hand wait for that too. While Clock shows another of its tabs, nothing is done to timers.
//!
//! A timer's key is made from its name, or from its length when it has none ([`timer_key`]):
//! one timer for each name, and one with no name for each length. Starting one with a key in use
//! starts that timer again.
//!
//! Illustrative, a timer as it travels: the Pixel's "Pasta", 10 minutes from 12:00 UTC:
//!
//! ```json
//! {"id":"n13b4e4a7a5cc3c74","o":"5pix9x","l":"Pasta","n":600,"e":1798372200000,"s":[1798371600000,0,"5pix9x"]}
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hlc::Hlc;
use crate::items::{ClockRequest, Ctx, TAG};
use crate::msg::{self, Stamp};

/// How far apart two ends may be and still be the same: Clock starts a timer for whole seconds,
/// and device clocks differ by up to 2 s.
pub const TIMER_SLACK_MS: i64 = 3_000;

/// The least time left for which a copy is started.
pub const MIN_START_MS: i64 = 2_000;

/// How long an ended timer is kept, so that a device coming back can't bring it back.
pub const KEEP_TIMER_MS: i64 = 86_400_000;

/// The label a copy of a timer with no name carries before its tag; also what ends the label
/// Clock gives a timer started by hand with no name, as `10m Timer`.
pub const NO_TIMER_LABEL: &str = "Timer";

/// What one press of Add 1 min adds.
const MINUTE_MS: i64 = 60_000;

/// The most presses of Add 1 min used to bring a timer here to its shared end; past that, the
/// timer is replaced.
const MAX_ADD_PRESSES: i64 = 10;

/// One shared timer, as every device holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    /// Its key, made from its name or its length ([`timer_key`]). Never shown.
    pub id: String,
    /// The device it belongs to: where it was started.
    pub o: String,
    /// Its name, as [`msg::label`] cuts it; empty if none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub l: String,
    /// Its length as it was set, in seconds.
    #[serde(default)]
    pub n: u32,
    /// When it reaches zero, in milliseconds since 1970, while it runs; 0 while paused.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub e: i64,
    /// What is left, in milliseconds, while paused; 0 while it runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub p: i64,
    /// True once it has ended: reset, deleted, or stopped after it rang.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rm: bool,
    /// True if it ended by a person's Delete on its card: its own device deletes it too. Reset,
    /// or stopped after it rang, it stays there reset, as Clock keeps it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub d: bool,
    /// When a person last changed it: the larger stamp wins.
    pub s: Stamp,
}

impl Timer {
    /// Checks whether it runs: not ended, and not paused.
    pub fn running(&self) -> bool {
        !self.rm && self.p == 0 && self.e > 0
    }

    /// Checks whether it is paused.
    pub fn paused(&self) -> bool {
        !self.rm && self.p > 0
    }

    /// Checks whether it has yet to ring: paused, or running with its end ahead.
    pub fn live(&self, now: i64) -> bool {
        self.paused() || (self.running() && self.e > now)
    }

    /// Gets the key it must have ([`timer_key`]).
    pub fn key(&self) -> String {
        timer_key(&self.l, self.n)
    }

    /// Checks whether it is under the key it must have, with a length.
    pub fn fits(&self) -> bool {
        self.n > 0 && self.id == self.key()
    }

    /// Gets the label its copies carry, one of a kind on a device: `Pasta ·` for "Pasta", or
    /// `Timer ·10:00` for the 10-minute timer with no name.
    pub fn copy_label(&self) -> String {
        if msg::name_of(&self.l).is_empty() {
            format!("{NO_TIMER_LABEL}{TAG}{}", length_text(self.n))
        } else {
            format!("{}{TAG}", self.l)
        }
    }

    /// Checks whether it can be forgotten: ended, or rung, more than [`KEEP_TIMER_MS`] ago.
    fn old(&self, now: i64) -> bool {
        let since = if self.rm || self.p == 0 {
            self.s.0.max(self.e)
        } else {
            return false;
        };
        now - since >= KEEP_TIMER_MS
    }
}

/// What a timer in Clock is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum TimerState {
    /// Counting down.
    Running,
    /// Paused.
    Paused,
    /// Reset: in Clock's list at its full length, not counting.
    Reset,
    /// Ringing: it reached zero, and no one has stopped it yet.
    Ringing,
}

/// One timer as the app sees it in Clock: on its notifications, or on its screen.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SeenTimer {
    /// Its label as Clock shows it; empty where Clock hides it, as the notification does for a
    /// paused timer.
    pub label: String,
    /// What it is doing.
    pub state: TimerState,
    /// When it reaches zero, in milliseconds since 1970, while it runs or rings; 0 otherwise.
    pub end: i64,
    /// What is left, in milliseconds, while it is paused; 0 otherwise.
    pub left: i64,
}

/// A button on a timer, on Clock's notification or on its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TimerButton {
    /// Pause.
    Pause,
    /// Resume: "Resume" on the notification, "Start" on the card.
    Resume,
    /// Add 1 min: "+1:00" on the card.
    AddMinute,
    /// Reset: it stays in Clock's list at its full length.
    Reset,
    /// The notification's "Reset all" while several timers run: resets every one that hasn't
    /// rung, paused ones too.
    ResetAll,
    /// Delete, on the card only.
    Delete,
}

/// One timer in this device's Clock, as the app last saw or left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockTimer {
    /// Its label in Clock.
    pub l: String,
    /// When it reaches zero, in milliseconds since 1970, while it runs or rings; 0 otherwise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub e: i64,
    /// What is left, in milliseconds, while it is paused; 0 otherwise. With `e`, also 0 for a
    /// reset copy left in Clock's list.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub p: i64,
    /// The id of the shared timer it stands for; empty for one that stands for none (a copy
    /// reset, or one whose timer ended while this device was away), which the app removes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub t: String,
    /// True for a person's own timer; false for a copy the app started.
    #[serde(default, skip_serializing_if = "is_false")]
    pub own: bool,
    /// True once a person's hand ended its ring on this device.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stopped: bool,
    /// Its length as the app started it, in milliseconds, for a copy; 0 if not known. Clock
    /// starts a reset timer again for a `SET_TIMER` with its label and length, and makes a new
    /// one for any other.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub n: i64,
}

impl ClockTimer {
    /// Checks whether it is a reset copy left in Clock's list.
    pub fn reset(&self) -> bool {
        self.e == 0 && self.p == 0
    }

    /// Checks whether it rang: its end has come, so it rings or has rung.
    fn rang(&self, now: i64) -> bool {
        self.e > 0 && self.e <= now
    }

    /// Checks whether it has yet to ring: running with its end ahead, or paused. Only these
    /// show on Clock's timers notification, and count for its buttons.
    fn unexpired(&self, now: i64) -> bool {
        self.p > 0 || self.e > now
    }

    /// Gets how much is left, in milliseconds; a reset one sorts last.
    fn left(&self, now: i64) -> i64 {
        match (self.e, self.p) {
            (0, 0) => i64::MAX / 4,
            (0, p) => p,
            (e, _) => e - now,
        }
    }

    /// Gets what it does, as a card on Clock's screen shows it.
    fn state(&self, now: i64) -> TimerState {
        if self.reset() {
            TimerState::Reset
        } else if self.p > 0 {
            TimerState::Paused
        } else if self.e <= now {
            TimerState::Ringing
        } else {
            TimerState::Running
        }
    }
}

/// What a request changes in the ledger once it takes effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimerAfter {
    /// The timer that was so is now so, or gone from Clock (`None`).
    Set(ClockTimer, Option<ClockTimer>),
    /// A copy started.
    Add(ClockTimer),
    /// Every timer that hadn't rung was reset: the copies stay in Clock's list, reset.
    ResetAll,
}

/// One request to Clock about timers, and what it changes once it takes effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimerOp {
    /// The id of the shared timer it is for; empty for tidying that no timer is held by.
    pub timer: String,
    /// The request.
    pub req: ClockRequest,
    /// What it changes in the ledger.
    pub then: TimerAfter,
}

/// What Clock should hold here for one timer in its ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// Running, reaching zero then.
    Run(i64),
    /// Paused.
    Pause,
    /// Left as it is: it rings now, or is about to.
    Keep,
    /// Nothing: it goes.
    Gone,
}

/// The ways this device can change one timer in Clock now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// On Clock's screen.
    Screen,
    /// With the notification's buttons, as it is the only timer.
    Alone,
    /// Neither: only "Reset all", if every timer here is a copy.
    None,
    /// None at all: Clock is open on another of its screens, which hides its timers
    /// notification as well as the timer cards.
    Hidden,
}

/// The group's timers, and this device's ledger of the timers in its Clock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerBook {
    /// Every timer, by id.
    #[serde(default)]
    pub timers: BTreeMap<String, Timer>,
    /// The timers in this device's Clock that the app knows of: those that stand for a shared
    /// timer, and copies left over to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clock: Vec<ClockTimer>,
    /// True once the app has reset copies that stay in Clock's list, until it brings Clock's
    /// timers forward to delete them, is refused that (the device is locked), or a person opens
    /// Clock.
    #[serde(skip)]
    pub tidy: bool,
}

impl TimerBook {
    /// Merges a timer heard from another device and returns true if it changed anything.
    ///
    /// * `now` - Now, in milliseconds since 1970: a timer that ended more than
    ///   [`KEEP_TIMER_MS`] ago is not taken back.
    pub fn merge(&mut self, now: i64, t: Timer) -> bool {
        if t.old(now) || !t.fits() {
            return false;
        }
        match self.timers.get(&t.id) {
            Some(o) if o.s >= t.s => false,
            _ => {
                self.timers.insert(t.id.clone(), t);
                true
            }
        }
    }

    /// Takes in Clock's timers as the app sees them, and returns the timers a person changed
    /// here, to share.
    ///
    /// * `seen` - The timers seen.
    /// * `whole` - True if `seen` is every timer that runs, is paused or rings, as Clock's
    ///   notifications show them: one missing went. False if it is what Clock's screen shows,
    ///   which may be only some.
    pub fn seen(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        seen: &[SeenTimer],
        whole: bool,
    ) -> Vec<Timer> {
        let now = ctx.now;
        let mut used = vec![false; self.clock.len()];
        let labelled = seen.iter().filter(|s| !s.label.is_empty());
        let hidden = seen.iter().filter(|s| s.label.is_empty());
        let mut pairs: Vec<(Option<usize>, &SeenTimer)> =
            labelled.chain(hidden).map(|s| (None, s)).collect();
        for (best, s) in &mut pairs {
            *best = self
                .clock
                .iter()
                .enumerate()
                .filter(|(i, c)| !used[*i] && matches(c, s, now))
                .min_by_key(|(_, c)| (c.left(now) - seen_left(s, now)).abs())
                .map(|(i, _)| i);
            if let Some(i) = *best {
                used[i] = true;
            }
        }
        // Then a reset card left over is one a person reset, of a timer that ran or was paused.
        for (best, s) in &mut pairs {
            if best.is_some() || s.state != TimerState::Reset || s.label.is_empty() {
                continue;
            }
            *best = (0..self.clock.len())
                .find(|&i| !used[i] && !self.clock[i].reset() && self.clock[i].l == s.label);
            if let Some(i) = *best {
                used[i] = true;
            }
        }
        let mut changed: BTreeMap<String, Timer> = BTreeMap::new();
        let mut gone: Vec<usize> = Vec::new();
        let mut found: Vec<ClockTimer> = Vec::new();
        for (i, s) in pairs {
            let (t, drop) = match i {
                Some(i) => self.update(ctx, hlc, i, s),
                None => {
                    let (c, t) = self.found(ctx, hlc, s);
                    found.extend(c);
                    (t, false)
                }
            };
            changed.extend(t.map(|t| (t.id.clone(), t)));
            if drop && let Some(i) = i {
                gone.push(i);
            }
        }
        if whole {
            for i in 0..used.len() {
                if used[i] || self.clock[i].reset() {
                    continue;
                }
                let (t, drop) = self.went(ctx, hlc, i);
                changed.extend(t.map(|t| (t.id.clone(), t)));
                if drop {
                    gone.push(i);
                }
            }
        }
        gone.sort_unstable();
        gone.dedup();
        for i in gone.into_iter().rev() {
            self.clock.remove(i);
        }
        self.clock.extend(found);
        changed.into_values().collect()
    }

    /// Updates a ledger timer from how it is seen, and returns its shared timer if that changed
    /// (a difference the ledger doesn't expect is a person's doing), and true if the ledger
    /// should forget the timer.
    fn update(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        i: usize,
        s: &SeenTimer,
    ) -> (Option<Timer>, bool) {
        let now = ctx.now;
        let c = self.clock[i].clone();
        let mut next = c.clone();
        match s.state {
            TimerState::Reset => {
                if c.reset() {
                    return (None, false);
                }
                // A person reset it.
                let t = self.end_timer(ctx, hlc, &c);
                if !c.own {
                    self.clock[i] = left_over(&c);
                }
                return (t, c.own);
            }
            TimerState::Running => {
                next.e = s.end;
                next.p = 0;
                next.stopped = false;
            }
            TimerState::Paused => {
                next.e = 0;
                next.p = s.left;
            }
            TimerState::Ringing => {
                if c.e > 0 && (c.e - s.end).abs() <= TIMER_SLACK_MS {
                    return (None, false);
                }
                next.e = s.end;
                next.p = 0;
            }
        }
        if !s.label.is_empty() {
            next.l = s.label.clone();
        }
        let person = match (c.state(now), s.state) {
            (TimerState::Running, TimerState::Running) => (c.e - s.end).abs() > TIMER_SLACK_MS,
            (TimerState::Ringing, TimerState::Running) => s.end > now,
            (TimerState::Paused, TimerState::Paused)
            | (TimerState::Reset, _)
            | (_, TimerState::Ringing) => false,
            _ => true,
        };
        if !person {
            // Clock's own figure is the better one.
            if c.state(now) == s.state || s.state == TimerState::Ringing {
                self.clock[i] = next;
            }
            return (None, false);
        }
        self.clock[i] = next.clone();
        let Some(t) = self.timers.get_mut(&c.t).filter(|t| !t.rm) else {
            return (None, false);
        };
        t.e = next.e;
        t.p = next.p;
        t.s = hlc.stamp(now, ctx.me);
        (Some(t.clone()), false)
    }

    /// Takes in a timer seen that the ledger doesn't hold, and returns its ledger entry and,
    /// for one a person started here, its new shared timer.
    fn found(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        s: &SeenTimer,
    ) -> (Option<ClockTimer>, Option<Timer>) {
        let now = ctx.now;
        let entry = |t: &str, own: bool| ClockTimer {
            l: s.label.clone(),
            e: if s.state == TimerState::Paused {
                0
            } else {
                s.end
            },
            p: if s.state == TimerState::Paused {
                s.left
            } else {
                0
            },
            t: t.to_string(),
            own,
            stopped: false,
            n: 0,
        };
        if let Some(key) = copy_key(&s.label) {
            // A copy: held again if its timer still wants it, otherwise removed.
            let wanted = self.timers.get(&key).is_some_and(|t| t.live(now))
                && !self.clock.iter().any(|c| c.t == key);
            return match s.state {
                TimerState::Ringing => (None, None),
                TimerState::Reset => (Some(left_over(&entry("", false))), None),
                _ => (Some(entry(if wanted { &key } else { "" }, false)), None),
            };
        }
        if !matches!(s.state, TimerState::Running | TimerState::Paused) {
            // A person's reset timer is no shared timer, and one ringing unseen before is
            // left to ring.
            return (None, None);
        }
        // Started by hand: the timer its name, or for no name its length, gives. One already
        // so starts again; the timer in Clock that stood for it here is then removed.
        let left = seen_left(s, now).max(1);
        let unnamed = clock_length(&s.label);
        let l = match unnamed {
            Some(_) => String::new(),
            None => msg::label(&s.label),
        };
        let n = unnamed
            .flatten()
            .unwrap_or_else(|| u32::try_from((left + 999) / 1000).unwrap_or(u32::MAX));
        let t = Timer {
            id: timer_key(&l, n),
            o: ctx.me.to_string(),
            l,
            n,
            e: if s.state == TimerState::Running {
                s.end
            } else {
                0
            },
            p: if s.state == TimerState::Paused {
                left
            } else {
                0
            },
            rm: false,
            d: false,
            s: hlc.stamp(now, ctx.me),
        };
        self.timers.insert(t.id.clone(), t.clone());
        (Some(entry(&t.id, true)), Some(t))
    }

    /// Drops the timers whose key doesn't fit them, as [`TimerBook::merge`] refuses them: for a
    /// book as it was saved. The copies that stood for them are removed, and a person's own
    /// timer is taken in again when next seen.
    pub fn fit(&mut self) {
        self.timers.retain(|k, t| *k == t.id && t.fits());
        let timers = &self.timers;
        self.clock
            .retain(|c| !c.own || c.t.is_empty() || timers.contains_key(&c.t));
        for c in &mut self.clock {
            if !timers.contains_key(&c.t) {
                c.t.clear();
            }
        }
    }

    /// Takes note that a ledger timer is gone from Clock's notifications, and returns its shared
    /// timer if a person ended it, and true if the ledger should forget the timer. A timer that
    /// rang went because its ring was stopped; one that hadn't, because a person reset or
    /// deleted it. A copy that hadn't rung is kept as left over, to delete on Clock's screen.
    fn went(&mut self, ctx: &Ctx, hlc: &mut Hlc, i: usize) -> (Option<Timer>, bool) {
        let now = ctx.now;
        let c = self.clock[i].clone();
        if c.rang(now + TIMER_SLACK_MS) {
            // Stopped: a copy deletes itself; a person's own timer is reset in Clock's list,
            // where it was before it ran.
            let t = if c.stopped {
                self.end_timer(ctx, hlc, &c)
            } else {
                None
            };
            return (t, true);
        }
        let t = self.end_timer(ctx, hlc, &c);
        if !c.own {
            self.clock[i] = left_over(&c);
        }
        (t, c.own)
    }

    /// Ends the shared timer a ledger timer stands for, as a person ended it here, unless the
    /// shared timer already moved on from it. Returns it if it changed.
    fn end_timer(&mut self, ctx: &Ctx, hlc: &mut Hlc, c: &ClockTimer) -> Option<Timer> {
        if c.t.is_empty() {
            return None;
        }
        let t = self.timers.get_mut(&c.t)?;
        let same = if c.p > 0 {
            t.paused()
        } else {
            t.running() && (t.e - c.e).abs() <= TIMER_SLACK_MS
        };
        if t.rm || !same {
            return None;
        }
        t.rm = true;
        t.s = hlc.stamp(ctx.now, ctx.me);
        Some(t.clone())
    }

    /// Takes note that a person deleted a timer's card on Clock's screen, as the card read last:
    /// the timer it stood for ends everywhere, and the ledger forgets it, as Clock no longer
    /// holds it. The screen can't show that a card went, as it may show only some (LESSONS.md).
    /// Returns the shared timer if it ended.
    pub fn deleted(&mut self, ctx: &Ctx, hlc: &mut Hlc, s: &SeenTimer) -> Option<Timer> {
        let now = ctx.now;
        let i = self
            .clock
            .iter()
            .enumerate()
            .filter(|(_, c)| matches(c, s, now))
            .min_by_key(|(_, c)| (c.left(now) - seen_left(s, now)).abs())
            .map(|(i, _)| i)?;
        let c = self.clock.remove(i);
        if c.reset() {
            return None;
        }
        self.end_timer(ctx, hlc, &c)?;
        let t = self.timers.get_mut(&c.t)?;
        t.d = true;
        Some(t.clone())
    }

    /// Takes note that a person's hand ended a timer's ring on this device: once Clock's
    /// notifications no longer show it, the timer has ended everywhere.
    ///
    /// * `label` - The ring's label.
    /// * `at` - When it started ringing.
    pub fn person_stopped(&mut self, label: &str, at: i64) {
        if let Some(c) = self
            .clock
            .iter_mut()
            .filter(|c| c.l == label && c.e > 0 && c.e <= at + TIMER_SLACK_MS)
            .min_by_key(|c| (c.e - at).abs())
        {
            c.stopped = true;
        }
    }

    /// Checks whether a timer that starts ringing here must be stopped at once: it no longer
    /// stands for a shared timer that ends now. The app couldn't change or remove it in time.
    ///
    /// * `label` - The ring's label.
    /// * `at` - When it started ringing.
    pub fn must_silence(&self, ctx: &Ctx, label: &str, at: i64) -> bool {
        let Some(c) = self
            .clock
            .iter()
            .filter(|c| c.l == label && c.e > 0)
            .min_by_key(|c| (c.e - at).abs())
        else {
            return false;
        };
        if (c.e - at).abs() > TIMER_SLACK_MS {
            return false;
        }
        match self.timers.get(&c.t) {
            _ if c.t.is_empty() => true,
            None => false,
            Some(t) => {
                // Its end has come, so the timer no longer counts as live: only whether the
                // two devices share now matters.
                let held = c.own || t.o == ctx.me || (ctx.syncing && (ctx.together)(&t.o));
                t.rm || !t.running() || (t.e - c.e).abs() > TIMER_SLACK_MS || !held
            }
        }
    }

    /// Applies what a request changed, once it took effect.
    ///
    /// * `op` - The request.
    /// * `now` - When it took effect, in milliseconds since 1970.
    pub fn done(&mut self, op: &TimerOp, now: i64) {
        match &op.then {
            TimerAfter::Set(was, to) => {
                if let Some(i) = self.find(was, now) {
                    match to {
                        Some(to) => {
                            self.tidy |= to.reset() && !was.reset();
                            self.clock[i] = to.clone();
                        }
                        None => {
                            self.clock.remove(i);
                        }
                    }
                }
            }
            TimerAfter::Add(c) => {
                // A reset copy with the same label and length is started again, not a new one.
                if let Some(i) = self
                    .clock
                    .iter()
                    .position(|o| o.reset() && o.l == c.l && o.n == c.n)
                {
                    self.clock.remove(i);
                }
                self.clock.push(c.clone());
                self.tidy &= self.clock.iter().any(ClockTimer::reset);
            }
            TimerAfter::ResetAll => {
                for c in &mut self.clock {
                    if !c.own && c.unexpired(now) {
                        *c = left_over(c);
                        self.tidy = true;
                    }
                }
                self.clock.retain(|c| !(c.own && c.unexpired(now)));
            }
        }
    }

    /// Gets the ledger timer a request was worked out for: the same label, shared timer and
    /// kind, the nearest in time left.
    fn find(&self, was: &ClockTimer, now: i64) -> Option<usize> {
        (0..self.clock.len())
            .filter(|&i| {
                let c = &self.clock[i];
                (c.l.as_str(), c.t.as_str(), c.own, c.reset())
                    == (was.l.as_str(), was.t.as_str(), was.own, was.reset())
            })
            .min_by_key(|&i| (self.clock[i].left(now) - was.left(now)).abs())
    }

    /// Forgets timers that ended more than [`KEEP_TIMER_MS`] ago, and ledger timers that rang
    /// over an hour ago and were never seen to go. Returns true if anything went.
    pub fn expire(&mut self, now: i64) -> bool {
        let before = (self.timers.len(), self.clock.len());
        self.timers.retain(|_, t| !t.old(now));
        self.clock
            .retain(|c| !(c.e > 0 && now - c.e > 3_600_000 && c.p == 0));
        before != (self.timers.len(), self.clock.len())
    }

    /// Checks whether a timer should be shared with this device now: live, made elsewhere, and
    /// its origin together with this one.
    fn shares(ctx: &Ctx, t: &Timer) -> bool {
        t.live(ctx.now) && t.o != ctx.me && ctx.syncing && (ctx.together)(&t.o)
    }

    /// Gets what Clock should hold here for each ledger timer, the ledger timer that stands for
    /// each shared timer, and the shared timers wanted here that nothing stands for yet.
    fn plan(&self, ctx: &Ctx) -> (Vec<Want>, Vec<&Timer>) {
        let now = ctx.now;
        let reach = self.reach(ctx);
        let mut wants = vec![Want::Gone; self.clock.len()];
        let mut starts = Vec::new();
        for t in self.timers.values() {
            let wanted = t.live(now) && (t.o == ctx.me || Self::shares(ctx, t));
            let mine: Vec<usize> = (0..self.clock.len())
                .filter(|&i| self.clock[i].t == t.id && !self.clock[i].reset())
                .collect();
            // A timer that rings, or is about to, is left to the stop rule.
            for &i in &mine {
                let c = &self.clock[i];
                if c.rang(now) || (c.e > 0 && c.e - now <= MIN_START_MS && fits_end(t, c)) {
                    wants[i] = Want::Keep;
                }
            }
            if !wanted {
                continue;
            }
            let fit = |i: &usize| {
                let c = &self.clock[*i];
                wants[*i] == Want::Gone && fits(t, c, now, reach)
            };
            // A person's own timer first, then the copy nearest to the shared timer.
            let best = mine
                .iter()
                .filter(|i| fit(i))
                .min_by_key(|&&i| {
                    let c = &self.clock[i];
                    (!c.own, (c.left(now) - left_of(t, now)).abs())
                })
                .copied();
            match best {
                Some(i) => {
                    wants[i] = if t.paused() {
                        Want::Pause
                    } else {
                        Want::Run(t.e)
                    }
                }
                None if t.running() && t.e - now > MIN_START_MS => starts.push(t),
                None => {}
            }
        }
        (wants, starts)
    }

    /// Gets how this device can change one timer in Clock now.
    fn reach(&self, ctx: &Ctx) -> Reach {
        if ctx.timers_shown {
            Reach::Screen
        } else if ctx.clock_open {
            Reach::Hidden
        } else if self.clock.iter().filter(|c| c.unexpired(ctx.now)).count() == 1 {
            Reach::Alone
        } else {
            Reach::None
        }
    }

    /// Gets every request Clock needs now for timers, in the order to make them: changes to
    /// timers here, then copies to start, then copies left over to delete, while Clock's screen
    /// shows timer cards. The app makes one at a time; after each, the list is worked out again.
    pub fn ops(&self, ctx: &Ctx) -> Vec<TimerOp> {
        let now = ctx.now;
        let reach = self.reach(ctx);
        let (wants, starts) = self.plan(ctx);
        let mut ops = Vec::new();
        let mut reset_all = false;
        for (c, want) in self.clock.iter().zip(&wants) {
            if c.reset() {
                continue;
            }
            let op = match (*want, c.state(now)) {
                (Want::Run(e), TimerState::Running) if (e - c.e).abs() <= TIMER_SLACK_MS => None,
                (Want::Run(e), TimerState::Running) => Some(press(
                    c,
                    now,
                    reach,
                    TimerButton::AddMinute,
                    ClockTimer {
                        e: c.e + MINUTE_MS,
                        ..c.clone()
                    },
                    e,
                )),
                (Want::Run(e), TimerState::Paused) => Some(press(
                    c,
                    now,
                    reach,
                    TimerButton::Resume,
                    ClockTimer {
                        e: now + c.p,
                        p: 0,
                        ..c.clone()
                    },
                    e,
                )),
                (Want::Pause, TimerState::Running) => Some(press(
                    c,
                    now,
                    reach,
                    TimerButton::Pause,
                    ClockTimer {
                        e: 0,
                        p: (c.e - now).max(1),
                        ..c.clone()
                    },
                    0,
                )),
                (Want::Gone, TimerState::Ringing) => None,
                (Want::Gone, _) => match reach {
                    Reach::None => {
                        // Every timer here a copy: reset them all and start again those still
                        // wanted. Otherwise the person's own timers are left alone, and this
                        // one is stopped when it rings.
                        reset_all = !self.clock.iter().any(|o| o.own && o.unexpired(now));
                        None
                    }
                    _ => Some(remove(
                        c,
                        self.timers.get(&c.t).is_some_and(|t| t.d),
                        reach,
                        now,
                    )),
                },
                // Kept, paused already, or ringing or reset with nothing to press.
                _ => None,
            };
            ops.extend(op.flatten().map(|req_then| TimerOp {
                timer: c.t.clone(),
                req: req_then.0,
                then: req_then.1,
            }));
        }
        if reset_all && ops.is_empty() {
            ops.push(TimerOp {
                timer: String::new(),
                req: ClockRequest::PressTimer {
                    label: String::new(),
                    button: TimerButton::ResetAll,
                },
                then: TimerAfter::ResetAll,
            });
            return ops;
        }
        // Hidden by Clock's other screens, a copy started can't be seen to start, and a second
        // try would start another: each waits for Clock to show its timers or to close.
        let starts = if reach == Reach::Hidden {
            Vec::new()
        } else {
            starts
        };
        for t in starts {
            let secs = ((t.e - now + 500) / 1000).clamp(1, 86_400);
            ops.push(TimerOp {
                timer: t.id.clone(),
                req: ClockRequest::StartTimer {
                    seconds: secs as u32,
                    label: t.copy_label(),
                },
                then: TimerAfter::Add(ClockTimer {
                    l: t.copy_label(),
                    e: now + secs * 1000,
                    p: 0,
                    t: t.id.clone(),
                    own: false,
                    stopped: false,
                    n: secs * 1000,
                }),
            });
        }
        if reach == Reach::Screen {
            for c in self.clock.iter().filter(|c| c.reset()) {
                ops.push(TimerOp {
                    timer: String::new(),
                    req: ClockRequest::TimerCard {
                        label: c.l.clone(),
                        state: TimerState::Reset,
                        button: TimerButton::Delete,
                    },
                    then: TimerAfter::Set(c.clone(), None),
                });
            }
        }
        ops
    }

    /// Gets the copies this device holds, by the id of the device each timer belongs to: they
    /// go once that device has been apart 5 minutes.
    pub fn copies_from(&self) -> Vec<&str> {
        self.clock
            .iter()
            .filter(|c| !c.own && !c.reset())
            .filter_map(|c| self.timers.get(&c.t).map(|t| t.o.as_str()))
            .collect()
    }

    /// Checks whether this device's Clock holds a timer for a shared timer now.
    pub fn holds(&self, id: &str, now: i64) -> bool {
        self.clock
            .iter()
            .any(|c| c.t == id && (c.unexpired(now) || c.rang(now)))
    }

    /// Starts a timer, as kaylee's command and MCP tools do: a new one, or the one with this
    /// name (for no name, of this length) started again. Returns it, and the timer as it was if
    /// it hadn't ended.
    ///
    /// * `o` - The id of the device a new timer belongs to. One started again keeps its own
    ///   while it runs or is paused.
    /// * `label` - Its name; empty for none.
    /// * `secs` - How long it runs, in seconds.
    pub fn start(
        &mut self,
        ctx: &Ctx,
        hlc: &mut Hlc,
        o: &str,
        label: &str,
        secs: u32,
    ) -> (Timer, Option<Timer>) {
        let l = msg::label(label);
        let id = timer_key(&l, secs);
        let was = self.timers.get(&id).filter(|t| t.live(ctx.now)).cloned();
        let t = Timer {
            id: id.clone(),
            o: was.as_ref().map_or(o, |w| w.o.as_str()).to_string(),
            l,
            n: secs,
            e: ctx.now + i64::from(secs) * 1000,
            p: 0,
            rm: false,
            d: false,
            s: hlc.stamp(ctx.now, ctx.me),
        };
        self.timers.insert(id, t.clone());
        (t, was)
    }

    /// Pauses, resumes or ends a shared timer, as kaylee's command and MCP tools do, and returns
    /// it if it changed.
    pub fn set(&mut self, ctx: &Ctx, hlc: &mut Hlc, id: &str, to: TimerChange) -> Option<Timer> {
        let now = ctx.now;
        let t = self.timers.get_mut(id)?;
        match to {
            TimerChange::Pause if t.running() && t.e > now => {
                t.p = t.e - now;
                t.e = 0;
            }
            TimerChange::Resume if t.paused() => {
                t.e = now + t.p;
                t.p = 0;
            }
            TimerChange::End if !t.rm => t.rm = true,
            _ => return None,
        }
        t.s = hlc.stamp(now, ctx.me);
        Some(t.clone())
    }
}

/// Gets the key of the timer with this name, or, for one with no name, of the one of this
/// length: `n` and [`msg::name_key`], or `l` and the seconds, as `l600`.
///
/// * `label` - Its name; empty, or nothing but spaces, for none.
/// * `secs` - Its length as set, in seconds.
pub fn timer_key(label: &str, secs: u32) -> String {
    let n = msg::name_key(label);
    if n.is_empty() {
        format!("l{secs}")
    } else {
        format!("n{n}")
    }
}

/// Gets a length as a copy's label gives it: `0:45`, `10:00` or `1:30:00`.
pub fn length_text(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Gets the key of the timer a copy's label names; none for a label that isn't a copy's.
///
/// * `label` - The label, as Clock shows it.
pub fn copy_key(label: &str) -> Option<String> {
    let (base, mark) = label.rsplit_once(TAG)?;
    if mark.is_empty() {
        let n = msg::name_key(base);
        return (!n.is_empty()).then(|| format!("n{n}"));
    }
    if base != NO_TIMER_LABEL {
        return None;
    }
    let mut secs = 0u32;
    for part in mark.split(':') {
        secs = secs.checked_mul(60)?.checked_add(part.parse().ok()?)?;
    }
    (secs > 0 && length_text(secs) == mark).then(|| format!("l{secs}"))
}

/// Checks whether a label is the one Clock gives a timer started by hand with no name, as
/// `10m Timer` or `Timer`: Some, with the length it names if it names one; None for a name.
fn clock_length(label: &str) -> Option<Option<u32>> {
    if label.is_empty() || label == NO_TIMER_LABEL {
        return Some(None);
    }
    let units = label.strip_suffix(NO_TIMER_LABEL)?.strip_suffix(' ')?;
    let mut secs = 0u32;
    for part in units.split(' ') {
        let (n, unit) = part.split_at(part.len().checked_sub(1)?);
        let per = match unit {
            "h" => 3600,
            "m" => 60,
            "s" => 1,
            _ => return None,
        };
        secs = secs.checked_add(n.parse::<u32>().ok()?.checked_mul(per)?)?;
    }
    Some((secs > 0).then_some(secs))
}

/// A change kaylee's command and MCP tools make to a shared timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerChange {
    /// Pause it.
    Pause,
    /// Resume it.
    Resume,
    /// End it, as Reset does.
    End,
}

/// Checks whether a ledger timer may be the one a timer seen is: the same label, or, for one
/// whose label Clock hides, a timer that hasn't rung.
fn matches(c: &ClockTimer, s: &SeenTimer, now: i64) -> bool {
    if s.label.is_empty() {
        return s.state == TimerState::Paused && c.unexpired(now);
    }
    c.l == s.label && (s.state == TimerState::Reset) == c.reset()
}

/// Gets how much a timer seen has left, in milliseconds.
fn seen_left(s: &SeenTimer, now: i64) -> i64 {
    match s.state {
        TimerState::Paused => s.left,
        TimerState::Reset => i64::MAX / 4,
        _ => s.end - now,
    }
}

/// Gets how much a shared timer has left, in milliseconds.
fn left_of(t: &Timer, now: i64) -> i64 {
    if t.paused() { t.p } else { t.e - now }
}

/// Checks whether a ledger timer ends when its shared timer does.
fn fits_end(t: &Timer, c: &ClockTimer) -> bool {
    t.running() && (t.e - c.e).abs() <= TIMER_SLACK_MS
}

/// Checks whether a ledger timer can stand for its shared timer: it matches it, or this device
/// can make it match now. Only Add 1 min changes a running timer's end, and only forward.
fn fits(t: &Timer, c: &ClockTimer, now: i64, reach: Reach) -> bool {
    // Hidden by Clock's other screens, it is changed once Clock shows its timers or closes.
    let can = reach != Reach::None;
    match c.state(now) {
        TimerState::Running if t.running() => {
            let d = t.e - c.e;
            if d.abs() <= TIMER_SLACK_MS {
                return true;
            }
            let n = (d + MINUTE_MS / 2).div_euclid(MINUTE_MS);
            can && (1..=MAX_ADD_PRESSES).contains(&n) && (d - n * MINUTE_MS).abs() <= TIMER_SLACK_MS
        }
        TimerState::Paused if t.paused() => true,
        TimerState::Running | TimerState::Paused => can,
        _ => false,
    }
}

/// Gets the request that presses a button on one timer, on Clock's screen or its notification,
/// and what it leaves; none if this device can't reach the timer now. Add 1 min is pressed only
/// while the end is still short of `goal`.
fn press(
    c: &ClockTimer,
    now: i64,
    reach: Reach,
    button: TimerButton,
    to: ClockTimer,
    goal: i64,
) -> Option<(ClockRequest, TimerAfter)> {
    if button == TimerButton::AddMinute && c.e + MINUTE_MS > goal + TIMER_SLACK_MS {
        return None;
    }
    let req = match reach {
        Reach::Screen => ClockRequest::TimerCard {
            label: c.l.clone(),
            state: c.state(now),
            button,
        },
        Reach::Alone => ClockRequest::PressTimer {
            label: c.l.clone(),
            button,
        },
        Reach::None | Reach::Hidden => return None,
    };
    Some((req, TimerAfter::Set(c.clone(), Some(to))))
}

/// Gets the request that takes one timer out of Clock: on Clock's screen a copy is deleted and
/// a person's own timer reset, or deleted if a person deleted it elsewhere; on the
/// notification, a running timer is paused first, then reset, and all but a person's own timer
/// that wasn't deleted are left to delete on Clock's screen.
///
/// * `deleted` - True if a person deleted the timer elsewhere ([`Timer::d`]).
fn remove(
    c: &ClockTimer,
    deleted: bool,
    reach: Reach,
    now: i64,
) -> Option<(ClockRequest, TimerAfter)> {
    let goes = !c.own || deleted;
    match reach {
        Reach::Screen => Some((
            ClockRequest::TimerCard {
                label: c.l.clone(),
                state: c.state(now),
                button: if goes {
                    TimerButton::Delete
                } else {
                    TimerButton::Reset
                },
            },
            TimerAfter::Set(c.clone(), None),
        )),
        Reach::Alone if c.p == 0 => Some((
            ClockRequest::PressTimer {
                label: c.l.clone(),
                button: TimerButton::Pause,
            },
            TimerAfter::Set(
                c.clone(),
                Some(ClockTimer {
                    e: 0,
                    p: (c.e - now).max(1),
                    ..c.clone()
                }),
            ),
        )),
        Reach::Alone => Some((
            ClockRequest::PressTimer {
                label: c.l.clone(),
                button: TimerButton::Reset,
            },
            TimerAfter::Set(c.clone(), goes.then(|| left_over(c))),
        )),
        Reach::None | Reach::Hidden => None,
    }
}

/// Gets a copy as Clock keeps it once reset: in its list at its full length, standing for no
/// timer, to be deleted on Clock's screen.
fn left_over(c: &ClockTimer) -> ClockTimer {
    ClockTimer {
        l: c.l.clone(),
        e: 0,
        p: 0,
        t: String::new(),
        own: false,
        stopped: false,
        n: c.n,
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Zone;

    /// Sunday 27 December 2026, 12:00 UTC.
    const NOON: i64 = 1_798_372_800_000;
    const MIN: i64 = 60_000;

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

        fn open<'a>(&'a self, me: &'a str, now: i64) -> Ctx<'a> {
            Ctx {
                clock_open: true,
                alarms_shown: true,
                timers_shown: true,
                ..self.ctx(me, now)
            }
        }
    }

    fn running(label: &str, end: i64) -> SeenTimer {
        SeenTimer {
            label: label.into(),
            state: TimerState::Running,
            end,
            left: 0,
        }
    }

    /// A paused timer as the notification shows it: without its label.
    fn paused(left: i64) -> SeenTimer {
        SeenTimer {
            label: String::new(),
            state: TimerState::Paused,
            end: 0,
            left,
        }
    }

    fn ringing(label: &str, end: i64) -> SeenTimer {
        SeenTimer {
            state: TimerState::Ringing,
            ..running(label, end)
        }
    }

    /// Makes the first request, as if Clock took it, and returns it.
    fn take(b: &mut TimerBook, c: &Ctx) -> Option<ClockRequest> {
        let op = b.ops(c).into_iter().next()?;
        b.done(&op, c.now);
        Some(op.req)
    }

    /// The Pixel starts "Pasta" for 10 minutes; the Tab gets it. Returns both books and the id.
    fn pasta(t: &T) -> (TimerBook, TimerBook, String) {
        let (mut px, mut tab) = (TimerBook::default(), TimerBook::default());
        let mut hlc = Hlc::default();
        let got = px.seen(
            &t.ctx("px", NOON),
            &mut hlc,
            &[running("Pasta", NOON + 10 * MIN)],
            true,
        );
        assert_eq!(got.len(), 1);
        let id = got[0].id.clone();
        assert!(tab.merge(NOON, got[0].clone()));
        (px, tab, id)
    }

    #[test]
    fn a_timer_started_by_hand_starts_on_the_devices_together() {
        let t = T::new();
        let (px, mut tab, id) = pasta(&t);
        // The Pixel holds its own timer: nothing to ask of Clock.
        assert!(px.ops(&t.ctx("px", NOON + 500)).is_empty());
        let req = take(&mut tab, &t.ctx("tb", NOON + 500));
        assert_eq!(
            req,
            Some(ClockRequest::StartTimer {
                seconds: 600,
                label: "Pasta ·".to_string(),
            })
        );
        // Clock's notification then shows it, a little later than the app reckoned.
        let mut hlc = Hlc::default();
        let got = tab.seen(
            &t.ctx("tb", NOON + 900),
            &mut hlc,
            &[running("Pasta ·", NOON + 10 * MIN + 700)],
            true,
        );
        assert!(got.is_empty());
        assert!(tab.ops(&t.ctx("tb", NOON + 1000)).is_empty());
        assert!(tab.holds(&id, NOON + 1000));
    }

    #[test]
    fn a_pause_resume_and_added_minute_reach_the_copy() {
        let t = T::new();
        let (mut px, mut tab, _) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let mut hlc = Hlc::default();
        // Paused on the Pixel with 7 minutes left: its notification hides the label.
        let now = NOON + 3 * MIN;
        let got = px.seen(&t.ctx("px", now), &mut hlc, &[paused(7 * MIN)], true);
        assert_eq!(got.len(), 1);
        assert!(got[0].paused());
        assert!(tab.merge(now, got[0].clone()));
        // The copy is the Tab's only timer: its notification's Pause.
        let req = take(&mut tab, &t.ctx("tb", now + 200));
        assert_eq!(
            req,
            Some(ClockRequest::PressTimer {
                label: "Pasta ·".to_string(),
                button: TimerButton::Pause,
            })
        );
        assert!(tab.ops(&t.ctx("tb", now + 300)).is_empty());
        // Resumed on the Pixel a minute later.
        let now = NOON + 4 * MIN;
        let got = px.seen(
            &t.ctx("px", now),
            &mut hlc,
            &[running("Pasta", now + 7 * MIN)],
            true,
        );
        assert_eq!(got[0].e, now + 7 * MIN);
        tab.merge(now, got[0].clone());
        let req = take(&mut tab, &t.ctx("tb", now + 200));
        assert!(matches!(
            req,
            Some(ClockRequest::PressTimer {
                button: TimerButton::Resume,
                ..
            })
        ));
        // A minute added on the Pixel.
        let now = NOON + 5 * MIN;
        let got = px.seen(
            &t.ctx("px", now),
            &mut hlc,
            &[running("Pasta", NOON + 12 * MIN)],
            true,
        );
        assert_eq!(got[0].e, NOON + 12 * MIN);
        tab.merge(now, got[0].clone());
        let req = take(&mut tab, &t.ctx("tb", now + 200));
        assert!(matches!(
            req,
            Some(ClockRequest::PressTimer {
                button: TimerButton::AddMinute,
                ..
            })
        ));
        assert!(tab.ops(&t.ctx("tb", now + 300)).is_empty());
    }

    /// Returns the Tab after "Pasta" was reset on the Pixel and the Tab reset its copy, which
    /// stays in Clock's list.
    fn reset_elsewhere(t: &T, now: i64) -> TimerBook {
        let (mut px, mut tab, _) = pasta(t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let mut hlc = Hlc::default();
        // Reset on the Pixel: gone from its notifications before it rang.
        let got = px.seen(&t.ctx("px", now), &mut hlc, &[], true);
        assert!(got[0].rm);
        assert!(px.clock.is_empty());
        tab.merge(now, got[0].clone());
        // Alone on the Tab: paused, then reset with the notification's buttons.
        let label = "Pasta ·".to_string();
        let req = take(&mut tab, &t.ctx("tb", now + 200));
        assert_eq!(
            req,
            Some(ClockRequest::PressTimer {
                label: label.clone(),
                button: TimerButton::Pause,
            })
        );
        let req = take(&mut tab, &t.ctx("tb", now + 400));
        assert_eq!(
            req,
            Some(ClockRequest::PressTimer {
                label,
                button: TimerButton::Reset,
            })
        );
        tab
    }

    #[test]
    fn a_reset_elsewhere_removes_the_copy_and_clock_screen_deletes_what_is_left() {
        let t = T::new();
        let now = NOON + 2 * MIN;
        let mut tab = reset_elsewhere(&t, now);
        // Reset, it stays in Clock's list: marked for Clock's timers to be brought forward.
        assert!(tab.tidy);
        assert!(tab.ops(&t.ctx("tb", now + 600)).is_empty());
        // Nothing is pressed while Clock shows another of its screens.
        let alarms = Ctx {
            timers_shown: false,
            ..t.open("tb", now + 1000)
        };
        assert!(tab.ops(&alarms).is_empty());
        let req = take(&mut tab, &t.open("tb", now + 1500));
        assert_eq!(
            req,
            Some(ClockRequest::TimerCard {
                label: "Pasta ·".into(),
                state: TimerState::Reset,
                button: TimerButton::Delete,
            })
        );
        assert!(tab.clock.is_empty());
        assert!(tab.ops(&t.open("tb", now + 2000)).is_empty());
    }

    #[test]
    fn a_copy_a_person_resets_waits_for_clock_to_be_open() {
        let t = T::new();
        let (_, mut tab, _) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let mut hlc = Hlc::default();
        // Reset with its notification's button on the Tab: the timer ends everywhere.
        let now = NOON + 2 * MIN;
        let got = tab.seen(&t.ctx("tb", now), &mut hlc, &[], true);
        assert!(got[0].rm);
        assert!(tab.clock.iter().any(ClockTimer::reset));
        assert!(!tab.tidy, "nothing brings Clock forward for it");
        assert!(tab.ops(&t.ctx("tb", now + 200)).is_empty());
        assert!(matches!(
            take(&mut tab, &t.open("tb", now + 5 * MIN)),
            Some(ClockRequest::TimerCard {
                button: TimerButton::Delete,
                ..
            })
        ));
    }

    #[test]
    fn a_stop_by_hand_ends_the_timer_and_a_stop_by_the_app_does_not() {
        let t = T::new();
        let (mut px, mut tab, _) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let label = "Pasta ·".to_string();
        let end = NOON + 10 * MIN;
        let mut hlc = Hlc::default();
        let now = end + 100;
        assert!(
            tab.seen(
                &t.ctx("tb", now),
                &mut hlc,
                &[ringing(&label, end + 500)],
                true
            )
            .is_empty()
        );
        assert!(
            px.seen(&t.ctx("px", now), &mut hlc, &[ringing("Pasta", end)], true)
                .is_empty()
        );
        // A person stops the Tab's; the Tab's app then presses the Pixel's.
        tab.person_stopped(&label, end + 400);
        let now = end + 4_000;
        let got = tab.seen(&t.ctx("tb", now), &mut hlc, &[], true);
        assert_eq!(got.len(), 1);
        assert!(got[0].rm);
        assert!(px.seen(&t.ctx("px", now), &mut hlc, &[], true).is_empty());
        assert!(tab.clock.is_empty() && px.clock.is_empty());
    }

    #[test]
    fn a_minute_added_to_a_ringing_copy_reaches_the_origin_as_a_new_copy() {
        let t = T::new();
        let (mut px, mut tab, _) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let label = "Pasta ·".to_string();
        let end = NOON + 10 * MIN;
        let mut hlc = Hlc::default();
        tab.seen(
            &t.ctx("tb", end + 100),
            &mut hlc,
            &[ringing(&label, end)],
            true,
        );
        px.seen(
            &t.ctx("px", end + 100),
            &mut hlc,
            &[ringing("Pasta", end)],
            true,
        );
        // On the Tab, a person presses Add 1 min on the ring: the Tab's stop silences the
        // Pixel, whose own timer is reset by it.
        let now = end + 5_000;
        let got = tab.seen(
            &t.ctx("tb", now),
            &mut hlc,
            &[running(&label, now + MIN)],
            true,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].e, now + MIN);
        assert!(px.seen(&t.ctx("px", now), &mut hlc, &[], true).is_empty());
        px.merge(now, got[0].clone());
        // The Pixel lost its own timer, so it starts a copy for itself.
        let req = take(&mut px, &t.ctx("px", now + 300));
        assert_eq!(req, Some(ClockRequest::StartTimer { seconds: 60, label }));
    }

    #[test]
    fn several_timers_with_one_of_the_persons_are_left_alone_and_the_wrong_one_silenced() {
        let t = T::new();
        let (mut px, mut tab, _) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let label = "Pasta ·".to_string();
        let mut hlc = Hlc::default();
        // The Tab's own "Rice" runs too, so its notification offers only "Reset all".
        let now = NOON + MIN;
        let rice = tab.seen(
            &t.ctx("tb", now),
            &mut hlc,
            &[
                running(&label, NOON + 10 * MIN),
                running("Rice", NOON + 20 * MIN),
            ],
            true,
        );
        assert_eq!(rice.len(), 1);
        // Paused on the Pixel: the Tab can't pause its copy, and won't reset "Rice".
        let now = NOON + 2 * MIN;
        let got = px.seen(&t.ctx("px", now), &mut hlc, &[paused(8 * MIN)], true);
        tab.merge(now, got[0].clone());
        assert!(tab.ops(&t.ctx("tb", now + 200)).is_empty());
        // So when the copy rings, it is stopped at once; "Rice" rings as it should.
        assert!(tab.must_silence(&t.ctx("tb", NOON + 10 * MIN), &label, NOON + 10 * MIN + 300));
        assert!(!tab.must_silence(&t.ctx("tb", NOON + 20 * MIN), "Rice", NOON + 20 * MIN + 300));
        // On Clock's screen, the Tab pauses it.
        let req = take(&mut tab, &t.open("tb", now + MIN));
        assert_eq!(
            req,
            Some(ClockRequest::TimerCard {
                label,
                state: TimerState::Running,
                button: TimerButton::Pause,
            })
        );
    }

    #[test]
    fn several_copies_are_reset_together_and_those_still_wanted_started_again() {
        let t = T::new();
        let (mut px, mut tab, id) = pasta(&t);
        take(&mut tab, &t.ctx("tb", NOON + 500));
        let mut hlc = Hlc::default();
        // A second timer of the Pixel's, "Rice", copied too.
        let now = NOON + MIN;
        let got = px.seen(
            &t.ctx("px", now),
            &mut hlc,
            &[
                running("Pasta", NOON + 10 * MIN),
                running("Rice", now + 20 * MIN),
            ],
            true,
        );
        let rice = got[0].clone();
        tab.merge(now, rice.clone());
        take(&mut tab, &t.ctx("tb", now + 200));
        assert_eq!(tab.clock.len(), 2);
        // Pasta reset on the Pixel: the Tab has only copies, so it resets all, then starts
        // Rice again with its time left.
        let now = NOON + 2 * MIN;
        let got = px.seen(
            &t.ctx("px", now),
            &mut hlc,
            &[running("Rice", rice.e)],
            true,
        );
        assert!(got[0].rm && got[0].id == id);
        tab.merge(now, got[0].clone());
        let req = take(&mut tab, &t.ctx("tb", now + 200));
        assert_eq!(
            req,
            Some(ClockRequest::PressTimer {
                label: String::new(),
                button: TimerButton::ResetAll,
            })
        );
        let req = take(&mut tab, &t.ctx("tb", now + 400));
        assert_eq!(
            req,
            Some(ClockRequest::StartTimer {
                seconds: ((rice.e - now - 400 + 500) / 1000) as u32,
                label: "Rice ·".to_string(),
            })
        );
        // Both copies reset stay in Clock's list, to be deleted on its screen.
        assert!(tab.tidy);
        assert!(tab.ops(&t.ctx("tb", now + 600)).is_empty());
        for label in ["Pasta ·", "Rice ·"] {
            let req = take(&mut tab, &t.open("tb", now + 1500));
            assert_eq!(
                req,
                Some(ClockRequest::TimerCard {
                    label: label.into(),
                    state: TimerState::Reset,
                    button: TimerButton::Delete,
                })
            );
        }
        assert_eq!(tab.clock.len(), 1);
        assert!(tab.ops(&t.open("tb", now + 2000)).is_empty());
    }

    #[test]
    fn a_timer_kaylee_starts_for_a_device_is_held_there_as_a_copy() {
        let t = T::new();
        let mut kaylee = TimerBook::default();
        let mut hlc = Hlc::default();
        let (tm, was) = kaylee.start(&t.ctx("ky", NOON), &mut hlc, "px", "Taxi", 300);
        assert!(was.is_none());
        let mut px = TimerBook::default();
        px.merge(NOON, tm.clone());
        let req = take(&mut px, &t.ctx("px", NOON + 300));
        assert_eq!(
            req,
            Some(ClockRequest::StartTimer {
                seconds: 300,
                label: "Taxi ·".into(),
            })
        );
        // Paused on kaylee: the Pixel pauses it.
        let p = kaylee.set(
            &t.ctx("ky", NOON + MIN),
            &mut hlc,
            &tm.id,
            TimerChange::Pause,
        );
        assert_eq!(p.as_ref().map(|p| p.p), Some(4 * MIN));
        px.merge(NOON + MIN, p.unwrap());
        assert!(matches!(
            take(&mut px, &t.ctx("px", NOON + MIN + 200)),
            Some(ClockRequest::PressTimer {
                button: TimerButton::Pause,
                ..
            })
        ));
    }

    #[test]
    fn the_later_change_wins_and_old_timers_are_not_taken_back() {
        let t = T::new();
        let (_, mut tab, id) = pasta(&t);
        let mut later = tab.timers[&id].clone();
        later.rm = true;
        later.s = Stamp(NOON + MIN, 0, "tb".into());
        assert!(tab.merge(NOON + MIN, later.clone()));
        let mut earlier = later.clone();
        earlier.rm = false;
        earlier.s = Stamp(NOON + 1, 0, "px".into());
        assert!(!tab.merge(NOON + MIN, earlier));
        let mut fresh = TimerBook::default();
        assert!(!fresh.merge(NOON + KEEP_TIMER_MS + 11 * MIN, later));
        assert!(tab.expire(NOON + KEEP_TIMER_MS + 11 * MIN));
        assert!(tab.timers.is_empty());
    }

    #[test]
    fn a_timer_has_one_key_for_its_name_or_its_length_and_its_copies_name_it() {
        let t = T::new();
        let (px, _, id) = pasta(&t);
        assert_eq!(id, timer_key("pasta", 0));
        assert_eq!(px.timers[&id].n, 600);
        // Started by hand with no name, Clock labels it by its length.
        let mut b = TimerBook::default();
        let mut hlc = Hlc::default();
        let got = b.seen(
            &t.ctx("px", NOON),
            &mut hlc,
            &[running("1h 30m Timer", NOON + 90 * MIN - 400)],
            true,
        );
        assert_eq!(
            (got[0].id.as_str(), got[0].l.as_str(), got[0].n),
            ("l5400", "", 5400)
        );
        assert_eq!(got[0].copy_label(), "Timer ·1:30:00");
        for (label, key) in [
            ("Pasta ·", Some(id.clone())),
            ("Timer ·1:30:00", Some("l5400".to_string())),
            ("Timer ·0:45", Some("l45".to_string())),
            ("Timer ·10:00", Some("l600".to_string())),
            ("Timer ·10:0", None),
            ("Timer ·0:00", None),
            ("Pasta", None),
            (" ·", None),
        ] {
            assert_eq!(copy_key(label), key, "{label:?}");
        }
        assert_eq!(clock_length("10m Timer"), Some(Some(600)));
        assert_eq!(clock_length("Timer"), Some(None));
        assert_eq!(clock_length("Egg Timer"), None, "a name");
    }

    #[test]
    fn starting_a_timer_of_a_name_in_use_starts_it_again() {
        let t = T::new();
        let mut kaylee = TimerBook::default();
        let mut hlc = Hlc::default();
        let (first, was) = kaylee.start(&t.ctx("ky", NOON), &mut hlc, "ky", "Pasta", 600);
        assert!(was.is_none());
        let (again, was) = kaylee.start(&t.ctx("ky", NOON + MIN), &mut hlc, "ky", "pasta", 480);
        assert_eq!(again.id, first.id);
        assert_eq!((again.n, again.e), (480, NOON + MIN + 480_000));
        assert_eq!(was.map(|w| w.e), Some(first.e));
        // With no name, one for each length.
        let (ten, _) = kaylee.start(&t.ctx("ky", NOON), &mut hlc, "ky", "", 600);
        let (five, _) = kaylee.start(&t.ctx("ky", NOON), &mut hlc, "ky", "", 300);
        assert_ne!(ten.id, five.id);
        assert_eq!(kaylee.timers.len(), 3);
        // A timer whose key doesn't fit it is refused.
        let mut tab = TimerBook::default();
        assert!(!tab.merge(
            NOON,
            Timer {
                n: 0,
                ..ten.clone()
            }
        ));
        assert!(!tab.merge(
            NOON,
            Timer {
                id: "m2d".into(),
                ..ten.clone()
            }
        ));
        assert!(tab.merge(NOON, ten));
    }

    #[test]
    fn a_second_timer_of_a_name_started_by_hand_replaces_the_first() {
        let t = T::new();
        let (mut px, _, id) = pasta(&t);
        let mut hlc = Hlc::default();
        // Another "Pasta", for 8 minutes, two minutes on.
        let now = NOON + 2 * MIN;
        let got = px.seen(
            &t.open("px", now),
            &mut hlc,
            &[
                running("Pasta", NOON + 10 * MIN),
                running("Pasta", now + 8 * MIN),
            ],
            true,
        );
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].id.clone(), got[0].e, got[0].n),
            (id, now + 8 * MIN, 480)
        );
        // The first, which no longer stands for it, is reset on Clock's screen.
        let req = take(&mut px, &t.open("px", now + 500));
        assert!(
            matches!(
                req,
                Some(ClockRequest::TimerCard {
                    button: TimerButton::Reset,
                    ..
                })
            ),
            "{req:?}"
        );
    }
}
