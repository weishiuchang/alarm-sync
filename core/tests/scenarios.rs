//! Whole-group scenarios on a simulated network: the Pixel, the Tab and kaylee.
//!
//! Timings come from the probe's recordings (probe/data/README.md): the Pixel's clock ran
//! 0.72 s ahead of kaylee's; a press on Stop removed the ring 48–449 ms later; Clock's own
//! "Silence after" removed a ring at 13:03:00.159 and posted its notice 0.238 s later.
//!
//! The network is the house's, as measured (LESSONS.md): kaylee is on the LAN and the tailnet,
//! and routes its own LAN address for the tailnet (192.168.0.10/32), nothing else of the LAN.
//! The Pixel is on both too. Its unicasts to kaylee's LAN address go through Tailscale and arrive
//! from its Tailscale address, at home or away; everything else it sends at home (to the Tab,
//! broadcasts) goes over Wi-Fi. The Tab is on the LAN only.
//!
//! A sleeping device behaves as a phone with its CPU suspended: its own timers don't fire, but a
//! message addressed to it wakes it long enough to handle it, as unicast and TCP do on Android.
//! A sleeping Pixel hears no broadcast; a ringing one does.
//!
//! Each device but kaylee has a fake Google Clock that behaves as LESSONS.md records: `SET_ALARM`
//! switches an equal alarm back on rather than making another; `DISMISS_ALARM` reaches only rings
//! under 24 h away, deletes a one-time alarm made by a request and switches off one made by
//! hand, skips a repeating one's next ring, and opens Clock's picker if it matches two alarms;
//! a request that arrives while another is under way is dropped; a one-time alarm made by a
//! request is deleted once it has rung.
//!
//! To see every message a scenario delivers, with milliseconds from its start:
//! `TRACE=1 cargo test -p alarm-sync-core --test scenarios <name> -- --nocapture`.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};

use alarm_sync_core::items::{
    Card, CardDay, ClockRequest, PauseLine, UPCOMING_MS, Upcoming, Zone, ZoneChange,
};
use alarm_sync_core::msg::{self, Body, Goes, Hello, Msg, RingKind};
use alarm_sync_core::node::{
    Action, BRING_GAP_MS, BRINGS_PER_HOUR, COPY_GRACE_MS, Config, FRESH_MS, Holding, LINK_GRACE_MS,
    LetGo, Net, Node, PING_WAIT_MS, Presence, Saved, UnreachedView, UpdateTap, Via,
};
use alarm_sync_core::timers::{SeenTimer, TIMER_SLACK_MS, TimerButton, TimerChange, TimerState};
use alarm_sync_core::update;

/// How long a message takes to arrive over Wi-Fi.
const LATENCY: i64 = 5;
/// How long a message takes through Tailscale: longer, so a message sent later over Wi-Fi can
/// arrive first (34 ms apart on the devices, 2026-12-27 18:29).
const TAIL_LATENCY: i64 = 40;
/// How long a press on Stop takes to remove the ring.
const PRESS_MS: i64 = 72;
/// How long a phone stays awake after a message wakes it: messages within this count as one
/// wake.
const WAKE_MS: i64 = 1_000;
/// A whole minute, in milliseconds since 1970.
const T0: i64 = 1_798_372_800_000;

/// How long Clock takes to act on a request, until the next-alarm broadcast that confirms it.
const CLOCK_MS: i64 = 300;
/// How long the app waits for that broadcast before reporting a request not taken.
const CLOCK_WAIT_MS: i64 = 3_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// Repeat days: every day of the week.
const EVERY_DAY: u8 = 0b111_1111;

const PIXEL: &str = "p7k2ab";
const TAB: &str = "tb9x2m";
const KAYLEE: &str = "k3c9cd";

/// One alarm in a fake Google Clock.
#[derive(Clone, Debug, PartialEq)]
struct FakeAlarm {
    h: u8,
    mi: u8,
    /// Bit 0 Monday to bit 6 Sunday; 0 for once.
    days: u8,
    label: String,
    on: bool,
    /// True if made by a request without showing Clock, which deletes it once it has rung.
    by_request: bool,
    /// Its next ring, in true time; for a repeating alarm, after any skipped.
    next: i64,
    /// When it rings again after a person snoozed it; none if not snoozed.
    snoozed: Option<i64>,
}

/// What a fake timer is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fake {
    /// Counting down to this time, in true time.
    Running(i64),
    /// Paused, with this much left.
    Paused(i64),
    /// Reset: in the list at its full length.
    Reset,
    /// Ringing since this time, in true time.
    Ringing(i64),
}

/// One timer in a fake Google Clock.
#[derive(Clone, Debug, PartialEq)]
struct FakeTimer {
    label: String,
    /// Its length, which a reset gives it back.
    len: i64,
    state: Fake,
    /// True if started by a request without showing Clock, which deletes it once it has rung
    /// and been stopped.
    by_request: bool,
}

/// A device's Google Clock, as LESSONS.md describes it.
#[derive(Default)]
struct FakeClock {
    alarms: Vec<FakeAlarm>,
    timers: Vec<FakeTimer>,
    /// The request under way, and whether Clock will take it.
    busy: Option<bool>,
    /// Every request made, in order.
    requests: Vec<ClockRequest>,
    /// Requests that arrived while another was under way, and DISMISS_ALARMs that matched two
    /// alarms and opened the picker: neither should ever happen.
    dropped: usize,
    pickers: usize,
    /// True while Clock is on screen, unlocked.
    open: bool,
    /// Snoozes a request ended, which should never happen: `SET_ALARM`, `DISMISS_ALARM` or a switch
    /// on the screen that matched a snoozed alarm.
    snoozes_lost: usize,
    /// How many DISMISS_ALARMs brought Clock's alarm list over another app, as the real one
    /// does: each a moment a banking app may refuse to go on.
    shown: usize,
    /// True if the person turned Clock's "Upcoming alarms" notifications off: none are posted.
    no_upcoming: bool,
    /// True if pressing "Dismiss alarm" on an "Upcoming alarm" fails.
    upcoming_fails: bool,
    /// True if its timers notification is late: while a timer request is under way, the app
    /// reads the timers as they were before it, as the Pixel did on 2027-01-01.
    late: bool,
    /// True if it takes no request to start a timer.
    starts_fail: bool,
    /// True if no alarm is deleted on its screen, as if Clock's editor changed.
    deletes_fail: bool,
    /// True while the device is unlocked with its screen on, so that the app may bring Clock
    /// forward.
    unlocked: bool,
    /// The tab Clock shows while it is open, and what the app last said its screen shows: the
    /// alarm list and timer cards.
    tab: Tab,
    view: (bool, bool),
    /// When the app brought Clock forward, by the device's clock, and whether it is on screen
    /// for that now: only then may the app leave it.
    forward_at: Vec<i64>,
    brought: bool,
}

/// Clock's tabs, as far as the app is concerned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Alarms,
    Timers,
}

struct Dev {
    node: Node,
    cfg: Config,
    name: &'static str,
    /// The LAN it is on, if any: the LAN's name and its address there, in a /24.
    lan: Option<(&'static str, IpAddr)>,
    /// Its Tailscale address, if on the tailnet.
    tail: Option<IpAddr>,
    /// True if its unicasts to the subnet router's own LAN address go through Tailscale, as the
    /// Pixel's do: kaylee routes only that address (192.168.0.10/32), so the Pixel reaches the
    /// rest of the LAN over Wi-Fi, and nothing of the LAN but kaylee from away.
    router_via_tail: bool,
    /// True if it hears no broadcast while asleep, as a Pixel with its screen off.
    deaf_asleep: bool,
    /// True if it never hears broadcasts.
    deaf: bool,
    /// Its clock's offset from true time.
    skew: i64,
    /// True if presses on Stop work.
    press_works: bool,
    /// True while suspended: its timers don't fire, but a message wakes it to handle it. A ring
    /// wakes it for good.
    asleep: bool,
    /// How many times a message woke it, and until when the latest wake lasts.
    wakes: usize,
    awake_until: i64,
    /// How many messages reached it over TCP links.
    over_links: usize,
    /// How many unicasts it sent, counted by address, whether or not they arrived anywhere.
    unicasts: usize,
    /// The makers of the messages it passed on by broadcast onto its LAN.
    relayed_by_broadcast: Vec<String>,
    /// How many times it asked for a link to addresses.
    dials: usize,
    /// The rings now, by key.
    rings: BTreeMap<String, RingKind>,
    /// When each ring's notification was posted, by its key, by the device's clock.
    posted: BTreeMap<String, i64>,
    /// The "Upcoming alarm" notifications the node was last told of; none before the first.
    upcoming: Option<Vec<Upcoming>>,
    /// The alarm each alarm ring is of, as it was when it started, by key.
    rang: BTreeMap<String, FakeAlarm>,
    presses: Vec<String>,
    logs: Vec<String>,
    /// What the node last asked to be saved, which a restart starts from.
    saved: Option<String>,
    clock: FakeClock,
    /// When the node asked to be woken by itself, in its own time.
    wake_at: i64,
    /// The build of the app it runs (kaylee: the newest it keeps); 0 for none.
    build: u32,
    /// False if it fails every fetch from it, as a peer whose file is gone.
    gives: bool,
    /// The fetches its node asked for: the build and the peer.
    fetches: Vec<(u32, String)>,
    /// The addresses each fetch was to try, in order.
    fetch_addrs: Vec<Vec<String>>,
    /// The newest build it fetched, kept in its folder until it runs one as new; 0 for none.
    downloaded: u32,
    /// The installs its node asked for.
    installs: Vec<u32>,
}

impl Dev {
    fn hears_bc(&self) -> bool {
        !self.deaf && !(self.asleep && self.deaf_asleep)
    }

    fn lan_ip(&self) -> Option<IpAddr> {
        self.lan.map(|l| l.1)
    }
}

enum Ev {
    Deliver {
        to: usize,
        bytes: Vec<u8>,
        via: Via,
    },
    RingEnded {
        dev: usize,
        key: String,
    },
    /// The accepting end of a link opens it, as the dialer's first bytes arrive.
    Accept {
        link: u64,
    },
    /// The app reports on its request to Clock. After an action on Clock's screen it reads the
    /// cards only then, so that the node knows the change for its own.
    ClockDone {
        dev: usize,
        ok: bool,
        screen: bool,
    },
    /// Clock posts "Snoozed alarm", naming the alarm and the minute it rings again.
    Snoozed {
        dev: usize,
        label: String,
        h: u8,
        mi: u8,
    },
    /// A fetch of the app ends: from this peer, or failed.
    Fetched {
        dev: usize,
        build: u32,
        from: String,
        ok: bool,
    },
}

struct Sim {
    t: i64,
    devs: Vec<Dev>,
    queue: Vec<(i64, Ev)>,
    /// Open links: id, then the dialing end and the accepting end.
    links: Vec<(u64, usize, usize)>,
    /// Links whose accepting end hasn't opened them yet.
    accepting: Vec<u64>,
    next_link: u64,
    /// The tailnet's subnet router for its LAN: kaylee.
    router: Option<usize>,
    /// How many messages were delivered.
    delivered: usize,
    /// Copies sent by unicast or link to a device that made them or passed them on: wasted.
    echoes: usize,
    /// True if each delivery is printed, for `TRACE=1 cargo test <name> -- --nocapture`.
    trace: bool,
}

/// Gets the label in a fake timer ring's key, `t:<label>@<end>`.
/// Ends the snooze of a fake alarm, as Clock does once it rings again or is dismissed: a
/// one-time alarm is then switched off, or deleted if a request made it.
fn end_snooze(alarms: &mut Vec<FakeAlarm>, i: usize) {
    let a = &mut alarms[i];
    a.snoozed = None;
    if a.days == 0 {
        a.on = false;
        if a.by_request {
            alarms.remove(i);
        }
    }
}

fn timer_label(key: &str) -> &str {
    key.strip_prefix("t:").unwrap().rsplit_once('@').unwrap().0
}

/// London's time zone around the scenarios: winter time, then summer time from 01:00 UTC on 28
/// March 2027 until 01:00 UTC on 31 October 2027.
fn london() -> Zone {
    Zone {
        base: 0,
        changes: vec![
            ZoneChange {
                at: 1_806_195_600_000,
                offset: 60,
            },
            ZoneChange {
                at: 1_824_944_400_000,
                offset: 0,
            },
        ],
    }
}

/// Checks whether two IPv4 addresses share a /24.
fn same_24(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a.octets()[..3] == b.octets()[..3],
        _ => false,
    }
}

impl Sim {
    fn new() -> Sim {
        Sim {
            t: T0,
            devs: vec![],
            queue: vec![],
            links: vec![],
            next_link: 1,
            accepting: vec![],
            router: None,
            delivered: 0,
            echoes: 0,
            trace: std::env::var_os("TRACE").is_some(),
        }
    }

    fn add(&mut self, id: &str, name: &'static str, link_host: bool) -> usize {
        let cfg = Config {
            id: id.into(),
            name: name.into(),
            link_host,
            clock: !link_host,
        };
        let saved = Saved {
            group: "Home Alarms".into(),
            ..Saved::default()
        };
        let mut node = Node::new(cfg.clone(), saved, self.t);
        node.set_zone(self.t, london());
        self.devs.push(Dev {
            node,
            cfg,
            name,
            lan: None,
            tail: None,
            router_via_tail: false,
            deaf_asleep: false,
            deaf: false,
            skew: 0,
            press_works: true,
            asleep: false,
            wakes: 0,
            over_links: 0,
            unicasts: 0,
            relayed_by_broadcast: vec![],
            dials: 0,
            awake_until: 0,
            rings: BTreeMap::new(),
            posted: BTreeMap::new(),
            upcoming: None,
            rang: BTreeMap::new(),
            presses: vec![],
            logs: vec![],
            saved: None,
            clock: FakeClock::default(),
            wake_at: i64::MAX,
            build: 0,
            gives: true,
            fetches: vec![],
            fetch_addrs: vec![],
            downloaded: 0,
            installs: vec![],
        });
        self.devs.len() - 1
    }

    /// Gives a device this build of the app: kaylee's as a new one is put in its folder, a
    /// device's as at its start.
    fn set_build(&mut self, d: usize, build: u32) {
        self.devs[d].build = build;
        let now = self.now(d);
        self.devs[d].node.set_build(now, build);
    }

    /// Pings the group from each of these devices, as the owner does from the app's screen, and
    /// runs 10 s for the answers: kaylee's tells each device which build it gives.
    fn ping_from(&mut self, ds: &[usize]) {
        for &d in ds {
            let now = self.now(d);
            self.devs[d].node.ping(now);
            self.settle_node(d);
        }
        self.run(10_000);
    }

    /// Taps the update button on device `d`, as the owner does on the app's screen.
    ///
    /// Returns what the tap does.
    fn owner_taps_update(&mut self, d: usize) -> UpdateTap {
        let now = self.now(d);
        let tap = self.devs[d].node.install_update(now);
        self.settle_node(d);
        tap
    }

    /// Gets the build device `d`'s screen offers to install; 0 for none.
    fn offered(&self, d: usize) -> u32 {
        self.devs[d].node.snapshot(self.now(d)).update
    }

    /// Installs the build the node last asked to: the app restarts with it, as Android does.
    fn install(&mut self, d: usize) {
        let build = *self.devs[d].installs.last().expect("an install asked for");
        self.devs[d].build = build;
        self.restart(d);
    }

    /// Puts a device on a LAN (its name and the device's address there) and the tailnet, or
    /// takes it off them, and tells its node. As the runtime does, a device whose addresses
    /// change reopens its links, through whatever route now reaches the other end.
    fn set_net(&mut self, d: usize, lan: Option<(&'static str, &str)>, tail: Option<&str>) {
        let dev = &mut self.devs[d];
        let before = (dev.lan, dev.tail);
        dev.lan = lan.map(|(n, a)| (n, a.parse().unwrap()));
        dev.tail = tail.map(|a| a.parse().unwrap());
        let moved = before != (dev.lan, dev.tail);
        let ends: Vec<usize> = self
            .links
            .iter()
            .filter(|l| l.1 == d || l.2 == d)
            .map(|l| if l.1 == d { l.2 } else { l.1 })
            .collect();
        if moved {
            self.unlink_all(d);
        }
        self.tell_addrs(d);
        if moved {
            for o in ends {
                let theirs = [self.devs[o].lan_ip(), self.devs[o].tail];
                if theirs
                    .iter()
                    .flatten()
                    .any(|ip| self.unicast(d, &ip.to_string()).is_some_and(|u| u.0 == o))
                {
                    self.link(d, o);
                }
            }
        }
    }

    fn tell_addrs(&mut self, d: usize) {
        let dev = &mut self.devs[d];
        let mut nets = vec![];
        if let Some((_, ip)) = dev.lan {
            nets.push(Net { ip, prefix: 24 });
        }
        if let Some(ip) = dev.tail {
            nets.push(Net { ip, prefix: 32 });
        }
        let now = self.t + dev.skew;
        dev.node.set_addrs(now, nets);
        dev.node.network_changed(now);
    }

    /// Restarts a device's app: a new node from what the old one last asked to save, as the
    /// app keeps it.
    fn restart(&mut self, d: usize) {
        self.unlink_all(d);
        let saved = self.devs[d]
            .saved
            .as_deref()
            .map(|j| serde_json::from_str(j).expect("saved state parses"))
            .unwrap_or_default();
        let now = self.now(d);
        let cfg = self.devs[d].cfg.clone();
        self.devs[d].node = Node::new(cfg, saved, now);
        self.devs[d].node.set_zone(now, london());
        let build = self.devs[d].build;
        self.devs[d].node.set_build(now, build);
        // As the runtime does: a download kept from before is the node's again.
        let kept = self.devs[d].downloaded;
        if kept > build {
            let path = format!("/downloads/{kept}.apk");
            self.devs[d].node.fetched(now, kept, path);
        }
        // A request under way when the app stopped is never reported.
        self.devs[d].clock.busy = None;
        self.devs[d].wake_at = i64::MAX;
        self.tell_addrs(d);
    }

    /// Reinstalls the app on device `d`: the same id (Android's `ANDROID_ID` for the app), no
    /// saved state, and the person types the group again. Clock keeps every alarm it had.
    fn reinstall(&mut self, d: usize) {
        self.devs[d].saved = None;
        self.restart(d);
        self.run(5_000);
        let now = self.now(d);
        self.devs[d].node.set_group(now, "Home Alarms");
    }

    /// Gets the device's own time.
    fn now(&self, d: usize) -> i64 {
        self.t + self.devs[d].skew
    }

    /// Gets where a unicast to `addr` from `from` arrives, from which address, and after how
    /// long, if it arrives anywhere.
    fn unicast(&self, from: usize, addr: &str) -> Option<(usize, IpAddr, i64)> {
        let ip: IpAddr = addr.parse().ok()?;
        let d = &self.devs[from];
        if let Some(o) = self.devs.iter().position(|x| x.tail == Some(ip)) {
            return d.tail.map(|src| (o, src, TAIL_LATENCY));
        }
        if self.via_tail(from, ip) {
            // Through Tailscale to the router itself, arriving from the sender's tailnet address.
            return Some((self.router?, d.tail?, TAIL_LATENCY));
        }
        // On the sender's own LAN, straight over Wi-Fi; nowhere if the sender is elsewhere.
        let (net, src) = d.lan?;
        if !same_24(src, ip) {
            return None;
        }
        let o = self.devs.iter().position(|x| x.lan == Some((net, ip)))?;
        Some((o, src, LATENCY))
    }

    /// Checks whether a unicast from `from` to `ip` goes through Tailscale: true if `ip` is the
    /// subnet router's LAN address, which the sender routes through Tailscale, and both are on
    /// the tailnet; false otherwise.
    fn via_tail(&self, from: usize, ip: IpAddr) -> bool {
        let d = &self.devs[from];
        let Some(r) = self.router else { return false };
        d.router_via_tail
            && d.tail.is_some()
            && r != from
            && self.devs[r].tail.is_some()
            && self.devs[r].lan.is_some_and(|l| l.1 == ip)
    }

    fn link(&mut self, a: usize, b: usize) {
        if self
            .links
            .iter()
            .any(|l| (l.1 == a && l.2 == b) || (l.1 == b && l.2 == a))
        {
            return;
        }
        let id = self.next_link;
        self.next_link += 1;
        self.links.push((id, a, b));
        self.accepting.push(id);
        // The dialer opens it at once; the far end once the handshake gets there.
        let after = self.link_ip(a, b).1;
        self.queue.push((self.t + after, Ev::Accept { link: id }));
        let now = self.now(a);
        self.devs[a].node.link_opened(now, id, true);
    }

    /// Closes every link of a device, as when it goes off every network.
    fn unlink_all(&mut self, d: usize) {
        let gone: Vec<(u64, usize, usize)> = self
            .links
            .iter()
            .filter(|l| l.1 == d || l.2 == d)
            .copied()
            .collect();
        self.links.retain(|l| l.1 != d && l.2 != d);
        for (id, a, b) in gone {
            let (ta, tb) = (self.now(a), self.now(b));
            self.devs[a].node.link_closed(ta, id);
            self.devs[b].node.link_closed(tb, id);
        }
    }

    /// Gets the address a link's far end sees this end at, and how long a message over the
    /// link takes.
    fn link_ip(&self, from: usize, to: usize) -> (IpAddr, i64) {
        let (a, b) = (&self.devs[from], &self.devs[to]);
        // A link runs over Tailscale if either end sends its traffic to the other that way.
        match (a.lan, b.lan) {
            (Some(x), Some(y)) if x.0 == y.0 && !self.via_tail(from, y.1) => {
                let back = if self.via_tail(to, x.1) {
                    TAIL_LATENCY
                } else {
                    LATENCY
                };
                (x.1, back)
            }
            _ => (
                a.tail
                    .or(a.lan_ip())
                    .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
                TAIL_LATENCY,
            ),
        }
    }

    fn other_end(&self, link: u64, me: usize) -> Option<usize> {
        let l = self.links.iter().find(|l| l.0 == link)?;
        Some(if l.1 == me { l.2 } else { l.1 })
    }

    fn deliver_later(&mut self, to: usize, bytes: Vec<u8>, via: Via, after: i64) {
        self.queue
            .push((self.t + after, Ev::Deliver { to, bytes, via }));
    }

    /// Counts a copy aimed at a device, by unicast or link, if that device already has it.
    fn count_echo(&mut self, to: usize, bytes: &[u8]) {
        let id = self.devs[to].node.id().to_string();
        if msg::decode(bytes).is_some_and(|m| m.from == id || m.rl.as_deref() == Some(id.as_str()))
        {
            self.echoes += 1;
        }
    }

    fn act(&mut self, d: usize) {
        let actions = self.devs[d].node.take_actions();
        for a in actions {
            match a {
                Action::Send { bytes, to } => {
                    // The LAN a relayed copy came from, which isn't broadcast onto again.
                    let not_onto = to.not_onto.and_then(|ip| {
                        self.devs
                            .iter()
                            .find(|x| x.lan_ip() == Some(ip))
                            .and_then(|x| x.lan)
                            .map(|l| l.0)
                    });
                    let onto = self.devs[d].lan.is_some_and(|l| not_onto != Some(l.0));
                    if to.broadcast
                        && onto
                        && let Some(m) = msg::decode(&bytes)
                        && m.rl.is_some()
                    {
                        self.devs[d].relayed_by_broadcast.push(m.from);
                    }
                    for o in 0..self.devs.len() {
                        if o == d {
                            continue;
                        }
                        let same_lan = matches!(
                            (self.devs[d].lan, self.devs[o].lan),
                            (Some(x), Some(y)) if x.0 == y.0
                        );
                        if to.broadcast && onto && same_lan && self.devs[o].hears_bc() {
                            let src = self.devs[d].lan_ip().unwrap();
                            self.deliver_later(o, bytes.clone(), Via::Udp(src), LATENCY);
                        }
                    }
                    self.devs[d].unicasts += to.addrs.len();
                    for addr in &to.addrs {
                        if let Some((o, src, after)) = self.unicast(d, addr) {
                            self.count_echo(o, &bytes);
                            self.deliver_later(o, bytes.clone(), Via::Udp(src), after);
                        }
                    }
                    let ends: Vec<(u64, usize)> = self
                        .links
                        .iter()
                        .filter(|l| l.1 == d || (l.2 == d && !self.accepting.contains(&l.0)))
                        .filter(|l| to.links.contains(&l.0))
                        .map(|l| (l.0, self.other_end(l.0, d).unwrap()))
                        .collect();
                    for (id, o) in ends {
                        self.count_echo(o, &bytes);
                        let (ip, after) = self.link_ip(d, o);
                        self.deliver_later(o, bytes.clone(), Via::Link(id, ip), after);
                    }
                }
                Action::Press(keys) => self.press(d, keys),
                Action::Silence(by) => {
                    // As the app does: every ring the shade shows that was posted by then.
                    let dev = &self.devs[d];
                    let keys: Vec<String> = dev
                        .rings
                        .keys()
                        .filter(|k| dev.posted.get(*k).is_some_and(|p| *p <= by))
                        .cloned()
                        .collect();
                    if !keys.is_empty() {
                        let now = self.now(d);
                        self.devs[d].node.silencing(now, keys.clone());
                        self.press(d, keys);
                    }
                }
                Action::Link { addrs, .. } => {
                    self.devs[d].dials += usize::from(!addrs.is_empty());
                    if let Some(o) = addrs.iter().find_map(|a| self.unicast(d, a).map(|x| x.0)) {
                        self.link(d, o);
                    }
                }
                Action::Save(json) => self.devs[d].saved = Some(json),
                Action::Unlink(peer) => {
                    // As the runtime does: the links this device opened to that peer close.
                    let gone: Vec<(u64, usize, usize)> = self
                        .links
                        .iter()
                        .filter(|l| l.1 == d && self.devs[l.2].node.id() == peer)
                        .copied()
                        .collect();
                    self.links.retain(|l| !gone.contains(l));
                    for (id, a, b) in gone {
                        let (ta, tb) = (self.now(a), self.now(b));
                        self.devs[a].node.link_closed(ta, id);
                        self.devs[b].node.link_closed(tb, id);
                    }
                }
                Action::Status => {}
                Action::Log(l) => self.devs[d].logs.push(l),
                Action::Clock(req) => self.clock_request(d, req),
                Action::WakeAt(at) => self.devs[d].wake_at = at,
                Action::Fetch { build, from, addrs } => {
                    self.devs[d].fetches.push((build, from.clone()));
                    self.devs[d].fetch_addrs.push(addrs.clone());
                    // As the runtime does: the first address that answers gives it, if it has
                    // it. A fetch takes 3 s; one that fails, as long.
                    let ok = addrs
                        .iter()
                        .filter_map(|a| self.unicast(d, a))
                        .any(|(o, _, _)| {
                            self.devs[o].node.id() == from
                                && self.devs[o].gives
                                && self.devs[o].build == build
                        });
                    let ev = Ev::Fetched {
                        dev: d,
                        build,
                        from,
                        ok,
                    };
                    self.queue.push((self.t + 3_000, ev));
                }
                Action::Install { build, .. } => self.devs[d].installs.push(build),
            }
        }
    }

    /// Presses Stop on these rings on device `d`.
    fn press(&mut self, d: usize, keys: Vec<String>) {
        for k in keys {
            self.devs[d].presses.push(k.clone());
            if self.devs[d].press_works && self.devs[d].rings.contains_key(&k) {
                self.queue
                    .push((self.t + PRESS_MS, Ev::RingEnded { dev: d, key: k }));
            }
        }
    }

    /// Gets the "Upcoming alarm" notifications device `d`'s Clock shows: one for each alarm on
    /// that rings under 2 h from now and isn't snoozed.
    fn upcoming_now(&self, d: usize) -> Vec<Upcoming> {
        let now = self.now(d);
        let c = &self.devs[d].clock;
        if c.no_upcoming {
            return vec![];
        }
        c.alarms
            .iter()
            .filter(|a| a.on && a.snoozed.is_none() && a.next > now && a.next - now <= UPCOMING_MS)
            .map(|a| Upcoming {
                at: a.next,
                label: a.label.clone(),
            })
            .collect()
    }

    /// Tells device `d`'s node of its "Upcoming alarm" notifications if they changed, as the
    /// app's notification listener does; a new one wakes a sleeping device for a moment.
    fn report_upcoming(&mut self, d: usize) {
        let now_shown = Some(self.upcoming_now(d));
        if self.devs[d].upcoming == now_shown {
            return;
        }
        let t = self.t;
        let now = self.now(d);
        let dev = &mut self.devs[d];
        dev.upcoming = now_shown.clone();
        dev.node.upcoming_shown(now, now_shown);
        if dev.asleep {
            if t >= dev.awake_until {
                dev.wakes += 1;
            }
            dev.awake_until = dev.awake_until.max(t + WAKE_MS);
        }
        if dev.node.next_due() <= now {
            dev.node.tick(now);
        }
    }

    /// Runs the group for `ms` milliseconds.
    fn run(&mut self, ms: i64) {
        let end = self.t + ms;
        for step in 0.. {
            assert!(
                step < 200_000,
                "the group never settles: {} events queued",
                self.queue.len()
            );
            for d in 0..self.devs.len() {
                self.report_upcoming(d);
                let now = self.now(d);
                if !self.devs[d].asleep && self.devs[d].node.next_due() <= now {
                    self.devs[d].node.tick(now);
                }
                self.act(d);
            }
            self.clock_rings();
            self.timer_rings();
            self.self_wakes();
            let next_ev = self
                .queue
                .iter()
                .map(|e| e.0)
                .chain(self.devs.iter().flat_map(|d| {
                    let t = self.t;
                    let rings = d
                        .clock
                        .alarms
                        .iter()
                        .flat_map(|a| a.on.then_some(a.next).into_iter().chain(a.snoozed));
                    // When each alarm's "Upcoming alarm" is posted.
                    let posts = d
                        .clock
                        .alarms
                        .iter()
                        .filter(|a| a.on && !d.clock.no_upcoming)
                        .map(|a| a.next - UPCOMING_MS)
                        .filter(move |&p| p > t);
                    let rings = rings.chain(posts);
                    let ends = d.clock.timers.iter().filter_map(|t| match t.state {
                        Fake::Running(e) => Some(e),
                        _ => None,
                    });
                    rings.chain(ends).chain([d.wake_at.saturating_sub(d.skew)])
                }))
                .min()
                .unwrap_or(i64::MAX);
            let next_tick = (0..self.devs.len())
                .filter(|d| !self.devs[*d].asleep)
                .map(|d| {
                    self.devs[d]
                        .node
                        .next_due()
                        .saturating_sub(self.devs[d].skew)
                })
                .min()
                .unwrap_or(i64::MAX);
            let next = next_ev.min(next_tick).max(self.t);
            if next > end {
                self.t = end;
                return;
            }
            self.t = next;
            let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue)
                .into_iter()
                .partition(|e| e.0 <= self.t);
            self.queue = rest;
            for (_, ev) in due {
                match ev {
                    Ev::Deliver { to, bytes, via } => {
                        self.delivered += 1;
                        if self.trace {
                            let text = String::from_utf8_lossy(&bytes);
                            eprintln!(
                                "{:>8} {:<11} {via:?} {text}",
                                self.t - T0,
                                self.devs[to].name
                            );
                        }
                        let now = self.now(to);
                        self.devs[to].node.receive(now, &bytes, via);
                        if matches!(via, Via::Link(..)) {
                            self.devs[to].over_links += 1;
                        }
                        let t = self.t;
                        let dev = &mut self.devs[to];
                        if dev.asleep {
                            // Awake for a moment: whatever is due runs, then it sleeps again.
                            if t >= dev.awake_until {
                                dev.wakes += 1;
                            }
                            dev.awake_until = dev.awake_until.max(t + WAKE_MS);
                        }
                        // As the runtime does after every event.
                        if dev.node.next_due() <= now {
                            dev.node.tick(now);
                        }
                    }
                    Ev::RingEnded { dev, key } => {
                        if self.devs[dev].rings.remove(&key).is_some() {
                            let now = self.now(dev);
                            self.devs[dev].node.ring_ended(now, &key);
                            if self.timer_stopped(dev, &key) {
                                self.timers_changed(dev);
                            }
                        }
                    }
                    Ev::Snoozed { dev, label, h, mi } => {
                        let now = self.now(dev);
                        self.devs[dev].node.snoozed(now, &label, h, mi);
                    }
                    Ev::Fetched {
                        dev,
                        build,
                        from,
                        ok,
                    } => {
                        let now = self.now(dev);
                        if ok {
                            if self.devs[dev].cfg.link_host {
                                self.devs[dev].build = build;
                            } else {
                                self.devs[dev].downloaded = build;
                            }
                            let path = format!("/downloads/{build}.apk");
                            self.devs[dev].node.fetched(now, build, path);
                        } else {
                            let why = "connection refused".to_string();
                            self.devs[dev].node.fetch_failed(now, build, &from, &why);
                        }
                        // As the runtime does, with the device kept awake until it has.
                        self.devs[dev].node.tick(now);
                    }
                    Ev::Accept { link } => {
                        self.accepting.retain(|l| *l != link);
                        if let Some(&(_, _, b)) = self.links.iter().find(|l| l.0 == link) {
                            let now = self.now(b);
                            self.devs[b].node.link_opened(now, link, false);
                        }
                    }
                    Ev::ClockDone { dev, ok, screen } => {
                        if self.devs[dev].clock.busy.take().is_some() {
                            let now = self.now(dev);
                            let node = &mut self.devs[dev].node;
                            node.clock_done(now, ok);
                            if screen && ok {
                                self.clock_changed(dev);
                            }
                            // The app tells Clock's timers again once a request is done.
                            self.timers_changed(dev);
                            let node = &mut self.devs[dev].node;
                            if node.next_due() <= now {
                                node.tick(now);
                            }
                        }
                    }
                }
            }
        }
    }

    fn ring(&mut self, d: usize, key: &str, kind: RingKind) {
        self.ring_labelled(d, key, kind, "Bins");
    }

    /// Rings on device `d` that its app missed: Clock rings, and the node is never told.
    fn ring_unseen(&mut self, d: usize, key: &str, kind: RingKind) {
        self.devs[d].rings.insert(key.into(), kind);
        let now = self.now(d);
        self.devs[d].posted.insert(key.into(), now);
    }

    fn ring_labelled(&mut self, d: usize, key: &str, kind: RingKind, label: &str) {
        self.devs[d].asleep = false;
        self.devs[d].rings.insert(key.into(), kind);
        let now = self.now(d);
        self.devs[d].posted.insert(key.into(), now);
        self.devs[d]
            .node
            .ring_started(now, key.into(), kind, label.into());
    }

    /// A person presses Stop (or Snooze) in Clock on device `d`.
    fn person_stops(&mut self, d: usize, key: &str) {
        assert!(
            self.devs[d].rings.remove(key).is_some(),
            "{} isn't ringing {key}",
            self.devs[d].name
        );
        let now = self.now(d);
        self.devs[d].node.ring_ended(now, key);
        if self.timer_stopped(d, key) {
            self.timers_changed(d);
        }
    }

    /// A person presses Snooze in Clock on device `d`: the alarm rings again 10 minutes later,
    /// with the seconds dropped, and Clock posts "Snoozed alarm" 0.25 s after the ring ends.
    fn person_snoozes(&mut self, d: usize, key: &str) {
        let a = self.devs[d]
            .rang
            .get(key)
            .unwrap_or_else(|| panic!("{} rings no alarm {key}", self.devs[d].name))
            .clone();
        self.person_stops(d, key);
        let now = self.now(d);
        let z = (now + 10 * MIN) / MIN * MIN;
        let next = if a.days == 0 {
            Sim::next_ring(now, a.h, a.mi, 0)
        } else {
            a.next
        };
        let c = &mut self.devs[d].clock;
        match c
            .alarms
            .iter_mut()
            .find(|x| (x.h, x.mi, x.days) == (a.h, a.mi, a.days) && x.label == a.label)
        {
            Some(x) => {
                x.on = true;
                x.next = next;
                x.snoozed = Some(z);
            }
            // A one-time alarm stays in Clock while snoozed.
            None => c.alarms.push(FakeAlarm {
                on: true,
                next,
                snoozed: Some(z),
                ..a.clone()
            }),
        }
        let lm = london().local_min(z).rem_euclid(1_440);
        self.queue.push((
            self.t + 250,
            Ev::Snoozed {
                dev: d,
                label: a.label,
                h: (lm / 60) as u8,
                mi: (lm % 60) as u8,
            },
        ));
    }

    /// A person presses "Dismiss alarm" on "Snoozed alarm" on device `d`.
    fn person_ends_snooze(&mut self, d: usize, label: &str) {
        let c = &mut self.devs[d].clock;
        let i = c
            .alarms
            .iter()
            .position(|a| a.snoozed.is_some() && a.label == label)
            .unwrap_or_else(|| panic!("nothing snoozed is labelled {label}"));
        end_snooze(&mut c.alarms, i);
        let now = self.now(d);
        self.devs[d].node.snooze_gone(now, label);
        self.clock_changed(d);
        self.settle_node(d);
    }

    /// Gets whether device `d` has a snoozed alarm with this label.
    fn snoozed(&self, d: usize, label: &str) -> bool {
        self.devs[d]
            .clock
            .alarms
            .iter()
            .any(|a| a.snoozed.is_some() && a.label == label)
    }

    fn ringing(&self, d: usize) -> bool {
        !self.devs[d].rings.is_empty()
    }

    fn view(&self, viewer: usize, of: usize) -> Option<alarm_sync_core::node::DeviceView> {
        let id = self.devs[of].node.id().to_string();
        let now = self.now(viewer);
        let s = self.devs[viewer].node.snapshot(now);
        s.devices.into_iter().find(|d| d.id == id)
    }

    fn presence(&self, viewer: usize, of: usize) -> Presence {
        self.view(viewer, of)
            .map(|d| d.presence)
            .unwrap_or(Presence::NotHeard)
    }

    /// Puts phones to sleep: screens off, CPUs suspended.
    fn sleep(&mut self, ds: &[usize]) {
        for d in ds {
            self.devs[*d].asleep = true;
        }
    }

    /// Runs what the runtime runs after every event: the tick, if due, and its actions.
    fn settle_node(&mut self, d: usize) {
        self.report_upcoming(d);
        let now = self.now(d);
        if self.devs[d].node.next_due() <= now {
            self.devs[d].node.tick(now);
        }
        self.act(d);
    }

    /// Gets when a fake alarm next rings after `now`, by the device's clock.
    fn next_ring(now: i64, h: u8, mi: u8, days: u8) -> i64 {
        let z = london();
        if days == 0 {
            z.next_hm(now, h, mi)
        } else {
            z.next_on_days(now, h, mi, days)
        }
    }

    /// Gets the cards Clock's list shows on device `d`, as the accessibility service reads them.
    fn cards(&self, d: usize) -> Vec<Card> {
        let z = london();
        let now = self.now(d);
        let today = z.local_min(now).div_euclid(1_440);
        self.devs[d]
            .clock
            .alarms
            .iter()
            .map(|a| {
                let day = z.local_min(a.next).div_euclid(1_440);
                Card {
                    hour: a.h,
                    minutes: a.mi,
                    label: a.label.clone(),
                    on: a.on,
                    day: if !a.on {
                        CardDay::NotScheduled
                    } else if a.days != 0 {
                        CardDay::Days { days: a.days }
                    } else if day == today {
                        CardDay::Today
                    } else {
                        CardDay::Tomorrow
                    },
                }
            })
            .collect()
    }

    /// Tells device `d`'s node what changed in its Clock: while Clock is on screen, its cards.
    fn clock_changed(&mut self, d: usize) {
        let now = self.now(d);
        let c = &self.devs[d].clock;
        if c.open && c.tab == Tab::Alarms {
            let cards = self.cards(d);
            self.devs[d].node.clock_cards(now, &cards);
        }
        self.view_changed(d);
    }

    /// Tells device `d`'s node what Clock's screen shows, if that changed, as the app does: the
    /// alarm list while its tab shows cards, and the Timers tab, by its cards or its keypad.
    fn view_changed(&mut self, d: usize) {
        let now = self.now(d);
        let c = &mut self.devs[d].clock;
        let view = (
            c.open && c.tab == Tab::Alarms && !c.alarms.is_empty(),
            c.open && c.tab == Tab::Timers,
        );
        if view != c.view {
            c.view = view;
            self.devs[d].node.clock_view(now, view.0, view.1);
        }
    }

    /// Brings Clock forward on device `d` at `tab` for the app, or changes its tab while it is
    /// forward, as `SHOW_ALARMS` and `SHOW_TIMERS` do. True, as the app says, once Clock came
    /// on screen, or once a tab changed to shows its cards. A locked device refuses it.
    fn show(&mut self, d: usize, tab: Tab) -> bool {
        let now = self.now(d);
        let c = &mut self.devs[d].clock;
        let was_open = c.open;
        if !was_open {
            if !c.unlocked {
                return false;
            }
            c.open = true;
            c.brought = true;
            c.forward_at.push(now);
            c.tab = tab;
            // The app sees Clock come on screen before it reports the request done.
            self.devs[d].node.clock_shown(now, true);
        } else {
            assert!(c.brought, "a tab changed under a person using Clock");
            c.tab = tab;
        }
        self.clock_changed(d);
        self.timers_changed(d);
        let v = self.devs[d].clock.view;
        !was_open || if tab == Tab::Alarms { v.0 } else { v.1 }
    }

    /// Checks that device `d`'s Clock shows the alarm list, for a request on it.
    fn assert_alarms_shown(c: &FakeClock, req: &ClockRequest) {
        assert!(
            c.open && c.view.0,
            "{req:?} on Clock's screen while it doesn't show its alarm list"
        );
    }

    /// Makes a request to device `d`'s Clock, as the app does, and reports on it as the app
    /// does: once the next alarm changes, or after waiting 3 s.
    fn clock_request(&mut self, d: usize, req: ClockRequest) {
        let now = self.now(d);
        let before = self.seen_timers(d);
        let c = &mut self.devs[d].clock;
        c.requests.push(req.clone());
        if c.busy.is_some() {
            c.dropped += 1;
            return;
        }
        let screen = matches!(
            req,
            ClockRequest::SwitchOff { .. }
                | ClockRequest::SetDays { .. }
                | ClockRequest::DeleteAlarm { .. }
                | ClockRequest::TimerCard { .. }
                | ClockRequest::ShowAlarms
                | ClockRequest::ShowTimers
                | ClockRequest::LeaveClock
        );
        let timers = matches!(
            req,
            ClockRequest::StartTimer { .. } | ClockRequest::PressTimer { .. }
        );
        // The app refuses it at once on a locked device.
        let at_once = matches!(req, ClockRequest::ShowAlarms | ClockRequest::ShowTimers);
        let ok = match req {
            ClockRequest::ShowAlarms => self.show(d, Tab::Alarms),
            ClockRequest::ShowTimers => self.show(d, Tab::Timers),
            ClockRequest::LeaveClock => {
                let c = &mut self.devs[d].clock;
                assert!(
                    c.open && c.brought,
                    "left a Clock the app didn't bring forward"
                );
                c.open = false;
                c.brought = false;
                self.devs[d].node.clock_shown(now, false);
                self.view_changed(d);
                true
            }
            req => self.clock_acts(d, req),
        };
        self.devs[d].clock.busy = Some(ok);
        if ok && timers {
            // The app reads the notification as it changes, before it reports the request done;
            // a late one still shows the timers as they were before the request.
            if self.devs[d].clock.late {
                self.devs[d].node.timers_seen(now, before.0, before.1);
            } else {
                self.timers_changed(d);
            }
        } else if ok && !screen {
            self.clock_changed(d);
        }
        let after = if ok || at_once {
            CLOCK_MS
        } else {
            CLOCK_WAIT_MS
        };
        self.queue
            .push((self.t + after, Ev::ClockDone { dev: d, ok, screen }));
    }

    /// Makes a request that changes device `d`'s alarms or timers, as Clock does: true if it
    /// took.
    fn clock_acts(&mut self, d: usize, req: ClockRequest) -> bool {
        let now = self.now(d);
        let t = self.t;
        let req_copy = req.clone();
        let c = &mut self.devs[d].clock;
        match req {
            ClockRequest::SetAlarm {
                hour,
                minutes,
                days,
                label,
            } => {
                let next = Sim::next_ring(now, hour, minutes, days);
                match c
                    .alarms
                    .iter_mut()
                    .find(|a| (a.h, a.mi, a.days) == (hour, minutes, days) && a.label == label)
                {
                    Some(a) => {
                        // Clock deletes the alarm's instances, a snoozed one included.
                        if a.snoozed.take().is_some() {
                            c.snoozes_lost += 1;
                        }
                        a.on = true;
                        a.next = next;
                    }
                    None => c.alarms.push(FakeAlarm {
                        h: hour,
                        mi: minutes,
                        days,
                        label,
                        on: true,
                        by_request: true,
                        next,
                        snoozed: None,
                    }),
                }
                true
            }
            ClockRequest::Dismiss {
                label,
                hour,
                minutes,
            } => {
                if !c.open {
                    c.shown += 1;
                }
                let found: Vec<usize> = (0..c.alarms.len())
                    .filter(|i| {
                        let a = &c.alarms[*i];
                        a.on && if label.is_empty() {
                            (a.h, a.mi) == (hour, minutes)
                        } else {
                            a.label == label
                        }
                    })
                    .collect();
                match found[..] {
                    [i] if c.alarms[i].snoozed.is_some() => {
                        // Its next instance is the snoozed one.
                        c.snoozes_lost += 1;
                        c.alarms[i].snoozed = None;
                        true
                    }
                    [i] if c.alarms[i].next - now <= DAY => {
                        let a = &mut c.alarms[i];
                        if a.days != 0 {
                            a.next = Sim::next_ring(a.next, a.h, a.mi, a.days);
                        } else if a.by_request {
                            c.alarms.remove(i);
                        } else {
                            a.on = false;
                        }
                        true
                    }
                    [_] | [] => false,
                    _ => {
                        c.pickers += 1;
                        false
                    }
                }
            }
            ClockRequest::SwitchOff {
                hour,
                minutes,
                days,
                label,
            } => {
                Self::assert_alarms_shown(c, &req_copy);
                match c
                    .alarms
                    .iter_mut()
                    .find(|a| (a.h, a.mi, a.days) == (hour, minutes, days) && a.label == label)
                {
                    Some(a) => {
                        if a.snoozed.take().is_some() {
                            c.snoozes_lost += 1;
                        }
                        a.on = false;
                        a.next = Sim::next_ring(now, a.h, a.mi, a.days);
                        true
                    }
                    None => false,
                }
            }
            ClockRequest::SetDays {
                hour,
                minutes,
                label,
                from,
                days,
            } => {
                Self::assert_alarms_shown(c, &req_copy);
                match c
                    .alarms
                    .iter_mut()
                    .find(|a| (a.h, a.mi, a.days) == (hour, minutes, from) && a.label == label)
                {
                    Some(a) => {
                        // Saving in the editor switches the alarm on.
                        a.days = days;
                        a.on = true;
                        a.next = Sim::next_ring(now, a.h, a.mi, days);
                        true
                    }
                    None => false,
                }
            }
            ClockRequest::DeleteAlarm {
                hour,
                minutes,
                days,
                label,
            } => {
                Self::assert_alarms_shown(c, &req_copy);
                if c.deletes_fail {
                    return false;
                }
                match c
                    .alarms
                    .iter()
                    .position(|a| (a.h, a.mi, a.days) == (hour, minutes, days) && a.label == label)
                {
                    Some(i) => {
                        if c.alarms[i].snoozed.is_some() {
                            c.snoozes_lost += 1;
                        }
                        c.alarms.remove(i);
                        true
                    }
                    None => false,
                }
            }
            ClockRequest::StartTimer { .. } if c.starts_fail => false,
            ClockRequest::StartTimer { seconds, label } => {
                let len = i64::from(seconds) * 1000;
                // A reset timer with the same length and label is started again.
                match c
                    .timers
                    .iter_mut()
                    .find(|x| x.state == Fake::Reset && x.len == len && x.label == label)
                {
                    Some(x) => x.state = Fake::Running(t + len),
                    None => c.timers.push(FakeTimer {
                        label,
                        len,
                        state: Fake::Running(t + len),
                        by_request: true,
                    }),
                }
                // Clock hides its notification while open: on another tab, the app can't see
                // the timer start.
                !c.open || c.tab == Tab::Timers
            }
            ClockRequest::PressTimer { label, button } => {
                assert!(
                    !c.open,
                    "a press on the timers notification, which Clock hides while open"
                );
                let unexpired: Vec<usize> = (0..c.timers.len())
                    .filter(|&i| matches!(c.timers[i].state, Fake::Running(_) | Fake::Paused(_)))
                    .collect();
                match (button, &unexpired[..]) {
                    (TimerButton::ResetAll, [_, _, ..]) => {
                        for i in unexpired {
                            c.timers[i].state = Fake::Reset;
                        }
                        true
                    }
                    (TimerButton::ResetAll, _) => false,
                    (_, [i]) => {
                        let x = &mut c.timers[*i];
                        let paused = matches!(x.state, Fake::Paused(_));
                        // A paused timer's notification hides its label.
                        assert!(paused || x.label == label, "pressed on {:?}", x.label);
                        match (x.state, button) {
                            (Fake::Running(e), TimerButton::Pause) => {
                                x.state = Fake::Paused(e - t);
                                true
                            }
                            (Fake::Paused(p), TimerButton::Resume) => {
                                x.state = Fake::Running(t + p);
                                true
                            }
                            (Fake::Running(e), TimerButton::AddMinute) => {
                                x.state = Fake::Running(e + MIN);
                                true
                            }
                            (Fake::Paused(_), TimerButton::Reset) => {
                                x.state = Fake::Reset;
                                true
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                }
            }
            ClockRequest::TimerCard {
                label,
                state,
                button,
            } => {
                assert!(
                    c.open && c.view.1,
                    "a timer card pressed while Clock's screen shows none"
                );
                let is = |f: Fake| match f {
                    Fake::Running(_) => TimerState::Running,
                    Fake::Paused(_) => TimerState::Paused,
                    Fake::Reset => TimerState::Reset,
                    Fake::Ringing(_) => TimerState::Ringing,
                };
                match c
                    .timers
                    .iter()
                    .position(|x| x.label == label && is(x.state) == state)
                {
                    None => false,
                    Some(i) => {
                        let x = &mut c.timers[i];
                        match (x.state, button) {
                            (_, TimerButton::Delete) => {
                                c.timers.remove(i);
                            }
                            (_, TimerButton::Reset) => x.state = Fake::Reset,
                            (Fake::Running(e), TimerButton::Pause) => x.state = Fake::Paused(e - t),
                            (Fake::Paused(p), TimerButton::Resume) => {
                                x.state = Fake::Running(t + p)
                            }
                            (Fake::Running(e), TimerButton::AddMinute) => {
                                x.state = Fake::Running(e + MIN)
                            }
                            (s, b) => panic!("{b:?} on a card that is {s:?}"),
                        }
                        true
                    }
                }
            }
            ClockRequest::DismissUpcoming { label, at } => {
                // Its "Upcoming alarm" notification's "Dismiss alarm": as DISMISS_ALARM does to
                // that alarm, showing nothing.
                let shown =
                    |a: &FakeAlarm| a.on && a.snoozed.is_none() && a.label == label && a.next == at;
                match c.alarms.iter().position(shown) {
                    Some(i) if !c.no_upcoming && !c.upcoming_fails && at - now <= UPCOMING_MS => {
                        let a = &mut c.alarms[i];
                        if a.days != 0 {
                            a.next = Sim::next_ring(a.next, a.h, a.mi, a.days);
                        } else if a.by_request {
                            c.alarms.remove(i);
                        } else {
                            a.on = false;
                        }
                        true
                    }
                    _ => false,
                }
            }
            ClockRequest::EndSnooze { label } => {
                match c
                    .alarms
                    .iter()
                    .position(|a| a.snoozed.is_some() && a.label == label)
                {
                    Some(i) => {
                        end_snooze(&mut c.alarms, i);
                        // The app sees "Snoozed alarm" go before it reports the request done.
                        self.devs[d].node.snooze_gone(now, &label);
                        true
                    }
                    None => false,
                }
            }
            ClockRequest::ShowAlarms | ClockRequest::ShowTimers | ClockRequest::LeaveClock => {
                unreachable!("made on Clock's screen")
            }
        }
    }

    /// Rings every fake alarm that is due. As Clock does, a repeating alarm moves on to its
    /// next ring; a one-time alarm made by a request is deleted, and one made by hand switched
    /// off.
    fn clock_rings(&mut self) {
        for d in 0..self.devs.len() {
            let now = self.now(d);
            let snoozes: Vec<(usize, FakeAlarm)> = self.devs[d]
                .clock
                .alarms
                .iter()
                .enumerate()
                .filter(|(_, a)| a.snoozed.is_some_and(|z| z <= now))
                .map(|(i, a)| (i, a.clone()))
                .collect();
            for (i, _) in snoozes.iter().rev() {
                end_snooze(&mut self.devs[d].clock.alarms, *i);
            }
            let due: Vec<FakeAlarm> = self.devs[d]
                .clock
                .alarms
                .iter()
                .filter(|a| a.on && a.next <= now)
                .cloned()
                .collect();
            if due.is_empty() && snoozes.is_empty() {
                continue;
            }
            self.devs[d].clock.alarms.retain_mut(|a| {
                if !(a.on && a.next <= now) {
                    return true;
                }
                if a.days != 0 {
                    a.next = Sim::next_ring(a.next, a.h, a.mi, a.days);
                    return true;
                }
                a.on = false;
                !a.by_request
            });
            for (_, a) in snoozes {
                let z = a.snoozed.expect("snoozed");
                // "Snoozed alarm" goes as the alarm rings again.
                self.devs[d].node.snooze_gone(now, &a.label);
                let key = format!("{}@{z}", a.label);
                self.devs[d].rang.insert(key.clone(), a.clone());
                self.ring_labelled(d, &key, RingKind::Alarm, &a.label);
            }
            for a in due {
                let key = format!("{}@{}", a.label, a.next);
                self.devs[d].rang.insert(key.clone(), a.clone());
                self.ring_labelled(d, &key, RingKind::Alarm, &a.label);
            }
            self.clock_changed(d);
            self.settle_node(d);
        }
    }

    /// Rings every fake timer that reaches zero, as Clock does: its notification moves from the
    /// running ones to the ringing ones.
    fn timer_rings(&mut self) {
        for d in 0..self.devs.len() {
            let t = self.t;
            let due: Vec<String> = self.devs[d]
                .clock
                .timers
                .iter_mut()
                .filter_map(|x| match x.state {
                    Fake::Running(e) if e <= t => {
                        x.state = Fake::Ringing(e);
                        Some(format!("t:{}@{e}", x.label))
                    }
                    _ => None,
                })
                .collect();
            if due.is_empty() {
                continue;
            }
            for key in due {
                let label = timer_label(&key).to_string();
                self.ring_labelled(d, &key, RingKind::Timer, &label);
            }
            self.timers_changed(d);
            self.settle_node(d);
        }
    }

    /// Takes a ringing timer's ring as ended: Clock deletes one a request started, and resets
    /// one started by hand. Returns true if the ring was a timer's.
    fn timer_stopped(&mut self, d: usize, key: &str) -> bool {
        let Some(rest) = key.strip_prefix("t:") else {
            return false;
        };
        let (label, end) = rest.rsplit_once('@').unwrap();
        let end: i64 = end.parse().unwrap();
        let c = &mut self.devs[d].clock;
        if let Some(i) = c
            .timers
            .iter()
            .position(|x| x.label == label && x.state == Fake::Ringing(end))
        {
            if c.timers[i].by_request {
                c.timers.remove(i);
            } else {
                c.timers[i].state = Fake::Reset;
            }
        }
        true
    }

    /// Gets Clock's timers on device `d` as the app sees them: on its screen while it is open,
    /// every card; otherwise on its notifications, which hide a paused timer's label and leave
    /// reset ones out. Returns them, and true for the notifications' whole view.
    fn seen_timers(&self, d: usize) -> (Vec<SeenTimer>, bool) {
        let dev = &self.devs[d];
        let now = self.now(d);
        let open = dev.clock.open;
        let seen = dev
            .clock
            .timers
            .iter()
            .filter_map(|x| {
                let (state, end, left) = match x.state {
                    Fake::Running(e) => (TimerState::Running, e + dev.skew, 0),
                    Fake::Paused(p) => (TimerState::Paused, 0, p),
                    Fake::Reset if open => (TimerState::Reset, 0, 0),
                    Fake::Reset => return None,
                    Fake::Ringing(e) => (TimerState::Ringing, e + dev.skew, 0),
                };
                let hidden = !open && state == TimerState::Paused;
                Some(SeenTimer {
                    label: if hidden {
                        String::new()
                    } else {
                        x.label.clone()
                    },
                    state,
                    end,
                    left,
                })
            })
            .collect();
        let _ = now;
        (seen, !open)
    }

    /// Tells device `d`'s node what its Clock's timers are now.
    fn timers_changed(&mut self, d: usize) {
        let c = &self.devs[d].clock;
        if !c.open || c.tab == Tab::Timers {
            let (seen, whole) = self.seen_timers(d);
            let now = self.now(d);
            self.devs[d].node.timers_seen(now, seen, whole);
        }
        self.view_changed(d);
    }

    /// A person starts a timer in Clock on device `d`.
    fn person_starts_timer(&mut self, d: usize, label: &str, ms: i64) {
        let t = self.t;
        self.devs[d].asleep = false;
        self.devs[d].clock.timers.push(FakeTimer {
            label: label.into(),
            len: ms,
            state: Fake::Running(t + ms),
            by_request: false,
        });
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// A person presses a button on a timer in Clock on device `d`.
    fn person_presses_timer(&mut self, d: usize, label: &str, button: TimerButton) {
        let t = self.t;
        let x = self.devs[d]
            .clock
            .timers
            .iter_mut()
            .find(|x| x.label == label && x.state != Fake::Reset)
            .expect("no such timer in Clock");
        x.state = match (x.state, button) {
            (Fake::Running(e), TimerButton::Pause) => Fake::Paused(e - t),
            (Fake::Paused(p), TimerButton::Resume) => Fake::Running(t + p),
            (Fake::Running(e), TimerButton::AddMinute) => Fake::Running(e + MIN),
            (_, TimerButton::Reset) => Fake::Reset,
            (s, b) => panic!("{b:?} on a timer that is {s:?}"),
        };
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// A person presses Delete on a timer's card on Clock's screen on device `d`, with Clock
    /// showing its Timers tab: the app tells the node of the card, as it read last.
    fn person_deletes_timer(&mut self, d: usize, label: &str) {
        let c = &self.devs[d].clock;
        assert!(
            c.open && c.tab == Tab::Timers,
            "no timer card shows on device {d}"
        );
        let (seen, _) = self.seen_timers(d);
        let i = c
            .timers
            .iter()
            .position(|x| x.label == label)
            .expect("no such timer in Clock");
        let card = seen[i].clone();
        self.devs[d].clock.timers.remove(i);
        let now = self.now(d);
        self.devs[d].node.timer_deleted(now, card);
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// A person presses Add 1 min on a ringing timer on device `d`: its ring ends, and it runs
    /// a minute more.
    fn person_adds_minute_to_ring(&mut self, d: usize, key: &str) {
        let t = self.t;
        let label = timer_label(key).to_string();
        assert!(self.devs[d].rings.remove(key).is_some());
        let x = self.devs[d]
            .clock
            .timers
            .iter_mut()
            .find(|x| x.label == label && matches!(x.state, Fake::Ringing(_)))
            .expect("no such ringing timer");
        x.state = Fake::Running(t + MIN);
        let now = self.now(d);
        self.devs[d].node.ring_ended(now, key);
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// Gets the timers in device `d`'s Clock, as (label, state).
    fn timers_in(&self, d: usize) -> Vec<(String, Fake)> {
        self.devs[d]
            .clock
            .timers
            .iter()
            .map(|x| (x.label.clone(), x.state))
            .collect()
    }

    /// Gets the key of the timer ringing on device `d`.
    fn timer_ring(&self, d: usize) -> String {
        let keys: Vec<&String> = self.devs[d]
            .rings
            .iter()
            .filter(|(_, k)| **k == RingKind::Timer)
            .map(|(key, _)| key)
            .collect();
        assert_eq!(keys.len(), 1, "{} rings {keys:?}", self.devs[d].name);
        keys[0].clone()
    }

    /// Wakes each device that asked to be woken by itself, as Android's `AlarmManager` does.
    fn self_wakes(&mut self) {
        for d in 0..self.devs.len() {
            let now = self.now(d);
            if self.devs[d].wake_at > now {
                continue;
            }
            self.devs[d].wake_at = i64::MAX;
            let t = self.t;
            let dev = &mut self.devs[d];
            if dev.asleep {
                if t >= dev.awake_until {
                    dev.wakes += 1;
                }
                dev.awake_until = dev.awake_until.max(t + WAKE_MS);
            }
            dev.node.woke(now);
            self.settle_node(d);
        }
    }

    /// A person opens Clock on device `d`, unlocked, at its alarm list, which shows every card.
    fn person_opens_clock(&mut self, d: usize) {
        self.person_opens(d, Tab::Alarms);
    }

    /// A person opens Clock on device `d`, unlocked, at its Timers tab.
    fn person_opens_timers(&mut self, d: usize) {
        self.person_opens(d, Tab::Timers);
    }

    fn person_opens(&mut self, d: usize, tab: Tab) {
        self.devs[d].asleep = false;
        let c = &mut self.devs[d].clock;
        c.open = true;
        c.brought = false;
        c.tab = tab;
        let now = self.now(d);
        self.devs[d].node.clock_shown(now, true);
        self.clock_changed(d);
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// A person goes to another of Clock's tabs on device `d`, taking Clock as theirs.
    fn person_picks_tab(&mut self, d: usize, tab: Tab) {
        let c = &mut self.devs[d].clock;
        assert!(c.open);
        c.brought = false;
        c.tab = tab;
        self.clock_changed(d);
        self.timers_changed(d);
        self.settle_node(d);
    }

    fn person_closes_clock(&mut self, d: usize) {
        self.devs[d].clock.open = false;
        self.devs[d].clock.brought = false;
        let now = self.now(d);
        self.devs[d].node.clock_shown(now, false);
        // The notifications come back once Clock is off screen.
        self.timers_changed(d);
        self.settle_node(d);
    }

    /// A person makes an alarm in Clock on device `d`: one-time, at the next `h`:`mi`.
    fn person_adds(&mut self, d: usize, h: u8, mi: u8, label: &str) {
        let now = self.now(d);
        self.devs[d].clock.alarms.push(FakeAlarm {
            h,
            mi,
            days: 0,
            label: label.into(),
            on: true,
            by_request: false,
            next: Sim::next_ring(now, h, mi, 0),
            snoozed: None,
        });
        self.clock_changed(d);
        self.settle_node(d);
    }

    /// A person ticks repeat days in an alarm's editor on device `d`, and saves.
    fn person_sets_days(&mut self, d: usize, h: u8, mi: u8, label: &str, days: u8) {
        let now = self.now(d);
        let card = |s: &Sim| {
            s.cards(d)
                .into_iter()
                .find(|c| (c.hour, c.minutes, c.label.as_str()) == (h, mi, label))
        };
        let from = card(self).expect("the alarm's card");
        let a = self.fake_alarm(d, h, mi, label);
        a.days = days;
        a.next = Sim::next_ring(now, h, mi, days);
        let to = card(self).expect("the alarm's card");
        self.devs[d]
            .node
            .clock_edited(now, &from, &to, PauseLine::Absent);
        self.clock_changed(d);
        self.settle_node(d);
    }

    /// A person switches an alarm on or off in Clock on device `d`.
    /// A person deletes an alarm in its editor on device `d`, with Clock open: the app is told
    /// by "Alarm deleted".
    fn person_deletes(&mut self, d: usize, h: u8, mi: u8, label: &str) {
        let now = self.now(d);
        let card = self
            .cards(d)
            .into_iter()
            .find(|c| (c.hour, c.minutes) == (h, mi) && c.label == label)
            .expect("no such card");
        self.devs[d]
            .clock
            .alarms
            .retain(|a| !((a.h, a.mi) == (h, mi) && a.label == label));
        self.devs[d].node.clock_deleted(now, &card);
        self.clock_changed(d);
        self.settle_node(d);
    }

    fn person_switches(&mut self, d: usize, h: u8, mi: u8, label: &str, on: bool) {
        let now = self.now(d);
        let a = self.fake_alarm(d, h, mi, label);
        a.on = on;
        a.next = Sim::next_ring(now, h, mi, a.days);
        self.clock_changed(d);
        self.settle_node(d);
    }

    /// A person presses "Dismiss alarm" on Clock's "Upcoming alarm" notification on device `d`.
    fn person_dismisses_upcoming(&mut self, d: usize, h: u8, mi: u8, label: &str) {
        let now = self.now(d);
        let a = self.fake_alarm(d, h, mi, label);
        let at = a.next;
        assert!(at - now < 2 * HOUR, "no Upcoming notification yet");
        if a.days != 0 {
            a.next = Sim::next_ring(at, h, mi, a.days);
        } else {
            a.on = false;
        }
        self.devs[d].clock.alarms.retain(|a| a.on || !a.by_request);
        self.clock_changed(d);
        self.settle_node(d);
    }

    fn fake_alarm(&mut self, d: usize, h: u8, mi: u8, label: &str) -> &mut FakeAlarm {
        self.devs[d]
            .clock
            .alarms
            .iter_mut()
            .find(|a| (a.h, a.mi) == (h, mi) && a.label == label)
            .expect("no such alarm in Clock")
    }

    /// Gets the alarms on in device `d`'s Clock, as (hour, minute, label).
    fn alarms_on(&self, d: usize) -> Vec<(u8, u8, String)> {
        let mut on: Vec<(u8, u8, String)> = self.devs[d]
            .clock
            .alarms
            .iter()
            .filter(|a| a.on)
            .map(|a| (a.h, a.mi, a.label.clone()))
            .collect();
        on.sort();
        on
    }

    /// Runs until the device's own clock reads `h`:`mi` local time, `days` days on.
    fn run_until(&mut self, d: usize, days: i64, h: u8, mi: u8) {
        let z = london();
        let now = self.now(d);
        let target = z.at_local(
            (z.local_min(now).div_euclid(1_440) + days) * 1_440 + h as i64 * 60 + mi as i64,
        );
        assert!(target > now, "that time has passed");
        self.run(target - now);
    }

    /// Switches a device off: it leaves every network without telling anyone.
    fn switch_off(&mut self, d: usize) {
        self.devs[d].lan = None;
        self.devs[d].tail = None;
        self.unlink_all(d);
    }
}

/// The house: kaylee, then the Tab, then the Pixel join "Home Alarms".
fn house() -> (Sim, usize, usize, usize) {
    house_with(Some("100.100.7.10"))
}

/// Sets up the house with kaylee at this Tailscale address, or with none.
fn house_with(kaylee_tail: Option<&str>) -> (Sim, usize, usize, usize) {
    let mut s = Sim::new();
    let kaylee = s.add(KAYLEE, "kaylee", true);
    s.set_net(kaylee, Some(("home", "192.168.0.10")), kaylee_tail);
    s.router = Some(kaylee);
    s.run(1_000);
    let tab = s.add(TAB, "Tab S9", false);
    s.set_net(tab, Some(("home", "192.168.0.13")), None);
    s.run(1_000);
    let pixel = s.add(PIXEL, "Pixel 7 Pro", false);
    s.devs[pixel].skew = 720;
    s.devs[pixel].router_via_tail = true;
    s.devs[pixel].deaf_asleep = true;
    s.set_net(pixel, Some(("home", "192.168.0.160")), Some("100.64.0.60"));
    s.run(30_000);
    (s, pixel, tab, kaylee)
}

#[test]
fn devices_join_and_are_together() {
    let (s, pixel, tab, kaylee) = house();
    for (a, b) in [(pixel, tab), (tab, pixel), (pixel, kaylee), (kaylee, pixel)] {
        assert_eq!(s.presence(a, b), Presence::Together, "{a} sees {b}");
    }
    assert_eq!(s.presence(tab, kaylee), Presence::Together);
    // Both phones opened a link to kaylee.
    assert_eq!(s.links.len(), 2);
    // The Pixel's unicasts go through Tailscale, but its broadcast proved it here.
    assert_eq!(s.view(tab, pixel).unwrap().route, "Wi-Fi");
}

#[test]
fn joining_wakes_each_sleeping_phone_once() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let new = s.add("w8tch2", "Pixel 8", false);
    s.set_net(new, Some(("home", "192.168.0.88")), None);
    s.run(30_000);
    assert_eq!(s.devs[pixel].wakes, 1, "the Pixel");
    assert_eq!(s.devs[tab].wakes, 1, "the Tab");
    // kaylee's list told the newcomer the whole group; the others heard it join.
    for d in [pixel, tab, kaylee] {
        assert!(s.view(new, d).is_some(), "the newcomer doesn't know {d}");
        assert!(s.view(d, new).is_some(), "{d} doesn't know the newcomer");
    }
    assert_eq!(s.presence(tab, new), Presence::Together);
    assert!(s.links.iter().any(|l| l.1 == new || l.2 == new));
}

#[test]
fn an_idle_group_sends_nothing() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let before = s.delivered;
    s.run(24 * 3_600_000);
    assert_eq!(
        s.delivered, before,
        "messages went out with nothing happening"
    );
    assert_eq!(s.devs[pixel].wakes + s.devs[tab].wakes, 0);
    // The list still shows how things were when each device was last heard.
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    assert_eq!(s.presence(pixel, kaylee), Presence::Together);
}

#[test]
fn restarting_or_a_new_address_on_the_same_wifi_wakes_no_phone() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel]);
    s.restart(tab);
    s.run(10_000);
    assert!(
        s.links.iter().any(|l| l.1 == tab || l.2 == tab),
        "the Tab didn't link to kaylee again"
    );
    s.set_net(tab, Some(("home", "192.168.0.14")), None);
    s.run(10_000);
    assert_eq!(s.devs[pixel].wakes, 0);
    // kaylee heard the Tab's new address directly: its check of the new link.
    assert_eq!(s.presence(kaylee, tab), Presence::Together);
    assert_eq!(s.presence(tab, kaylee), Presence::Together);
}

#[test]
fn turning_syncing_off_or_on_wakes_each_sleeping_phone_once() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel]);
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, false);
    s.run(10_000);
    // Once, so that copies of each other's alarms leave both at once.
    assert_eq!(s.devs[pixel].wakes, 1);
    assert!(s.view(kaylee, tab).unwrap().sync_off);
    assert_eq!(s.presence(kaylee, tab), Presence::Apart);
    assert_eq!(s.presence(pixel, tab), Presence::Apart);
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, true);
    s.run(10_000);
    assert_eq!(s.devs[pixel].wakes, 2);
    assert_eq!(s.presence(kaylee, tab), Presence::Together);
    assert_eq!(s.presence(pixel, tab), Presence::Together);
}

#[test]
fn a_stop_on_one_device_silences_the_others() {
    let (mut s, pixel, tab, kaylee) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(3_000);
    s.person_stops(tab, "t-a1");
    s.run(1_000);
    assert!(!s.ringing(pixel), "the Pixel still rings");
    assert_eq!(s.devs[pixel].presses, vec!["p-a1"]);
    // The Tab's broadcast reached the house: nobody broadcast what the Tab sent onto it again,
    // though each passed it on by unicast and link.
    for d in [pixel, kaylee] {
        assert!(
            !s.devs[d].relayed_by_broadcast.contains(&TAB.to_string()),
            "{} broadcast the Tab's messages again",
            s.devs[d].name
        );
    }
    // The Pixel's own silencing was its own doing, so the Pixel sent no stop of its own.
    assert!(
        !s.devs[pixel]
            .logs
            .iter()
            .any(|l| l == "stop sent to the group")
    );
    assert!(s.devs[kaylee].presses.is_empty());
    // The next alarm, a minute later.
    s.run(60_000);
    s.ring(pixel, "p-a2", RingKind::Alarm);
    s.ring(tab, "t-a2", RingKind::Alarm);
    s.run(3_000);
    s.person_stops(pixel, "p-a2");
    s.run(1_000);
    assert!(!s.ringing(tab), "the Tab still rings");
    // No copy went back by unicast or link to a device that made it or passed it on.
    assert_eq!(s.echoes, 0);
}

#[test]
fn every_ring_on_a_device_stops_alarms_and_timers_alike() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(pixel, "p-t1", RingKind::Timer);
    s.ring(tab, "t-t1", RingKind::Timer);
    s.run(2_000);
    s.person_stops(tab, "t-t1");
    s.run(1_000);
    assert!(!s.ringing(pixel));
}

#[test]
fn stop_all_on_the_screen_stops_everything_including_here() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    let now = s.now(tab);
    s.devs[tab].node.stop_all(now);
    s.run(1_000);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
}

#[test]
fn a_ring_wakes_a_sleeping_phone_once_and_its_end_once() {
    let (mut s, pixel, tab, _) = house();
    s.sleep(&[pixel, tab]);
    s.run(3_600_000);
    // The Tab's timer rings for three minutes before it is stopped there.
    s.ring(tab, "t-t1", RingKind::Timer);
    s.run(3 * 60_000);
    assert_eq!(s.devs[pixel].wakes, 1, "wakes while the Tab rang");
    s.person_stops(tab, "t-t1");
    s.run(10_000);
    assert_eq!(s.devs[pixel].wakes, 2, "wakes for the stop");
    let before = s.delivered;
    s.run(3_600_000);
    assert_eq!(s.delivered, before, "messages went on after the ring");
}

#[test]
fn the_tabs_unicast_proves_it_here_to_a_phone_deaf_to_broadcasts() {
    let (mut s, pixel, tab, _) = house();
    s.devs[pixel].deaf = true;
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(tab, "t-a1");
    s.run(1_000);
    assert!(!s.ringing(pixel), "the Tab's unicast stop didn't count");
}

#[test]
fn the_pixels_unicast_proves_it_here_to_a_tab_that_misses_its_broadcast() {
    let (mut s, pixel, tab, _) = house();
    // The Tab misses the Pixel's broadcast. The Pixel's unicast to the Tab goes over Wi-Fi, as
    // Tailscale on the Pixel carries only kaylee's address, so it proves the Pixel here.
    s.devs[tab].deaf = true;
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(1_000);
    assert!(!s.ringing(tab), "the Pixel's stop over Wi-Fi didn't count");
    assert_eq!(s.view(tab, pixel).unwrap().route, "Wi-Fi");
}

#[test]
fn a_device_away_from_home_is_apart_and_not_silenced() {
    let (mut s, pixel, tab, _) = house();
    // The Pixel leaves: mobile data and Tailscale only.
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(60_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    assert_eq!(s.presence(tab, pixel), Presence::Apart);
    assert_eq!(s.presence(pixel, tab), Presence::Apart);
    s.person_stops(tab, "t-a1");
    s.run(10_000);
    assert!(
        s.ringing(pixel),
        "a stop at home silenced the Pixel away from home"
    );
    s.ring(tab, "t-a2", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    assert!(s.ringing(tab), "a stop away silenced the Tab at home");
    // The Tab's screen still shows the Pixel's ring, and how it heard of it.
    let p = s.view(tab, pixel).unwrap();
    assert!(p.rings.is_empty());
    assert!(
        p.route == "Tailscale" || p.route == "via kaylee",
        "{}",
        p.route
    );
}

#[test]
fn a_friends_wifi_numbered_like_home_proves_nothing() {
    let (mut s, pixel, tab, _) = house();
    // The Pixel is at a friend's, whose Wi-Fi gives it the same address as at home.
    s.set_net(
        pixel,
        Some(("friend", "192.168.0.160")),
        Some("100.64.0.60"),
    );
    s.run(60_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(tab, "t-a1");
    s.run(10_000);
    assert!(s.ringing(pixel), "the Tab's stop reached the Pixel");
    s.ring(tab, "t-a2", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    assert!(s.ringing(tab), "the Pixel's stop reached the Tab");
}

#[test]
fn stop_on_a_device_that_is_apart_works_when_asked_for() {
    let (mut s, pixel, tab, _) = house();
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(60_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.run(1_000);
    let now = s.now(tab);
    s.devs[tab].node.stop_device(now, PIXEL);
    s.run(1_000);
    assert!(!s.ringing(pixel));
}

#[test]
fn a_device_whose_wifi_drops_as_it_rings_is_followed_up() {
    let (mut s, pixel, tab, _) = house();
    s.set_net(tab, Some(("home", "192.168.0.13")), Some("100.73.1.13"));
    s.run(10_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    // The Tab's Wi-Fi drops: mobile data and Tailscale only.
    s.set_net(tab, None, Some("100.73.1.13"));
    s.run(20_000);
    s.person_stops(pixel, "p-a1");
    s.run(1_000);
    assert!(s.ringing(tab), "silenced before the follow-up");
    s.run(6_000);
    assert!(!s.ringing(tab), "the Tab rings on");
}

#[test]
fn a_device_cut_off_while_ringing_is_silenced_when_it_reconnects() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    // The Tab drops off every route for 2 minutes; the Pixel is stopped meanwhile.
    s.switch_off(tab);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    let now = s.now(pixel);
    assert_eq!(
        s.devs[pixel].node.snapshot(now).banners,
        vec!["Can't reach Tab S9: it may still be ringing"]
    );
    s.run(2 * 60_000);
    assert!(s.ringing(tab));
    s.set_net(tab, Some(("home", "192.168.0.13")), None);
    s.run(5_000);
    assert!(!s.ringing(tab), "the Tab rings on after reconnecting");
}

#[test]
fn coming_home_after_a_stop_elsewhere_silences_nothing() {
    let (mut s, pixel, tab, _) = house();
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(60_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    // The Pixel comes home moments later; the Tab's ring started while the two were apart.
    s.run(FRESH_MS / 2);
    s.set_net(pixel, Some(("home", "192.168.0.160")), Some("100.64.0.60"));
    s.run(2 * 60_000);
    assert!(s.ringing(tab));
}

#[test]
fn coming_home_ringing_after_a_stop_at_home_silences_nothing() {
    let (mut s, pixel, tab, _) = house();
    s.set_net(tab, Some(("friend", "192.168.1.13")), Some("100.73.1.13"));
    s.run(60_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(2 * 60_000);
    // Home again and still ringing: it tells the group, whose stop was for rings at home.
    s.set_net(tab, Some(("home", "192.168.0.13")), Some("100.73.1.13"));
    s.run(30_000);
    assert!(s.ringing(tab));
}

#[test]
fn clocks_own_silencing_stops_nothing_else() {
    let (mut s, pixel, tab, _) = house();
    // Run to 0.16 s before a whole minute on the Pixel's clock.
    let to_minute = 60_000 - (s.now(pixel) % 60_000);
    s.run(to_minute);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(60_000 + 159);
    // Clock removes the ring at :00.159, then posts "automatically silenced" 0.238 s later.
    s.person_stops(pixel, "p-a1");
    s.run(238);
    let now = s.now(pixel);
    s.devs[pixel].node.auto_silenced(now);
    s.run(3_000);
    assert!(
        s.ringing(tab),
        "Clock giving up on the Pixel silenced the Tab"
    );
    assert!(
        s.devs[pixel]
            .logs
            .iter()
            .any(|l| l.contains("silenced an alarm by itself"))
    );
}

#[test]
fn a_person_stopping_on_the_minute_still_stops_everything() {
    let (mut s, pixel, tab, _) = house();
    let to_minute = 60_000 - (s.now(pixel) % 60_000);
    s.run(to_minute - 5_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(5_300);
    // A person presses Stop at :00.3; no "automatically silenced" notice follows.
    s.person_stops(pixel, "p-a1");
    s.run(2_000);
    assert!(!s.ringing(tab));
}

#[test]
fn a_ring_starting_just_after_the_stop_is_silenced_too() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(1_000);
    // The Tab's copy starts 1 s after the Pixel's stop: within the 2 s allowance.
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    assert!(!s.ringing(tab));
    // A ring a minute later is a new one, and rings.
    s.run(60_000);
    s.ring(tab, "t-a2", RingKind::Alarm);
    s.run(1_000);
    assert!(s.ringing(tab));
}

#[test]
fn syncing_off_shares_nothing_either_way() {
    let (mut s, pixel, tab, _) = house();
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, false);
    s.run(15_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    assert!(s.ringing(tab));
    // Past the Pixel's own 2 s window after its stop, so its next ring is a new one.
    s.ring(pixel, "p-a2", RingKind::Alarm);
    s.person_stops(tab, "t-a1");
    s.run(10_000);
    assert!(s.ringing(pixel));
    // The Tab's screen shows the others apart.
    assert_eq!(s.presence(tab, pixel), Presence::Apart);
}

#[test]
fn a_failed_press_is_retried_and_shown() {
    let (mut s, pixel, tab, _) = house();
    s.devs[tab].press_works = false;
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(6_000);
    assert!(
        s.devs[tab].presses.len() >= 2,
        "presses {:?}",
        s.devs[tab].presses
    );
    let now = s.now(pixel);
    let snap = s.devs[pixel].node.snapshot(now);
    assert_eq!(snap.banners, vec!["Tab S9 is still ringing"]);
    // The press works on a later try; the warning goes.
    s.devs[tab].press_works = true;
    s.run(15_000);
    assert!(!s.ringing(tab));
    let now = s.now(pixel);
    assert!(s.devs[pixel].node.snapshot(now).banners.is_empty());
}

#[test]
fn a_blocked_device_is_told_and_takes_no_part() {
    let (mut s, pixel, tab, kaylee) = house();
    let now = s.now(tab);
    assert!(s.devs[tab].node.block(now, PIXEL));
    s.run(10_000);
    let now = s.now(pixel);
    let snap = s.devs[pixel].node.snapshot(now);
    assert_eq!(
        snap.blocked_notice.as_deref(),
        Some("Blocked from Home Alarms by Tab S9")
    );
    let now = s.now(kaylee);
    assert_eq!(s.devs[kaylee].node.snapshot(now).blocked.len(), 1);
    assert!(s.view(kaylee, pixel).is_none());
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    assert!(s.ringing(tab));
    s.person_stops(tab, "t-a1");
    // Unblocked from kaylee's screen: the Pixel joins again.
    let now = s.now(kaylee);
    s.devs[kaylee].node.unblock(now, PIXEL);
    s.run(10_000);
    let now = s.now(pixel);
    assert_eq!(s.devs[pixel].node.snapshot(now).blocked_notice, None);
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    assert_eq!(s.presence(kaylee, pixel), Presence::Together);
}

#[test]
fn kaylee_sees_the_group_and_stops_it() {
    let (mut s, pixel, tab, kaylee) = house();
    let now = s.now(kaylee);
    let snap = s.devs[kaylee].node.snapshot(now);
    assert_eq!(snap.group, "Home Alarms");
    let names: Vec<&str> = snap.devices.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["kaylee", "Pixel 7 Pro", "Tab S9"]);
    assert!(
        snap.devices
            .iter()
            .all(|d| d.presence == Presence::Together),
        "{:?}",
        snap.devices
    );
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    let now = s.now(kaylee);
    assert!(s.devs[kaylee].node.snapshot(now).ringing);
    assert_eq!(s.view(kaylee, pixel).unwrap().rings.len(), 1);
    s.on(kaylee, Node::stop_all);
    s.run(1_000);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
}

#[test]
fn a_ping_shows_who_is_here_now_and_answers_only_the_pinger() {
    let (mut s, pixel, tab, kaylee) = house();
    s.run(3_600_000);
    s.switch_off(pixel);
    s.run(60_000);
    assert_eq!(
        s.presence(tab, pixel),
        Presence::Together,
        "the list changed with nothing heard"
    );
    let now = s.now(tab);
    s.devs[tab].node.ping(now);
    s.run(PING_WAIT_MS + 500);
    assert_eq!(s.presence(tab, pixel), Presence::NotHeard);
    assert_eq!(s.presence(tab, kaylee), Presence::Together);
    let now = s.now(tab);
    assert_eq!(
        s.devs[tab].node.snapshot(now).pinged,
        now - PING_WAIT_MS - 500
    );
    // The Pixel, back and asleep, wakes once for a ping and answers the pinger alone.
    s.set_net(pixel, Some(("home", "192.168.0.160")), Some("100.64.0.60"));
    s.run(10_000);
    s.sleep(&[pixel]);
    let now = s.now(kaylee);
    s.devs[kaylee].node.ping(now);
    s.run(PING_WAIT_MS + 500);
    assert_eq!(s.devs[pixel].wakes, 1);
    assert_eq!(s.presence(kaylee, pixel), Presence::Together);
    assert!(
        !s.devs[tab]
            .logs
            .iter()
            .any(|l| l.contains("Pixel 7 Pro asked")),
        "the Tab heard an answer meant for kaylee"
    );
}

#[test]
fn a_copy_passed_on_over_a_lan_proves_nothing() {
    let (mut s, pixel, tab, _) = house();
    // The Tab and a third phone are away together on a hotel's Wi-Fi; the Tab is on the
    // tailnet too, so it hears the Pixel at home through kaylee and passes its stop on.
    let other = s.add("x9y8z7", "Pixel 6", false);
    s.set_net(other, Some(("home", "192.168.0.66")), None);
    s.run(10_000);
    s.set_net(tab, Some(("hotel", "10.20.0.13")), Some("100.73.1.13"));
    s.set_net(other, Some(("hotel", "10.20.0.66")), None);
    s.run(10_000);
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(other, "o-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(10_000);
    assert!(
        s.ringing(other),
        "the Pixel's stop, passed on by the Tab, silenced a phone away from home"
    );
}

#[test]
fn messages_are_passed_on_once_and_never_loop() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(pixel, "p-a1");
    s.run(500);
    assert!(
        s.queue.len() < 50,
        "{} messages still in flight",
        s.queue.len()
    );
    s.run(5_000);
    assert_eq!(s.devs[tab].presses, vec!["t-a1"]);
}

#[test]
fn two_rings_with_the_longest_labels_fit_one_message_whole() {
    let (mut s, pixel, tab, _) = house();
    // Emoji take four bytes each: the most a label can take.
    let long = "😀".repeat(msg::MAX_LABEL);
    for i in 0..2 {
        s.ring_labelled(pixel, &format!("p-t{i}"), RingKind::Timer, &long);
        s.run(100);
    }
    s.run(1_000);
    let p = s.view(tab, pixel).unwrap();
    assert_eq!(p.rings.len(), 2);
    assert!(p.rings.iter().all(|r| r.label == long), "{:?}", p.rings);
}

#[test]
fn six_rings_with_everyday_labels_fit_one_message_whole() {
    let (mut s, pixel, tab, _) = house();
    let label = "Take the bins out before the lorry comes at seven";
    for i in 0..6 {
        s.ring_labelled(pixel, &format!("p-t{i}"), RingKind::Timer, label);
        s.run(100);
    }
    s.run(1_000);
    let p = s.view(tab, pixel).unwrap();
    assert_eq!(p.rings.len(), 6);
    assert!(p.rings.iter().all(|r| r.label == label), "{:?}", p.rings);
}

#[test]
fn any_number_of_rings_fits_one_message_and_a_stop_silences_them_all() {
    let (mut s, pixel, tab, _) = house();
    // Emoji take four bytes each, so even cut labels leave room for only some of 60 rings.
    let long = "😀".repeat(msg::MAX_LABEL);
    for i in 0..60 {
        s.ring_labelled(pixel, &format!("p-t{i}"), RingKind::Timer, &long);
        s.run(100);
    }
    s.run(1_000);
    // Debug builds panic on a message over the limit: the latest rings were left out instead.
    let p = s.view(tab, pixel).unwrap();
    assert!(!p.rings.is_empty() && p.rings.len() < 60, "{:?}", p.rings);
    let mine = s.view(pixel, pixel).unwrap();
    let earliest: Vec<i64> = mine
        .rings
        .iter()
        .map(|r| r.started)
        .take(p.rings.len())
        .collect();
    assert_eq!(
        p.rings.iter().map(|r| r.started).collect::<Vec<_>>(),
        earliest
    );
    assert!(p.rings.iter().all(|r| r.label.len() < long.len()));
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.person_stops(tab, "t-a1");
    s.run(3_000);
    assert!(!s.ringing(pixel), "the Pixel rings on");
}

impl Sim {
    /// Gets the link hosts a device's status says it can't reach.
    fn unreached(&self, d: usize) -> Vec<UnreachedView> {
        self.devs[d].node.snapshot(self.now(d)).unreached
    }
}

#[test]
fn a_phone_away_without_tailscale_says_nothing_of_kaylee_and_sends_home_nothing() {
    let (mut s, pixel, _, kaylee) = house();
    assert!(s.unreached(pixel).is_empty());
    // Away, with another VPN in Tailscale's place: no route home, so nothing is sent there,
    // nothing is dialled, and nothing is said about it.
    let before = (s.devs[pixel].unicasts, s.devs[pixel].dials);
    s.set_net(pixel, None, None);
    s.run(LINK_GRACE_MS + 2_000);
    assert_eq!(
        (s.devs[pixel].unicasts, s.devs[pixel].dials),
        before,
        "(unicasts, dials)"
    );
    assert!(s.unreached(pixel).is_empty(), "{:?}", s.unreached(pixel));
    // Tailscale on: the Pixel links to kaylee's Tailscale address by itself.
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(1_000);
    assert!(s.linked(pixel, kaylee), "no link over Tailscale");
    assert!(s.unreached(pixel).is_empty());
}

#[test]
fn a_device_at_home_that_cant_reach_kaylee_says_so_and_away_it_doesnt() {
    let (mut s, pixel, tab, kaylee) = house();
    // kaylee off every network, while the Tab and the Pixel are together at home.
    s.set_net(kaylee, None, None);
    s.run(LINK_GRACE_MS + 1_000);
    for d in [tab, pixel] {
        let u = s.unreached(d);
        assert_eq!(u.len(), 1, "device {d}: {u:?}");
        assert_eq!((u[0].id.as_str(), u[0].name.as_str()), (KAYLEE, "kaylee"));
    }
    // Away, with Tailscale up or not, the Pixel says nothing of it.
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(1_000);
    assert!(s.unreached(pixel).is_empty(), "{:?}", s.unreached(pixel));
    s.set_net(pixel, Some(("home", "192.168.0.160")), Some("100.64.0.60"));
    // A link that drops and comes back within the grace never shows.
    s.set_net(kaylee, Some(("home", "192.168.0.10")), Some("100.100.7.10"));
    s.link(tab, kaylee);
    s.link(pixel, kaylee);
    s.run(1_000);
    assert!(s.unreached(tab).is_empty() && s.unreached(pixel).is_empty());
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(LINK_GRACE_MS + 1_000);
    assert!(s.unreached(pixel).is_empty());
}

#[test]
fn state_survives_a_restart() {
    let (mut s, pixel, tab, _) = house();
    let now = s.now(tab);
    s.devs[tab].node.block(now, KAYLEE);
    s.devs[tab].node.set_sync(now, false);
    s.run(1_000);
    let back: Saved = serde_json::from_str(s.devs[tab].saved.as_deref().unwrap()).unwrap();
    assert_eq!(back, s.devs[tab].node.saved());
    assert!(!back.sync_on && back.blocked.contains_key(KAYLEE) && back.peers.contains_key(PIXEL));
    assert!(back.peers[PIXEL].direct > 0);
    // A fresh install starts with syncing on.
    assert!(Saved::default().sync_on);
    let fresh: Saved = serde_json::from_str("{}").unwrap();
    assert!(fresh.sync_on);
    // The list looks the same after a restart, as of the latest ping: nothing is sent to find
    // out.
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, true);
    s.run(3_600_000);
    let now = s.now(tab);
    s.devs[tab].node.ping(now);
    s.run(PING_WAIT_MS + 500);
    let before = s.view(tab, pixel).unwrap();
    s.restart(tab);
    s.run(1_000);
    let after = s.view(tab, pixel).unwrap();
    assert_eq!(after.presence, Presence::Together);
    assert_eq!(
        (after.last_heard, after.heard_directly),
        (before.last_heard, before.heard_directly)
    );
}

#[test]
fn the_latest_message_sent_counts_not_the_latest_to_arrive() {
    let (mut s, pixel, _, kaylee) = house();
    // The Pixel's link to kaylee runs through Tailscale, so kaylee's check, sent last but over
    // Wi-Fi, arrives before what kaylee sent first over the link.
    s.restart(pixel);
    s.run(1_000);
    assert_eq!(s.presence(pixel, kaylee), Presence::Together);
    assert_eq!(s.presence(kaylee, pixel), Presence::Together);
    // Away, with Tailscale alone, the latest messages come over the link, and nothing can be
    // checked directly.
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(1_000);
    assert_eq!(s.presence(pixel, kaylee), Presence::Apart);
    assert_eq!(s.presence(kaylee, pixel), Presence::Apart);
}

#[test]
fn a_device_restarted_with_its_clock_set_back_still_counts() {
    let (mut s, pixel, _, kaylee) = house();
    assert_eq!(s.presence(kaylee, pixel), Presence::Together);
    // Its new messages are numbered below its old ones, and it is away now.
    s.devs[pixel].skew -= 3_600_000;
    s.restart(pixel);
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(1_000);
    assert_eq!(s.presence(kaylee, pixel), Presence::Apart);
}

// Alarms in sync (step 2). The house's clocks read London time; T0 is Sunday 27 December 2026,
// 12:00.

impl Sim {
    /// Gets the id of the armed item with this label, as device `d` lists it.
    fn item_id(&self, d: usize, label: &str) -> String {
        let s = self.devs[d].node.snapshot(self.now(d));
        s.items
            .iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("{} lists no {label}: {:?}", self.devs[d].name, s.items))
            .id
            .clone()
    }

    /// Gets the id of the timer device `d` lists with this label.
    fn timer_id(&self, d: usize, label: &str) -> String {
        let s = self.devs[d].node.snapshot(self.now(d));
        s.timers
            .iter()
            .find(|t| t.label == label)
            .unwrap_or_else(|| panic!("{} lists no {label}: {:?}", self.devs[d].name, s.timers))
            .id
            .clone()
    }

    /// Gets whether device `viewer` shows `holder` holding item `id`.
    fn holding(&self, viewer: usize, id: &str, holder: &str) -> Holding {
        let s = self.devs[viewer].node.snapshot(self.now(viewer));
        let it = s.items.iter().find(|i| i.id == id).expect("item listed");
        it.holders
            .iter()
            .find(|h| h.name == holder)
            .unwrap_or_else(|| panic!("{holder} not among {:?}", it.holders))
            .holding
    }

    /// Checks that no device's Clock got a request while busy, or one that opened its picker.
    fn assert_clocks_fine(&self) {
        for d in &self.devs {
            assert_eq!(d.clock.dropped, 0, "{}: a request while busy", d.name);
            assert_eq!(d.clock.pickers, 0, "{}: Clock's picker opened", d.name);
            assert_eq!(
                d.clock.snoozes_lost, 0,
                "{}: a request ended a snooze",
                d.name
            );
            if !d.clock.no_upcoming {
                assert_eq!(
                    d.clock.shown, 0,
                    "{}: DISMISS_ALARM showed Clock over another app",
                    d.name
                );
            }
            let at = &d.clock.forward_at;
            for w in at.windows(2) {
                assert!(
                    w[1] - w[0] >= BRING_GAP_MS,
                    "{}: Clock brought forward {} ms apart",
                    d.name,
                    w[1] - w[0]
                );
            }
            for (i, t) in at.iter().enumerate() {
                let hour = at[i..].iter().take_while(|&&u| u - t < HOUR).count();
                assert!(
                    hour <= BRINGS_PER_HOUR,
                    "{}: Clock brought forward {hour} times in an hour",
                    d.name
                );
            }
            assert!(!d.clock.brought, "{}: Clock left in front", d.name);
        }
    }

    /// Gets the key of the ring on device `d`.
    fn ring_key(&self, d: usize) -> String {
        self.devs[d]
            .rings
            .keys()
            .next()
            .unwrap_or_else(|| panic!("{} isn't ringing", self.devs[d].name))
            .clone()
    }

    /// Puts an alarm in device `d`'s Clock as if set by hand before the app ran.
    fn had_alarm(&mut self, d: usize, h: u8, mi: u8, days: u8, label: &str) {
        let now = self.now(d);
        self.devs[d].clock.alarms.push(FakeAlarm {
            h,
            mi,
            days,
            label: label.into(),
            on: true,
            by_request: false,
            next: Sim::next_ring(now, h, mi, days),
            snoozed: None,
        });
    }

    /// A person makes an alarm on device `d`, with Clock open for it.
    fn person_makes(&mut self, d: usize, h: u8, mi: u8, label: &str, days: u8) {
        self.person_opens_clock(d);
        self.person_adds(d, h, mi, label);
        if days != 0 {
            self.person_sets_days(d, h, mi, label, days);
        }
        self.person_closes_clock(d);
    }
}

#[test]
fn the_longest_label_reaches_the_other_devices_clock_whole() {
    let (mut s, pixel, tab, _) = house();
    // Letters of every width: an emoji takes four bytes, an accented letter two.
    let long: String = "Bins 😀 é ".chars().cycle().take(msg::MAX_LABEL).collect();
    s.person_makes(pixel, 6, 45, &long, 0);
    s.run(10_000);
    assert_eq!(s.alarms_on(tab), vec![(6, 45, format!("{long} ·"))]);
}

#[test]
fn an_alarm_armed_on_the_pixel_is_copied_to_the_tab_waking_it_once() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[tab]);
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    let id = s.item_id(pixel, "Wake up");
    assert_eq!(s.alarms_on(tab), vec![(6, 45, "Wake up ·".to_string())]);
    assert_eq!(s.devs[tab].wakes, 1, "arming wakes the Tab once");
    assert_eq!(s.holding(pixel, &id, "Tab S9"), Holding::Holds);
    assert!(
        s.devs[pixel].clock.requests.is_empty(),
        "its own alarm stands"
    );
    assert_eq!(s.item_id(kaylee, "Wake up"), id);
    // Overnight, nothing is sent.
    s.sleep(&[pixel, tab]);
    let before = s.delivered;
    s.run_until(pixel, 1, 6, 44);
    assert_eq!(s.delivered, before, "messages went out overnight");
    s.run(2 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 06:45");
    let key = s.ring_key(pixel);
    s.person_stops(pixel, &key);
    s.run(2_000);
    assert!(!s.ringing(tab));
    assert!(
        s.devs[tab].clock.alarms.is_empty(),
        "the copy deleted itself"
    );
    assert!(
        s.alarms_on(pixel).is_empty(),
        "Clock switched the one-time alarm off"
    );
    // Rung, it is done: listed nowhere, and no message said so.
    let now = s.now(tab);
    assert!(s.devs[tab].node.snapshot(now).items.is_empty());
    s.assert_clocks_fine();
}

#[test]
fn switching_the_tabs_copy_off_disarms_the_alarm_on_the_pixel_too() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.sleep(&[pixel]);
    let copy = "Wake up ·".to_string();
    s.person_opens_clock(tab);
    s.person_switches(tab, 6, 45, &copy, false);
    s.person_closes_clock(tab);
    s.run(10_000);
    assert_eq!(s.devs[pixel].wakes, 1);
    // Switching it off now would show Clock: it waits for its "Upcoming alarm", 2 h ahead.
    assert_eq!(s.alarms_on(pixel).len(), 1);
    s.run_until(pixel, 1, 4, 46);
    assert!(
        s.alarms_on(pixel).is_empty(),
        "the Pixel's alarm is still on"
    );
    assert_eq!(s.devs[pixel].wakes, 2, "the notification woke it once");
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_repeating_alarm_disarmed_elsewhere_skips_each_ring_until_clock_opens_there() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x7f);
    s.run(10_000);
    let copy = "Wake up ·".to_string();
    assert_eq!(s.alarms_on(tab), vec![(6, 45, copy.clone())]);
    s.person_opens_clock(tab);
    s.person_switches(tab, 6, 45, &copy, false);
    s.person_closes_clock(tab);
    s.run(10_000);
    s.sleep(&[pixel, tab]);
    // No request switches a repeating alarm off, so the Pixel skips each ring a day ahead.
    s.run_until(pixel, 2, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "it rang");
    assert_eq!(s.devs[pixel].wakes, 2, "woke by itself to skip each ring");
    assert_eq!(s.alarms_on(pixel).len(), 1, "still on in Clock, skipping");
    s.person_opens_clock(pixel);
    s.run(5_000);
    assert!(
        s.alarms_on(pixel).is_empty(),
        "switched off on Clock's screen"
    );
    s.person_closes_clock(pixel);
    s.assert_clocks_fine();
}

#[test]
fn leaving_home_takes_the_copies_away_before_they_ring_and_coming_back_brings_them() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.person_makes(tab, 7, 30, "School", 0);
    s.run(10_000);
    let wake = "Wake up ·".to_string();
    let school = "School ·".to_string();
    assert_eq!(s.alarms_on(tab).len(), 2);
    assert_eq!(s.alarms_on(pixel).len(), 2);
    s.sleep(&[pixel, tab]);
    // Off the house's Wi-Fi, on mobile data and Tailscale.
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(3_000);
    assert_eq!(s.presence(tab, pixel), Presence::Apart);
    assert_eq!(s.presence(pixel, tab), Presence::Apart);
    s.run(COPY_GRACE_MS + MIN);
    // Gone for good, each copy leaves as Clock posts its "Upcoming alarm", 2 h before it rings.
    assert_eq!(
        s.alarms_on(tab).len(),
        2,
        "removing them now would show Clock"
    );
    s.run_until(tab, 1, 4, 46);
    assert_eq!(s.alarms_on(tab), vec![(7, 30, "School".into())]);
    s.run_until(pixel, 0, 5, 31);
    assert_eq!(s.alarms_on(pixel), vec![(6, 45, "Wake up".into())]);
    s.set_net(pixel, Some(("home", "192.168.0.160")), Some("100.64.0.60"));
    s.run(5_000);
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    assert!(s.alarms_on(tab).contains(&(6, 45, wake)));
    assert!(s.alarms_on(pixel).contains(&(7, 30, school)));
    s.assert_clocks_fine();
}

#[test]
fn syncing_off_takes_the_copies_away_both_ways_before_they_ring() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.person_makes(tab, 7, 30, "School", 0);
    s.run(10_000);
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, false);
    s.run(5_000);
    let id = s.item_id(pixel, "Wake up");
    assert_eq!(s.holding(pixel, &id, "Tab S9"), Holding::NotShared);
    assert_eq!(s.alarms_on(tab).len(), 2, "until each one's Upcoming alarm");
    s.run_until(tab, 1, 5, 31);
    assert_eq!(s.alarms_on(tab), vec![(7, 30, "School".into())]);
    assert_eq!(s.alarms_on(pixel), vec![(6, 45, "Wake up".into())]);
    let now = s.now(tab);
    s.devs[tab].node.set_sync(now, true);
    s.run(5_000);
    assert_eq!(s.alarms_on(tab).len(), 2);
    assert_eq!(s.alarms_on(pixel).len(), 2);
    s.assert_clocks_fine();
}

#[test]
fn the_same_alarm_set_by_hand_on_both_devices_rings_once_on_each() {
    let (mut s, pixel, tab, _) = house();
    s.had_alarm(pixel, 7, 0, 0, "Gym");
    s.had_alarm(tab, 7, 0, 0, "Gym");
    s.person_opens_clock(pixel);
    s.person_opens_clock(tab);
    s.run(10_000);
    s.person_closes_clock(pixel);
    s.person_closes_clock(tab);
    assert_eq!(s.alarms_on(pixel), vec![(7, 0, "Gym".into())]);
    assert_eq!(s.alarms_on(tab), vec![(7, 0, "Gym".into())]);
    let id = s.item_id(pixel, "Gym");
    assert_eq!(s.item_id(tab, "Gym"), id, "two items for one alarm");
    // They act as one: switched off on the Pixel, the Tab's goes off too.
    s.person_opens_clock(pixel);
    s.person_switches(pixel, 7, 0, "Gym", false);
    s.person_closes_clock(pixel);
    s.run(10_000);
    s.run_until(tab, 1, 5, 1);
    assert!(s.alarms_on(tab).is_empty());
    s.run_until(tab, 0, 7, 1);
    assert!(!s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_ring_dismissed_ahead_of_time_is_skipped_everywhere() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x7f);
    s.run(10_000);
    s.sleep(&[pixel, tab]);
    s.run_until(pixel, 1, 5, 0);
    s.person_dismisses_upcoming(pixel, 6, 45, "Wake up");
    s.run(10_000);
    assert!(s.alarms_on(tab).is_empty(), "Monday's copy stayed");
    s.run_until(pixel, 0, 7, 0);
    assert!(
        !s.ringing(pixel) && !s.ringing(tab),
        "Monday's ring wasn't skipped"
    );
    // Tuesday's copy is made a day ahead, and rings.
    let copy = "Wake up ·".to_string();
    assert_eq!(s.alarms_on(tab), vec![(6, 45, copy)]);
    s.run_until(pixel, 1, 6, 46);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_restart_keeps_the_ledger_and_asks_clock_nothing_again() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    let asked = s.devs[tab].clock.requests.len();
    s.restart(tab);
    s.run(10_000);
    assert_eq!(s.devs[tab].clock.requests.len(), asked);
    assert_eq!(s.alarms_on(tab).len(), 1);
    s.assert_clocks_fine();
}

#[test]
fn a_repeating_alarm_set_before_the_app_is_shared_with_the_days_its_card_shows() {
    let (mut s, pixel, tab, _) = house();
    // Wednesdays at 11:11, set before the app, seen once Clock's list is open.
    s.had_alarm(pixel, 11, 11, 1 << 2, "Bins");
    s.person_opens_clock(pixel);
    s.person_closes_clock(pixel);
    s.run(10_000);
    let now = s.now(tab);
    let shown = s.devs[tab].node.snapshot(now).items;
    assert_eq!(shown[0].days, 1 << 2, "the days, from the card");
    assert!(s.alarms_on(tab).is_empty(), "Wednesday is over a day away");
    s.sleep(&[pixel, tab]);
    s.run_until(tab, 2, 11, 12);
    let copy = "Bins ·".to_string();
    assert_eq!(
        s.alarms_on(tab),
        vec![(11, 11, copy.clone())],
        "Tuesday: copied"
    );
    s.run_until(pixel, 1, 11, 12);
    assert!(s.ringing(pixel) && s.ringing(tab));
    let key = s.ring_key(tab);
    s.person_stops(tab, &key);
    s.run(5_000);
    s.sleep(&[pixel, tab]);
    s.run_until(tab, 6, 11, 12);
    assert_eq!(
        s.alarms_on(tab),
        vec![(11, 11, copy)],
        "next Tuesday: copied again, with nothing seen on the Pixel"
    );
    // Thursdays too, changed in the Pixel's editor: Wednesday's copy stays, Thursday's follows.
    s.person_opens_clock(pixel);
    s.person_sets_days(pixel, 11, 11, "Bins", 0b1100);
    s.person_closes_clock(pixel);
    s.run(5_000);
    let now = s.now(tab);
    assert_eq!(s.devs[tab].node.snapshot(now).items[0].days, 0b1100);
    s.run_until(pixel, 1, 11, 12);
    let key = s.ring_key(tab);
    s.person_stops(tab, &key);
    s.run(5_000);
    let copy = "Bins ·".to_string();
    assert_eq!(s.alarms_on(tab), vec![(11, 11, copy)], "Thursday's");
    s.assert_clocks_fine();
}

#[test]
fn days_ticked_on_a_copy_reach_the_alarm_on_its_own_device() {
    let (mut s, pixel, tab, _) = house();
    // Wednesdays at 11:11 on the Pixel; on Tuesday the Tab holds Wednesday's copy.
    s.had_alarm(pixel, 11, 11, 1 << 2, "Bins");
    s.person_opens_clock(pixel);
    s.person_closes_clock(pixel);
    s.run(10_000);
    s.sleep(&[pixel, tab]);
    s.run_until(tab, 2, 11, 12);
    let copy = "Bins ·".to_string();
    assert_eq!(s.alarms_on(tab), vec![(11, 11, copy.clone())]);
    let days = |s: &Sim, d: usize| -> Vec<(String, u8)> {
        let mut on: Vec<(String, u8)> = s.devs[d]
            .clock
            .alarms
            .iter()
            .filter(|a| a.on)
            .map(|a| (a.label.clone(), a.days))
            .collect();
        on.sort();
        on
    };
    // Thursdays too, ticked in the copy's editor on the Tab: the copy turns one-time at once.
    s.person_opens_clock(tab);
    s.person_sets_days(tab, 11, 11, &copy, 0b1100);
    s.run(5_000);
    s.person_closes_clock(tab);
    assert_eq!(days(&s, tab), vec![(copy.clone(), 0)], "a copy again");
    let now = s.now(pixel);
    assert_eq!(s.devs[pixel].node.snapshot(now).items[0].days, 0b1100);
    assert_eq!(
        days(&s, pixel),
        vec![("Bins".into(), 1 << 2)],
        "unchanged until Clock is open there"
    );
    // Wednesday rings on both. The Pixel's own alarm won't ring on Thursday, so a copy does.
    s.run_until(pixel, 1, 11, 12);
    assert!(s.ringing(pixel) && s.ringing(tab));
    let key = s.ring_key(pixel);
    s.person_stops(pixel, &key);
    s.run(5_000);
    assert_eq!(
        s.alarms_on(pixel),
        vec![(11, 11, "Bins".into()), (11, 11, copy.clone())]
    );
    // Clock opened on the Pixel: its own alarm gets Thursdays, and the copy goes.
    s.person_opens_clock(pixel);
    s.run(10_000);
    s.person_closes_clock(pixel);
    assert_eq!(days(&s, pixel), vec![("Bins".into(), 0b1100)]);
    s.run_until(pixel, 1, 11, 12);
    assert!(s.ringing(pixel) && s.ringing(tab), "Thursday");
    s.assert_clocks_fine();
}

#[test]
fn a_timer_started_on_the_pixel_runs_on_the_tab_and_a_stop_ends_it_everywhere() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[tab]);
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.run(5_000);
    let id = s.timer_id(pixel, "Pasta");
    let copy = "Pasta ·".to_string();
    let end = T0 + 30_000 + 2_000 + 10 * MIN;
    match s.timers_in(tab)[..] {
        [(ref l, Fake::Running(e))] if *l == copy => {
            assert!(
                (e - (s.t - 5_000 + 10 * MIN)).abs() < 2_000,
                "ends {}",
                e - end
            )
        }
        ref other => panic!("the Tab holds {other:?}"),
    }
    assert_eq!(s.devs[tab].wakes, 1, "starting it wakes the Tab once");
    assert_eq!(s.timer_id(kaylee, "Pasta"), id);
    s.sleep(&[pixel, tab]);
    let before = s.delivered;
    s.run(9 * MIN);
    assert_eq!(s.delivered, before, "messages went out while it ran");
    s.run(2 * MIN);
    assert!(
        s.ringing(pixel) && s.ringing(tab),
        "both ring: {:?} {:?} {:?} {:?}",
        s.devs[pixel].rings,
        s.devs[tab].rings,
        s.devs[tab].presses,
        s.devs[tab].logs.iter().rev().take(12).collect::<Vec<_>>()
    );
    let key = s.timer_ring(pixel);
    s.person_stops(pixel, &key);
    s.run(3_000);
    assert!(!s.ringing(tab));
    assert!(s.timers_in(tab).is_empty(), "the copy deleted itself");
    assert_eq!(s.timers_in(pixel), vec![("Pasta".into(), Fake::Reset)]);
    let now = s.now(kaylee);
    assert!(s.devs[kaylee].node.snapshot(now).timers.is_empty());
    s.assert_clocks_fine();
}

#[test]
fn pausing_resuming_and_adding_a_minute_reach_the_copy() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.run(5_000);
    let copy = "Pasta ·".to_string();
    s.run(2 * MIN);
    s.person_presses_timer(pixel, "Pasta", TimerButton::Pause);
    s.run(3_000);
    assert!(
        matches!(s.timers_in(tab)[..], [(_, Fake::Paused(p))] if (p - (8 * MIN - 5_000)).abs() < 2_000),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    s.run(MIN);
    s.person_presses_timer(pixel, "Pasta", TimerButton::Resume);
    s.run(3_000);
    s.person_presses_timer(pixel, "Pasta", TimerButton::AddMinute);
    s.run(3_000);
    let want = match s.timers_in(pixel)[..] {
        [(_, Fake::Running(e))] => e,
        ref other => panic!("the Pixel holds {other:?}"),
    };
    match s.timers_in(tab)[..] {
        [(ref l, Fake::Running(e))] if *l == copy => {
            assert!((e - want).abs() < 2_000, "{} ms apart", e - want)
        }
        ref other => panic!("the Tab holds {other:?}"),
    }
    s.run(10 * MIN);
    assert!(
        s.ringing(pixel) && s.ringing(tab),
        "both ring, a minute late"
    );
    s.assert_clocks_fine();
}

#[test]
fn a_timer_reset_on_one_device_leaves_no_ring_on_the_other() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.run(5_000);
    let copy = "Pasta ·".to_string();
    s.person_presses_timer(pixel, "Pasta", TimerButton::Reset);
    s.run(5_000);
    // Reset with its notification's buttons, it stays in Clock's list.
    assert_eq!(s.timers_in(tab), vec![(copy, Fake::Reset)]);
    s.run(10 * MIN);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
    // Nothing is pressed on the alarm list; Clock's Timers tab deletes what is left.
    s.person_opens_clock(tab);
    s.run(3_000);
    assert_eq!(requests(&s, tab, is_delete), 0);
    s.person_picks_tab(tab, Tab::Timers);
    s.run(3_000);
    assert!(s.timers_in(tab).is_empty());
    s.person_closes_clock(tab);
    s.assert_clocks_fine();
}

#[test]
fn a_copy_that_cant_be_changed_is_stopped_the_moment_it_rings() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(tab, "Rice", 30 * MIN);
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.run(5_000);
    let pasta = "Pasta ·".to_string();
    // The Tab now has its own Rice and a copy of Pasta: its notification offers only "Reset
    // all", which would reset Rice. So a pause on the Pixel can't reach the copy.
    s.person_presses_timer(pixel, "Pasta", TimerButton::Pause);
    s.run(5_000);
    assert!(
        s.timers_in(tab)
            .iter()
            .any(|(l, f)| *l == pasta && matches!(f, Fake::Running(_)))
    );
    s.sleep(&[pixel, tab]);
    s.run(10 * MIN);
    assert!(!s.ringing(tab), "the copy rang on");
    assert!(
        s.devs[tab].presses.iter().any(|k| k.contains(&pasta)),
        "Stop wasn't pressed on the copy"
    );
    assert!(!s.ringing(pixel));
    assert_eq!(s.devs[pixel].wakes, 0, "the group heard of the stray ring");
    // Resumed, it runs again on the Tab as a new copy, and rings with the Pixel's.
    s.person_presses_timer(pixel, "Pasta", TimerButton::Resume);
    s.run(5_000);
    assert!(
        s.timers_in(tab)
            .iter()
            .any(|(l, f)| *l == pasta && matches!(f, Fake::Running(_)))
    );
    // It had 9 min 55 s left when paused.
    s.run(10 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn several_copies_are_reset_together_and_those_still_running_started_again() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.person_starts_timer(pixel, "Rice", 20 * MIN);
    s.run(5_000);
    let rice = "Rice ·".to_string();
    assert_eq!(s.timers_in(tab).len(), 2);
    s.person_presses_timer(pixel, "Pasta", TimerButton::Reset);
    s.run(5_000);
    let running: Vec<(String, Fake)> = s
        .timers_in(tab)
        .into_iter()
        .filter(|(_, f)| matches!(f, Fake::Running(_)))
        .collect();
    assert_eq!(running.len(), 1, "the Tab holds {:?}", s.timers_in(tab));
    assert_eq!(running[0].0, rice);
    assert!(
        s.devs[tab]
            .clock
            .requests
            .contains(&ClockRequest::PressTimer {
                label: String::new(),
                button: TimerButton::ResetAll,
            })
    );
    s.run(10 * MIN);
    assert!(!s.ringing(tab), "Pasta rang on the Tab");
    s.run(10 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab), "Rice rings on both");
    s.person_opens_timers(tab);
    s.run(5_000);
    assert!(
        !s.timers_in(tab).iter().any(|(_, f)| *f == Fake::Reset),
        "left over: {:?}",
        s.timers_in(tab)
    );
    s.assert_clocks_fine();
}

#[test]
fn a_minute_added_to_a_ringing_copy_rings_everywhere_a_minute_later() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(pixel, "Pasta", 10 * MIN);
    s.run(5_000);
    s.run(10 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab));
    let key = s.timer_ring(tab);
    s.person_adds_minute_to_ring(tab, &key);
    s.run(3_000);
    assert!(!s.ringing(pixel), "the Tab's press didn't stop the Pixel");
    // The Pixel's own timer was reset by the stop; it holds a copy for the minute instead.
    assert!(
        s.timers_in(pixel)
            .iter()
            .any(|(l, f)| l.starts_with("Pasta ·") && matches!(f, Fake::Running(_))),
        "the Pixel holds {:?}",
        s.timers_in(pixel)
    );
    s.run(MIN);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring again");
    s.assert_clocks_fine();
}

#[test]
fn a_snooze_on_the_pixel_rings_every_device_again_at_its_minute() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.sleep(&[pixel, tab]);
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    assert!(s.ringing(pixel) && s.ringing(tab));
    let key = s.ring_key(pixel);
    s.person_snoozes(pixel, &key);
    s.run(3_000);
    assert!(!s.ringing(tab), "the snooze didn't silence the Tab");
    assert!(s.snoozed(pixel, "Wake up"));
    let z = s.devs[kaylee]
        .node
        .snapshot(s.now(kaylee))
        .items
        .into_iter()
        .find(|i| i.snooze)
        .expect("the snooze is shared");
    assert_eq!((z.hour, z.minutes, z.label.as_str()), (6, 55, "Wake up"));
    assert_eq!(
        s.alarms_on(tab),
        vec![(6, 55, "Wake up ·snoozed".to_string())]
    );
    assert!(
        s.devs[pixel].clock.requests.is_empty(),
        "the Pixel's own snooze needs nothing"
    );
    s.run_until(pixel, 0, 6, 55);
    s.run(5_000);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 06:55");
    let key = s.ring_key(tab);
    s.person_stops(tab, &key);
    s.run(3_000);
    assert!(!s.ringing(pixel));
    assert!(s.alarms_on(pixel).is_empty() && s.alarms_on(tab).is_empty());
    s.assert_clocks_fine();
}

#[test]
fn a_copy_snoozed_on_the_tab_rings_the_pixel_again_too() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(tab);
    s.person_snoozes(tab, &key);
    s.run(3_000);
    assert!(!s.ringing(pixel));
    assert!(s.snoozed(tab, &key[..key.rfind('@').unwrap()]));
    let pixel_has = s.alarms_on(pixel);
    assert!(
        pixel_has
            .iter()
            .any(|(h, mi, l)| (*h, *mi) == (6, 55) && l.starts_with("Wake up ·")),
        "the Pixel holds {pixel_has:?}"
    );
    s.run_until(pixel, 0, 6, 55);
    s.run(5_000);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 06:55");
    s.assert_clocks_fine();
}

#[test]
fn ending_a_snooze_early_ends_it_everywhere() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(pixel);
    s.person_snoozes(pixel, &key);
    s.run(3_000);
    assert_eq!(s.alarms_on(tab).len(), 1);
    s.person_ends_snooze(pixel, "Wake up");
    s.run(5_000);
    assert!(s.alarms_on(tab).is_empty(), "the Tab's copy stayed");
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn switching_off_a_snoozes_copy_ends_the_snooze_where_it_was_pressed() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(pixel);
    s.person_snoozes(pixel, &key);
    s.run(3_000);
    let (h, mi, copy) = s.alarms_on(tab)[0].clone();
    s.person_opens_clock(tab);
    s.person_switches(tab, h, mi, &copy, false);
    s.person_closes_clock(tab);
    s.run(5_000);
    assert!(!s.snoozed(pixel, "Wake up"), "the Pixel's snooze goes on");
    assert!(
        s.devs[pixel]
            .clock
            .requests
            .contains(&ClockRequest::EndSnooze {
                label: "Wake up".into()
            })
    );
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_snoozed_repeating_alarm_switched_off_elsewhere_ends_its_snooze_and_skips_tomorrow() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x7f);
    s.run(10_000);
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(pixel);
    s.person_snoozes(pixel, &key);
    s.run(3_000);
    // Switched off on the Tab while the Pixel snoozes it, as switching it off in Clock would.
    let copy = s
        .alarms_on(tab)
        .into_iter()
        .find(|a| (a.0, a.1) == (6, 45))
        .expect("a copy for tomorrow")
        .2;
    s.person_opens_clock(tab);
    s.person_switches(tab, 6, 45, &copy, false);
    s.person_closes_clock(tab);
    s.run(5_000);
    assert!(!s.snoozed(pixel, "Wake up"), "the snooze goes on");
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "the snooze rang");
    s.run_until(pixel, 1, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "it rang the next day");
    s.assert_clocks_fine();
}

#[test]
fn a_snoozed_copy_of_a_repeating_alarm_rings_again_before_tomorrows_copy_is_made() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x7f);
    s.run(10_000);
    let copy = "Wake up ·".to_string();
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(tab);
    s.person_snoozes(tab, &key);
    s.run(5_000);
    // Tomorrow's copy has the snoozed copy's label and time: SET_ALARM for it would end the
    // snooze, so it waits.
    assert!(s.snoozed(tab, &copy), "the Tab's snooze ended");
    s.run_until(pixel, 0, 6, 55);
    s.run(5_000);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 06:55");
    let key = s.ring_key(pixel);
    s.person_stops(pixel, &key);
    s.run(10_000);
    assert!(
        s.alarms_on(tab).contains(&(6, 45, copy)),
        "no copy for tomorrow"
    );
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_switched_off_while_snoozed_elsewhere_rings_nowhere_again() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x7f);
    s.run(10_000);
    let copy = "Wake up ·".to_string();
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(tab);
    s.person_snoozes(tab, &key);
    s.run(5_000);
    assert!(s.snoozed(tab, &copy));
    // Switched off on the Pixel, which isn't snoozing it: in Clock, switching an alarm off
    // ends its snooze, so the Tab's ends too.
    s.person_opens_clock(pixel);
    s.person_switches(pixel, 6, 45, "Wake up", false);
    s.person_closes_clock(pixel);
    s.run(5_000);
    assert!(!s.snoozed(tab, &copy), "the Tab's snooze goes on");
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "the snooze rang");
    s.run_until(pixel, 1, 7, 0);
    assert!(s.alarms_on(tab).is_empty(), "a copy for tomorrow");
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_switched_off_on_kaylee_while_snoozed_rings_nowhere_again() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    let id = s.item_id(pixel, "Wake up");
    s.run_until(pixel, 1, 6, 45);
    s.run(10_000);
    let key = s.ring_key(pixel);
    s.person_snoozes(pixel, &key);
    s.run(5_000);
    assert_eq!(s.alarms_on(tab).len(), 1, "no copy of the snooze");
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, false)));
    s.run(5_000);
    assert!(!s.snoozed(pixel, "Wake up"), "the Pixel's snooze goes on");
    assert!(
        s.alarms_on(tab).is_empty(),
        "the Tab's copy of the snooze stayed"
    );
    s.run_until(pixel, 0, 7, 0);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "the snooze rang");
    s.assert_clocks_fine();
}

#[test]
fn kaylee_restarting_still_shows_which_copies_are_in_place() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0x1f);
    s.run(10_000);
    let id = s.item_id(pixel, "Wake up");
    let tab_holds = |s: &Sim| {
        s.holders(kaylee, &id)
            .contains(&("Tab S9".to_string(), Holding::Holds))
    };
    assert!(tab_holds(&s), "{:?}", s.holders(kaylee, &id));
    let wakes = s.devs[tab].wakes;
    s.restart(kaylee);
    // The devices' runtimes open their links to kaylee again, as they did within 1.3 s on
    // 2026-12-28.
    s.run(1_000);
    s.link(tab, kaylee);
    s.link(pixel, kaylee);
    s.run(10_000);
    assert!(
        tab_holds(&s),
        "after the restart: {:?}",
        s.holders(kaylee, &id)
    );
    assert_eq!(s.devs[tab].wakes, wakes, "the Tab was woken");
    s.assert_clocks_fine();
}

#[test]
fn kaylee_moved_to_another_group_takes_its_own_alarms_and_the_devices_stay() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 10, "Gym", 0);
    let kaylees = s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi").0.id
    });
    let pasta = s.on(kaylee, |n, now| n.make_timer(now, 3_600, "Pasta").0.id);
    s.run(10_000);
    let gym = (6, 10, "Gym".to_string());
    let copy = (6, 10, "Gym ·".to_string());
    assert_eq!(s.alarms_on(tab).len(), 2);
    assert_eq!(s.timers_in(tab).len(), 1);
    s.on(kaylee, |n, now| n.set_group(now, "Upstairs"));
    s.run(10_000);
    assert_eq!(s.devs[kaylee].node.group(), "Upstairs");
    assert_eq!(s.devs[kaylee].node.saved().group, "Upstairs", "not kept");
    // kaylee's own alarm and timer go with it, and the devices take their copies out of Clock:
    // the timer's at once, the alarm's once its "Upcoming alarm" comes. The devices' own alarms
    // stay, and still reach each other while they are together.
    let kept = s.devs[kaylee].node.saved();
    assert_eq!(kept.book.items.keys().collect::<Vec<_>>(), vec![&kaylees]);
    assert_eq!(kept.timers.timers.keys().collect::<Vec<_>>(), vec![&pasta]);
    assert_eq!(
        s.alarms_on(tab).len(),
        2,
        "removing it now would show Clock"
    );
    // Clock keeps a timer it was told to stop, reset to its length.
    for d in [pixel, tab] {
        let left = s.timers_in(d);
        assert!(left.iter().all(|t| t.1 == Fake::Reset), "{left:?}");
    }
    // The devices stay in their group and hear kaylee leave it. They keep their links to it,
    // but its messages in the new group never wake them.
    for d in [pixel, tab] {
        let snap = s.devs[d].node.snapshot(s.now(d));
        assert_eq!(snap.group, "Home Alarms");
        assert!(
            !snap.devices.iter().any(|v| v.name == "kaylee"),
            "device {d} still lists kaylee"
        );
        assert!(s.linked(d, kaylee), "device {d} dropped its link to kaylee");
    }
    let wakes = s.devs[pixel].wakes;
    s.on(kaylee, Node::ping);
    s.run(5_000);
    assert_eq!(
        s.devs[pixel].wakes, wakes,
        "kaylee's new group woke the Pixel"
    );
    // At home they hear each other without kaylee, so they stay together.
    s.run(600_000);
    assert_eq!(s.presence(pixel, tab), Presence::Together);
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    s.run_until(tab, 1, 5, 31);
    assert_eq!(s.alarms_on(pixel), vec![gym]);
    assert_eq!(s.alarms_on(tab), vec![copy]);
    s.assert_clocks_fine();
}

#[test]
fn kaylee_moved_to_another_group_and_back_reaches_sleeping_phones_at_once() {
    let (mut s, pixel, tab, kaylee) = house();
    s.on(kaylee, |n, now| n.set_group(now, "Upstairs"));
    s.run(10_000);
    // The Pixel's app restarts meanwhile, as for an update: it links to kaylee again.
    s.restart(pixel);
    s.run(10_000);
    assert!(
        s.linked(pixel, kaylee),
        "the restarted Pixel didn't link to kaylee"
    );
    // Nothing of kaylee's new group goes over the phones' links, or wakes the Pixel, which
    // hears no broadcast asleep.
    s.sleep(&[pixel, tab]);
    let before = (
        s.devs[pixel].wakes,
        s.devs[pixel].over_links,
        s.devs[tab].over_links,
    );
    assert_eq!(
        s.devs[kaylee].node.snapshot(s.now(kaylee)).group,
        "Upstairs"
    );
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (9, 0, Some(0)), None, "Upstairs").0.id
    });
    s.on(kaylee, Node::ping);
    s.run(10_000);
    assert_eq!(
        (
            s.devs[pixel].wakes,
            s.devs[pixel].over_links,
            s.devs[tab].over_links
        ),
        before,
        "kaylee's new group reached a phone: (Pixel's wakes, the Pixel's and the Tab's link \
         messages)"
    );
    // kaylee comes back while the phones sleep. The Pixel doesn't hear kaylee's broadcast
    // asleep, so only its link brings kaylee's join.
    s.on(kaylee, |n, now| n.set_group(now, "Home Alarms"));
    s.run(5_000);
    for d in [pixel, tab] {
        assert_eq!(s.presence(d, kaylee), Presence::Together, "device {d}");
        assert_eq!(s.presence(kaylee, d), Presence::Together, "kaylee sees {d}");
        let unreached = s.devs[d].node.snapshot(s.now(d)).unreached;
        assert!(
            unreached.is_empty(),
            "device {d} can't reach {:?}",
            unreached[0].name
        );
    }
    // An alarm set through kaylee, by a new command, reaches both, as does the one kaylee
    // brought back.
    let id = s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 15, Some(0)), None, "Taxi").0.id
    });
    s.run(10_000);
    let upstairs = s
        .alarms_on(pixel)
        .into_iter()
        .find(|a| a.0 == 9)
        .expect("kaylee's alarm");
    let copy = (7, 15, "Taxi ·".to_string());
    for d in [pixel, tab] {
        assert_eq!(
            s.alarms_on(d),
            vec![copy.clone(), upstairs.clone()],
            "device {d}"
        );
    }
    for d in ["Pixel 7 Pro", "Tab S9"] {
        assert!(
            s.holders(kaylee, &id)
                .contains(&(d.to_string(), Holding::Holds)),
            "{:?}",
            s.holders(kaylee, &id)
        );
    }
    s.assert_clocks_fine();
}

#[test]
fn a_device_moved_to_another_group_and_back_keeps_its_link_to_kaylee() {
    let (mut s, pixel, tab, kaylee) = house();
    let now = s.now(tab);
    s.devs[tab].node.set_group(now, "Upstairs");
    s.settle_node(tab);
    s.run(10_000);
    assert!(s.linked(tab, kaylee), "the Tab dropped its link to kaylee");
    assert!(s.view(kaylee, tab).is_none(), "kaylee still lists the Tab");
    // Nothing of the group's goes over its link: an alarm set through kaylee.
    let before = s.devs[tab].over_links;
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (9, 0, Some(0)), None, "Bins").0.id
    });
    s.run(10_000);
    assert_eq!(
        s.devs[tab].over_links, before,
        "the group's alarm went over the link"
    );
    assert!(s.alarms_on(tab).is_empty(), "{:?}", s.alarms_on(tab));
    // Back in the group, kaylee takes it in over the same link at once.
    let now = s.now(tab);
    s.devs[tab].node.set_group(now, "Home Alarms");
    s.settle_node(tab);
    s.run(5_000);
    assert_eq!(s.presence(kaylee, tab), Presence::Together);
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    s.run(10_000);
    assert_eq!(s.alarms_on(tab).len(), 1, "{:?}", s.alarms_on(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_device_off_while_kaylee_moved_learns_it_left_once_it_links_again() {
    let (mut s, pixel, tab, kaylee) = house();
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi")
    });
    s.run(10_000);
    assert_eq!(s.alarms_on(tab), vec![(7, 30, "Taxi ·".to_string())]);
    // The Tab is off the network while kaylee moves, so its leave never reaches the Tab.
    s.set_net(tab, None, None);
    s.run(1_000);
    s.on(kaylee, |n, now| n.set_group(now, "Upstairs"));
    s.run(10_000);
    assert!(
        s.devs[tab]
            .node
            .snapshot(s.now(tab))
            .devices
            .iter()
            .any(|v| v.name == "kaylee")
    );
    // Back home, its runtime opens the link to kaylee again, as it still wants it (the
    // simulation keeps no wanted links), and kaylee's hello on it is in the other group.
    s.set_net(tab, Some(("home", "192.168.0.13")), None);
    s.run(1_000);
    s.link(tab, kaylee);
    s.run(30_000);
    let snap = s.devs[tab].node.snapshot(s.now(tab));
    assert!(
        !snap.devices.iter().any(|v| v.name == "kaylee"),
        "{:?}",
        snap.devices
    );
    s.run_until(tab, 1, 5, 31);
    assert!(s.alarms_on(tab).is_empty(), "{:?}", s.alarms_on(tab));
    assert_eq!(s.presence(tab, pixel), Presence::Together);
    assert!(
        s.devs[tab]
            .logs
            .iter()
            .any(|l| l.contains("in another group now")),
        "{:?}",
        s.devs[tab].logs
    );
}

#[test]
fn a_link_to_kaylee_hears_nothing_of_the_group_until_it_says_hello_in_it() {
    let (mut s, _, _, kaylee) = house();
    let key = msg::group_key("Home Alarms");
    let hello = |g: &str, seq: u64| {
        msg::encode(&Msg {
            v: msg::VERSION,
            g: g.into(),
            from: "zz9zz9".into(),
            seq,
            local: true,
            a: vec![],
            rl: None,
            body: Body::Hello(Hello {
                n: "Stranger".into(),
                ..Hello::default()
            }),
        })
    };
    let here = Via::Link(90, IpAddr::V4(Ipv4Addr::new(192, 168, 0, 99)));
    // What kaylee sends on the link while `f` runs.
    let heard = |s: &mut Sim, f: &dyn Fn(&mut Node, i64)| -> Vec<Msg> {
        let now = s.now(kaylee);
        let node = &mut s.devs[kaylee].node;
        f(node, now);
        node.tick(now);
        node.take_actions()
            .into_iter()
            .filter_map(|a| match a {
                Action::Send { bytes, to } if to.links.contains(&90) => msg::decode(&bytes),
                _ => None,
            })
            .collect()
    };
    // Open and silent: not even a ping of the group, or a change to it, goes on it.
    assert_eq!(
        heard(&mut s, &|n, now| n.link_opened(now, 90, false)),
        vec![]
    );
    let ping = |n: &mut Node, now: i64| n.ping(now);
    assert_eq!(heard(&mut s, &ping), vec![]);
    let alarm = |n: &mut Node, now: i64| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi");
    };
    assert_eq!(heard(&mut s, &alarm), vec![]);
    // A hello in another group gets one hello in no group, once, and nothing of the group.
    let got = heard(&mut s, &|n, now| {
        n.receive(now, &hello("0000beef", 1), here);
    });
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].g, "");
    assert!(matches!(got[0].body, Body::Hello(_)));
    let again = heard(&mut s, &|n, now| {
        n.receive(now, &hello("0000beef", 2), here);
        n.ping(now);
    });
    assert_eq!(again, vec![]);
    // A hello in the group: kaylee's hello and the group's list, and the group's messages
    // from then on.
    let got = heard(&mut s, &|n, now| {
        n.receive(now, &hello(&key, 3), here);
    });
    assert!(
        got.iter()
            .any(|m| m.g == key && matches!(m.body, Body::Hello(_))),
        "{got:?}"
    );
    assert!(
        got.iter().any(|m| matches!(m.body, Body::Peer(_))),
        "no list: {got:?}"
    );
    let got = heard(&mut s, &ping);
    assert!(
        got.iter().any(|m| matches!(&m.body, Body::Hello(h) if h.q)),
        "{got:?}"
    );
    // Back in another group, it hears nothing of this one again.
    heard(&mut s, &|n, now| {
        n.receive(now, &hello("0000beef", 4), here);
    });
    assert_eq!(heard(&mut s, &ping), vec![]);
}

#[test]
fn devices_dial_kaylee_and_say_hello_first() {
    let (s, pixel, tab, kaylee) = house();
    for d in [pixel, tab] {
        assert!(
            s.links.iter().any(|l| l.1 == d && l.2 == kaylee),
            "{} doesn't dial kaylee",
            s.devs[d].name
        );
    }
    assert!(
        !s.links.iter().any(|l| l.1 == kaylee),
        "kaylee dialed a device"
    );
}

impl Sim {
    /// Checks whether a link is open between two devices.
    fn linked(&self, a: usize, b: usize) -> bool {
        self.links
            .iter()
            .any(|l| (l.1 == a && l.2 == b) || (l.1 == b && l.2 == a))
    }

    /// Makes a change on device `d` as kaylee's command and MCP tools do, sends it, and returns
    /// what the change returned.
    fn on<T>(&mut self, d: usize, f: impl FnOnce(&mut Node, i64) -> T) -> T {
        let now = self.now(d);
        let out = f(&mut self.devs[d].node, now);
        self.settle_node(d);
        out
    }

    /// Gets how device `viewer` shows each holder of item `id`, by name.
    fn holders(&self, viewer: usize, id: &str) -> Vec<(String, Holding)> {
        let s = self.devs[viewer].node.snapshot(self.now(viewer));
        let views = s.items.iter().map(|i| (&i.id, &i.holders));
        let timers = s.timers.iter().map(|t| (&t.id, &t.holders));
        views
            .chain(timers)
            .find(|(i, _)| *i == id)
            .unwrap_or_else(|| panic!("{} lists no {id}", self.devs[viewer].name))
            .1
            .iter()
            .map(|h| (h.name.clone(), h.holding))
            .collect()
    }
}

#[test]
fn an_alarm_kaylee_arms_for_the_house_is_held_by_every_phone_at_home() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let id = s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi").0.id
    });
    s.run(10_000);
    let copy = "Taxi ·".to_string();
    assert_eq!(s.alarms_on(pixel), vec![(7, 30, copy.clone())]);
    assert_eq!(s.alarms_on(tab), vec![(7, 30, copy.clone())]);
    assert_eq!(
        s.devs[pixel].wakes, 1,
        "arming woke the Pixel more than once"
    );
    let mut seen = s.holders(kaylee, &id);
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        vec![
            ("Pixel 7 Pro".to_string(), Holding::Holds),
            ("Tab S9".to_string(), Holding::Holds)
        ],
        "kaylee didn't hear both phones say so"
    );
    let item = s.devs[pixel]
        .node
        .snapshot(s.now(pixel))
        .items
        .into_iter()
        .find(|i| i.id == id)
        .unwrap();
    assert_eq!(item.origin, "kaylee", "it is kaylee's");
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, false)));
    s.run(10_000);
    s.run_until(pixel, 1, 5, 31);
    assert!(s.alarms_on(pixel).is_empty() && s.alarms_on(tab).is_empty());
    s.assert_clocks_fine();
}

impl Sim {
    /// Gets the next ring of the armed alarm with this label in device `d`'s Clock.
    fn ring_of(&self, d: usize, label: &str) -> i64 {
        self.devs[d]
            .clock
            .alarms
            .iter()
            .find(|a| a.on && a.label == label)
            .unwrap_or_else(|| panic!("no {label} armed on {}", self.devs[d].name))
            .next
    }

    /// Deletes item `id` on kaylee as its `alarm-sync delete` does, then runs 10 s: gets what
    /// each device that held it before says its Clock did with it, and those devices.
    fn delete_on_kaylee(&mut self, kaylee: usize, id: &str) -> (Vec<(String, LetGo)>, Vec<String>) {
        let id = id.to_string();
        let held = self.on(kaylee, |n, now| {
            let held = n.holders_of(&id);
            assert!(n.set_alarm(now, &id, false, true), "not deleted");
            held
        });
        self.run(10_000);
        let states = self.devs[kaylee].node.letting_go(&id, &held);
        (states, held)
    }
}

#[test]
fn deleting_an_alarm_kaylee_armed_tells_kaylee_when_each_copy_goes() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let id = s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi").0.id
    });
    s.run(10_000);
    let copy = "Taxi ·".to_string();
    let ring = s.ring_of(pixel, &copy);
    assert_eq!(s.ring_of(tab, &copy), ring);
    let wakes = (s.devs[pixel].wakes, s.devs[tab].wakes);
    let (states, held) = s.delete_on_kaylee(kaylee, &id);
    // With Clock closed, each copy waits for Clock's "Upcoming alarm", and its device says so.
    assert_eq!(
        states,
        vec![
            ("Pixel 7 Pro".to_string(), LetGo::Goes(Goes::Before(ring))),
            ("Tab S9".to_string(), LetGo::Goes(Goes::Before(ring))),
        ]
    );
    assert_eq!(s.alarms_on(pixel), vec![(7, 30, copy.clone())]);
    assert_eq!(
        (s.devs[pixel].wakes, s.devs[tab].wakes),
        (wakes.0 + 1, wakes.1 + 1),
        "the delete woke a phone more than once"
    );
    s.run_until(pixel, 1, 5, 31);
    assert!(s.alarms_on(pixel).is_empty() && s.alarms_on(tab).is_empty());
    assert_eq!(
        s.devs[kaylee].node.letting_go(&id, &held),
        vec![
            ("Pixel 7 Pro".to_string(), LetGo::Gone),
            ("Tab S9".to_string(), LetGo::Gone),
        ]
    );
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_set_again_before_its_copies_went_is_confirmed_by_the_copies_still_there() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let make = |s: &mut Sim| {
        s.on(kaylee, |n, now| {
            n.make_alarm(now, (17, 3, None), None, "Hack & Chat").0.id
        })
    };
    let id = make(&mut s);
    s.run(10_000);
    let copy = "Hack & Chat ·".to_string();
    s.delete_on_kaylee(kaylee, &id);
    // Clock is closed: both copies wait for their "Upcoming alarm", and the alarm is set again.
    assert_eq!(s.alarms_on(pixel), vec![(17, 3, copy.clone())]);
    assert_eq!(make(&mut s), id);
    s.run(10_000);
    let mut seen = s.holders(kaylee, &id);
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        vec![
            ("Pixel 7 Pro".to_string(), Holding::Holds),
            ("Tab S9".to_string(), Holding::Holds)
        ],
        "a device holding the copy already didn't say so"
    );
    assert_eq!(s.alarms_on(pixel), vec![(17, 3, copy.clone())]);
    assert_eq!(s.alarms_on(tab), vec![(17, 3, copy)]);
    // Disarmed and armed again, the same.
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, false)));
    s.run(10_000);
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, true, false)));
    s.run(10_000);
    assert!(
        s.holders(kaylee, &id)
            .iter()
            .all(|(_, h)| *h == Holding::Holds),
        "armed again, a copy still there wasn't confirmed"
    );
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_more_than_a_day_away_shows_when_its_copies_come_then_that_they_came() {
    let (mut s, pixel, tab, kaylee) = house();
    s.sleep(&[pixel, tab]);
    let (id, ring) = s.on(kaylee, |n, now| {
        let it = n
            .make_alarm(now, (17, 3, Some(0)), Some(now / 86_400_000 + 3), "Far")
            .0;
        (it.id.clone(), it.nx * 60_000)
    });
    s.run(10_000);
    // No copy is due yet, so no device is waited for: each shows when its copy comes.
    let from = ring - 86_400_000;
    let mut seen = s.holders(kaylee, &id);
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        vec![
            ("Pixel 7 Pro".to_string(), Holding::Later { from }),
            ("Tab S9".to_string(), Holding::Later { from })
        ]
    );
    assert_eq!(
        s.holders(pixel, &id)[0],
        ("Pixel 7 Pro".to_string(), Holding::Later { from })
    );
    assert!(s.alarms_on(pixel).is_empty() && s.alarms_on(tab).is_empty());
    s.run_until(kaylee, 2, 17, 4);
    assert!(
        s.holders(kaylee, &id)
            .iter()
            .all(|(_, h)| *h == Holding::Holds),
        "a copy made a day before wasn't confirmed: {:?}",
        s.holders(kaylee, &id)
    );
    assert_eq!(s.alarms_on(tab), vec![(17, 3, "Far ·".to_string())]);
    s.assert_clocks_fine();
}

#[test]
fn a_copy_deleted_while_clock_is_open_goes_at_once_and_its_device_says_so() {
    let (mut s, pixel, tab, kaylee) = house();
    let id = s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Taxi").0.id
    });
    s.run(10_000);
    let ring = s.ring_of(pixel, "Taxi ·");
    s.person_opens_clock(tab);
    let (states, _) = s.delete_on_kaylee(kaylee, &id);
    assert_eq!(
        states,
        vec![
            ("Pixel 7 Pro".to_string(), LetGo::Goes(Goes::Before(ring))),
            ("Tab S9".to_string(), LetGo::Gone),
        ]
    );
    assert!(s.alarms_on(tab).is_empty());
    s.person_closes_clock(tab);
    s.assert_clocks_fine();
}

#[test]
fn the_pixels_own_alarm_deleted_on_kaylee_is_switched_off_there_before_it_rings() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    let id = s.item_id(pixel, "Wake up");
    let ring = s.ring_of(pixel, "Wake up");
    let (states, held) = s.delete_on_kaylee(kaylee, &id);
    assert_eq!(
        states,
        vec![
            ("Pixel 7 Pro".to_string(), LetGo::Goes(Goes::Before(ring))),
            ("Tab S9".to_string(), LetGo::Goes(Goes::Before(ring))),
        ]
    );
    s.run_until(pixel, 1, 4, 46);
    assert!(s.alarms_on(pixel).is_empty() && s.alarms_on(tab).is_empty());
    assert_eq!(
        s.devs[kaylee].node.letting_go(&id, &held),
        vec![
            ("Pixel 7 Pro".to_string(), LetGo::Off),
            ("Tab S9".to_string(), LetGo::Gone),
        ]
    );
    s.assert_clocks_fine();
}

#[test]
fn a_timer_kaylee_starts_runs_on_every_phone_at_home_and_pauses_there() {
    let (mut s, pixel, tab, kaylee) = house();
    let id = s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta").0.id);
    s.run(5_000);
    let copy = "Pasta ·".to_string();
    for d in [pixel, tab] {
        assert!(
            matches!(s.timers_in(d)[..], [(ref l, Fake::Running(_))] if *l == copy),
            "{} holds {:?}",
            s.devs[d].name,
            s.timers_in(d)
        );
    }
    assert!(s.on(kaylee, |n, now| n.set_timer(now, &id, TimerChange::Pause)));
    s.run(5_000);
    for d in [pixel, tab] {
        assert!(
            matches!(s.timers_in(d)[..], [(_, Fake::Paused(_))]),
            "{} holds {:?}",
            s.devs[d].name,
            s.timers_in(d)
        );
    }
    assert!(s.on(kaylee, |n, now| n.set_timer(now, &id, TimerChange::End)));
    s.run(5_000);
    s.run(15 * MIN);
    assert!(!s.ringing(pixel) && !s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_build_put_on_kaylee_is_offered_and_fetched_only_at_the_owners_tap() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    assert!(
        s.devs.iter().all(|d| d.fetches.is_empty()),
        "the same build everywhere"
    );
    s.sleep(&[pixel, tab]);
    // `app/publish.sh` puts build 200 in kaylee's folder, which kaylee reads within 30 s. It
    // sends nothing for it: no phone wakes for a build.
    s.set_build(kaylee, 200);
    s.run(10_000);
    for d in [pixel, tab] {
        assert_eq!(s.offered(d), 0, "{}: told of it", s.devs[d].name);
        assert_eq!(s.devs[d].wakes, 0, "{}: woken for it", s.devs[d].name);
    }
    // The Tab hears of it as it pings; the Pixel as its link to kaylee opens again, as it
    // leaves home. Each screen offers it, and neither fetches it.
    s.ping_from(&[tab]);
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(HOUR);
    for d in [pixel, tab] {
        let dev = &s.devs[d];
        assert_eq!(s.offered(d), 200, "{}", dev.name);
        let from = dev.node.snapshot(s.now(d)).update_from;
        assert_eq!(from, "kaylee", "{}: the build's giver", dev.name);
        assert!(dev.fetches.is_empty(), "{}: fetched untapped", dev.name);
        assert!(dev.installs.is_empty(), "{}", dev.name);
    }
    // The owner taps update on the Tab: it fetches the build, installs it at once, and
    // restarts with it.
    assert_eq!(s.owner_taps_update(tab), UpdateTap::Now);
    assert!(s.devs[tab].node.snapshot(s.now(tab)).updating);
    s.run(10_000);
    assert_eq!(s.devs[tab].fetches, [(200, KAYLEE.to_string())]);
    assert_eq!(
        s.devs[tab].fetch_addrs[0][0], "192.168.0.10",
        "kaylee's LAN address first"
    );
    assert_eq!(s.devs[tab].installs, [200]);
    s.install(tab);
    s.run(10_000);
    assert!(
        s.devs[kaylee]
            .logs
            .contains(&"Tab S9 runs build 200".to_string())
    );
    assert_eq!(s.offered(tab), 0, "the Tab runs it");
    assert!(!s.devs[tab].node.snapshot(s.now(tab)).updating);
    assert_eq!(s.offered(pixel), 200, "the Pixel waits for its own tap");
    s.run(HOUR);
    assert!(s.devs[pixel].fetches.is_empty());
    assert_eq!(s.devs[tab].fetches.len(), 1, "fetched once");
}

#[test]
fn a_tap_installs_once_nothing_rings_is_due_or_has_clock_open() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    // 12:00:32 now: an alarm for 12:03 on both, and Clock open on the Tab.
    s.person_makes(pixel, 12, 3, "Bins", 0);
    s.run(MIN);
    assert_eq!(s.alarms_on(tab).len(), 1, "the alarm is shared");
    s.person_opens_clock(tab);
    s.set_build(kaylee, 200);
    s.ping_from(&[pixel, tab]);
    for d in [pixel, tab] {
        assert_eq!(s.offered(d), 200, "{}", s.devs[d].name);
        let tap = s.owner_taps_update(d);
        assert_eq!(
            tap,
            UpdateTap::AfterRings,
            "{}: the alarm is due",
            s.devs[d].name
        );
    }
    s.run(10_000);
    for d in [pixel, tab] {
        let dev = &s.devs[d];
        assert_eq!(dev.fetches.len(), 1, "{}: fetched at once", dev.name);
        assert!(dev.installs.is_empty(), "{}", dev.name);
    }
    // It rings on both; a stop on the Pixel stops the Tab.
    s.run_until(pixel, 0, 12, 3);
    s.run(2_000);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.run(30_000);
    assert!(s.devs[pixel].installs.is_empty(), "it rings");
    let key = s.ring_key(pixel);
    s.person_stops(pixel, &key);
    s.run(update::INSTALL_CHECK_MS + 1_000);
    assert_eq!(s.devs[pixel].installs, [200]);
    assert!(s.devs[tab].installs.is_empty(), "Clock is open on the Tab");
    s.person_closes_clock(tab);
    s.run(update::INSTALL_CHECK_MS + 1_000);
    assert_eq!(s.devs[tab].installs, [200]);
}

#[test]
fn builds_come_from_kaylee_alone() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    // A newer build on the Pixel, installed by hand: nobody fetches it, though the Tab hears
    // the Pixel run it as it pings.
    s.devs[pixel].build = 300;
    s.restart(pixel);
    s.run(10_000);
    let now = s.now(tab);
    s.devs[tab].node.ping(now);
    s.run(HOUR);
    for d in [tab, kaylee] {
        assert!(s.devs[d].fetches.is_empty(), "{}", s.devs[d].name);
    }
    assert!(
        s.devs[kaylee]
            .logs
            .contains(&"Pixel 7 Pro runs build 300".to_string())
    );
}

#[test]
fn a_failed_fetch_waits_for_another_tap_and_a_download_turned_down_is_kept() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    // kaylee gives build 200 but fails to send it at first.
    s.devs[kaylee].gives = false;
    s.set_build(kaylee, 200);
    s.ping_from(&[tab]);
    assert_eq!(s.owner_taps_update(tab), UpdateTap::Now);
    s.run(10_000);
    assert_eq!(s.devs[tab].fetches, [(200, KAYLEE.to_string())]);
    let now = s.now(tab);
    let snap = s.devs[tab].node.snapshot(now);
    assert!(!snap.updating, "the update ended");
    assert!(
        snap.banners
            .contains(&"Couldn't get the new build from kaylee".to_string()),
        "{:?}",
        snap.banners
    );
    s.run(HOUR);
    assert_eq!(s.devs[tab].fetches.len(), 1, "asked again untapped");
    assert_eq!(s.offered(tab), 200, "still offered");
    // The owner taps again, and it comes.
    s.devs[kaylee].gives = true;
    s.ping_from(&[tab]);
    assert_eq!(s.owner_taps_update(tab), UpdateTap::Now);
    s.run(10_000);
    assert_eq!(s.devs[tab].fetches.len(), 2);
    assert_eq!(s.devs[tab].installs, [200]);
    // Android refuses it (say, signed with another key): the next tap installs the same
    // download, even after a restart, without fetching it again.
    let now = s.now(tab);
    s.devs[tab]
        .node
        .install_failed(now, 200, "INSTALL_FAILED_UPDATE_INCOMPATIBLE");
    s.restart(tab);
    s.run(10_000);
    assert_eq!(s.offered(tab), 200);
    assert_eq!(s.owner_taps_update(tab), UpdateTap::Now);
    s.run(10_000);
    assert_eq!(s.devs[tab].installs, [200, 200]);
    assert_eq!(s.devs[tab].fetches.len(), 2);
}

#[test]
fn a_tap_with_kaylee_out_of_reach_says_so() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    s.set_build(kaylee, 200);
    s.ping_from(&[tab]);
    s.switch_off(kaylee);
    s.run(update::HEARD_LATELY_MS + MIN);
    assert_eq!(s.offered(tab), 200, "as last heard");
    assert_eq!(s.owner_taps_update(tab), UpdateTap::Unreachable);
    s.run(HOUR);
    assert!(s.devs[tab].fetches.is_empty());
    assert!(!s.devs[tab].node.snapshot(s.now(tab)).updating);
}

#[test]
fn a_build_taken_off_kaylee_is_offered_no_more() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    s.set_build(kaylee, 200);
    s.ping_from(&[pixel, tab]);
    assert_eq!(s.offered(tab), 200);
    // Build 200 turns out bad before anyone installs it: taken out of kaylee's folder, kaylee
    // gives 100 again, which each device hears as it next pings.
    s.set_build(kaylee, 100);
    s.ping_from(&[pixel, tab]);
    for d in [pixel, tab] {
        assert_eq!(s.offered(d), 0, "{}", s.devs[d].name);
        assert_eq!(
            s.owner_taps_update(d),
            UpdateTap::Nothing,
            "{}",
            s.devs[d].name
        );
    }
    // A fixed build replaces it.
    s.set_build(kaylee, 300);
    s.ping_from(&[pixel, tab]);
    for d in [pixel, tab] {
        assert_eq!(s.offered(d), 300, "{}", s.devs[d].name);
        assert!(s.devs[d].fetches.is_empty(), "{}", s.devs[d].name);
    }
}

#[test]
fn a_tap_waits_to_install_for_a_timer_about_to_ring() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    s.person_starts_timer(tab, "Pasta", 90_000);
    s.run(5_000);
    s.set_build(kaylee, 200);
    s.ping_from(&[pixel, tab]);
    for d in [pixel, tab] {
        let tap = s.owner_taps_update(d);
        assert_eq!(
            tap,
            UpdateTap::AfterRings,
            "{}: the timer ends soon",
            s.devs[d].name
        );
    }
    s.run(80_000);
    for d in [pixel, tab] {
        assert!(
            s.devs[d].installs.is_empty(),
            "{}: it rings",
            s.devs[d].name
        );
    }
    let key = s.ring_key(tab);
    s.person_stops(tab, &key);
    s.run(update::INSTALL_CHECK_MS + 1_000);
    for d in [pixel, tab] {
        assert_eq!(s.devs[d].installs, [200], "{}", s.devs[d].name);
    }
}

#[test]
fn a_tap_waits_to_install_while_clock_works_on_a_request() {
    let (mut s, pixel, tab, kaylee) = house();
    for d in [pixel, tab, kaylee] {
        s.set_build(d, 100);
    }
    s.run(MIN);
    s.set_build(kaylee, 200);
    s.ping_from(&[pixel, tab]);
    // An alarm for 13:00 on the Pixel: the Tab asks its Clock for the copy, and Clock is slow
    // to answer, 30 s instead of 0.3.
    s.person_makes(pixel, 13, 0, "Lunch", 0);
    s.run(50);
    let slow = s
        .queue
        .iter_mut()
        .find(|e| matches!(e.1, Ev::ClockDone { dev, .. } if dev == tab))
        .expect("the Tab's request under way");
    slow.0 += 30_000;
    assert_eq!(s.owner_taps_update(pixel), UpdateTap::Now);
    assert_eq!(
        s.owner_taps_update(tab),
        UpdateTap::AfterRings,
        "Clock is busy"
    );
    s.run(10_000);
    assert_eq!(s.devs[pixel].installs, [200]);
    assert!(s.devs[tab].installs.is_empty());
    s.run(30_000 + update::INSTALL_CHECK_MS);
    assert_eq!(s.devs[tab].installs, [200]);
    assert_eq!(s.alarms_on(tab).len(), 1);
}

#[test]
fn without_upcoming_notifications_a_copy_goes_15_minutes_before_it_would_ring() {
    let (mut s, pixel, tab, _) = house();
    s.devs[tab].clock.no_upcoming = true;
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    assert_eq!(s.alarms_on(tab).len(), 1);
    s.person_opens_clock(pixel);
    s.person_switches(pixel, 6, 45, "Wake up", false);
    s.person_closes_clock(pixel);
    s.sleep(&[tab]);
    s.run_until(tab, 1, 6, 29);
    assert_eq!(s.alarms_on(tab).len(), 1, "it waits as long as it can");
    s.run(2 * MIN);
    assert!(s.alarms_on(tab).is_empty());
    assert_eq!(
        s.devs[tab].clock.shown, 1,
        "DISMISS_ALARM, showing Clock once"
    );
    s.run_until(tab, 0, 7, 0);
    assert!(!s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_copy_whose_upcoming_alarm_cant_be_pressed_still_goes_before_it_would_ring() {
    let (mut s, pixel, tab, _) = house();
    s.devs[tab].clock.upcoming_fails = true;
    s.person_makes(pixel, 6, 45, "Wake up", 0);
    s.run(10_000);
    s.person_opens_clock(pixel);
    s.person_switches(pixel, 6, 45, "Wake up", false);
    s.person_closes_clock(pixel);
    s.run_until(tab, 1, 4, 50);
    assert!(
        s.devs[tab]
            .clock
            .requests
            .iter()
            .any(|r| matches!(r, ClockRequest::DismissUpcoming { .. })),
        "it tried the notification first"
    );
    assert_eq!(s.alarms_on(tab).len(), 1, "the press failed");
    s.run_until(tab, 0, 6, 31);
    assert!(s.alarms_on(tab).is_empty(), "the copy would have rung");
    assert_eq!(s.devs[tab].clock.shown, 1);
    s.run_until(tab, 0, 7, 0);
    assert!(!s.ringing(tab));
}

#[test]
fn a_stop_for_one_device_stops_whatever_rings_there_and_nothing_else() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    // The Tab's app missed this ring: Clock rings, and the Tab's node doesn't know.
    s.ring_unseen(tab, "t-a1", RingKind::Alarm);
    s.run(2_000);
    let now = s.now(pixel);
    s.devs[pixel].node.stop_device(now, TAB);
    s.run(2_000);
    assert!(!s.ringing(tab), "the Tab rings on");
    assert!(s.ringing(pixel), "a stop for the Tab stopped the Pixel");
    assert!(
        !s.devs[tab]
            .logs
            .iter()
            .any(|l| l == "stop sent to the group")
    );
    // Nothing rings on the Tab now: another stop for it does nothing there.
    let presses = s.devs[tab].presses.len();
    let now = s.now(pixel);
    s.devs[pixel].node.stop_device(now, TAB);
    s.run(10_000);
    assert_eq!(s.devs[tab].presses.len(), presses);
    assert!(s.ringing(pixel));
    let now = s.now(pixel);
    assert!(s.devs[pixel].node.snapshot(now).banners.is_empty());
}

#[test]
fn a_stop_for_this_device_alone_leaves_the_others_ringing() {
    let (mut s, pixel, tab, _) = house();
    s.ring(pixel, "p-a1", RingKind::Alarm);
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(2_000);
    let now = s.now(tab);
    s.devs[tab].node.stop_device(now, TAB);
    s.run(5_000);
    assert!(!s.ringing(tab));
    assert!(s.ringing(pixel), "the Pixel was stopped too");
}

#[test]
fn a_stop_for_a_device_cut_off_reaches_it_once_it_is_back() {
    let (mut s, pixel, tab, _) = house();
    s.ring(tab, "t-a1", RingKind::Alarm);
    s.run(1_000);
    s.switch_off(tab);
    let now = s.now(pixel);
    s.devs[pixel].node.stop_device(now, TAB);
    s.run(10_000);
    let now = s.now(pixel);
    assert_eq!(
        s.devs[pixel].node.snapshot(now).banners,
        vec!["Can't reach Tab S9: it may still be ringing"]
    );
    assert!(s.ringing(tab));
    s.set_net(tab, Some(("home", "192.168.0.13")), None);
    s.run(5_000);
    assert!(!s.ringing(tab), "the Tab rings on after reconnecting");
}

/// The house, with the Pixel's app reinstalled: its old install, "Old Pixel", made the 16:15
/// "Tea" alarm before it went; the new one holds that alarm as its own, from its own Clock.
fn house_after_a_reinstall() -> (Sim, usize, usize, usize, usize, String) {
    let (mut s, pixel, tab, kaylee) = house();
    let old = s.add("0ldp7x", "Old Pixel", false);
    s.set_net(old, Some(("home", "192.168.0.161")), None);
    s.run(2_000);
    s.person_makes(old, 16, 15, "Tea", 0);
    s.run(10_000);
    let id = s.item_id(tab, "Tea");
    s.switch_off(old);
    s.person_makes(pixel, 16, 15, "Tea", 0);
    s.run(10_000);
    assert_eq!(
        s.item_id(pixel, "Tea"),
        id,
        "the new install took it for its own alarm"
    );
    (s, pixel, tab, kaylee, old, id)
}

#[test]
fn forgetting_a_reinstalled_phones_old_install_hands_its_alarms_to_the_new_one() {
    let (mut s, pixel, tab, kaylee, _old, id) = house_after_a_reinstall();
    let copy = (16, 15, "Tea ·".to_string());
    assert!(s.alarms_on(tab).contains(&copy));
    let asked = s.devs[tab].clock.requests.len();
    let now = s.now(tab);
    assert!(s.devs[tab].node.forget(now, "0ldp7x"));
    s.run(10_000);
    for d in [pixel, tab, kaylee] {
        let snap = s.devs[d].node.snapshot(s.now(d));
        assert!(
            !snap.devices.iter().any(|v| v.name == "Old Pixel"),
            "{} still lists the old install",
            s.devs[d].name
        );
        let it = snap
            .items
            .iter()
            .find(|i| i.id == id)
            .expect("the alarm is kept");
        assert_eq!(it.origin, "Pixel 7 Pro", "{}", s.devs[d].name);
    }
    assert!(s.alarms_on(tab).contains(&copy), "the Tab's copy went");
    assert_eq!(
        s.devs[tab].clock.requests.len(),
        asked,
        "the Tab asked Clock for something: {:?}",
        &s.devs[tab].clock.requests[asked..]
    );
    // The copy the Pixel held before its own alarm stood for the item went, showing nothing.
    s.run_until(pixel, 0, 16, 14);
    assert_eq!(s.alarms_on(pixel), vec![(16, 15, "Tea".to_string())]);
    s.run(2 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 16:15");
    s.assert_clocks_fine();
}

#[test]
fn a_command_on_kaylee_forgets_a_device_for_the_whole_group() {
    let (mut s, pixel, tab, kaylee, _old, id) = house_after_a_reinstall();
    assert!(s.on(kaylee, |n, now| n.forget(now, "0ldp7x")));
    s.run(10_000);
    for d in [pixel, tab, kaylee] {
        let snap = s.devs[d].node.snapshot(s.now(d));
        assert!(!snap.devices.iter().any(|v| v.name == "Old Pixel"));
        assert_eq!(
            snap.items.iter().find(|i| i.id == id).unwrap().origin,
            "Pixel 7 Pro"
        );
    }
}

#[test]
fn a_device_forgotten_while_still_about_joins_again_and_its_copies_stay() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(tab, 7, 30, "School", 0);
    s.run(10_000);
    let copy = (7, 30, "School ·".to_string());
    assert!(s.alarms_on(pixel).contains(&copy));
    let now = s.now(pixel);
    assert!(s.devs[pixel].node.forget(now, TAB));
    s.run(10_000);
    for d in [pixel, kaylee] {
        assert_eq!(s.presence(d, tab), Presence::Together, "{}", s.devs[d].name);
    }
    assert!(s.alarms_on(pixel).contains(&copy));
    s.run_until(pixel, 1, 7, 31);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_group_name_in_other_capitals_is_the_same_group() {
    let (mut s, pixel, tab, kaylee) = house();
    let now = s.now(tab);
    s.devs[tab].node.set_group(now, "HOME ALARMS");
    s.run(5_000);
    assert_eq!(s.devs[tab].node.group(), "HOME ALARMS", "kept as typed");
    assert_eq!(s.presence(pixel, tab), Presence::Together, "it never left");
    // Moved away and back, typed in lower case.
    let now = s.now(tab);
    s.devs[tab].node.set_group(now, "Upstairs");
    s.run(5_000);
    assert_ne!(s.presence(pixel, tab), Presence::Together, "it left");
    let now = s.now(tab);
    s.devs[tab].node.set_group(now, "home alarms");
    s.run(5_000);
    assert_eq!(s.presence(pixel, tab), Presence::Together);
    assert_eq!(s.presence(kaylee, tab), Presence::Together);
}

#[test]
fn a_reinstalled_app_takes_up_its_alarms_again_and_makes_no_new_ones() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 6, 45, "Wake up", 0b0011111);
    s.person_makes(tab, 7, 30, "School", 0);
    s.run(10_000);
    let wake = s.item_id(tab, "Wake up");
    let school = s.item_id(pixel, "School");
    let clock_before = s.alarms_on(pixel);
    s.reinstall(pixel);
    s.run(10_000);
    s.person_opens_clock(pixel);
    s.run(5_000);
    s.person_closes_clock(pixel);
    s.run(60_000);
    for d in [pixel, tab, kaylee] {
        let snap = s.devs[d].node.snapshot(s.now(d));
        let ids: Vec<&str> = snap.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "{} has {ids:?}", s.devs[d].name);
        assert!(ids.contains(&wake.as_str()) && ids.contains(&school.as_str()));
        assert_eq!(
            snap.devices.len(),
            3,
            "{} lists the Pixel twice",
            s.devs[d].name
        );
    }
    assert_eq!(
        s.alarms_on(pixel),
        clock_before,
        "the Pixel's Clock changed"
    );
    s.run_until(pixel, 1, 7, 31);
    assert!(s.ringing(pixel) && s.ringing(tab), "both ring at 07:30");
    s.assert_clocks_fine();
}

#[test]
fn setting_a_name_in_use_from_kaylee_moves_that_alarm_on_every_device() {
    let (mut s, pixel, tab, kaylee) = house();
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (7, 30, Some(0)), None, "Pills")
    });
    s.run(10_000);
    let (it, was) = s.on(kaylee, |n, now| {
        n.make_alarm(now, (8, 15, None), None, "pills")
    });
    assert_eq!(was.map(|w| (w.h, w.mi)), Some((7, 30)));
    assert_eq!((it.h, it.mi, it.dy), (8, 15, 0), "its days kept");
    s.run(10_000);
    let items = s.devs[tab].node.snapshot(s.now(tab)).items;
    assert_eq!(items.len(), 1, "{items:?}");
    // The copies move once Clock can let go of the old ones: at their "Upcoming alarm".
    s.run_until(tab, 1, 7, 31);
    for d in [pixel, tab] {
        assert_eq!(
            s.alarms_on(d),
            vec![(8, 15, "pills ·".to_string())],
            "device {d}"
        );
        assert!(!s.ringing(d));
    }
    s.run_until(tab, 1, 8, 15);
    s.run(30_000);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_second_alarm_of_a_name_made_by_hand_elsewhere_moves_the_first() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_makes(pixel, 8, 0, "Pills", 0x7f);
    s.run(10_000);
    assert_eq!(s.alarms_on(tab), vec![(8, 0, "Pills ·".to_string())]);
    // On the Tab, a person makes another "Pills", for 09:00: the Pixel's moves to it.
    s.person_makes(tab, 9, 0, "Pills", 0x7f);
    s.run(10_000);
    for d in [pixel, tab, kaylee] {
        let items = s.devs[d].node.snapshot(s.now(d)).items;
        let got: Vec<(u8, u8, &str)> = items
            .iter()
            .map(|i| (i.hour, i.minutes, i.label.as_str()))
            .collect();
        assert_eq!(got, vec![(9, 0, "Pills")], "device {d}");
    }
    s.run_until(tab, 1, 8, 0);
    s.run(30_000);
    assert!(!s.ringing(pixel) && !s.ringing(tab), "the 08:00 rang");
    s.run_until(tab, 1, 9, 0);
    s.run(30_000);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn copies_started_again_under_a_late_notification_end_no_timer() {
    // On 2027-01-01 the Pixel held copies of two timers from kaylee. One's end moved, so it reset
    // both and started them again. Its notification, late, still showed the timers from before
    // each request, and a copy just started, missing from it, read as one a person reset: both
    // timers ended everywhere.
    let (mut s, pixel, tab, kaylee) = house();
    s.on(kaylee, |n, now| n.make_timer(now, 1_200, "Rice"));
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    s.run(10_000);
    for d in [pixel, tab] {
        assert_eq!(s.timers_in(d).len(), 2, "{}", s.devs[d].name);
        s.devs[d].clock.late = true;
    }
    // Started again, Pasta ends 10 s later than its copies, which can't be moved from the
    // background: each phone resets both and starts them again.
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    s.run(20_000);
    let reset_all = ClockRequest::PressTimer {
        label: String::new(),
        button: TimerButton::ResetAll,
    };
    for d in [pixel, tab] {
        let dev = &s.devs[d];
        assert!(dev.clock.requests.contains(&reset_all), "{}", dev.name);
        let running: Vec<String> = s
            .timers_in(d)
            .into_iter()
            .filter(|(_, f)| matches!(f, Fake::Running(_)))
            .map(|(l, _)| l)
            .collect();
        assert_eq!(running, ["Pasta ·", "Rice ·"], "{}", dev.name);
    }
    for d in [pixel, tab, kaylee] {
        let timers = s.devs[d].node.snapshot(s.now(d)).timers;
        assert_eq!(timers.len(), 2, "{}: {timers:?}", s.devs[d].name);
    }
    s.run(10 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab), "Pasta rings on both");
    s.assert_clocks_fine();
}

/// Counts the requests device `d` made that `f` accepts.
fn requests(s: &Sim, d: usize, f: impl Fn(&ClockRequest) -> bool) -> usize {
    s.devs[d].clock.requests.iter().filter(|r| f(r)).count()
}

fn is_delete(r: &ClockRequest) -> bool {
    matches!(
        r,
        ClockRequest::TimerCard {
            button: TimerButton::Delete,
            ..
        }
    )
}

#[test]
fn a_timer_ended_elsewhere_leaves_no_copy_in_clock_on_an_unlocked_device() {
    // The owner, 2027-01-01: a copy the app resets is deleted at once on an unlocked device,
    // with Clock's timers brought forward for it; on a locked one it waits for Clock to be open.
    let (mut s, pixel, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    let id = s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta").0.id);
    s.run(5_000);
    assert!(s.on(kaylee, |n, now| n.set_timer(now, &id, TimerChange::End)));
    s.run(10_000);
    // The Tab reset its copy, brought Clock's timers forward, deleted it, and left Clock.
    assert!(
        s.timers_in(tab).is_empty(),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    let c = &s.devs[tab].clock;
    assert_eq!(c.forward_at.len(), 1);
    assert!(!c.open);
    assert_eq!(c.requests.last(), Some(&ClockRequest::LeaveClock));
    // The Pixel, locked, let it be: its copy stays reset, and nothing asks again once unlocked.
    assert!(
        matches!(s.timers_in(pixel)[..], [(ref l, Fake::Reset)] if l == "Pasta ·"),
        "the Pixel holds {:?}",
        s.timers_in(pixel)
    );
    let shows = |s: &Sim| requests(s, pixel, |r| *r == ClockRequest::ShowTimers);
    assert_eq!(shows(&s), 1);
    s.devs[pixel].clock.unlocked = true;
    s.run(5 * MIN);
    assert_eq!(shows(&s), 1);
    // Opened by the owner at its timers: the copy is deleted, and Clock stays.
    s.person_opens_timers(pixel);
    s.run(5_000);
    assert!(s.timers_in(pixel).is_empty());
    assert!(s.devs[pixel].clock.open);
    assert_eq!(requests(&s, pixel, |r| *r == ClockRequest::LeaveClock), 0);
    s.assert_clocks_fine();
}

#[test]
fn a_timer_started_again_at_its_length_reuses_its_reset_copy() {
    let (mut s, _, tab, kaylee) = house();
    let id = s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta").0.id);
    s.run(5_000);
    assert!(s.on(kaylee, |n, now| n.set_timer(now, &id, TimerChange::End)));
    s.run(10_000);
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    s.run(5_000);
    assert!(
        matches!(s.timers_in(tab)[..], [(ref l, Fake::Running(_))] if l == "Pasta ·"),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    // Nothing left over to delete.
    s.person_opens_timers(tab);
    s.run(MIN);
    assert_eq!(requests(&s, tab, is_delete), 0);
    s.assert_clocks_fine();
}

#[test]
fn a_reset_copy_clock_doesnt_show_is_let_go_after_three_tries() {
    // After each start on 2027-01-01, the Tab tried three times to delete a reset copy that its
    // Clock's screen didn't show, and gave up until the next.
    let (mut s, _, tab, kaylee) = house();
    let id = s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta").0.id);
    s.run(5_000);
    assert!(s.on(kaylee, |n, now| n.set_timer(now, &id, TimerChange::End)));
    s.run(10_000);
    assert!(matches!(s.timers_in(tab)[..], [(_, Fake::Reset)]));
    // Gone from Clock in a way the app didn't see; the Tab's own Eggs shows on its Timers tab.
    s.devs[tab].clock.timers.clear();
    s.person_starts_timer(tab, "Eggs", 30 * MIN);
    s.run(5_000);
    s.person_opens_timers(tab);
    s.run(2 * MIN);
    assert_eq!(requests(&s, tab, is_delete), 3);
    s.person_closes_clock(tab);
    s.run(10_000);
    s.restart(tab);
    s.run(10_000);
    s.person_opens_timers(tab);
    s.run(MIN);
    assert_eq!(requests(&s, tab, is_delete), 3, "let go");
    s.assert_clocks_fine();
}

#[test]
fn a_start_clock_doesnt_take_is_tried_again_30_s_later() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.starts_fail = true;
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    let starts = |s: &Sim| {
        s.devs[tab]
            .clock
            .requests
            .iter()
            .filter(|r| matches!(r, ClockRequest::StartTimer { .. }))
            .count()
    };
    // Each try has fewer seconds to run: it is still the same start.
    s.run(20_000);
    assert_eq!(starts(&s), 1);
    s.run(30_000);
    assert_eq!(starts(&s), 2);
    s.run(40_000);
    assert_eq!(starts(&s), 3);
    s.run(2 * MIN);
    assert_eq!(starts(&s), 3, "three tries in all");
    // Once the timer changes, it is tried afresh.
    s.devs[tab].clock.starts_fail = false;
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    s.run(10_000);
    assert!(
        matches!(s.timers_in(tab)[..], [(ref l, Fake::Running(_))] if l == "Pasta ·"),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    s.assert_clocks_fine();
}

#[test]
fn a_timer_of_a_name_in_use_started_from_kaylee_starts_again_everywhere() {
    let (mut s, pixel, tab, kaylee) = house();
    s.person_starts_timer(pixel, "Pasta", 600_000);
    s.run(10_000);
    assert_eq!(s.timers_in(tab).len(), 1);
    let (t, was) = s.on(kaylee, |n, now| n.make_timer(now, 480, "Pasta"));
    assert!(was.is_some());
    assert_eq!(t.n, 480);
    s.run(10_000);
    for d in [pixel, tab, kaylee] {
        let timers = s.devs[d].node.snapshot(s.now(d)).timers;
        assert_eq!(timers.len(), 1, "device {d}: {timers:?}");
        assert_eq!(timers[0].length, 480);
    }
    // Two with no name are one for each length.
    s.on(kaylee, |n, now| n.make_timer(now, 300, ""));
    s.on(kaylee, |n, now| n.make_timer(now, 300, ""));
    s.on(kaylee, |n, now| n.make_timer(now, 120, ""));
    s.run(10_000);
    assert_eq!(s.devs[tab].node.snapshot(s.now(tab)).timers.len(), 3);
    s.assert_clocks_fine();
}

/// Checks whether device `d`'s Clock holds an alarm with this label, on or off.
fn has_alarm(s: &Sim, d: usize, label: &str) -> bool {
    s.devs[d].clock.alarms.iter().any(|a| a.label == label)
}

/// Gets device `d`'s alarm in Clock with this label.
fn alarm_in<'a>(s: &'a Sim, d: usize, label: &str) -> &'a FakeAlarm {
    s.devs[d]
        .clock
        .alarms
        .iter()
        .find(|a| a.label == label)
        .unwrap_or_else(|| panic!("{} holds no {label}", s.devs[d].name))
}

/// Checks that device `d`'s app brought Clock forward `n` times, and went back from it.
fn assert_brought(s: &Sim, d: usize, n: usize) {
    let c = &s.devs[d].clock;
    assert_eq!(c.forward_at.len(), n, "{}", s.devs[d].name);
    assert!(!c.open, "{}: Clock left open", s.devs[d].name);
}

#[test]
fn an_alarm_deleted_elsewhere_goes_from_clock_at_once_on_an_unlocked_device() {
    // The owner, 2027-01-01: an alarm deleted elsewhere is deleted from Clock at once on an
    // unlocked device, an own alarm made by hand and copies alike, with Clock's alarm list
    // brought forward for it ("always delete"). On a locked device it waits.
    let (mut s, pixel, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_makes(tab, 18, 0, "Gym", 0);
    s.run(10_000);
    assert!(has_alarm(&s, pixel, "Gym ·"));
    let id = s.item_id(kaylee, "Gym");
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, true)));
    s.run(20_000);
    assert!(
        !has_alarm(&s, tab, "Gym"),
        "the Tab holds {:?}",
        s.alarms_on(tab)
    );
    assert_brought(&s, tab, 1);
    assert_eq!(
        s.devs[tab].clock.requests.last(),
        Some(&ClockRequest::LeaveClock)
    );
    // The Pixel, locked, was refused once: its copy waits, and nothing asks again once unlocked.
    assert!(has_alarm(&s, pixel, "Gym ·"));
    let shows = |s: &Sim| requests(s, pixel, |r| *r == ClockRequest::ShowAlarms);
    assert_eq!(shows(&s), 1);
    s.devs[pixel].clock.unlocked = true;
    s.run(5 * MIN);
    assert_eq!(shows(&s), 1);
    assert_brought(&s, pixel, 0);
    // Opened by the owner: the copy is deleted, and Clock stays.
    s.person_opens_clock(pixel);
    s.run(5_000);
    assert!(!has_alarm(&s, pixel, "Gym ·"));
    assert!(s.devs[pixel].clock.open);
    assert_eq!(requests(&s, pixel, |r| *r == ClockRequest::LeaveClock), 0);
    s.person_closes_clock(pixel);
    s.run_until(tab, 0, 18, 1);
    assert!(!s.ringing(tab) && !s.ringing(pixel));
    s.assert_clocks_fine();
}

#[test]
fn a_copy_of_an_alarm_deleted_elsewhere_waits_on_a_locked_device_until_before_its_ring() {
    let (mut s, pixel, tab, _) = house();
    s.person_makes(tab, 18, 0, "Gym", 0);
    s.run(10_000);
    s.person_opens_clock(tab);
    s.person_deletes(tab, 18, 0, "Gym");
    s.person_closes_clock(tab);
    s.run(10_000);
    assert!(has_alarm(&s, pixel, "Gym ·"));
    // It goes from the background, as a last resort, before it would ring.
    s.run_until(pixel, 0, 17, 50);
    assert!(!has_alarm(&s, pixel, "Gym ·"));
    assert_brought(&s, pixel, 0);
    s.run_until(pixel, 0, 18, 1);
    assert!(!s.ringing(pixel));
    s.devs[pixel].clock.shown = 0;
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_disarmed_elsewhere_is_switched_off_at_once_and_armed_again_from_the_background() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_makes(tab, 18, 0, "Gym", EVERY_DAY);
    s.run(10_000);
    let id = s.item_id(kaylee, "Gym");
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, false)));
    s.run(20_000);
    assert!(!alarm_in(&s, tab, "Gym").on, "switched off");
    assert_brought(&s, tab, 1);
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, true, false)));
    s.run(20_000);
    assert!(alarm_in(&s, tab, "Gym").on, "armed again");
    assert_brought(&s, tab, 1);
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_edited_elsewhere_is_put_right_at_once_on_an_unlocked_device() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_makes(tab, 18, 0, "Gym", EVERY_DAY);
    s.run(10_000);
    // Other days: given them in its editor.
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (18, 0, Some(0b001_1111)), None, "Gym")
    });
    s.run(20_000);
    assert_eq!(alarm_in(&s, tab, "Gym").days, 0b001_1111);
    assert_brought(&s, tab, 1);
    // Another time: the old one deleted, and its own alarm set at the new one.
    s.run(MIN);
    s.on(kaylee, |n, now| {
        n.make_alarm(now, (19, 30, Some(0b001_1111)), None, "Gym")
    });
    s.run(20_000);
    let held: Vec<(u8, u8, String)> = s.devs[tab]
        .clock
        .alarms
        .iter()
        .map(|a| (a.h, a.mi, a.label.clone()))
        .collect();
    assert_eq!(held, vec![(19, 30, "Gym".into())]);
    assert_brought(&s, tab, 2);
    s.assert_clocks_fine();
}

#[test]
fn an_alarm_clock_wont_delete_brings_it_forward_once_then_is_switched_off() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.devs[tab].clock.deletes_fail = true;
    s.person_makes(tab, 18, 0, "Gym", 0);
    s.run(10_000);
    let id = s.item_id(kaylee, "Gym");
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &id, false, true)));
    s.run(20_000);
    let deletes = |s: &Sim| requests(s, tab, |r| matches!(r, ClockRequest::DeleteAlarm { .. }));
    assert_eq!(deletes(&s), 1);
    assert_brought(&s, tab, 1);
    // Nothing brings Clock forward for it again.
    s.run(30 * MIN);
    assert_brought(&s, tab, 1);
    assert!(alarm_in(&s, tab, "Gym").on);
    // Opened by the owner: tried twice more, then switched off instead.
    s.person_opens_clock(tab);
    s.run(2 * MIN);
    assert_eq!(deletes(&s), 3);
    assert!(!alarm_in(&s, tab, "Gym").on);
    s.person_closes_clock(tab);
    s.run_until(tab, 0, 18, 1);
    assert!(!s.ringing(tab));
    assert_brought(&s, tab, 1);
    s.assert_clocks_fine();
}

#[test]
fn clock_comes_forward_at_most_ten_times_an_hour_whatever_changes() {
    // The owner, 2027-01-01: "just make sure it doesn't get into an infinite loop like before".
    let (mut s, pixel, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.devs[pixel].clock.unlocked = true;
    // An agent on kaylee makes alarms and deletes them, over and over: each copy deleted is new
    // work for Clock's screen.
    for i in 0..40 {
        let label = format!("Agent {i}");
        let (it, _) = s.on(kaylee, |n, now| {
            n.make_alarm(now, (18, 0, Some(0)), None, &label)
        });
        s.run(5_000);
        assert!(s.on(kaylee, |n, now| n.set_alarm(now, &it.id, false, true)));
        s.run(10_000);
    }
    for d in [pixel, tab] {
        assert_eq!(s.devs[d].clock.forward_at.len(), BRINGS_PER_HOUR);
    }
    // The rest wait for Clock to be open, or for their last resort, even once the hour is over.
    s.run(HOUR);
    for d in [pixel, tab] {
        assert_eq!(s.devs[d].clock.forward_at.len(), BRINGS_PER_HOUR);
    }
    // Each copy goes in time, by Clock's screen or from the background.
    s.run_until(tab, 0, 18, 1);
    for d in [pixel, tab] {
        assert!(
            !s.devs[d]
                .clock
                .alarms
                .iter()
                .any(|a| a.label.starts_with("Agent")),
            "{} holds {:?}",
            s.devs[d].name,
            s.alarms_on(d)
        );
        assert!(!s.ringing(d));
    }
    s.devs[pixel].clock.shown = 0;
    s.devs[tab].clock.shown = 0;
    s.assert_clocks_fine();
}

#[test]
fn two_alarms_deleted_moments_apart_each_go_at_once() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_makes(tab, 18, 0, "Gym", 0);
    s.person_makes(tab, 19, 0, "Swim", 0);
    s.run(10_000);
    let gym = s.item_id(kaylee, "Gym");
    let swim = s.item_id(kaylee, "Swim");
    s.sleep(&[tab]);
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &gym, false, true)));
    s.run(5_000);
    assert!(s.on(kaylee, |n, now| n.set_alarm(now, &swim, false, true)));
    s.run(MIN);
    assert!(!has_alarm(&s, tab, "Gym") && !has_alarm(&s, tab, "Swim"));
    assert_brought(&s, tab, 2);
    s.assert_clocks_fine();
}

#[test]
fn the_same_alarm_deleted_again_and_again_brings_clock_forward_once_an_hour() {
    let (mut s, _, tab, kaylee) = house();
    s.devs[tab].clock.unlocked = true;
    for _ in 0..20 {
        let (it, _) = s.on(kaylee, |n, now| {
            n.make_alarm(now, (18, 0, Some(0)), None, "Agent")
        });
        s.run(5_000);
        assert!(s.on(kaylee, |n, now| n.set_alarm(now, &it.id, false, true)));
        s.run(MIN);
    }
    assert_brought(&s, tab, 1);
    // Its copy, armed, goes from the background before it would ring.
    s.run_until(tab, 0, 18, 1);
    assert!(!has_alarm(&s, tab, "Agent ·"));
    assert!(!s.ringing(tab));
    s.devs[tab].clock.shown = 0;
    s.assert_clocks_fine();
}

#[test]
fn copies_of_a_device_gone_away_go_without_clock_coming_forward() {
    // Nothing changed to the alarm: its copy goes as it did before the app could bring Clock
    // forward, with "Dismiss alarm" on its "Upcoming alarm".
    let (mut s, pixel, tab, _) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_makes(pixel, 18, 0, "Gym", 0);
    s.run(10_000);
    assert!(has_alarm(&s, tab, "Gym ·"));
    s.set_net(pixel, None, Some("100.64.0.60"));
    s.run(3_000);
    assert_eq!(s.presence(tab, pixel), Presence::Apart);
    s.run(COPY_GRACE_MS + MIN);
    assert!(has_alarm(&s, tab, "Gym ·"));
    assert_brought(&s, tab, 0);
    s.run_until(tab, 0, 16, 1);
    assert!(!has_alarm(&s, tab, "Gym ·"));
    assert_brought(&s, tab, 0);
    s.assert_clocks_fine();
}

#[test]
fn a_timer_started_elsewhere_shows_at_once_on_an_empty_timers_tab() {
    // The owner, 2027-01-01, with the Tab's Clock open at its Timers tab, no timers in it: "I
    // created a timer on my pixel 7 pro, but it didn't show up on my tab s9".
    let (mut s, pixel, tab, _) = house();
    s.person_opens_timers(tab);
    s.person_starts_timer(pixel, "", 5 * MIN);
    s.run(5_000);
    assert!(
        matches!(s.timers_in(tab)[..], [(_, Fake::Running(_))]),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    s.run(5 * MIN);
    assert!(s.ringing(pixel) && s.ringing(tab));
    s.assert_clocks_fine();
}

#[test]
fn a_timer_copy_deleted_on_clock_screen_ends_the_timer_everywhere() {
    // The owner, 2027-01-01, 23:51: on the Tab, +1 min on the copy of the Pixel's timer, which
    // the Pixel followed, then Delete on it. The Tab didn't notice the Delete, and the Pixel's
    // timer rang at 23:57.
    let (mut s, pixel, tab, _) = house();
    s.devs[pixel].clock.unlocked = true;
    s.person_starts_timer(pixel, "Pasta", 5 * MIN);
    s.run(5_000);
    s.person_opens_timers(tab);
    s.run(5_000);
    let copy = match &s.timers_in(tab)[..] {
        [(l, Fake::Running(_))] => l.clone(),
        other => panic!("the Tab holds {other:?}"),
    };
    let end = |s: &Sim, d| match s.timers_in(d)[..] {
        [(_, Fake::Running(e))] => e,
        ref other => panic!("device {d} holds {other:?}"),
    };
    let before = end(&s, pixel);
    s.person_presses_timer(tab, &copy, TimerButton::AddMinute);
    s.run(10_000);
    assert!((end(&s, pixel) - before - MIN).abs() <= TIMER_SLACK_MS);
    s.person_deletes_timer(tab, &copy);
    s.run(7 * MIN);
    for d in [pixel, tab] {
        assert!(!s.ringing(d), "device {d} rings");
        assert!(
            s.timers_in(d).is_empty(),
            "device {d} holds {:?}",
            s.timers_in(d)
        );
    }
    // Its timer reset from the notification, then deleted with Clock brought forward once.
    assert_brought(&s, pixel, 1);
    s.assert_clocks_fine();
}

#[test]
fn a_timer_copy_deleted_on_clock_screen_is_deleted_at_once_where_clock_shows_the_timer() {
    // The owner, 2027-01-02 01:09, with Clock's Timers open on both: the Pixel reset its timer
    // for the Tab's Delete, and the owner deleted it by hand.
    let (mut s, pixel, tab, _) = house();
    s.person_opens_timers(pixel);
    s.person_starts_timer(pixel, "Pasta", 5 * MIN);
    s.person_opens_timers(tab);
    s.run(5_000);
    let copy = match &s.timers_in(tab)[..] {
        [(l, Fake::Running(_))] => l.clone(),
        other => panic!("the Tab holds {other:?}"),
    };
    s.person_deletes_timer(tab, &copy);
    s.run(5_000);
    for d in [pixel, tab] {
        assert!(
            s.timers_in(d).is_empty(),
            "device {d} holds {:?}",
            s.timers_in(d)
        );
    }
    // Clock was open already: never brought forward.
    assert!(s.devs[pixel].clock.forward_at.is_empty());
    s.assert_clocks_fine();
}

#[test]
fn a_timer_reset_elsewhere_stays_reset_in_its_own_clock() {
    let (mut s, pixel, tab, _) = house();
    s.person_starts_timer(pixel, "Pasta", 5 * MIN);
    s.person_opens_timers(tab);
    s.run(5_000);
    let copy = match &s.timers_in(tab)[..] {
        [(l, Fake::Running(_))] => l.clone(),
        other => panic!("the Tab holds {other:?}"),
    };
    s.person_presses_timer(tab, &copy, TimerButton::Pause);
    s.run(5_000);
    s.person_presses_timer(tab, &copy, TimerButton::Reset);
    s.run(7 * MIN);
    assert!(!s.ringing(pixel));
    assert_eq!(s.timers_in(pixel), vec![("Pasta".to_string(), Fake::Reset)]);
    s.assert_clocks_fine();
}

#[test]
fn a_timer_deleted_on_its_own_clock_screen_goes_from_the_others() {
    let (mut s, pixel, tab, _) = house();
    s.devs[tab].clock.unlocked = true;
    s.person_opens_timers(pixel);
    s.person_starts_timer(pixel, "Pasta", 5 * MIN);
    s.run(5_000);
    assert!(matches!(s.timers_in(tab)[..], [(_, Fake::Running(_))]));
    s.person_deletes_timer(pixel, "Pasta");
    s.run(7 * MIN);
    for d in [pixel, tab] {
        assert!(!s.ringing(d), "device {d} rings");
        assert!(
            s.timers_in(d).is_empty(),
            "device {d} holds {:?}",
            s.timers_in(d)
        );
    }
    assert_brought(&s, tab, 1);
    s.assert_clocks_fine();
}

#[test]
fn a_timer_started_while_clock_shows_its_alarms_waits_for_it_to_close() {
    // Clock shows no timers there, and hides their notification: a copy started then couldn't
    // be seen to start, and a second try would start another.
    let (mut s, pixel, tab, kaylee) = house();
    s.person_opens_clock(tab);
    s.on(kaylee, |n, now| n.make_timer(now, 600, "Pasta"));
    s.run(30_000);
    let starts = |s: &Sim| requests(s, tab, |r| matches!(r, ClockRequest::StartTimer { .. }));
    assert_eq!(starts(&s), 0);
    s.person_closes_clock(tab);
    s.run(5_000);
    assert_eq!(starts(&s), 1);
    assert!(
        matches!(s.timers_in(tab)[..], [(ref l, Fake::Running(_))] if l == "Pasta ·"),
        "the Tab holds {:?}",
        s.timers_in(tab)
    );
    s.run(10 * MIN);
    assert!(
        s.ringing(pixel) && s.ringing(tab),
        "both ring, at the timer's end"
    );
    s.assert_clocks_fine();
}
