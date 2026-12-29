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
use alarm_sync_core::timers::TimerChange;
use serde_json::json;

/// The command's usage, shown for a request it can't read.
pub const USAGE: &str = "usage:
  alarm-sync serve [--group NAME] [--name NAME]
  alarm-sync group [NAME]
  alarm-sync status
  alarm-sync ping
  alarm-sync watch
  alarm-sync alarm HH:MM [--days DAYS] [--label LABEL] [--device NAME|ID]
  alarm-sync on|off|delete ID
  alarm-sync timer LENGTH [--label LABEL] [--device NAME|ID]
  alarm-sync pause|resume|cancel ID
  alarm-sync stop [--device NAME|ID]
  alarm-sync forget NAME|ID

DAYS: daily, weekdays, weekends, or days and ranges such as mon-fri or mon,wed,fri.
LENGTH: 10m, 90s, 1h30m, 25:00 or 1:30:00.
Every command but serve asks the peer that serve runs on this machine, as the same user.
serve's --group is the group a new peer starts in; after that, `group NAME` moves it.
Each option takes the word after it as its value, whatever it is; -- ends the options.";

/// The options the command takes, each with a value.
const OPTIONS: [&str; 5] = ["--group", "--name", "--days", "--label", "--device"];

/// How long a change waits for every device to say what its Clock did.
const ANSWER_MS: u64 = 10_000;

/// A command line, as [`read_line`] reads it.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    /// What to do: `status`, `alarm` and so on.
    pub verb: Option<String>,
    /// The verb's argument: a time, a length, an id or a group's name.
    pub arg: Option<String>,
    /// Each option given, with its value.
    pub opts: HashMap<String, String>,
}

/// Reads the words after the command's name, left to right: each option takes the next word as
/// its value, and `--` ends the options, so that a label or an id from another program is never
/// read as an option. Returns None for an unknown option, an option without a value, or more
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

/// A change to one alarm or timer, by its id.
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
    /// Arms an alarm.
    Alarm {
        time: String,
        days: Option<String>,
        label: String,
        device: Option<String>,
    },
    /// Starts a timer.
    Timer {
        length: String,
        label: String,
        device: Option<String>,
    },
    /// Changes one alarm or timer, by its id.
    Change(Change, String),
}

impl Request {
    /// Gets what a command line asks, or None if it is no request: `serve`, or not a command
    /// line [`USAGE`] describes.
    ///
    /// * `line` - The command line, as [`read_line`] read it.
    pub fn read(line: &Line) -> Option<Request> {
        let opt = |name: &str| line.opts.get(name).cloned();
        let label = opt("--label").unwrap_or_default();
        let change = |c| Some(Request::Change(c, line.arg.clone()?));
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
                label,
                device: opt("--device"),
            }),
            (Some("timer"), Some(length)) => Some(Request::Timer {
                length,
                label,
                device: opt("--device"),
            }),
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
            Request::Alarm {
                time,
                days,
                label,
                device,
            } => self.alarm(&time, days.as_deref(), &label, device.as_deref()),
            Request::Timer {
                length,
                label,
                device,
            } => self.timer(&length, &label, device.as_deref()),
            Request::Change(c, id) => self.change(c, &id),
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

    /// Arms an alarm, then says which devices hold it.
    fn alarm(&mut self, time: &str, days: Option<&str>, label: &str, device: Option<&str>) -> u8 {
        let Some((h, mi)) = parse_time(time) else {
            self.err(format!("not a time: {time:?} (HH:MM, 24-hour)\n"));
            return MISREAD;
        };
        let dy = match days.map(parse_days) {
            None => ONCE,
            Some(Some(d)) => d,
            Some(None) => {
                self.err(format!(
                    "not days: {:?} (daily, weekdays, weekends, or days such as mon-fri or \
                     mon,wed,fri)\n",
                    days.unwrap_or_default()
                ));
                return MISREAD;
            }
        };
        let Ok(dev) = self.device(device) else {
            return FAILED;
        };
        let rx = self.peer.hub.subscribe();
        let label = label.to_string();
        let id = self.act(move |n, now| n.make_alarm(now, (h, mi, dy), &label, dev.as_deref()));
        match id {
            Some(id) => self.report(&rx, &id, "set"),
            None => self.not_done("the peer made no alarm: is the device blocked?"),
        }
    }

    /// Starts a timer, then says which devices run it.
    fn timer(&mut self, length: &str, label: &str, device: Option<&str>) -> u8 {
        let Some(secs) = parse_length(length) else {
            self.err(format!(
                "not a length: {length:?} (for example 10m, 90s, 1h30m, 25:00 or 1:30:00)\n"
            ));
            return MISREAD;
        };
        let Ok(dev) = self.device(device) else {
            return FAILED;
        };
        let rx = self.peer.hub.subscribe();
        let label = label.to_string();
        let id = self.act(move |n, now| n.make_timer(now, secs, &label, dev.as_deref()));
        match id {
            Some(id) => self.report(&rx, &id, "started"),
            None => self.not_done("the peer started no timer: is the device blocked?"),
        }
    }

    /// Gets the id of the device a person named, if they named one; Err, said, if the group
    /// has no such device.
    fn device(&mut self, named: Option<&str>) -> Result<Option<String>, ()> {
        let Some(d) = named else {
            return Ok(None);
        };
        match device_named(&self.now(), d) {
            Ok(v) => Ok(Some(v.id.clone())),
            Err(why) => {
                self.err(format!("{why}\n"));
                Err(())
            }
        }
    }

    /// Arms, disarms or deletes an alarm, or pauses, resumes or ends a timer, by its id.
    fn change(&mut self, c: Change, id: &str) -> u8 {
        let rx = self.peer.hub.subscribe();
        let target = id.to_string();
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
            let (what, state) = match c {
                Change::On => ("alarm", "armed"),
                Change::Off => ("alarm", "disarmed"),
                Change::Delete => ("alarm", "deleted"),
                Change::Pause => ("timer", "paused"),
                Change::Resume => ("timer", "running"),
                Change::Cancel => ("timer", "ended"),
            };
            return self.not_done(&format!("{id}: no such {what}, or it is {state} already"));
        };
        match c {
            Change::On => self.report(&rx, id, "set"),
            Change::Pause => self.report(&rx, id, "paused"),
            Change::Resume => self.report(&rx, id, "running"),
            Change::Off => self.let_go(&rx, id, "disarmed", &held),
            Change::Delete => self.let_go(&rx, id, "deleted", &held),
            Change::Cancel => {
                // Gone from the list: the devices end their copies as they hear of it.
                std::thread::sleep(Duration::from_millis(1_500));
                self.out(format!("{id}: cancelled\n"));
                DONE
            }
        }
    }

    /// Waits up to [`ANSWER_MS`] for each device in `held` to say what its Clock did with an
    /// alarm just disarmed or deleted, then says so ([`let_go_text`]).
    fn let_go(&mut self, rx: &Receiver<Snapshot>, id: &str, done: &str, held: &[String]) -> u8 {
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
        let text = let_go_text(zone(), now_ms(), id, done, &states);
        self.out(format!("{text}\n"));
        DONE
    }

    /// Waits up to [`ANSWER_MS`] for every device sharing an alarm or timer to say what its
    /// Clock did, then says so: "k7q: set on Pixel 7 Pro, Tab S9; no answer yet from Tab S9".
    fn report(&mut self, rx: &Receiver<Snapshot>, id: &str, done: &str) -> u8 {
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
                let settled =
                    !h.is_empty() && h.iter().all(|h| !matches!(h.holding, Holding::Unconfirmed));
                last = Some(h);
                if settled {
                    break;
                }
            }
        }
        let Some(holders) = last else {
            return self.err(format!("{id}: made, but the peer hasn't shown it yet\n"));
        };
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
        let mut line = if on.is_empty() {
            format!("{id}: on no device yet")
        } else {
            format!("{id}: {done} on {}", on.join(", "))
        };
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
        let code = if on.is_empty() { FAILED } else { DONE };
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

/// Gets an hour and minute from "06:45" or "6:45".
///
/// * `s` - The time, as typed.
pub fn parse_time(s: &str) -> Option<(u8, u8)> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u8, u8) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && s.len() <= 5).then_some((h, m))
}

/// Gets days as bits, bit 0 Monday: "daily", "weekdays", "weekends", or names and ranges such
/// as "mon-fri" or "mon,wed,fri".
///
/// * `s` - The days, as typed.
pub fn parse_days(s: &str) -> Option<u8> {
    const NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let day = |n: &str| {
        let n = n.trim().to_ascii_lowercase();
        NAMES
            .iter()
            .position(|d| n.len() >= 3 && d.starts_with(&n[..3]))
    };
    match s.to_ascii_lowercase().as_str() {
        "daily" | "every day" => return Some(0x7f),
        "weekdays" => return Some(0x1f),
        "weekends" => return Some(0x60),
        _ => {}
    }
    let mut bits = 0u8;
    for part in s.split(',') {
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
    (bits != 0).then_some(bits)
}

/// Gets a length in seconds from "10m", "90s", "1h30m", "25:00" (minutes and seconds) or
/// "1:30:00"; at most 24 hours.
///
/// * `s` - The length, as typed.
pub fn parse_length(s: &str) -> Option<u32> {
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
        let mut total = 0;
        let mut n = String::new();
        for c in s.chars() {
            match c {
                '0'..='9' => n.push(c),
                'h' | 'm' | 's' if !n.is_empty() => {
                    let v: u64 = n.parse().ok()?;
                    total += v * match c {
                        'h' => 3600,
                        'm' => 60,
                        _ => 1,
                    };
                    n.clear();
                }
                _ => return None,
            }
        }
        if !n.is_empty() {
            return None;
        }
        total
    };
    (1..=86_400).contains(&secs).then_some(secs as u32)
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
                json!({"id": it.id, "label": it.label, "hour": it.hour, "minutes": it.minutes,
                       "days": days(it.days), "next": it.next, "origin": it.origin,
                       "snooze": it.snooze, "holders": holders(&it.holders)}),
            );
        }
    }
    for t in &s.timers {
        if before.is_none_or(|b| !b.timers.contains(t)) {
            ev(
                "timer",
                json!({"id": t.id, "label": t.label, "end": t.end, "left": t.left,
                       "origin": t.origin, "holders": holders(&t.holders)}),
            );
        }
    }
    if let Some(b) = before {
        for it in b
            .items
            .iter()
            .filter(|i| !s.items.iter().any(|x| x.id == i.id))
        {
            ev("alarm_gone", json!({"id": it.id}));
        }
        for t in b
            .timers
            .iter()
            .filter(|t| !s.timers.iter().any(|x| x.id == t.id))
        {
            ev("timer_gone", json!({"id": t.id}));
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

fn holding(h: &Holding) -> &'static str {
    match h {
        Holding::Holds => "holds",
        Holding::Unconfirmed => "unconfirmed",
        Holding::NotShared => "not shared",
        Holding::Not { .. } => "not",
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
    let mut out = format!(
        "{}  ·  syncing {}  ·  {pinged}\n\n",
        s.group,
        if s.sync_on { "on" } else { "off" }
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
            let when = format!(
                "{:02}:{:02} {}",
                it.hour,
                it.minutes,
                if it.snooze {
                    "snoozed".to_string()
                } else {
                    days(it.days)
                }
            );
            out += &shared_line(&it.id, &it.label, &when, &it.origin, &it.holders);
        }
    }
    if !s.timers.is_empty() {
        out += "\nTimers:\n";
        for t in &s.timers {
            let when = if t.end == 0 {
                format!("paused, {} left", length(t.left))
            } else if t.end <= now {
                "ringing".to_string()
            } else {
                format!("rings {}", clock(t.end))
            };
            out += &shared_line(&t.id, &t.label, &when, &t.origin, &t.holders);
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

/// Gets one alarm or timer as `status` lists it: its id, label and time, whose it is, and who
/// holds it.
fn shared_line(id: &str, label: &str, when: &str, origin: &str, holders: &[HolderView]) -> String {
    let label = if label.is_empty() {
        String::new()
    } else {
        format!("  \"{label}\"")
    };
    let held: Vec<String> = holders
        .iter()
        .map(|h| match &h.holding {
            Holding::Holds => format!("on {} ✓", h.name),
            Holding::Unconfirmed => format!("on {}?", h.name),
            Holding::NotShared => format!("not shared with {}", h.name),
            Holding::Not { .. } => format!("not on {}", h.name),
        })
        .collect();
    let mut line = format!("  {id}  {when}{label}  from {origin}");
    if !held.is_empty() {
        line += &format!("  ·  {}", held.join(", "));
    }
    line + "\n"
}

/// Gets a length of time as "4:12" or "1:04:12".
fn length(ms: i64) -> String {
    let s = (ms + 999) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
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
/// held it said since, for example "4e1: deleted; still armed in Clock on Pixel 7 Pro, Tab S9
/// until 15:45 tomorrow (17:30 at the latest), or until Clock is opened there".
///
/// * `done` - What was done: "disarmed" or "deleted".
/// * `states` - Each device's name and what its Clock did, from [`Node::letting_go`].
fn let_go_text(zone: &Zone, now: i64, id: &str, done: &str, states: &[(String, LetGo)]) -> String {
    let names = |want: &dyn Fn(&LetGo) -> bool| -> String {
        let n: Vec<&str> = states
            .iter()
            .filter(|(_, l)| want(l))
            .map(|(name, _)| name.as_str())
            .collect();
        n.join(", ")
    };
    let mut parts = vec![format!("{id}: {done}")];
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
            let_go_text(&utc, now, "4e1", "deleted", &both),
            "4e1: deleted; still armed in Clock on Galaxy Tab S9, Pixel 7 Pro until 15:45 \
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
            let_go_text(&utc, now, "k7q", "disarmed", &mixed),
            "k7q: disarmed; taken out of Clock on Tab S9; switched off on Pixel 7 Pro; still armed \
             in Clock on Tablet until 19:07 at the latest, or until Clock is opened there; still \
             armed in Clock on Watch until Clock is opened there; no answer yet from Old phone"
        );
        assert_eq!(
            let_go_text(&utc, now, "k7q", "deleted", &[]),
            "k7q: deleted"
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
        let line = read(&["alarm", "--label", "--device", "--days", "mon-fri", "06:45"]).unwrap();
        assert_eq!(line.verb.as_deref(), Some("alarm"));
        assert_eq!(line.arg.as_deref(), Some("06:45"));
        assert_eq!(
            line.opts.get("--label").map(String::as_str),
            Some("--device")
        );
        assert_eq!(line.opts.get("--days").map(String::as_str), Some("mon-fri"));
        assert_eq!(line.opts.get("--device"), None);
        let line = read(&["on", "--", "--label"]).unwrap();
        assert_eq!(line.arg.as_deref(), Some("--label"));
        assert_eq!(line.opts.get("--label"), None);
        assert_eq!(
            read(&["status", "--label"]),
            None,
            "an option without its value"
        );
        assert_eq!(
            read(&["status", "--colour", "red"]),
            None,
            "an unknown option"
        );
        assert_eq!(read(&["on", "k7q", "hu0"]), None, "two arguments");
        let line = read(&["group", "--", "Upstairs"]).unwrap();
        assert_eq!(
            (line.verb.as_deref(), line.arg.as_deref()),
            (Some("group"), Some("Upstairs"))
        );
    }

    #[test]
    fn reads_times_days_and_lengths_as_people_write_them() {
        assert_eq!(parse_time("06:45"), Some((6, 45)));
        assert_eq!(parse_time("6:05"), Some((6, 5)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("6.45"), None);
        assert_eq!(parse_days("mon-fri"), Some(0x1f));
        assert_eq!(parse_days("Sat-Mon"), Some(0x61));
        assert_eq!(parse_days("mon,wed,fri"), Some(0x15));
        assert_eq!(parse_days("weekends"), Some(0x60));
        assert_eq!(parse_days("daily"), Some(0x7f));
        assert_eq!(parse_days("someday"), None);
        assert_eq!(parse_length("10m"), Some(600));
        assert_eq!(parse_length("1h30m"), Some(5_400));
        assert_eq!(parse_length("90s"), Some(90));
        assert_eq!(parse_length("25:00"), Some(1_500));
        assert_eq!(parse_length("1:30:00"), Some(5_400));
        assert_eq!(parse_length("10"), None);
        assert_eq!(parse_length("25h"), None);
        assert_eq!(days(0x1f), "mon,tue,wed,thu,fri");
        assert_eq!(days(ONCE), "once");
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
    }
}
