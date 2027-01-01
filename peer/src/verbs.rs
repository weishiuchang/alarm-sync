//! What the `alarm-sync` command and kaylee's MCP tools do: each verb, done once, on the peer's
//! own node. The command reaches them through the peer's control socket ([`crate::control`]);
//! the MCP tools call them directly ([`crate::mcp`]). Either way a verb says what happened in
//! the same words.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alarm_sync_core::items::{self, LAST_RESORT_MS, ONCE, UPCOMING_MS, Zone};
use alarm_sync_core::msg::{self, Goes, RingKind};
use alarm_sync_core::node::{
    DeviceView, HolderView, Holding, LetGo, Node, PING_WAIT_MS, Presence, Snapshot,
};
use alarm_sync_core::runtime::{Runtime, now_ms};
use alarm_sync_core::timers::{self, TimerChange};
use serde_json::json;

/// The command's usage, shown for a request it can't read.
pub const USAGE: &str = "usage:
  alarm-sync serve [--group NAME] [--name NAME]
  alarm-sync group [NAME]
  alarm-sync status
  alarm-sync ping
  alarm-sync watch
  alarm-sync alarm HH:MM [--days DAYS] [--name NAME]
  alarm-sync on|off|delete NAME|HH:MM
  alarm-sync timer LENGTH [--name NAME]
  alarm-sync pause|resume|cancel [NAME|LENGTH]
  alarm-sync stop [--device NAME|ID]
  alarm-sync forget NAME|ID

Only one alarm has a name: setting an alarm with a name in use changes that alarm, keeping
its days unless --days is given. An alarm with no name is known by its time, and setting one
at a time in use changes that one. Timers likewise, by name or by length; pause, resume or
cancel with nothing after it is for the only timer.
HH:MM: 06:45, 6:45, 6:45 am or 7pm.
DAYS: once, today, tomorrow, daily, weekdays, weekends, or days and ranges such as mon-fri or
mon,wed,fri.
LENGTH: 10m, 90s, 1h30m, 10 min, 25:00 or 1:30:00.
Every command but serve asks the peer that serve runs on this machine, as the same user.
serve's --group is the group a new peer starts in; after that, `group NAME` moves it.
Each option takes the word after it as its value, whatever it is; -- ends the options.";

/// The options the command takes, each with a value.
const OPTIONS: [&str; 4] = ["--group", "--name", "--days", "--device"];

/// How long a change waits for every device to say what its Clock did.
const ANSWER_MS: u64 = 10_000;

/// A command line, as [`read_line`] reads it.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    /// What to do: `status`, `alarm` and so on.
    pub verb: Option<String>,
    /// The verb's argument: a time, a length, a name or a group's name.
    pub arg: Option<String>,
    /// Each option given, with its value.
    pub opts: HashMap<String, String>,
}

/// Reads the words after the command's name, left to right: each option takes the next word as
/// its value, and `--` ends the options, so that a name from another program is never read as an
/// option. Returns None for an unknown option, an option without a value, or more
/// than one argument.
///
/// * `words` - The words, as the shell split them.
pub fn read_line(words: &[String]) -> Option<Line> {
    let mut line = Line::default();
    let mut words = words.iter();
    let mut options = true;
    while let Some(w) = words.next() {
        if options && w == "--" {
            options = false;
        } else if options && w.starts_with("--") {
            if !OPTIONS.contains(&w.as_str()) {
                return None;
            }
            line.opts.insert(w.clone(), words.next()?.clone());
        } else if line.verb.is_none() {
            line.verb = Some(w.clone());
        } else if line.arg.is_none() {
            line.arg = Some(w.clone());
        } else {
            return None;
        }
    }
    Some(line)
}

/// A change to one alarm or timer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// Arms an alarm.
    On,
    /// Disarms an alarm.
    Off,
    /// Deletes an alarm.
    Delete,
    /// Pauses a timer.
    Pause,
    /// Resumes a paused timer.
    Resume,
    /// Ends a timer.
    Cancel,
}

impl Change {
    /// Checks whether it is a change to a timer.
    pub fn of_timer(self) -> bool {
        matches!(self, Change::Pause | Change::Resume | Change::Cancel)
    }
}

/// Which alarm or timer a change is for: by its name, or, for one with no name, by its time (an
/// alarm) or its length (a timer). A timer change with neither is for the only timer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    /// Its name, in any case.
    pub name: Option<String>,
    /// For an alarm with no name, its time; for a timer with no name, its length; as written.
    pub at: Option<String>,
}

impl Target {
    /// Gets what the command's one word names: a time for an alarm or a length for a timer, else
    /// a name.
    ///
    /// * `c` - The change it is for.
    /// * `w` - The word.
    pub fn word(c: Change, w: &str) -> Target {
        let at = if c.of_timer() {
            parse_length(w).is_some()
        } else {
            parse_time(w).is_some()
        };
        if at {
            Target {
                name: None,
                at: Some(w.to_string()),
            }
        } else {
            Target {
                name: Some(w.to_string()),
                at: None,
            }
        }
    }
}

/// One thing to do, as the command line or an MCP tool asks it. Times, days and lengths are as
/// a person writes them; [`run`] reads them.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Shows the group.
    Status,
    /// Asks every device to answer, then shows the group.
    Ping,
    /// Prints one JSON line per change, until the reader goes.
    Watch,
    /// Shows the group's name, or moves the peer to the group named.
    Group(Option<String>),
    /// Stops every ring on the devices together, or on the one device named.
    Stop {
        /// The device's name or id; `None` for every device together.
        device: Option<String>,
    },
    /// Forgets a device, by its name or id, on every device.
    Forget(String),
    /// Sets an alarm: a new one, or the one with this name (for no name, at this time) changed.
    Alarm {
        time: String,
        /// None to keep the days it has; one time for a new alarm.
        days: Option<String>,
        /// Empty for none.
        name: String,
    },
    /// Starts a timer: a new one, or the one with this name (for no name, of this length) again.
    Timer {
        length: String,
        /// Empty for none.
        name: String,
    },
    /// Changes one alarm or timer.
    Change(Change, Target),
}

impl Request {
    /// Gets what a command line asks, or None if it is no request: `serve`, or not a command
    /// line [`USAGE`] describes.
    ///
    /// * `line` - The command line, as [`read_line`] read it.
    pub fn read(line: &Line) -> Option<Request> {
        let opt = |name: &str| line.opts.get(name).cloned();
        let name = opt("--name").unwrap_or_default();
        let change = |c: Change| {
            let target = match &line.arg {
                Some(w) => Target::word(c, w),
                None if c.of_timer() => Target::default(),
                None => return None,
            };
            Some(Request::Change(c, target))
        };
        let takes: &[&str] = match line.verb.as_deref() {
            Some("alarm") => &["--days", "--name"],
            Some("timer") => &["--name"],
            Some("stop") => &["--device"],
            _ => &[],
        };
        if line.opts.keys().any(|k| !takes.contains(&k.as_str())) {
            return None;
        }
        match (line.verb.as_deref(), line.arg.clone()) {
            (Some("status"), None) => Some(Request::Status),
            (Some("ping"), None) => Some(Request::Ping),
            (Some("watch"), None) => Some(Request::Watch),
            (Some("group"), name) => Some(Request::Group(name)),
            (Some("stop"), None) => Some(Request::Stop {
                device: opt("--device"),
            }),
            (Some("forget"), Some(d)) => Some(Request::Forget(d)),
            (Some("alarm"), Some(time)) => Some(Request::Alarm {
                time,
                days: opt("--days"),
                name,
            }),
            (Some("timer"), Some(length)) => Some(Request::Timer { length, name }),
            (Some("on"), _) => change(Change::On),
            (Some("off"), _) => change(Change::Off),
            (Some("delete"), _) => change(Change::Delete),
            (Some("pause"), _) => change(Change::Pause),
            (Some("resume"), _) => change(Change::Resume),
            (Some("cancel"), _) => change(Change::Cancel),
            _ => None,
        }
    }
}

/// Where a verb says what happened: the command's standard output and error, or an MCP tool's
/// answer.
pub trait Sink {
    /// Says a result, as the command prints it to its standard output.
    fn out(&mut self, text: &str) -> std::io::Result<()>;
    /// Says what went wrong, as the command prints it to its standard error.
    fn err(&mut self, text: &str) -> std::io::Result<()>;
    /// Checks whether whoever reads this has gone, so that a verb that runs until then can end.
    fn gone(&mut self) -> bool {
        false
    }
}

/// What a verb says, kept: for an MCP tool's answer and for tests.
#[derive(Debug, Default)]
pub struct Said {
    /// The results, in order.
    pub out: String,
    /// What went wrong, in order.
    pub err: String,
}

impl Sink for Said {
    fn out(&mut self, text: &str) -> std::io::Result<()> {
        self.out += text;
        Ok(())
    }

    fn err(&mut self, text: &str) -> std::io::Result<()> {
        self.err += text;
        Ok(())
    }
}

/// The snapshots of the peer's node, to every verb that waits for one: the peer's platform
/// gives each to [`Hub::publish`].
#[derive(Default)]
pub struct Hub {
    subs: Mutex<Vec<Sender<Snapshot>>>,
}

impl Hub {
    /// Gets each snapshot from now on, until the receiver is dropped.
    pub fn subscribe(&self) -> Receiver<Snapshot> {
        let (tx, rx) = mpsc::channel();
        self.subs.lock().expect("hub lock").push(tx);
        rx
    }

    /// Gets how many receivers are still held.
    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.subs.lock().expect("hub lock").len()
    }

    /// Gives a snapshot to every receiver still held.
    ///
    /// * `s` - The snapshot.
    pub fn publish(&self, s: &Snapshot) {
        self.subs
            .lock()
            .expect("hub lock")
            .retain(|tx| tx.send(s.clone()).is_ok());
    }
}

/// The peer, as a verb reaches it.
#[derive(Clone)]
pub struct Peer {
    /// The peer's node.
    pub rt: Arc<Runtime>,
    /// Its snapshots.
    pub hub: Arc<Hub>,
}

/// The exit code for a request done.
pub const DONE: u8 = 0;
/// The exit code for a request that failed.
pub const FAILED: u8 = 1;
/// The exit code for a request the command can't read.
pub const MISREAD: u8 = 2;

/// Does what a request asks on the peer's node, says what happened to `say`, and returns the
/// command's exit code: [`DONE`], [`FAILED`], or [`MISREAD`] for a time, days or length it
/// can't read. This is the command's way in: it acts in whatever group the peer is in.
///
/// * `peer` - The peer.
/// * `req` - The request.
/// * `say` - Where what happened goes: the command's output, or an MCP tool's answer.
pub fn run(peer: &Peer, req: Request, say: &mut dyn Sink) -> u8 {
    Verb {
        peer,
        say,
        asked: None,
    }
    .run(req)
}

/// Does what a request asks, as [`run`] does, for an asker who names the group, as an MCP
/// tool's address does. In a group the peer isn't in, the group is empty: `status` and `ping`
/// show no device, and anything else fails, changing nothing. The answer never says which group
/// the peer is in.
///
/// * `peer` - The peer.
/// * `group` - The group's name, as the asker gave it, in any case.
/// * `req` - The request.
/// * `say` - Where what happened goes: the command's output, or an MCP tool's answer.
pub fn run_in(peer: &Peer, group: &str, req: Request, say: &mut dyn Sink) -> u8 {
    let group = msg::group_name(group);
    let mut v = Verb {
        peer,
        say,
        asked: Some(&group),
    };
    if v.elsewhere() {
        return v.empty(req);
    }
    v.run(req)
}

/// One request being done.
struct Verb<'a> {
    peer: &'a Peer,
    say: &'a mut dyn Sink,
    /// The group the asker named, as the node keeps names; None for the command, which acts in
    /// the peer's own group.
    asked: Option<&'a str>,
}

impl Verb<'_> {
    fn run(&mut self, req: Request) -> u8 {
        match req {
            Request::Status => self.status(),
            Request::Ping => self.ping(),
            Request::Watch => self.watch(),
            Request::Group(name) => self.group(name),
            Request::Stop { device } => self.stop(device.as_deref()),
            Request::Forget(d) => self.forget(&d),
            Request::Alarm { time, days, name } => self.alarm(&time, days.as_deref(), &name),
            Request::Timer { length, name } => self.timer(&length, &name),
            Request::Change(c, target) => self.change(c, &target),
        }
    }

    /// Checks whether the asker named a group the peer isn't in.
    fn elsewhere(&self) -> bool {
        self.asked
            .is_some_and(|g| !msg::same_group(&self.peer.rt.snapshot().group, g))
    }

    /// Answers a request in a group the peer isn't in: an empty group, where nothing changes.
    fn empty(&mut self, req: Request) -> u8 {
        let g = self.asked.unwrap_or_default();
        match req {
            Request::Status | Request::Ping => {
                self.out(format!(
                    "{g}\n\nNo device: the peer isn't in {g}, and has heard from no device in it.\n"
                ));
                DONE
            }
            _ => self.err(format!("the peer isn't in {g}: nothing changed\n")),
        }
    }

    /// Does `f` on the peer's node and gets its result. For an asker who named a group, `f`
    /// runs only while the peer is still in it, so that a change can't land in the group the
    /// peer has just moved to. Gets `T`'s default, meaning nothing was done, if `f` didn't run
    /// or the node didn't answer.
    fn act<T: Default + Send + 'static>(
        &self,
        f: impl FnOnce(&mut Node, i64) -> T + Send + 'static,
    ) -> T {
        let asked = self.asked.map(str::to_string);
        self.peer
            .rt
            .ask(move |n, now| match asked {
                Some(g) if !msg::same_group(n.group(), &g) => T::default(),
                _ => f(n, now),
            })
            .unwrap_or_default()
    }

    /// Says why a change wasn't done: `why`, or that the peer has left the asker's group.
    fn not_done(&mut self, why: &str) -> u8 {
        match self.asked {
            Some(g) if self.elsewhere() => {
                self.err(format!("the peer isn't in {g}: nothing changed\n"))
            }
            _ => self.err(format!("{why}\n")),
        }
    }

    /// Gets what kaylee's own row says in the place of a route: where the asker is, as seen
    /// from the peer.
    fn here(&self) -> &'static str {
        if self.asked.is_some() {
            "this server"
        } else {
            "this machine"
        }
    }

    fn out(&mut self, text: String) {
        let _ = self.say.out(&text);
    }

    fn err(&mut self, text: String) -> u8 {
        let _ = self.say.err(&text);
        FAILED
    }

    /// Gets the group as the node shows it now.
    fn now(&self) -> Snapshot {
        seen(self.peer.rt.snapshot())
    }

    fn status(&mut self) -> u8 {
        let s = self.now();
        self.out(render(&s, now_ms(), self.here()));
        DONE
    }

    /// Asks every device to answer, waits for the answers, and shows the group.
    fn ping(&mut self) -> u8 {
        if !self.act(|n, now| {
            n.ping(now);
            true
        }) {
            return self.not_done("the peer sent no ping");
        }
        // A device that doesn't answer within PING_WAIT_MS shows as not heard.
        std::thread::sleep(Duration::from_millis(PING_WAIT_MS as u64 + 500));
        self.status()
    }

    /// Says one JSON line per change, until the reader goes: first the group as it is, then
    /// what changes.
    ///
    /// ```text
    /// {"at":1798400100000,"event":"device","id":"5pix9x","name":"Pixel 7 Pro","presence":"together"}
    /// {"at":1798400100000,"event":"alarm","id":"k7q","label":"Wake up","hour":6,"minutes":45,…}
    /// {"at":1798423500000,"event":"ring","device":"Pixel 7 Pro","kind":"alarm","label":"Wake up",…}
    /// {"at":1798423512000,"event":"quiet","device":"Pixel 7 Pro"}
    /// ```
    fn watch(&mut self) -> u8 {
        let rx = self.peer.hub.subscribe();
        let mut last: Option<Snapshot> = None;
        let mut next = Some(self.now());
        loop {
            if let Some(s) = next.take() {
                for line in events(last.as_ref(), &s, now_ms()) {
                    if self.say.out(&format!("{line}\n")).is_err() {
                        return DONE;
                    }
                }
                last = Some(s);
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(s) => next = Some(seen(s)),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return FAILED,
            }
            if self.say.gone() {
                return DONE;
            }
        }
    }

    /// Shows the group the peer is in; or, given `name`, moves the peer to that group.
    fn group(&mut self, name: Option<String>) -> u8 {
        // The group is read on the node, and moved there in the same call: the last snapshot
        // can lag a move just made.
        let Some(name) = name else {
            return match self.peer.rt.ask(|n, _| n.group().to_string()) {
                Some(was) => {
                    self.out(format!("{was}\n"));
                    DONE
                }
                None => self.err("the peer didn't answer\n".into()),
            };
        };
        // As the node keeps it.
        let wanted = msg::group_name(&name);
        if wanted.is_empty() {
            self.err("a group's name can't be empty\n".into());
            return MISREAD;
        }
        let asked = wanted.clone();
        let Some((was, now_in)) = self.peer.rt.ask(move |n, now| {
            let was = n.group().to_string();
            if was != asked {
                n.set_group(now, &asked);
            }
            (was, n.saved().group)
        }) else {
            return self.err("the peer didn't answer\n".into());
        };
        if wanted == was {
            self.out(format!("the peer is in {wanted} already\n"));
            return DONE;
        }
        if now_in != wanted {
            return self.err(format!("the peer is still in {was}\n"));
        }
        if msg::same_group(&was, &wanted) {
            self.out(format!(
                "the peer now names its group {wanted}: the same group\n"
            ));
        } else {
            self.out(format!("moved the peer from {was} to {wanted}\n"));
        }
        DONE
    }

    /// Sets an alarm, then says what it is now, which devices hold it, and what it was.
    fn alarm(&mut self, time: &str, days: Option<&str>, name: &str) -> u8 {
        let Some((h, mi)) = parse_time(time) else {
            self.err(format!(
                "not a time: {time:?} (for example 06:45, 6:45 am or 7pm)\n"
            ));
            return MISREAD;
        };
        if let Err(why) = check_name(name) {
            self.err(format!("{why}\n"));
            return MISREAD;
        }
        let (z, now) = (zone(), now_ms());
        let (dy, day) = match days.map(parse_days) {
            None => (None, None),
            Some(Some(Days::Once)) => (Some(ONCE), None),
            Some(Some(Days::On(bits))) => (Some(bits), None),
            Some(Some(Days::Today)) if z.at(z.day(now), h, mi) <= now => {
                self.err(format!("{h:02}:{mi:02} today has passed\n"));
                return MISREAD;
            }
            Some(Some(Days::Today)) => (Some(ONCE), Some(z.day(now))),
            Some(Some(Days::Tomorrow)) => (Some(ONCE), Some(z.day(now) + 1)),
            Some(None) => {
                self.err(format!(
                    "not days: {:?} (once, today, tomorrow, daily, weekdays, weekends, or days \
                     such as mon-fri or mon,wed,fri)\n",
                    days.unwrap_or_default()
                ));
                return MISREAD;
            }
        };
        let rx = self.peer.hub.subscribe();
        let name = name.trim().to_string();
        let Some((it, was)) =
            self.act(move |n, now| Some(n.make_alarm(now, (h, mi, dy), day, &name)))
        else {
            return self.not_done("the peer set no alarm");
        };
        let what = alarm_text(&it.l, it.h, it.mi, it.dy);
        let mut note = it
            .next_ring(now, z)
            .map(|r| format!("rings {}", when(z, now, r)))
            .unwrap_or_default();
        if let Some(w) = was {
            let before = alarm_text(&w.l, w.h, w.mi, w.dy);
            if before != what {
                note += &format!(" (was {before})");
            }
        }
        self.report(&rx, &it.id, &what, "set", &note)
    }

    /// Starts a timer, then says what it is, which devices run it, and what it was.
    fn timer(&mut self, length: &str, name: &str) -> u8 {
        let Some(secs) = parse_length(length) else {
            self.err(format!(
                "not a length: {length:?} (for example 10m, 90s, 1h30m, 10 min or 25:00)\n"
            ));
            return MISREAD;
        };
        if let Err(why) = check_name(name) {
            self.err(format!("{why}\n"));
            return MISREAD;
        }
        let rx = self.peer.hub.subscribe();
        let name = name.trim().to_string();
        let Some((t, was)) = self.act(move |n, now| Some(n.make_timer(now, secs, &name))) else {
            return self.not_done("the peer started no timer");
        };
        let what = timer_text(&t.l, t.n);
        let mut note = format!("rings {}", when(zone(), now_ms(), t.e));
        if let Some(w) = was {
            let left = if w.paused() { w.p } else { w.e - now_ms() };
            note += &format!(
                " (started again: it was {} with {} left)",
                span(i64::from(w.n) * 1000),
                span(left)
            );
        }
        self.report(&rx, &t.id, &what, "started", &note)
    }

    /// Arms, disarms or deletes an alarm, or pauses, resumes or ends a timer.
    fn change(&mut self, c: Change, target: &Target) -> u8 {
        let found = if c.of_timer() {
            self.find_timer(target)
        } else {
            self.find_alarm(target)
        };
        let (key, what) = match found {
            Ok(found) => found,
            Err((why, code)) => {
                self.err(format!("{why}\n"));
                return code;
            }
        };
        let rx = self.peer.hub.subscribe();
        let target = key.clone();
        // The devices that hold an alarm before it is disarmed or deleted, which answer it.
        let done = self.act(move |n, now| {
            let held = n.holders_of(&target);
            let done = match c {
                Change::On => n.set_alarm(now, &target, true, false),
                Change::Off => n.set_alarm(now, &target, false, false),
                Change::Delete => n.set_alarm(now, &target, false, true),
                Change::Pause => n.set_timer(now, &target, TimerChange::Pause),
                Change::Resume => n.set_timer(now, &target, TimerChange::Resume),
                Change::Cancel => n.set_timer(now, &target, TimerChange::End),
            };
            done.then_some(held)
        });
        let Some(held) = done else {
            let state = match c {
                Change::On => "armed",
                Change::Off => "disarmed",
                Change::Delete => "deleted",
                Change::Pause => "paused",
                Change::Resume => "running",
                Change::Cancel => "ended",
            };
            return self.not_done(&format!("{what}: it is {state} already"));
        };
        match c {
            Change::On => self.report(&rx, &key, &what, "set", ""),
            Change::Pause => self.report(&rx, &key, &what, "paused", ""),
            Change::Resume => self.report(&rx, &key, &what, "running", ""),
            Change::Off => self.let_go(&rx, &key, &what, "disarmed", &held),
            Change::Delete => self.let_go(&rx, &key, &what, "deleted", &held),
            Change::Cancel => {
                // Gone from the list: the devices end their copies as they hear of it.
                std::thread::sleep(Duration::from_millis(1_500));
                self.out(format!("{what}: cancelled\n"));
                DONE
            }
        }
    }

    /// Gets the key of the alarm a target names, and how it reads; Err with what to say, and
    /// the exit code, if there is none.
    fn find_alarm(&self, t: &Target) -> Result<(String, String), (String, u8)> {
        let at = match t.at.as_deref().filter(|a| !a.trim().is_empty()) {
            Some(a) => match parse_time(a) {
                Some(hm) => Some(hm),
                None => return Err((format!("not a time: {a:?} (for example 06:45)"), MISREAD)),
            },
            None => None,
        };
        let name = t.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let key = match (name, at) {
            (Some(n), _) => items::alarm_key(n, 0, 0),
            (None, Some((h, mi))) => items::alarm_key("", h, mi),
            (None, None) => {
                return Err((
                    format!(
                        "which alarm? Give its name, or for one with no name its time{}",
                        self.alarm_list()
                    ),
                    MISREAD,
                ));
            }
        };
        let k = key.clone();
        let it = self.peer.rt.ask(move |n, _| n.alarm(&k).cloned()).flatten();
        let Some(it) = it else {
            let s = self.now();
            let mut why = match (name, at) {
                (Some(n), _) => format!("no alarm named {n:?}"),
                (None, Some((h, mi))) => {
                    let named: Vec<String> = s
                        .items
                        .iter()
                        .filter(|i| !i.snooze && (i.hour, i.minutes) == (h, mi))
                        .map(|i| format!("{:?}", i.label))
                        .collect();
                    if named.is_empty() {
                        format!("no alarm at {h:02}:{mi:02}")
                    } else {
                        format!(
                            "no alarm with no name at {h:02}:{mi:02}; {} at {h:02}:{mi:02}: give its name",
                            named.join(", ")
                        )
                    }
                }
                (None, None) => unreachable!("a target was given"),
            };
            if let Some(n) = name
                && s.timers
                    .iter()
                    .any(|t| msg::name_of(&t.label) == msg::name_of(n))
            {
                why += &format!("; {n:?} is a timer");
            }
            return Err((why + &self.alarm_list(), FAILED));
        };
        if let (Some(_), Some((h, mi))) = (name, at)
            && (it.h, it.mi) != (h, mi)
            && t.at != t.name
        {
            return Err((
                format!(
                    "{} is at {:02}:{:02}, not {h:02}:{mi:02}: give only its name",
                    alarm_text(&it.l, it.h, it.mi, it.dy),
                    it.h,
                    it.mi
                ),
                FAILED,
            ));
        }
        Ok((key, alarm_text(&it.l, it.h, it.mi, it.dy)))
    }

    /// Gets the key of the timer a target names, and how it reads; Err with what to say, and
    /// the exit code, if there is none. With no name and no length, the only timer.
    fn find_timer(&self, t: &Target) -> Result<(String, String), (String, u8)> {
        let secs = match t.at.as_deref().filter(|a| !a.trim().is_empty()) {
            Some(a) => match parse_length(a) {
                Some(secs) => Some(secs),
                None => {
                    return Err((format!("not a length: {a:?} (for example 10m)"), MISREAD));
                }
            },
            None => None,
        };
        let name = t.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let s = self.now();
        let key = match (name, secs) {
            (Some(n), _) => timers::timer_key(n, 0),
            (None, Some(secs)) => timers::timer_key("", secs),
            (None, None) => match &s.timers[..] {
                [only] => only.id.clone(),
                [] => return Err(("no timer runs or is paused".into(), FAILED)),
                _ => {
                    return Err((
                        format!(
                            "which timer? Give its name, or for one with no name its length{}",
                            self.timer_list()
                        ),
                        MISREAD,
                    ));
                }
            },
        };
        let k = key.clone();
        let tm = self.peer.rt.ask(move |n, _| n.timer(&k).cloned()).flatten();
        let Some(tm) = tm else {
            let mut why = match (name, secs) {
                (Some(n), _) => format!("no timer named {n:?}"),
                (None, Some(secs)) => {
                    format!("no timer with no name of {}", span(i64::from(secs) * 1000))
                }
                (None, None) => "no timer".into(),
            };
            if let Some(n) = name
                && s.items
                    .iter()
                    .any(|i| msg::name_of(&i.label) == msg::name_of(n))
            {
                why += &format!("; {n:?} is an alarm");
            }
            return Err((why + &self.timer_list(), FAILED));
        };
        Ok((key, timer_text(&tm.l, tm.n)))
    }

    /// Gets the alarms there are, as an error lists them: "; alarms: ..." or "; there are no
    /// alarms".
    fn alarm_list(&self) -> String {
        let s = self.now();
        let all: Vec<String> = s
            .items
            .iter()
            .filter(|i| !i.snooze)
            .map(|i| alarm_text(&i.label, i.hour, i.minutes, i.days))
            .collect();
        if all.is_empty() {
            "; there are no alarms".into()
        } else {
            format!("; the alarms: {}", all.join(", "))
        }
    }

    /// Gets the timers there are, as an error lists them.
    fn timer_list(&self) -> String {
        let s = self.now();
        let all: Vec<String> = s
            .timers
            .iter()
            .map(|t| timer_text(&t.label, t.length))
            .collect();
        if all.is_empty() {
            "; there are no timers".into()
        } else {
            format!("; the timers: {}", all.join(", "))
        }
    }

    /// Waits up to [`ANSWER_MS`] for each device in `held` to say what its Clock did with an
    /// alarm just disarmed or deleted, then says so ([`let_go_text`]).
    fn let_go(
        &mut self,
        rx: &Receiver<Snapshot>,
        id: &str,
        what: &str,
        done: &str,
        held: &[String],
    ) -> u8 {
        let read = |v: &Self| {
            let (id, held) = (id.to_string(), held.to_vec());
            v.act(move |n, _| n.letting_go(&id, &held))
        };
        let start = Instant::now();
        let limit = Duration::from_millis(ANSWER_MS);
        let mut states = read(self);
        while states.iter().any(|(_, l)| *l == LetGo::Unconfirmed) {
            let Some(left) = limit.checked_sub(start.elapsed()) else {
                break;
            };
            if rx.recv_timeout(left).is_err() {
                break;
            }
            states = read(self);
        }
        let text = let_go_text(zone(), now_ms(), what, done, &states);
        self.out(format!("{text}\n"));
        DONE
    }

    /// Waits up to [`ANSWER_MS`] for every device sharing an alarm or timer to say what its
    /// Clock did, then says so: `alarm "Pills" 08:00 daily: set on Pixel 7 Pro; no answer yet
    /// from Tab S9; rings 08:00 tomorrow`.
    ///
    /// * `id` - Its key.
    /// * `what` - How it reads.
    /// * `done` - What was done, as "set".
    /// * `note` - What to say after, if anything.
    fn report(
        &mut self,
        rx: &Receiver<Snapshot>,
        id: &str,
        what: &str,
        done: &str,
        note: &str,
    ) -> u8 {
        let start = Instant::now();
        let mut last: Option<Vec<HolderView>> = None;
        let limit = Duration::from_millis(ANSWER_MS);
        while let Some(left) = limit.checked_sub(start.elapsed()) {
            let Ok(s) = rx.recv_timeout(left) else { break };
            let holders = s
                .items
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.holders.clone())
                .or_else(|| {
                    s.timers
                        .iter()
                        .find(|t| t.id == id)
                        .map(|t| t.holders.clone())
                });
            if let Some(h) = holders {
                // With no device of the group to hold it, none will answer.
                let settled = h.iter().all(|h| !matches!(h.holding, Holding::Unconfirmed));
                last = Some(h);
                if settled {
                    break;
                }
            }
        }
        let Some(holders) = last else {
            return self.err(format!(
                "{what}: {done}, but the peer hasn't shown it yet\n"
            ));
        };
        let (line, code) = held_text(zone(), now_ms(), what, done, &holders, note);
        self.out(format!("{line}\n"));
        code
    }

    /// Stops every ring on the devices together, or on one device, and says what still rings.
    fn stop(&mut self, device: Option<&str>) -> u8 {
        let before = self.now();
        let target = match device {
            Some(d) => match device_named(&before, d) {
                Ok(v) => Some(v.clone()),
                Err(why) => return self.err(format!("{why}\n")),
            },
            None => None,
        };
        let rx = self.peer.hub.subscribe();
        let id = target.as_ref().map(|v| v.id.clone());
        let sent = self.act(move |n, now| {
            match id {
                Some(id) => n.stop_device(now, &id),
                None => n.stop_all(now),
            }
            true
        });
        if !sent {
            return self.not_done("the peer sent no stop");
        }
        // Clock takes under half a second to quiet a ring; the peer checks at 5 s.
        let after = settle(
            &rx,
            Duration::from_millis(5_600),
            Duration::from_millis(6_500),
        )
        .unwrap_or(before.clone());
        let watched: Vec<&DeviceView> = match &target {
            Some(v) => after.devices.iter().filter(|d| d.id == v.id).collect(),
            None => after
                .devices
                .iter()
                .filter(|d| d.presence == Presence::Together)
                .collect(),
        };
        let still: Vec<&str> = watched
            .iter()
            .filter(|d| !d.rings.is_empty())
            .map(|d| d.name.as_str())
            .collect();
        let mut text: String = after.banners.iter().map(|b| format!("{b}\n")).collect();
        let code = if still.is_empty() {
            let was: Vec<&str> = before
                .devices
                .iter()
                .filter(|d| !d.rings.is_empty())
                .map(|d| d.name.as_str())
                .collect();
            if was.is_empty() {
                text += "Stop sent; nothing was ringing.\n";
            } else {
                text += &format!("Quiet now: {}.\n", was.join(", "));
            }
            DONE
        } else {
            text += &format!("Still ringing: {}.\n", still.join(", "));
            FAILED
        };
        self.out(text);
        code
    }

    /// Forgets a device on every device in the group, for one gone for good, such as a phone
    /// reset or an app reinstalled under a new id. The devices that hold its alarms as their
    /// own in Clock take them over; a device still about joins again.
    fn forget(&mut self, device: &str) -> u8 {
        let before = self.now();
        let v = match device_named(&before, device) {
            Ok(v) => v.clone(),
            Err(why) => return self.err(format!("{why}\n")),
        };
        let rx = self.peer.hub.subscribe();
        let id = v.id.clone();
        let forgot = self.peer.rt.ask(move |n, now| n.forget(now, &id));
        if forgot != Some(true) {
            return self.err(format!(
                "{} ({}) is the peer itself: it can't forget itself\n",
                v.name, v.id
            ));
        }
        let after = settle(&rx, Duration::from_millis(400), Duration::from_secs(3))
            .unwrap_or_else(|| self.now());
        if after.devices.iter().any(|d| d.id == v.id) {
            self.err(format!("{} ({}) said hello again\n", v.name, v.id))
        } else {
            self.out(format!(
                "Forgot {} ({}) in {}.\n",
                v.name, v.id, after.group
            ));
            DONE
        }
    }
}

/// Gets the group as a verb shows it: the peer's own row among the others, and together, since
/// the asker reaches the group through the peer. [`render`] still finds that row by its id.
fn seen(mut s: Snapshot) -> Snapshot {
    for d in s.devices.iter_mut().filter(|d| d.is_me) {
        d.is_me = false;
        d.presence = Presence::Together;
    }
    let rank = |p: Presence| match p {
        Presence::Together => 0,
        Presence::Apart => 1,
        Presence::NotHeard => 2,
    };
    s.devices
        .sort_by(|a, b| (rank(a.presence), &a.name).cmp(&(rank(b.presence), &b.name)));
    s
}

/// Waits for the snapshot that settles within `settle` of the last change, or gives up after
/// `limit`. Returns the latest snapshot, if any came.
fn settle(rx: &Receiver<Snapshot>, settle: Duration, limit: Duration) -> Option<Snapshot> {
    let start = Instant::now();
    let mut last: Option<Snapshot> = None;
    loop {
        let left = limit.saturating_sub(start.elapsed());
        let wait = if last.is_some() {
            settle.min(left)
        } else {
            left
        };
        match rx.recv_timeout(wait) {
            Ok(s) => last = Some(seen(s)),
            Err(_) => return last,
        }
    }
}

/// Gets the device the group knows by this id, or else by this name, if only one has it.
///
/// * `s` - The group, as the snapshot shows it.
/// * `d` - The device's id, or its name in any case.
pub fn device_named<'a>(s: &'a Snapshot, d: &str) -> Result<&'a DeviceView, String> {
    if let Some(v) = s.devices.iter().find(|v| v.id == d) {
        return Ok(v);
    }
    let named: Vec<&DeviceView> = s
        .devices
        .iter()
        .filter(|v| v.name.eq_ignore_ascii_case(d))
        .collect();
    match named[..] {
        [v] => Ok(v),
        [] => Err(format!("no device {d:?} in {}", s.group)),
        _ => {
            let ids: Vec<&str> = named.iter().map(|v| v.id.as_str()).collect();
            Err(format!(
                "{} devices are named {d:?}: give one of their ids, {}",
                named.len(),
                ids.join(", ")
            ))
        }
    }
}

/// Gets an hour and minute from a time as people write it: "06:45", "6:45", "6:45:00",
/// "6:45 am", "6:45pm" or "7 am". A time with am or pm has its hour from 1 to 12.
///
/// * `s` - The time, as typed.
pub fn parse_time(s: &str) -> Option<(u8, u8)> {
    let t = s
        .trim()
        .to_ascii_lowercase()
        .replace("a.m.", "am")
        .replace("p.m.", "pm");
    let (hm, pm) = match (t.strip_suffix("am"), t.strip_suffix("pm")) {
        (Some(hm), _) => (hm.trim_end(), Some(false)),
        (_, Some(hm)) => (hm.trim_end(), Some(true)),
        _ => (t.as_str(), None),
    };
    let number = |p: &str, most: usize| -> Option<u8> {
        let ok = (1..=most).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| p.parse().ok()).flatten()
    };
    let mut parts = hm.split(':');
    let h = number(parts.next()?, 2)?;
    let mi = match parts.next() {
        Some(m) if m.len() == 2 => number(m, 2)?,
        Some(_) => return None,
        None if pm.is_some() => 0,
        None => return None,
    };
    if let Some(sec) = parts.next()
        && (sec.len() != 2 || number(sec, 2)? != 0)
    {
        return None;
    }
    if parts.next().is_some() {
        return None;
    }
    let h = match pm {
        None => h,
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(pm) => h % 12 + if pm { 12 } else { 0 },
    };
    (h < 24 && mi < 60).then_some((h, mi))
}

/// When an alarm rings, as a person gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Days {
    /// One time: the next time the clock reads its time.
    Once,
    /// One time, today.
    Today,
    /// One time, tomorrow.
    Tomorrow,
    /// On these days, bit 0 Monday.
    On(u8),
}

/// Gets when an alarm rings from what a person wrote: "once", "today", "tomorrow", "daily",
/// "weekdays", "weekends", or day names and ranges such as "mon-fri", "mon to fri",
/// "mon,wed,fri" or "tuesdays and thursdays".
///
/// * `s` - The days, as typed.
pub fn parse_days(s: &str) -> Option<Days> {
    const NAMES: [&str; 7] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let t = s.trim().to_ascii_lowercase();
    match t.as_str() {
        "once" | "one time" | "no repeat" => return Some(Days::Once),
        "today" | "tonight" => return Some(Days::Today),
        "tomorrow" => return Some(Days::Tomorrow),
        "daily" | "every day" | "everyday" => return Some(Days::On(0x7f)),
        "weekdays" | "weekday" | "every weekday" => return Some(Days::On(0x1f)),
        "weekends" | "weekend" | "every weekend" => return Some(Days::On(0x60)),
        _ => {}
    }
    let day = |w: &str| {
        let w = w.strip_suffix('s').filter(|w| w.len() >= 3).unwrap_or(w);
        NAMES.iter().position(|d| w.len() >= 3 && d.starts_with(w))
    };
    let t = t
        .replace(" to ", "-")
        .replace(" through ", "-")
        .replace(" and ", ",")
        .replace('&', ",");
    let mut bits = 0u8;
    for part in t
        .split([',', ' '])
        .filter(|p| !p.is_empty() && *p != "every")
    {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (day(a)?, day(b)?);
                let mut d = a;
                loop {
                    bits |= 1 << d;
                    if d == b {
                        break;
                    }
                    d = (d + 1) % 7;
                }
            }
            None => bits |= 1 << day(part)?,
        }
    }
    (bits != 0).then_some(Days::On(bits))
}

/// Gets a length in seconds from what a person wrote: "10m", "90s", "1h30m", "10 min",
/// "1 hour 30 minutes", "25:00" (minutes and seconds) or "1:30:00"; at most 24 hours.
///
/// * `s` - The length, as typed.
pub fn parse_length(s: &str) -> Option<u32> {
    let s = s.trim().to_ascii_lowercase();
    let secs: u64 = if s.contains(':') {
        let parts: Vec<u64> = s
            .split(':')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        match parts[..] {
            [m, sec] if sec < 60 => m * 60 + sec,
            [h, m, sec] if m < 60 && sec < 60 => h * 3600 + m * 60 + sec,
            _ => return None,
        }
    } else {
        // Numbers and units, in turn: "1", "hour", "30", "minutes".
        let mut words: Vec<String> = Vec::new();
        for c in s.replace(" and ", " ").chars() {
            let digit = c.is_ascii_digit();
            match words.last_mut() {
                _ if c == ' ' => words.push(String::new()),
                Some(w) if !w.is_empty() && w.as_bytes()[0].is_ascii_digit() == digit => w.push(c),
                _ => words.push(c.to_string()),
            }
        }
        words.retain(|w| !w.is_empty());
        if words.is_empty() || words.len() % 2 != 0 {
            return None;
        }
        let mut total = 0u64;
        for pair in words.chunks(2) {
            let n: u64 = pair[0].parse().ok()?;
            let per = match pair[1].as_str() {
                "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
                "m" | "min" | "mins" | "minute" | "minutes" => 60,
                "s" | "sec" | "secs" | "second" | "seconds" => 1,
                _ => return None,
            };
            total = total.checked_add(n.checked_mul(per)?)?;
        }
        total
    };
    (1..=86_400).contains(&secs).then_some(secs as u32)
}

/// Checks a name given for an alarm or timer: Err, saying why, for one that can't be told from
/// a time, a length or days, or that Clock's copies can't carry.
///
/// * `name` - The name; empty for none.
pub fn check_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.chars().count() > msg::MAX_LABEL {
        return Err(format!("a name has at most {} characters", msg::MAX_LABEL));
    }
    if n.contains(items::TAG.trim_start()) {
        return Err(format!(
            "a name can't have {:?} in it",
            items::TAG.trim_start()
        ));
    }
    let days = matches!(
        parse_days(n),
        Some(Days::Once | Days::Today | Days::Tomorrow)
    );
    if !n.is_empty() && (parse_time(n).is_some() || parse_length(n).is_some() || days) {
        return Err(format!(
            "{n:?} is a time, a length or days, not a name: give it as that, and the name apart, \
             or no name"
        ));
    }
    Ok(())
}

/// Gets how an alarm reads in what the command says: `alarm "Pills" 08:00 daily`, or for one
/// with no name `alarm 07:00 weekdays`.
pub fn alarm_text(name: &str, h: u8, mi: u8, dy: u8) -> String {
    let name = if name.trim().is_empty() {
        String::new()
    } else {
        format!("{name:?} ")
    };
    format!("alarm {name}{h:02}:{mi:02} {}", days(dy))
}

/// Gets how a timer reads in what the command says: `timer "Pasta" 10 min`, or for one with no
/// name `timer 10 min`.
pub fn timer_text(name: &str, secs: u32) -> String {
    let name = if name.trim().is_empty() {
        String::new()
    } else {
        format!("{name:?} ")
    };
    format!("timer {name}{}", span(i64::from(secs) * 1000))
}

/// Gets a length of time as a person says it: "45 s", "10 min", "6 min 12 s", "1 h 30 min".
///
/// * `ms` - The length, in milliseconds: rounded up to the second.
pub fn span(ms: i64) -> String {
    let s = (ms.max(0) + 999) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    let parts: Vec<String> = [(h, "h"), (m, "min"), (s, "s")]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect();
    if parts.is_empty() {
        "0 s".into()
    } else {
        parts.join(" ")
    }
}

/// Gets what changed from one snapshot to the next, as JSON lines; everything, without one
/// before.
fn events(before: Option<&Snapshot>, s: &Snapshot, at: i64) -> Vec<String> {
    let mut out = Vec::new();
    let mut ev = |kind: &str, mut v: serde_json::Value| {
        v["at"] = json!(at);
        v["event"] = json!(kind);
        out.push(v.to_string());
    };
    let old_dev = |id: &str| before.and_then(|b| b.devices.iter().find(|d| d.id == id));
    for d in &s.devices {
        let was = old_dev(&d.id);
        if was.is_none_or(|w| presence(w) != presence(d)) {
            ev(
                "device",
                json!({"id": d.id, "name": d.name, "presence": presence(d)}),
            );
        }
        let rang = |r: &alarm_sync_core::node::RingView| {
            was.is_some_and(|w| {
                w.rings
                    .iter()
                    .any(|x| x.started == r.started && x.label == r.label)
            })
        };
        for r in d.rings.iter().filter(|r| !rang(r)) {
            ev(
                "ring",
                json!({"device": d.name, "kind": kind(r.kind), "label": r.label,
                       "started": r.started}),
            );
        }
        if d.rings.is_empty() && was.is_some_and(|w| !w.rings.is_empty()) {
            ev("quiet", json!({"device": d.name}));
        }
    }
    let holders = |hs: &[HolderView]| -> serde_json::Value {
        hs.iter()
            .map(|h| (h.name.clone(), json!(holding(&h.holding))))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    for it in &s.items {
        if before.is_none_or(|b| !b.items.contains(it)) {
            ev(
                "alarm",
                json!({"name": it.label, "hour": it.hour, "minutes": it.minutes,
                       "days": days(it.days), "next": it.next, "snooze": it.snooze,
                       "holders": holders(&it.holders)}),
            );
        }
    }
    for t in &s.timers {
        if before.is_none_or(|b| !b.timers.contains(t)) {
            ev(
                "timer",
                json!({"name": t.label, "length": t.length, "end": t.end, "left": t.left,
                       "holders": holders(&t.holders)}),
            );
        }
    }
    if let Some(b) = before {
        for it in b
            .items
            .iter()
            .filter(|i| !s.items.iter().any(|x| x.id == i.id))
        {
            ev(
                "alarm_gone",
                json!({"name": it.label, "hour": it.hour, "minutes": it.minutes,
                       "snooze": it.snooze}),
            );
        }
        for t in b
            .timers
            .iter()
            .filter(|t| !s.timers.iter().any(|x| x.id == t.id))
        {
            ev("timer_gone", json!({"name": t.label, "length": t.length}));
        }
    }
    for text in s
        .banners
        .iter()
        .filter(|t| before.is_none_or(|b| !b.banners.contains(t)))
    {
        ev("banner", json!({"text": text}));
    }
    out
}

fn kind(k: RingKind) -> &'static str {
    match k {
        RingKind::Alarm => "alarm",
        RingKind::Timer => "timer",
    }
}

/// Gets what the devices sharing an alarm or timer did with a change, and the exit status:
/// DONE once a device holds it, or while its copies are due later; FAILED otherwise. For
/// example `alarm "Pills" 08:00 daily: set on Pixel 7 Pro; no answer yet from Tab S9; rings
/// 08:00 tomorrow`.
///
/// * `what` - How it reads.
/// * `done` - What was done, as "set".
/// * `holders` - The devices sharing it, as the peer last showed them.
/// * `note` - What to say after, if anything.
fn held_text(
    zone: &Zone,
    now: i64,
    what: &str,
    done: &str,
    holders: &[HolderView],
    note: &str,
) -> (String, u8) {
    let names = |want: fn(&Holding) -> bool| -> Vec<&str> {
        holders
            .iter()
            .filter(|h| want(&h.holding))
            .map(|h| h.name.as_str())
            .collect()
    };
    let on = names(|h| matches!(h, Holding::Holds));
    let waiting = names(|h| matches!(h, Holding::Unconfirmed));
    let apart = names(|h| matches!(h, Holding::NotShared));
    let not = names(|h| matches!(h, Holding::Not { .. }));
    let later = names(|h| matches!(h, Holding::Later { .. }));
    let mut line = match (on.is_empty(), later.is_empty()) {
        (false, _) => format!("{what}: {done} on {}", on.join(", ")),
        (true, false) => format!("{what}: {done}"),
        (true, true) => format!("{what}: {done}, but on no device yet"),
    };
    let from = holders.iter().find_map(|h| match h.holding {
        Holding::Later { from } => Some(from),
        _ => None,
    });
    if let Some(from) = from {
        line += &format!(
            "; on {} from {}, a day before it rings",
            later.join(", "),
            when(zone, now, from)
        );
    }
    if !waiting.is_empty() {
        line += &format!("; no answer yet from {}", waiting.join(", "));
    }
    if !not.is_empty() {
        line += &format!("; Clock didn't take it on {}", not.join(", "));
    }
    if !apart.is_empty() {
        line += &format!(
            "; not shared with {} (apart, or syncing off)",
            apart.join(", ")
        );
    }
    if !note.is_empty() {
        line += &format!("; {note}");
    }
    let code = if on.is_empty() && later.is_empty() {
        FAILED
    } else {
        DONE
    };
    (line, code)
}

fn holding(h: &Holding) -> &'static str {
    match h {
        Holding::Holds => "holds",
        Holding::Unconfirmed => "unconfirmed",
        Holding::NotShared => "not shared",
        Holding::Not { .. } => "not",
        Holding::Later { .. } => "later",
    }
}

/// Gets days given as bits as text: "once", "daily" or "mon,tue,fri".
///
/// * `bits` - The days, bit 0 Monday; 0 for once.
pub fn days(bits: u8) -> String {
    const NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    match bits {
        ONCE => "once".into(),
        0x7f => "daily".into(),
        _ => (0..7)
            .filter(|d| bits & (1 << d) != 0)
            .map(|d| NAMES[d])
            .collect::<Vec<_>>()
            .join(","),
    }
}

/// Gets a one-line summary of the group: who is together, apart or not heard, and what rings.
///
/// * `s` - The group, as the snapshot shows it.
pub fn summary(s: &Snapshot) -> String {
    let mut parts = vec![format!(
        "{}{}",
        s.group,
        if s.sync_on { "" } else { " (syncing off)" }
    )];
    for d in &s.devices {
        let mut p = format!("{}: {}", d.name, presence(d));
        if !d.rings.is_empty() {
            p += &format!(", ringing {}", d.rings.len());
        }
        parts.push(p);
    }
    parts.extend(s.banners.iter().cloned());
    parts.join(" | ")
}

fn presence(d: &DeviceView) -> &'static str {
    match (d.is_me, d.presence, d.sync_off) {
        (true, _, _) => "this device",
        (_, _, true) => "syncing off",
        (_, Presence::Together, _) => "together",
        (_, Presence::Apart, _) => "apart",
        (_, Presence::NotHeard, _) => "not heard",
    }
}

/// Renders the group for a person to read, much as the app's screen shows it.
///
/// * `here` - What the peer's own row says in the place of a route, for example
///   "this machine".
fn render(s: &Snapshot, now: i64, here: &str) -> String {
    let pinged = if s.pinged == 0 {
        "not pinged yet".to_string()
    } else {
        format!("pinged {}, {}", clock(s.pinged), ago(now - s.pinged))
    };
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let today = DAYS[items::weekday(zone().day(now)) as usize];
    let mut out = format!(
        "{}  ·  syncing {}  ·  {pinged}\nNow {} {today}\n\n",
        s.group,
        if s.sync_on { "on" } else { "off" },
        &clock(now)[..5]
    );
    let w = s
        .devices
        .iter()
        .map(|d| d.name.chars().count())
        .max()
        .unwrap_or(0);
    for d in &s.devices {
        // When the peer last heard each device, and when directly (over Wi-Fi, not
        // Tailscale), rather than the route.
        let when = if d.id == s.me {
            here.to_string()
        } else if d.last_heard == 0 {
            String::new()
        } else if d.heard_directly == 0 {
            format!("heard {}", ago(now - d.last_heard))
        } else {
            format!(
                "heard {}, directly {}",
                ago(now - d.last_heard),
                ago(now - d.heard_directly)
            )
        };
        out += &format!("  {:<w$}  {:<11}  {}\n", d.name, presence(d), when);
        for r in &d.rings {
            let label = if r.label.is_empty() {
                String::new()
            } else {
                format!(" \"{}\"", r.label)
            };
            out += &format!(
                "  {:<w$}  RINGING {}{label} since {}\n",
                "",
                kind(r.kind),
                clock(r.started)
            );
        }
    }
    if !s.items.is_empty() {
        out += "\nAlarms:\n";
        for it in &s.items {
            let (what, next) = if it.snooze {
                (
                    format!("snoozed until {:02}:{:02}", it.hour, it.minutes),
                    String::new(),
                )
            } else {
                (
                    format!("{:02}:{:02} {}", it.hour, it.minutes, days(it.days)),
                    format!("next {}", when(zone(), now, it.next)),
                )
            };
            out += &shared_line(&it.label, &what, &next, &it.holders);
        }
    }
    if !s.timers.is_empty() {
        out += "\nTimers:\n";
        for t in &s.timers {
            let state = if t.end == 0 {
                format!("paused, {} left", span(t.left))
            } else if t.end <= now {
                "ringing".to_string()
            } else {
                format!("{} left, rings {}", span(t.end - now), &clock(t.end)[..5])
            };
            out += &shared_line(
                &t.label,
                &span(i64::from(t.length) * 1000),
                &state,
                &t.holders,
            );
        }
    }
    for b in &s.banners {
        out += &format!("\n  ! {b}\n");
    }
    if !s.blocked.is_empty() {
        out += "\nBlocked:\n";
        for b in &s.blocked {
            out += &format!("  {} (by {})\n", b.name, b.by);
        }
    }
    out
}

/// Gets one alarm or timer as `status` lists it: its name, what it is, where it stands, and
/// which devices hold it, for example
/// `  "Pills"  08:00 daily  ·  next 08:00 tomorrow  ·  on Pixel 7 Pro ✓, Tab S9 ✓`.
fn shared_line(name: &str, what: &str, state: &str, holders: &[HolderView]) -> String {
    let name = if name.trim().is_empty() {
        "(no name)".to_string()
    } else {
        format!("{name:?}")
    };
    let held: Vec<String> = holders
        .iter()
        .map(|h| match &h.holding {
            Holding::Holds => format!("on {} ✓", h.name),
            Holding::Unconfirmed => format!("on {}?", h.name),
            Holding::NotShared => format!("not shared with {}", h.name),
            Holding::Not { .. } => format!("not on {}", h.name),
            Holding::Later { from } => {
                format!("on {} from {}", h.name, when(zone(), now_ms(), *from))
            }
        })
        .collect();
    let mut line = format!("  {name}  {what}");
    for part in [state.to_string(), held.join(", ")] {
        if !part.is_empty() {
            line += &format!("  ·  {part}");
        }
    }
    line + "\n"
}

/// Gets the local time of a time in milliseconds since 1970 as the command says it, from `now`:
/// "15:45" today, "15:45 tomorrow", "15:45 Wed" within the week, or "15:45 in 9 days".
fn when(zone: &Zone, now: i64, ms: i64) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let lm = zone.local_min(ms);
    let day = lm.div_euclid(1_440);
    let ahead = day - zone.local_min(now).div_euclid(1_440);
    let hm = format!("{:02}:{:02}", lm.rem_euclid(1_440) / 60, lm.rem_euclid(60));
    match ahead {
        ..=0 => hm,
        1 => format!("{hm} tomorrow"),
        2..=6 => format!("{hm} {}", NAMES[items::weekday(day) as usize]),
        _ => format!("{hm} in {ahead} days"),
    }
}

/// Gets what the command says after disarming or deleting an alarm, from what each device that
/// held it said since, for example `alarm "Pills" 08:00 daily: deleted; still armed in Clock on
/// Pixel 7 Pro, Tab S9 until 15:45 tomorrow (17:30 at the latest), or until Clock is opened
/// there`.
///
/// * `what` - How the alarm reads ([`alarm_text`]).
/// * `done` - What was done: "disarmed" or "deleted".
/// * `states` - Each device's name and what its Clock did, from [`Node::letting_go`].
fn let_go_text(
    zone: &Zone,
    now: i64,
    what: &str,
    done: &str,
    states: &[(String, LetGo)],
) -> String {
    let names = |want: &dyn Fn(&LetGo) -> bool| -> String {
        let n: Vec<&str> = states
            .iter()
            .filter(|(_, l)| want(l))
            .map(|(name, _)| name.as_str())
            .collect();
        n.join(", ")
    };
    let mut parts = vec![format!("{what}: {done}")];
    let mut part = |text: String, names: String| {
        if !names.is_empty() {
            parts.push(text.replace("{}", &names));
        }
    };
    part(
        "taken out of Clock on {}".into(),
        names(&|l| *l == LetGo::Gone),
    );
    part("switched off on {}".into(), names(&|l| *l == LetGo::Off));
    let mut rings: Vec<i64> = states
        .iter()
        .filter_map(|(_, l)| match l {
            LetGo::Goes(Goes::Before(r)) => Some(*r),
            _ => None,
        })
        .collect();
    rings.sort();
    rings.dedup();
    for r in rings {
        let (first, latest) = (r - UPCOMING_MS, r - LAST_RESORT_MS);
        let until = if first > now {
            // The latest time on the same day as the first goes without its day again.
            let day = |ms: i64| zone.local_min(ms).div_euclid(1_440);
            let from = if day(first) == day(latest) {
                latest
            } else {
                now
            };
            format!(
                "{} ({} at the latest)",
                when(zone, now, first),
                when(zone, from, latest)
            )
        } else {
            format!("{} at the latest", when(zone, now, latest))
        };
        part(
            format!("still armed in Clock on {{}} until {until}, or until Clock is opened there"),
            names(&|l| *l == LetGo::Goes(Goes::Before(r))),
        );
    }
    part(
        "still armed in Clock on {} until Clock is opened there".into(),
        names(&|l| *l == LetGo::Goes(Goes::Open)),
    );
    part(
        "still in Clock on {}".into(),
        names(&|l| *l == LetGo::Holds),
    );
    part(
        "no answer yet from {}".into(),
        names(&|l| *l == LetGo::Unconfirmed),
    );
    parts.join("; ")
}

/// Gets how long ago something was, for example "4 s ago".
fn ago(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => format!("{s} s ago"),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// Gets this machine's time zone, read once.
fn zone() -> &'static Zone {
    static ZONE: std::sync::OnceLock<Zone> = std::sync::OnceLock::new();
    ZONE.get_or_init(crate::local_zone)
}

/// Gets the local time of day for a time in milliseconds since 1970, for example "07:00:03".
fn clock(ms: i64) -> String {
    let lm = zone().local_min(ms).rem_euclid(1_440);
    let s = ms.div_euclid(1000).rem_euclid(60);
    format!("{:02}:{:02}:{s:02}", lm / 60, lm % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alarm_sync_core::node::{Config, Node, Saved, SavedPeer};

    #[test]
    fn a_time_is_said_by_its_day_from_now() {
        let utc = Zone::default();
        // Monday 2026-12-28 18:22:56, as the owner's probe alarm was deleted.
        let now = 1_798_482_176_000;
        let at = |min: i64| now - 18 * 3_600_000 - 22 * 60_000 - 56_000 + min * 60_000;
        assert_eq!(when(&utc, now, at(23 * 60 + 59)), "23:59");
        assert_eq!(
            when(&utc, now, at(24 * 60 + 15 * 60 + 45)),
            "15:45 tomorrow"
        );
        assert_eq!(when(&utc, now, at(3 * 24 * 60 + 7 * 60)), "07:00 Thu");
        assert_eq!(when(&utc, now, at(9 * 24 * 60)), "00:00 in 9 days");
    }

    #[test]
    fn a_disarm_or_delete_says_what_each_devices_clock_did() {
        let utc = Zone::default();
        let now = 1_798_482_176_000;
        // Tuesday 17:45, the next day.
        let ring = 1_798_566_300_000;
        let named = |list: &[(&str, LetGo)]| -> Vec<(String, LetGo)> {
            list.iter().map(|(n, l)| (n.to_string(), *l)).collect()
        };
        let both = named(&[
            ("Galaxy Tab S9", LetGo::Goes(Goes::Before(ring))),
            ("Pixel 7 Pro", LetGo::Goes(Goes::Before(ring))),
        ]);
        assert_eq!(
            let_go_text(&utc, now, "alarm \"Bins\" 17:45 once", "deleted", &both),
            "alarm \"Bins\" 17:45 once: deleted; still armed in Clock on Galaxy Tab S9, Pixel 7 Pro until 15:45 \
             tomorrow (17:30 at the latest), or until Clock is opened there"
        );
        let soon = now + 3_600_000;
        let mixed = named(&[
            ("Old phone", LetGo::Unconfirmed),
            ("Pixel 7 Pro", LetGo::Off),
            ("Tab S9", LetGo::Gone),
            ("Tablet", LetGo::Goes(Goes::Before(soon))),
            ("Watch", LetGo::Goes(Goes::Open)),
        ]);
        assert_eq!(
            let_go_text(&utc, now, "alarm 07:00 daily", "disarmed", &mixed),
            "alarm 07:00 daily: disarmed; taken out of Clock on Tab S9; switched off on Pixel 7 Pro; still armed \
             in Clock on Tablet until 19:07 at the latest, or until Clock is opened there; still \
             armed in Clock on Watch until Clock is opened there; no answer yet from Old phone"
        );
        assert_eq!(
            let_go_text(&utc, now, "alarm 07:00 daily", "deleted", &[]),
            "alarm 07:00 daily: deleted"
        );
    }

    #[test]
    fn a_set_says_which_devices_hold_it_and_when_copies_due_later_come() {
        let utc = Zone::default();
        let now = 1_798_482_176_000;
        // Thursday 17:03, a day before a ring on the Friday.
        let from = 1_798_736_580_000;
        let held = |list: &[(&str, Holding)]| -> Vec<HolderView> {
            list.iter()
                .map(|(name, holding)| HolderView {
                    name: name.to_string(),
                    holding: *holding,
                })
                .collect()
        };
        let what = "alarm \"Far\" 17:03 once";
        let later = held(&[
            ("Pixel 7 Pro", Holding::Later { from }),
            ("Tab S9", Holding::Later { from }),
        ]);
        assert_eq!(
            held_text(&utc, now, what, "set", &later, "rings 17:03 Fri"),
            (
                "alarm \"Far\" 17:03 once: set; on Pixel 7 Pro, Tab S9 from 17:03 Thu, a day \
                 before it rings; rings 17:03 Fri"
                    .to_string(),
                DONE
            )
        );
        let mixed = held(&[
            ("Old phone", Holding::Unconfirmed),
            ("Pixel 7 Pro", Holding::Holds),
            ("Tab S9", Holding::NotShared),
            (
                "Watch",
                Holding::Not {
                    why: Some(msg::Why::NoAnswer),
                },
            ),
        ]);
        assert_eq!(
            held_text(&utc, now, "timer 10 min", "started", &mixed, ""),
            (
                "timer 10 min: started on Pixel 7 Pro; no answer yet from Old phone; Clock didn't \
                 take it on Watch; not shared with Tab S9 (apart, or syncing off)"
                    .to_string(),
                DONE
            )
        );
        let waiting = held(&[("Tab S9", Holding::Unconfirmed)]);
        assert_eq!(
            held_text(&utc, now, "alarm 07:00 once", "set", &waiting, ""),
            (
                "alarm 07:00 once: set, but on no device yet; no answer yet from Tab S9"
                    .to_string(),
                FAILED
            )
        );
    }

    #[test]
    fn a_device_is_found_by_its_id_or_by_a_name_no_other_has() {
        let peer = |name: &str| SavedPeer {
            name: name.into(),
            heard: 1,
            ..SavedPeer::default()
        };
        let saved = Saved {
            group: "Home Alarms".into(),
            peers: [
                ("5pix9x".to_string(), peer("Pixel 7 Pro")),
                ("jd4udr".to_string(), peer("Pixel 7 Pro")),
                ("ftab9x".to_string(), peer("Galaxy Tab S9")),
            ]
            .into(),
            ..Saved::default()
        };
        let cfg = Config {
            id: "7kay9x".into(),
            name: "kaylee".into(),
            link_host: true,
            clock: false,
        };
        let s = Node::new(cfg, saved, 10).snapshot(10);
        assert_eq!(device_named(&s, "galaxy tab s9").unwrap().id, "ftab9x");
        assert_eq!(device_named(&s, "5pix9x").unwrap().id, "5pix9x");
        let two = device_named(&s, "Pixel 7 Pro").unwrap_err();
        assert!(two.contains("5pix9x, jd4udr"), "{two}");
        assert!(device_named(&s, "Pixel 8").is_err());
    }

    #[test]
    fn reads_every_value_as_given_whatever_it_looks_like() {
        let read =
            |words: &[&str]| read_line(&words.iter().map(ToString::to_string).collect::<Vec<_>>());
        let line = read(&["alarm", "--name", "--device", "--days", "mon-fri", "06:45"]).unwrap();
        assert_eq!(line.verb.as_deref(), Some("alarm"));
        assert_eq!(line.arg.as_deref(), Some("06:45"));
        assert_eq!(
            line.opts.get("--name").map(String::as_str),
            Some("--device")
        );
        assert_eq!(line.opts.get("--days").map(String::as_str), Some("mon-fri"));
        assert_eq!(line.opts.get("--device"), None);
        let line = read(&["on", "--", "--name"]).unwrap();
        assert_eq!(line.arg.as_deref(), Some("--name"));
        assert_eq!(line.opts.get("--name"), None);
        assert_eq!(
            read(&["status", "--name"]),
            None,
            "an option without its value"
        );
        assert_eq!(read(&["alarm", "07:00", "--label", "x"]), None, "gone");
        assert_eq!(
            read(&["status", "--colour", "red"]),
            None,
            "an unknown option"
        );
        assert_eq!(read(&["on", "Pills", "Gym"]), None, "two arguments");
        let line = read(&["group", "--", "Upstairs"]).unwrap();
        assert_eq!(
            (line.verb.as_deref(), line.arg.as_deref()),
            (Some("group"), Some("Upstairs"))
        );
    }

    #[test]
    fn reads_times_days_and_lengths_as_people_write_them() {
        for (t, hm) in [
            ("06:45", Some((6, 45))),
            ("6:05", Some((6, 5))),
            ("06:45:00", Some((6, 45))),
            ("6:45 am", Some((6, 45))),
            ("6:45PM", Some((18, 45))),
            ("7 p.m.", Some((19, 0))),
            ("12 am", Some((0, 0))),
            ("12:30 pm", Some((12, 30))),
            ("24:00", None),
            ("6.45", None),
            ("6:5", None),
            ("13 pm", None),
            ("06:45:30", None),
            ("7", None),
        ] {
            assert_eq!(parse_time(t), hm, "{t:?}");
        }
        for (d, days) in [
            ("mon-fri", Some(Days::On(0x1f))),
            ("Sat-Mon", Some(Days::On(0x61))),
            ("mon,wed,fri", Some(Days::On(0x15))),
            ("mon to fri", Some(Days::On(0x1f))),
            ("tuesdays and thursdays", Some(Days::On(0x0a))),
            ("mon wed", Some(Days::On(0x05))),
            ("weekends", Some(Days::On(0x60))),
            ("every weekday", Some(Days::On(0x1f))),
            ("daily", Some(Days::On(0x7f))),
            ("once", Some(Days::Once)),
            ("Tomorrow", Some(Days::Tomorrow)),
            ("today", Some(Days::Today)),
            ("someday", None),
            ("monkey", None),
        ] {
            assert_eq!(parse_days(d), days, "{d:?}");
        }
        for (l, secs) in [
            ("10m", Some(600)),
            ("1h30m", Some(5_400)),
            ("90s", Some(90)),
            ("10 min", Some(600)),
            ("1 hour 30 minutes", Some(5_400)),
            ("1 h 30 min", Some(5_400)),
            ("2 minutes and 30 seconds", Some(150)),
            ("25:00", Some(1_500)),
            ("1:30:00", Some(5_400)),
            ("10", None),
            ("25h", None),
            ("10 parsecs", None),
        ] {
            assert_eq!(parse_length(l), secs, "{l:?}");
        }
        assert_eq!(days(0x1f), "mon,tue,wed,thu,fri");
        assert_eq!(days(ONCE), "once");
        assert_eq!(span(372_000), "6 min 12 s");
        assert_eq!(span(5_400_000), "1 h 30 min");
        assert_eq!(span(44_100), "45 s");
    }

    #[test]
    fn names_that_read_as_times_lengths_or_days_are_refused() {
        for bad in [
            "7:30",
            "7pm",
            "10m",
            "tomorrow",
            "Pills ·",
            &"a".repeat(101),
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        for good in ["", "Pills", "Wake up 😀", "Monday gym", &"a".repeat(100)] {
            assert!(check_name(good).is_ok(), "{good:?}");
        }
        assert_eq!(
            alarm_text("Pills", 8, 0, 0x7f),
            "alarm \"Pills\" 08:00 daily"
        );
        assert_eq!(
            alarm_text("", 7, 0, 0x1f),
            "alarm 07:00 mon,tue,wed,thu,fri"
        );
        assert_eq!(timer_text("", 600), "timer 10 min");
        let w = |c, w: &str| Target::word(c, w);
        assert_eq!(w(Change::Off, "07:00").at.as_deref(), Some("07:00"));
        assert_eq!(w(Change::Off, "Pills").name.as_deref(), Some("Pills"));
        assert_eq!(w(Change::Cancel, "10m").at.as_deref(), Some("10m"));
        assert_eq!(
            w(Change::Cancel, "07:00").at.as_deref(),
            Some("07:00"),
            "25:00 is a length"
        );
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            group: "Home Alarms".into(),
            me: "7kay9x".into(),
            sync_on: true,
            devices: vec![DeviceView {
                id: "5pix9x".into(),
                name: "Pixel 7 Pro".into(),
                is_me: false,
                presence: Presence::Together,
                route: String::new(),
                routes: vec![],
                last_heard: 0,
                heard_directly: 0,
                sync_off: false,
                rings: vec![],
                same_name: false,
                build: 0,
            }],
            banners: vec![],
            blocked: vec![],
            blocked_notice: None,
            ringing: false,
            pinged: 0,
            items: vec![],
            timers: vec![],
            unreached: vec![],
            update: 0,
            update_from: String::new(),
            updating: false,
        }
    }

    #[test]
    fn watch_says_everything_first_then_what_changes() {
        let a = snapshot();
        let first = events(None, &a, 1);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains(r#""event":"device""#), "{first:?}");
        assert!(events(Some(&a), &a, 2).is_empty());
        let mut b = a.clone();
        b.devices[0].rings.push(alarm_sync_core::node::RingView {
            kind: RingKind::Alarm,
            label: "Wake up".into(),
            started: 5,
        });
        let rang = events(Some(&a), &b, 3);
        assert_eq!(rang.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&rang[0]).unwrap();
        assert_eq!(v["event"], "ring");
        assert_eq!(v["device"], "Pixel 7 Pro");
        assert_eq!(v["label"], "Wake up");
        let quiet = events(Some(&b), &a, 4);
        assert_eq!(
            quiet,
            vec![r#"{"at":4,"device":"Pixel 7 Pro","event":"quiet"}"#]
        );
        // Alarms and timers go by their names, never by their keys.
        let mut c = a.clone();
        c.items.push(alarm_sync_core::node::ItemView {
            id: items::alarm_key("Pills", 8, 0),
            label: "Pills".into(),
            hour: 8,
            minutes: 0,
            days: 0x7f,
            next: 9,
            origin: "kaylee".into(),
            mine: true,
            holders: vec![],
            snooze: false,
        });
        c.timers.push(alarm_sync_core::node::TimerView {
            id: timers::timer_key("", 600),
            label: String::new(),
            length: 600,
            end: 10,
            left: 0,
            origin: "kaylee".into(),
            mine: true,
            holders: vec![],
        });
        let set = events(Some(&a), &c, 5);
        assert_eq!(
            set,
            vec![
                r#"{"at":5,"days":"daily","event":"alarm","holders":{},"hour":8,"minutes":0,"name":"Pills","next":9,"snooze":false}"#,
                r#"{"at":5,"end":10,"event":"timer","holders":{},"left":0,"length":600,"name":""}"#,
            ]
        );
        assert_eq!(
            events(Some(&c), &a, 6),
            vec![
                r#"{"at":6,"event":"alarm_gone","hour":8,"minutes":0,"name":"Pills","snooze":false}"#,
                r#"{"at":6,"event":"timer_gone","length":600,"name":""}"#,
            ]
        );
    }
}
