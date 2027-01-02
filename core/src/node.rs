//! One device's view of the group, and every rule that decides what it does.
//!
//! A [`Node`] does no I/O. Events go in (a message heard, a ring starting or ending, a tap on
//! STOP ALL, the time passing) and [`Action`]s come out (send this, press Stop on that, save,
//! refresh the screen), so every rule runs in tests on any machine. DESIGN.md ("How it works")
//! explains the rules; the constants below are its numbers.
//!
//! Nothing is sent while nothing happens. A message goes out for an event (a ring starting or
//! ending, a stop, a change to an alarm, a block, joining or leaving, a move to another network,
//! PING), and whether two devices are together is proved by how a message arrives: from its
//! maker's own address on a network the receiver is on, and not passed on by another device.
//!
//! The shared alarms and this device's ledger of Google Clock are in [`crate::items`]; the node
//! feeds it what the app sees, shares what changed, and hands the app one Clock request at a
//! time.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::hlc::Hlc;
use crate::items::{
    self, After, Book, Card, ClockRequest, Ctx, Item, NO_LABEL, Op, PauseLine, SNOOZE_FOLLOWS_MS,
    Upcoming, Zone,
};
use crate::msg::{self, BlockEntry, Body, Goes, Hello, Msg, PeerInfo, Ring, RingKind, Stamp, Why};
use crate::timers::{
    ClockTimer, SeenTimer, Timer, TimerAfter, TimerBook, TimerChange, TimerOp, TimerState,
};
use crate::update::{self, Source, Updates};

/// How old a stop may be, by its maker's clock, and still count when it arrives directly: room
/// for clocks that differ and a phone slow to wake, but too little for a stop made elsewhere to
/// count when its maker comes home.
pub const FRESH_MS: i64 = 10_000;
/// How long after a stop the stopping device re-sends it to a device that rings on, if that
/// ring started while the two were together: as when the other's Wi-Fi dropped as it rang.
pub const FOLLOW_MS: i64 = 5 * 60_000;
/// How long a ping waits for answers. After it, a device that didn't answer shows as not heard.
/// On the devices, answers came within 0.3 s.
pub const PING_WAIT_MS: i64 = 3_000;
/// How long without first-hand news before second-hand news (kaylee's list) may change a
/// device's addresses.
pub const NOT_HEARD_MS: i64 = 60_000;
/// How long a device stays in the device list without being heard.
pub const KEEP_PEER_MS: i64 = 30 * 24 * 3_600_000;
/// The clock difference allowed between devices: the Pixel corrects its clock only past 2 s.
pub const SKEW_MS: i64 = 2_000;
/// How long after the app presses Stop a ring's end still counts as the app's own doing.
pub const OURS_MS: i64 = 5_000;
/// How long a ring may outlast a press on Stop before the press is tried again. Presses took
/// 48–449 ms in the probe.
pub const PRESS_RETRY_MS: i64 = 1_500;
/// How many times Stop is pressed on one ring before giving up.
pub const PRESS_TRIES: u32 = 5;
/// A ring that ends this soon after a whole minute may be Clock's own "Silence after" timeout.
pub const AUTO_WINDOW_MS: i64 = 2_000;
/// How long to wait for Clock's "automatically silenced" notification after such an end.
pub const AUTO_WAIT_MS: i64 = 1_000;
/// How long after a stop the stopping device checks that the others went quiet.
pub const CONFIRM_MS: i64 = 5_000;
/// How long a warning such as "Tab S9 is still ringing" stays up.
pub const BANNER_MS: i64 = 60_000;
/// How long a device goes without its link to kaylee before its status says so: long enough to
/// link again as it changes networks.
pub const LINK_GRACE_MS: i64 = 60_000;
/// How often, at most, a node pushes its shared state to a device whose digest differs.
pub const PUSH_MS: i64 = 15_000;
/// How long a device's items stay copied here, and this device's on it, after the two stop
/// being together: long enough to ride out a Wi-Fi drop.
pub const COPY_GRACE_MS: i64 = 5 * 60_000;
/// How long the app has to report on a request to Clock before it counts as not taken.
pub const CLOCK_TIMEOUT_MS: i64 = 20_000;
/// How long after a request Clock didn't take it is tried again.
pub const CLOCK_RETRY_MS: i64 = 30_000;
/// How many times a request is made before giving up on it until the item changes again.
pub const CLOCK_TRIES: u32 = 3;
/// The least time between two times the app brings Clock forward, and the most times it does
/// in an hour: a bound on what it shows over other apps, whatever goes wrong.
pub const BRING_GAP_MS: i64 = 30_000;
pub const BRINGS_PER_HOUR: usize = 10;
/// How long the work Clock was brought forward for is remembered, at least.
const BROUGHT_KEEP_MS: i64 = HOUR_MS;
const HOUR_MS: i64 = 3_600_000;
/// How long after a request to Clock a notification going counts as that request's doing.
const CLOCK_QUIET_MS: i64 = 10_000;
/// How many times a stop is re-sent to one device that rings on.
const RESENDS: u32 = 5;
/// How many message ids are remembered for dropping repeats.
const SEEN_KEEP: usize = 4096;
/// How far below a device's latest message number another can be and still be older news.
/// Numbers start from the clock's milliseconds times 1000 and go up one a message, so one
/// further below comes from a restart with the clock set back.
const RESTART_GAP: u64 = 1_000;
/// The room kept in a ringing message for the mark a device adds when it passes the message
/// on (`,"rl":"<id>"`).
const RELAY_ROOM: usize = 24;

/// How a message arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// UDP from this address: unicast or broadcast.
    Udp(IpAddr),
    /// A TCP link: its id, and the address at the other end.
    Link(u64, IpAddr),
}

/// Which TCP links a message goes on, before [`Node::send`] picks them.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Links {
    /// None.
    None,
    /// Every link that carries the group ([`Link::carries`]).
    All,
    /// The link to this device, if one carries the group.
    Peer(String),
    /// This one link, whatever it carries.
    Conn(u64),
    /// Every link that carries the group, but those to these devices.
    Except(Vec<String>),
}

/// Where a message goes, before [`Node::send`] picks its links and the addresses this device
/// can reach.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Route {
    broadcast: bool,
    not_onto: Option<IpAddr>,
    addrs: Vec<String>,
    links: Links,
}

impl Route {
    /// Creates a route of TCP links only.
    fn links(links: Links) -> Route {
        Route {
            broadcast: false,
            not_onto: None,
            addrs: vec![],
            links,
        }
    }
}

/// Where a message goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dest {
    /// True to send it by LAN broadcast; false otherwise.
    pub broadcast: bool,
    /// An address on the LAN not to broadcast it onto: the one a relayed copy came from by
    /// UDP, whose devices had it by broadcast already. Copies by unicast and link still go.
    pub not_onto: Option<IpAddr>,
    /// The addresses to send it to by UDP unicast.
    pub addrs: Vec<String>,
    /// The TCP links to send it on.
    pub links: Vec<u64>,
}

/// Something the node needs done.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sends these bytes, one message, to these places.
    Send { bytes: Vec<u8>, to: Dest },
    /// Presses Stop on the rings with these keys.
    Press(Vec<String>),
    /// Presses Stop on every ring that Clock shows and that started no later than this time
    /// (milliseconds since 1970), whether the node knows of it or not; the app tells which with
    /// [`Node::silencing`]. Nothing rings: nothing is pressed.
    Silence(i64),
    /// Keeps a TCP link open to this device, at the first of these addresses that answers.
    Link { peer: String, addrs: Vec<String> },
    /// Stops keeping a link open to this device: it was blocked or forgotten.
    Unlink(String),
    /// Saves this state (JSON) for the next start.
    Save(String),
    /// Makes this request to Google Clock; the app reports with [`Node::clock_done`].
    Clock(ClockRequest),
    /// Wakes the device by itself at this time (milliseconds since 1970), replacing the time
    /// given before; `i64::MAX` for never. The app reports with [`Node::woke`].
    WakeAt(i64),
    /// The snapshot has changed: the screen and notification should refresh.
    Status,
    /// Fetches this build of the app from this peer, at the first of these addresses that
    /// answers; the runtime reports with [`Node::fetched`] or [`Node::fetch_failed`].
    Fetch {
        build: u32,
        from: String,
        addrs: Vec<String>,
    },
    /// Installs this download of the app, replacing the running app; the app reports a failure
    /// with [`Node::install_failed`].
    Install { build: u32, path: String },
    /// Logs this line.
    Log(String),
}

/// Who this node is.
#[derive(Clone, Debug)]
pub struct Config {
    /// The node's id: from `ANDROID_ID` on a device ([`msg::device_id`]), random and kept in
    /// its `id` file on kaylee.
    pub id: String,
    /// The name others see, for example "Pixel 7 Pro".
    pub name: String,
    /// True if devices should keep a TCP link open to this node and it keeps the group's list,
    /// as kaylee does; false otherwise.
    pub link_host: bool,
    /// True if the node keeps this device's Google Clock in step with the group's alarms, as on
    /// Android; false for kaylee, which only holds the state.
    pub clock: bool,
}

/// One of this device's own addresses, with the length of its network's prefix: 24 for a
/// typical home LAN, 32 for a VPN tunnel such as Tailscale's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Net {
    /// The address.
    pub ip: IpAddr,
    /// The prefix length.
    pub prefix: u8,
}

impl Net {
    /// Gets the network, such as "192.168.0.0/24", if it is an IPv4 LAN rather than a tunnel.
    fn lan(&self) -> Option<String> {
        match self.ip {
            IpAddr::V4(a) if self.prefix < 32 => {
                let mask = u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0);
                Some(format!(
                    "{}/{}",
                    std::net::Ipv4Addr::from(u32::from(a) & mask),
                    self.prefix
                ))
            }
            _ => None,
        }
    }

    /// Checks whether `ip` is on this network, and the network is one other devices share: a
    /// LAN, not a tunnel with a single address.
    fn shares(&self, ip: IpAddr) -> bool {
        match (self.ip, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) if self.prefix < 32 => {
                let mask = u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0);
                u32::from(a) & mask == u32::from(b) & mask
            }
            (IpAddr::V6(a), IpAddr::V6(b)) if self.prefix < 128 => {
                let mask = u128::MAX.checked_shl(128 - self.prefix as u32).unwrap_or(0);
                u128::from(a) & mask == u128::from(b) & mask
            }
            _ => false,
        }
    }
}

/// Checks whether an address is in Tailscale's range, 100.64.0.0/10.
///
/// * `ip` - The address.
pub fn is_tailscale(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]),
        IpAddr::V6(_) => false,
    }
}

/// What a node keeps between starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// The group name; empty until set.
    #[serde(default)]
    pub group: String,
    /// True while syncing is on; false once turned off.
    #[serde(default = "yes")]
    pub sync_on: bool,
    /// The block list.
    #[serde(default)]
    pub blocked: BTreeMap<String, BlockEntry>,
    /// The devices known.
    #[serde(default)]
    pub peers: BTreeMap<String, SavedPeer>,
    /// Devices forgotten on the screen, and when.
    #[serde(default)]
    pub forgotten: BTreeMap<String, i64>,
    /// The group's alarms, and the ledger of what this device's Clock holds for them.
    #[serde(default)]
    pub book: Book,
    /// The group's timers, and the ledger of the timers in this device's Clock.
    #[serde(default)]
    pub timers: TimerBook,
    /// The LANs this device was last on, such as "192.168.0.0/24": a device that starts on
    /// others has moved.
    #[serde(default)]
    pub lans: Vec<String>,
    /// The link hosts in another group that this device keeps its link to, by id, with their
    /// addresses: see `Node::elsewhere`.
    #[serde(default)]
    pub hosts_elsewhere: BTreeMap<String, Vec<String>>,
}

impl Default for Saved {
    fn default() -> Saved {
        Saved {
            group: String::new(),
            sync_on: true,
            blocked: BTreeMap::new(),
            peers: BTreeMap::new(),
            forgotten: BTreeMap::new(),
            book: Book::default(),
            timers: TimerBook::default(),
            lans: Vec::new(),
            hosts_elsewhere: BTreeMap::new(),
        }
    }
}

fn yes() -> bool {
    true
}

/// A known device, as kept between starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPeer {
    /// Its name.
    pub name: String,
    /// Its addresses.
    #[serde(default)]
    pub addrs: Vec<String>,
    /// True if devices keep a TCP link open to it; false otherwise.
    #[serde(default)]
    pub link_host: bool,
    /// When it was last heard, in milliseconds since 1970; 0 if only kaylee's list named it.
    #[serde(default)]
    pub heard: i64,
    /// When it was last heard directly, in milliseconds since 1970; 0 if never.
    #[serde(default)]
    pub direct: i64,
    /// The number of its latest message, in the order it sent them; 0 if none.
    #[serde(default)]
    pub latest: u64,
    /// True if that message proved it together with this one; false otherwise.
    #[serde(default)]
    pub here: bool,
}

/// Whether a device is together with this one, as of the last time it was heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Presence {
    /// As of its latest message, in the order it sent them, it was here: that message arrived
    /// directly, or said one from here had. Alarms and stops are shared.
    Together,
    /// Its latest message came another way, or one of the two has syncing off: nothing is
    /// shared but what rings.
    Apart,
    /// Nothing from it has reached this device, or it didn't answer the latest PING.
    NotHeard,
}

/// One ring, as shown on the screen.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct RingView {
    /// Whether it is an alarm or a timer.
    pub kind: RingKind,
    /// Its label.
    pub label: String,
    /// When it started, by the ringing device's clock.
    pub started: i64,
}

/// One way a device was reached, and when.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct RouteView {
    /// The route: "Wi-Fi", "Tailscale", or "via kaylee".
    pub route: String,
    /// When the device was last heard by it, in milliseconds since 1970.
    pub last: i64,
}

/// One device, as shown on the screen.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DeviceView {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// True for the device showing the screen; false otherwise.
    pub is_me: bool,
    /// Whether it is together with this one, as of `last_heard`.
    pub presence: Presence,
    /// How its latest message came, for example "Wi-Fi" or "via kaylee"; empty if none did.
    pub route: String,
    /// Every way it was reached, Wi-Fi first.
    pub routes: Vec<RouteView>,
    /// When it was last heard from, first- or second-hand, in milliseconds since 1970; 0 for
    /// this device and for one never heard.
    pub last_heard: i64,
    /// When it was last heard directly, in milliseconds since 1970; 0 if never.
    pub heard_directly: i64,
    /// True if its syncing is off; false otherwise.
    pub sync_off: bool,
    /// What it rings.
    pub rings: Vec<RingView>,
    /// True if another listed device has the same name, so the screen should show the id.
    pub same_name: bool,
    /// The build of the app it runs (kaylee: the newest it gives this device), as its version
    /// code; 0 if not known.
    pub build: u32,
}

/// Whether a device holds one of the group's alarms in its Clock, as far as this one knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Holding {
    /// It said it holds it: "on Tab ✓".
    Holds,
    /// It said it doesn't: "not on Tab".
    Not {
        /// Why, if it said.
        why: Option<Why>,
    },
    /// It should, and hasn't said: "on Tab?".
    Unconfirmed,
    /// It is apart from the alarm's device, or its syncing is off: "not shared now".
    NotShared,
    /// Its copy is due later: copies are made a day before each ring. "on Tab from Sun".
    Later {
        /// When its copy is made, in milliseconds since 1970: the alarm's time a day before
        /// its next ring.
        from: i64,
    },
}

/// What a device's Clock has done with an alarm since a change that took it off the device, as
/// the device last said: for kaylee's `alarm-sync`, which waits for each after a disarm or
/// delete ([`Node::letting_go`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LetGo {
    /// It took the alarm out of Clock.
    Gone,
    /// It switched off its own alarm, which stays in Clock's list.
    Off,
    /// It still has the alarm armed, and lets go of it as [`Goes`] says.
    Goes(Goes),
    /// It still holds the alarm, and said nothing of letting go of it.
    Holds,
    /// It held the alarm, and hasn't said since the change.
    Unconfirmed,
}

/// A device that holds, or should hold, one of the group's alarms.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct HolderView {
    /// The device's name.
    pub name: String,
    /// Whether it holds it.
    pub holding: Holding,
}

/// One of the group's alarms, as shown on the screen.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ItemView {
    /// Its key, made from its name, or its time if it has none: for lists, never shown.
    pub id: String,
    /// Its name; empty if none.
    pub label: String,
    /// The hour.
    pub hour: u8,
    /// The minute.
    pub minutes: u8,
    /// The repeat days, bit 0 Monday to bit 6 Sunday; 0 for once.
    pub days: u8,
    /// Its next ring, in milliseconds since 1970; 0 if none.
    pub next: i64,
    /// The name of the device it belongs to.
    pub origin: String,
    /// True if it belongs to this device; false otherwise.
    pub mine: bool,
    /// The other devices with Clock, and whether each holds it.
    pub holders: Vec<HolderView>,
    /// True if it is a snooze: the alarm rings again then, everywhere it rang.
    pub snooze: bool,
}

/// One shared timer, as shown.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct TimerView {
    /// Its key, made from its name, or its length if it has none: for lists, never shown.
    pub id: String,
    /// Its name; empty if none.
    pub label: String,
    /// Its length as it was set, in seconds.
    pub length: u32,
    /// When it reaches zero, in milliseconds since 1970, while it runs; 0 while paused.
    pub end: i64,
    /// What is left, in milliseconds, while paused; 0 while it runs.
    pub left: i64,
    /// The name of the device it belongs to.
    pub origin: String,
    /// True if it belongs to this device; false otherwise.
    pub mine: bool,
    /// The other devices with Clock, and whether each holds it.
    pub holders: Vec<HolderView>,
}

/// One blocked device, as shown on the screen.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct BlockedView {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// When it was blocked, in milliseconds since 1970.
    pub at: i64,
    /// The name of the device that blocked it.
    pub by: String,
}

/// Everything the screen and the notification show.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Snapshot {
    /// The group name; empty until set.
    pub group: String,
    /// This node's id.
    pub me: String,
    /// True while syncing is on; false once turned off.
    pub sync_on: bool,
    /// The devices: this one first, then the rest.
    pub devices: Vec<DeviceView>,
    /// Warnings, for example "Tab S9 is still ringing".
    pub banners: Vec<String>,
    /// The block list.
    pub blocked: Vec<BlockedView>,
    /// `Blocked from <group> by <device>` if the group has blocked this device.
    pub blocked_notice: Option<String>,
    /// True if anything rings here or on a device together with this one; false otherwise.
    pub ringing: bool,
    /// When this node last pinged, in milliseconds since 1970; 0 if it never did.
    pub pinged: i64,
    /// The group's armed alarms, soonest first.
    pub items: Vec<ItemView>,
    /// The group's timers that have yet to ring, soonest first, paused ones last.
    pub timers: Vec<TimerView>,
    /// The link hosts (kaylee) this device has had no link to for [`LINK_GRACE_MS`] or more.
    pub unreached: Vec<UnreachedView>,
    /// A newer build of the app that kaylee gives, as last heard, for the owner to install with
    /// a tap; 0 if none.
    pub update: u32,
    /// The name of the link host that gives [`Snapshot::update`]; empty if none.
    pub update_from: String,
    /// True while an update the owner asked for is fetched, waits or installs; false
    /// otherwise.
    pub updating: bool,
}

/// What a tap on the update button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum UpdateTap {
    /// The build is fetched, unless its download is here, and installed at once.
    Now,
    /// It is fetched now, if need be, and installed once nothing rings or is about to.
    AfterRings,
    /// No link host that gives it is in reach, and its download isn't here.
    Unreachable,
    /// The screen offers no build.
    Nothing,
}

/// A link host (kaylee) a device has no link to: "Can't reach kaylee since 14:02".
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UnreachedView {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Since when this device has had no link to it, in milliseconds since 1970.
    pub since: i64,
}

#[derive(Clone, Debug, Default)]
struct Peer {
    name: String,
    addrs: Vec<String>,
    off: bool,
    link_host: bool,
    /// When its latest message arrived, by any route.
    heard: i64,
    /// When a message last proved it together with this node: one that arrived directly, or an
    /// answer saying an ask reached it directly.
    direct: i64,
    /// The number of its latest message, in the order it sent them. Messages can arrive out of
    /// order by different routes, so arrival doesn't say which is latest.
    latest: u64,
    /// True if its latest message proved it together with this node: that message, or a copy
    /// of it, arrived directly, or it was an answer saying an ask reached it directly; false
    /// otherwise.
    here: bool,
    /// How its latest message came, and when each route last carried one.
    route: String,
    routes: BTreeMap<String, i64>,
    /// The latest second-hand news of it (kaylee's list), and who gave it.
    told: i64,
    told_by: String,
    rings: Vec<Ring>,
    /// For each of its rings, by start time: the message that first told of it, and whether
    /// that message, or a copy of it, came directly. A ring first heard of directly started
    /// while the two were together, so a stop made here follows it up; one heard of first
    /// from elsewhere stays apart, even once its device comes here.
    ring_news: BTreeMap<i64, (u64, bool)>,
    digest: String,
    pushed: i64,
    /// On a device, if this is a link host: since when the device has had no link to it, from
    /// the link closing or from wanting one; `None` while linked.
    unlinked: Option<i64>,
    /// True once the status shows that link as missing, [`LINK_GRACE_MS`] after `unlinked`.
    unlinked_shown: bool,
    /// The newest build of the app it can give, from its hellos; 0 if not known.
    build: u32,
}

impl Peer {
    fn last_heard(&self) -> i64 {
        self.heard.max(self.told)
    }

    /// Takes note of one of its messages, or a copy of one, numbered `seq`, for whether it is
    /// here. Only its latest message counts: it is here if a copy of that one proved it.
    ///
    /// * `proved` - True if this copy proved it here; false otherwise.
    /// * `decides` - True if this message can show it apart: one sent to the whole group, or
    ///   an answer to an ask. False for any other message for one route (`local`), which only
    ///   proves: a device's unicasts may go another way than its broadcasts (the Pixel's go over
    ///   Tailscale), so one arriving indirectly shows nothing.
    fn note_seq(&mut self, seq: u64, proved: bool, decides: bool) {
        if !decides && !proved {
            return;
        }
        // Far below the latest, it restarted with its clock set back: a new start, not old news.
        if seq > self.latest || self.latest - seq > RESTART_GAP {
            self.latest = seq;
            self.here = proved;
        } else if seq == self.latest && proved {
            self.here = true;
        }
    }
}

/// A request to Clock under way: for an alarm or for a timer.
#[derive(Clone, Debug)]
enum Job {
    Alarm(Op),
    Timer(TimerOp),
    /// Bringing Clock forward, or going back from it: for no item or timer, made once.
    Screen(ClockRequest),
}

impl Job {
    fn req(&self) -> &ClockRequest {
        match self {
            Job::Alarm(op) => &op.req,
            Job::Timer(op) => &op.req,
            Job::Screen(req) => req,
        }
    }

    /// Gets the key `applied` keeps what devices say under: an item's id, or `t` and a
    /// timer's id.
    fn subject(&self) -> String {
        match self {
            Job::Alarm(op) => op.item.clone(),
            Job::Timer(op) => timer_key(&op.timer),
            Job::Screen(_) => String::new(),
        }
    }
}

/// Clock on screen because the app brought it forward: for what, and which of its screens the
/// app asked for. Each is asked for once, and then the app goes back, once.
#[derive(Clone, Debug, Default)]
struct Bring {
    /// True if it is for reset timer copies to delete, and for work on the alarm list.
    timers: bool,
    alarms: bool,
    /// True once the app asked for the Timers tab, and for the alarm list.
    asked_timers: bool,
    asked_alarms: bool,
    /// True once Clock came forward for the app: until then, a Clock on screen is a person's.
    forward: bool,
    /// True once the app asked to go back.
    leaving: bool,
}

/// Gets the key a timer's entries in `applied` and `clock_failed` are kept under, apart from
/// items' ids.
fn timer_key(id: &str) -> String {
    format!("t{id}")
}

/// What a device said its Clock holds for an item, in an [`Body::Applied`].
#[derive(Clone, Debug)]
struct Said {
    /// The item's stamp it applied.
    s: Stamp,
    /// True if Clock holds its copy (or its own alarm); false otherwise.
    on: bool,
    /// Why it doesn't, if it said.
    why: Option<Why>,
    /// When it lets go of an alarm still armed there that should no longer ring, if it said.
    goes: Option<Goes>,
}

#[derive(Clone, Debug)]
struct LocalRing {
    key: String,
    kind: RingKind,
    label: String,
    started: i64,
}

#[derive(Clone, Debug)]
struct Banner {
    peer: String,
    text: String,
    until: i64,
}

/// One of this node's TCP links.
#[derive(Clone, Debug, Default)]
struct Link {
    /// The device at the other end, once its hello arrives.
    end: Option<String>,
    /// True if this node dialed the link; false if it accepted it.
    dialed: bool,
    /// True once this node has said hello on the link in its group: at once on a link it
    /// dialed, else once the other end has said hello in that group.
    greeted: bool,
    /// True once the other end has said hello on the link in this node's group, and the link
    /// has done what that calls for ([`Node::link_joined`]).
    joined: bool,
    /// The group key the other end's latest hello on the link carried; `None` until one
    /// arrives.
    key: Option<String>,
}

impl Link {
    /// Checks whether the link carries this node's group: this node has said hello on it in
    /// the group, and the other end hasn't since said hello in another.
    ///
    /// * `key` - This node's group key.
    fn carries(&self, key: &str) -> bool {
        self.greeted && self.key.as_deref().is_none_or(|k| k == key)
    }
}

/// One device's view of the group.
pub struct Node {
    cfg: Config,
    group: String,
    /// [`msg::group_key`] of the group name.
    key: String,
    sync_on: bool,
    seq: u64,
    hlc: Hlc,
    addrs: Vec<String>,
    nets: Vec<Net>,
    peers: BTreeMap<String, Peer>,
    seen: HashSet<(String, u64)>,
    seen_order: VecDeque<(String, u64)>,
    blocked: BTreeMap<String, BlockEntry>,
    forgotten: BTreeMap<String, i64>,
    /// The open TCP links.
    links: BTreeMap<u64, Link>,
    /// The devices and link hosts at the other end of a link that are in another group, with
    /// a link host's addresses for a device that links to it (empty for others). Links stay
    /// open whatever group either end is in, and nothing of this group's goes over theirs, so
    /// the two hear each other at once when they share a group again. An end leaves the list
    /// when it says hello in this group.
    elsewhere: BTreeMap<String, Vec<String>>,
    /// True if the next join goes over every link, those to ends in other groups too: the
    /// first after moving, so that they learn this node's group.
    join_everywhere: bool,
    rings: Vec<LocalRing>,
    /// The app's presses on Stop, by ring key: the last time and how many.
    pressed: BTreeMap<String, (i64, u32)>,
    /// Ends of rings that may be Clock's own timeout: (end time, give up waiting at).
    pending: Vec<(i64, i64)>,
    last_auto: i64,
    /// Rings that start no later than this are silenced on sight.
    window_until: i64,
    /// This node's latest person stop, and when to check the others went quiet.
    my_stop: Option<i64>,
    /// Stops sent to one device from here, by that device: when each was made. Each is sent
    /// again while its device rings on, as a person stop is.
    aimed: BTreeMap<String, i64>,
    /// This device's latest [`Action::Silence`]: the time it reached to, and when it was given.
    silenced: Option<(i64, i64)>,
    /// Why this device last silenced its rings, for the log once the app says which it pressed.
    silenced_for: String,
    confirm_at: Option<i64>,
    resent: BTreeMap<String, (i64, u32)>,
    banners: Vec<Banner>,
    blocked_notice: Option<String>,
    noticed: BTreeMap<String, i64>,
    /// True if this device should announce itself to the group at the next tick.
    join_due: bool,
    /// The latest ask answered for each device: its sequence number, and whether the answer
    /// said the ask arrived directly.
    answered: BTreeMap<String, (u64, bool)>,
    /// When this node last pinged, and whether the screen has shown the ping's end.
    pinged: i64,
    ping_shown: bool,
    /// The group's alarms and this device's ledger of Clock.
    book: Book,
    /// The group's timers and this device's ledger of Clock's timers.
    timers: TimerBook,
    /// Timer rings here pressed at once, as they no longer stood for a shared timer: never
    /// told to the group.
    muted: BTreeSet<String>,
    /// Alarm rings here that a person ended in the last [`SNOOZE_FOLLOWS_MS`]: each one's
    /// label, and when it started and ended. A snooze is known by its ring.
    ended: Vec<(String, i64, i64)>,
    zone: Zone,
    /// True while Clock is on screen with the device unlocked.
    clock_open: bool,
    /// True while Clock's screen shows its alarm list, and timer cards.
    alarms_shown: bool,
    timers_shown: bool,
    /// Clock brought forward by the app, while it is on screen for that.
    bringing: Option<Bring>,
    /// The requests only Clock's screen can make that the app brought Clock forward for, or was
    /// refused that for, by [`job_key`], and when: none brings it forward twice. Each is kept
    /// while the ledger wants it, and for [`BROUGHT_KEEP_MS`] at least, so that work that goes and
    /// comes back, as when a snooze holds it, brings Clock forward only once.
    brought_for: BTreeMap<String, i64>,
    /// When the app brought Clock forward, over the last hour.
    brings: VecDeque<i64>,
    /// When work held back by [`BRING_GAP_MS`] may bring Clock forward; none if none is.
    bring_at: Option<i64>,
    /// The "Upcoming alarm" notifications Clock shows, as the app last said; none until it
    /// says, or while it can't read notifications.
    upcoming: Option<Vec<Upcoming>>,
    /// The request to Clock the app is making, when it was handed over, and how many times
    /// it was made before.
    clock_op: Option<(Job, i64, u32)>,
    /// When the app last reported on a request to Clock.
    clock_last: i64,
    /// Requests Clock didn't take: how many times, and when to try again; at
    /// [`CLOCK_TRIES`], given up on until the item's stamp changes from the one kept.
    clock_failed: BTreeMap<String, (u32, i64, Option<Stamp>)>,
    /// What each device said its Clock holds, by item and then device.
    applied: BTreeMap<String, BTreeMap<String, Said>>,
    /// The devices together with this one at the last tick, and since when each other one
    /// stopped being.
    together: BTreeSet<String>,
    apart_since: BTreeMap<String, i64>,
    /// The LANs this device is on, and true once they changed, until it asks the group where
    /// it is.
    lans: Vec<String>,
    moved: bool,
    /// The time last given in [`Action::WakeAt`].
    wake_at: i64,
    /// The builds of the app: on a device, the one it runs and those it fetches and
    /// installs; on kaylee, the newest it keeps.
    updates: Updates,
    /// True if the next tick should run at once: something the ledger acts on changed.
    due: bool,
    out: Vec<Action>,
    save_due: bool,
    status_due: bool,
}

impl Node {
    /// Creates a node from its config and what it saved last time. A device in a group that
    /// knows no other device announces itself at the first tick; one that knows kaylee links to
    /// it.
    ///
    /// * `cfg` - Who the node is.
    /// * `saved` - What it saved last time, or [`Saved::default`] on the first start.
    /// * `now` - Now, in milliseconds since 1970.
    pub fn new(cfg: Config, mut saved: Saved, now: i64) -> Node {
        saved.book.fit();
        saved.timers.fit();
        let peers: BTreeMap<String, Peer> = saved
            .peers
            .into_iter()
            .map(|(id, s)| {
                let p = Peer {
                    name: s.name,
                    addrs: s.addrs,
                    link_host: s.link_host,
                    heard: s.heard,
                    direct: s.direct,
                    latest: s.latest,
                    here: s.here,
                    ..Peer::default()
                };
                (id, p)
            })
            .collect();
        let join_due = !saved.group.is_empty() && peers.is_empty();
        let mut n = Node {
            key: msg::group_key(&saved.group),
            group: saved.group,
            sync_on: saved.sync_on,
            // Sequence numbers start from the clock, so a restarted node's messages are never
            // taken for repeats of its earlier ones.
            seq: now.max(0) as u64 * 1000,
            hlc: Hlc::default(),
            addrs: Vec::new(),
            nets: Vec::new(),
            peers,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            blocked: saved.blocked,
            forgotten: saved.forgotten,
            links: BTreeMap::new(),
            elsewhere: saved.hosts_elsewhere,
            join_everywhere: false,
            rings: Vec::new(),
            pressed: BTreeMap::new(),
            pending: Vec::new(),
            last_auto: i64::MIN / 2,
            window_until: i64::MIN,
            my_stop: None,
            aimed: BTreeMap::new(),
            silenced: None,
            silenced_for: String::new(),
            confirm_at: None,
            resent: BTreeMap::new(),
            banners: Vec::new(),
            blocked_notice: None,
            noticed: BTreeMap::new(),
            join_due,
            answered: BTreeMap::new(),
            pinged: 0,
            ping_shown: true,
            book: saved.book,
            timers: saved.timers,
            muted: BTreeSet::new(),
            ended: Vec::new(),
            lans: saved.lans,
            zone: Zone::default(),
            clock_open: false,
            upcoming: None,
            alarms_shown: false,
            timers_shown: false,
            bringing: None,
            brought_for: BTreeMap::new(),
            brings: VecDeque::new(),
            bring_at: None,
            clock_op: None,
            clock_last: i64::MIN / 2,
            clock_failed: BTreeMap::new(),
            applied: BTreeMap::new(),
            together: BTreeSet::new(),
            apart_since: BTreeMap::new(),
            moved: false,
            wake_at: i64::MAX,
            updates: Updates::new(0),
            due: false,
            out: Vec::new(),
            save_due: false,
            status_due: true,
            cfg,
        };
        for e in n.blocked.values() {
            n.hlc.observe(&e.s);
        }
        for it in n.book.items.values() {
            n.hlc.observe(&it.s);
        }
        let me = n.cfg.id.clone();
        if let Some(e) = n.blocked.get(&me).filter(|e| e.on) {
            n.blocked_notice = Some(format!("Blocked from {} by {}", n.group, e.by));
        }
        if !n.cfg.link_host {
            let hosts: Vec<(String, Vec<String>)> = n
                .peers
                .iter()
                .filter(|(_, p)| p.link_host && !p.addrs.is_empty())
                .map(|(id, p)| (id.clone(), p.addrs.clone()))
                .chain(n.elsewhere.clone())
                .collect();
            for (id, addrs) in hosts {
                n.want_link(now, &id, addrs);
            }
        }
        n
    }

    /// Gets this node's id.
    pub fn id(&self) -> &str {
        &self.cfg.id
    }

    /// Gets the addresses this node's messages carry.
    pub fn addrs(&self) -> &[String] {
        &self.addrs
    }

    /// Gets the group name; empty until set.
    pub fn group(&self) -> &str {
        &self.group
    }

    /// Gets the actions due, and clears them.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.out)
    }

    /// Sets this device's own addresses: the first [`msg::MAX_ADDRS`] are announced, and a
    /// message from a network among them can prove its maker is here. The links to kaylee
    /// follow: only to addresses reachable from these networks (`Node::reachable`).
    ///
    /// * `now` - Now, in milliseconds since 1970.
    /// * `nets` - The addresses, with their networks' prefix lengths.
    pub fn set_addrs(&mut self, now: i64, nets: Vec<Net>) {
        self.addrs = nets
            .iter()
            .take(msg::MAX_ADDRS)
            .map(|n| n.ip.to_string())
            .collect();
        let mut lans: Vec<String> = nets.iter().filter_map(Net::lan).collect();
        lans.sort();
        lans.dedup();
        if lans != self.lans {
            self.lans = lans;
            self.moved = true;
            self.save_due = true;
        }
        let changed = nets != self.nets;
        self.nets = nets;
        if changed && !self.cfg.link_host {
            // The link hosts' addresses this device can reach may differ now: none away from
            // home without Tailscale, so the runtime stops dialling them there.
            let hosts: Vec<(String, Vec<String>)> = self
                .peers
                .iter()
                .filter(|(_, p)| p.link_host && !p.addrs.is_empty())
                .map(|(id, p)| (id.clone(), p.addrs.clone()))
                .chain(
                    self.elsewhere
                        .clone()
                        .into_iter()
                        .filter(|(_, a)| !a.is_empty()),
                )
                .collect();
            for (id, addrs) in hosts {
                self.want_link(now, &id, addrs);
            }
        }
    }

    /// Checks whether this device can send to an address from where it is: one on a LAN it is
    /// on, or a Tailscale address while it is on Tailscale. Anything else would go out over
    /// mobile data or another network to whoever has that address there: kaylee's Tailscale
    /// address is in the range mobile carriers number their own customers in.
    ///
    /// * `addr` - The address.
    fn reachable(&self, addr: &str) -> bool {
        let Ok(ip) = addr.parse::<IpAddr>() else {
            return false;
        };
        if is_tailscale(&ip) {
            self.nets.iter().any(|n| is_tailscale(&n.ip))
        } else {
            self.nets.iter().any(|n| n.shares(ip))
        }
    }

    /// Called by the runtime when a TCP link opens. The end that dialed says hello at once. The
    /// end that accepted says nothing of its group until the other end has said hello in it, so
    /// that whatever opens a link learns nothing of the group, and hears none of its messages,
    /// without naming it.
    ///
    /// * `conn` - The link's number.
    /// * `dialed` - True if this node dialed the link; false if it accepted it.
    pub fn link_opened(&mut self, now: i64, conn: u64, dialed: bool) {
        self.links.insert(
            conn,
            Link {
                dialed,
                ..Link::default()
            },
        );
        if dialed {
            self.greet(now, conn);
        }
    }

    /// Says hello on a link in this node's group, once. A link host sends the group's list too,
    /// so that the device at the other end has the whole picture within milliseconds.
    fn greet(&mut self, now: i64, conn: u64) {
        if self.group.is_empty() {
            return;
        }
        match self.links.get_mut(&conn) {
            Some(l) if !l.greeted => l.greeted = true,
            _ => return,
        }
        let to = Route::links(Links::Conn(conn));
        let h = self.hello_body(false, false, None);
        let mut m = self.msg(Body::Hello(h), true);
        if self.cfg.link_host {
            // A device gets kaylee's addresses from its check of the link, which follows at once
            // by UDP.
            m.a.clear();
        }
        self.send(m, to.clone());
        if self.cfg.link_host {
            for m in self.roster(now) {
                self.send(m, to.clone());
            }
        }
    }

    /// Answers a hello in another group, on a link this node accepted and hasn't greeted, with
    /// a hello in no group: the other end learns only that this node isn't in its group, as a
    /// device learns that kaylee has moved.
    fn not_here(&mut self, conn: u64) {
        let h = Hello {
            n: msg::name(&self.cfg.name),
            l: self.cfg.link_host,
            ..Hello::default()
        };
        let mut m = self.msg(Body::Hello(h), true);
        m.g = String::new();
        m.a.clear();
        self.send(m, Route::links(Links::Conn(conn)));
    }

    /// Checks whether a link to this device is open and has said hello.
    fn linked(&self, id: &str) -> bool {
        self.links.values().any(|l| l.end.as_deref() == Some(id))
    }

    /// Called by the runtime when a TCP link closes. For a link host, a device notes since when
    /// it has had no link.
    ///
    /// * `conn` - The link's number.
    pub fn link_closed(&mut self, now: i64, conn: u64) {
        let Some(Link { end: Some(id), .. }) = self.links.remove(&conn) else {
            return;
        };
        if self.linked(&id) {
            return;
        }
        if self.elsewhere.get(&id).is_some_and(Vec::is_empty) {
            // It says its group again if it links again.
            self.elsewhere.remove(&id);
        }
        if !self.cfg.link_host
            && let Some(p) = self.peers.get_mut(&id)
            && p.link_host
        {
            p.unlinked = Some(now);
            p.unlinked_shown = false;
            self.status_due = true;
        }
    }

    /// Called by the runtime when the device's addresses change, as when it leaves or comes
    /// home. The runtime reopens the link to kaylee. A device that rings tells the group, so a
    /// stop can follow it; one that knows no other device yet announces itself.
    ///
    /// When the device's own networks (its LANs, not a tunnel) changed, nobody is known to be
    /// here any more, and the device asks the group where it is, in one message: each device
    /// answers, saying whether the ask reached it directly. So both sides know within a second
    /// who is together, and copies follow 5 minutes later.
    pub fn network_changed(&mut self, _now: i64) {
        if self.group.is_empty() {
            return;
        }
        if !self.rings.is_empty() {
            self.flood_ringing();
        }
        if self.peers.is_empty() {
            self.join_due = true;
            self.moved = false;
        }
        if std::mem::take(&mut self.moved) && !self.cfg.link_host {
            for p in self.peers.values_mut() {
                p.here = false;
            }
            let h = self.hello_body(true, false, None);
            let m = self.msg(Body::Hello(h), false);
            self.flood(m);
            self.log("networks changed: asking who is here".into());
            self.save_due = true;
            self.status_due = true;
        }
    }

    /// Asks every device to answer now, to the pinger only. Called for PING on the screen and by
    /// `alarm-sync ping`.
    pub fn ping(&mut self, now: i64) {
        if self.group.is_empty() {
            return;
        }
        self.pinged = now;
        self.ping_shown = false;
        let h = self.hello_body(true, false, None);
        let m = self.msg(Body::Hello(h), false);
        self.flood(m);
        self.log("pinging the group".into());
        self.status_due = true;
    }

    /// Handles one message from the network. Returns the sender's id if the message was a
    /// first-hand hello: on a TCP link, the sender is then the other end.
    pub fn receive(&mut self, now: i64, bytes: &[u8], via: Via) -> Option<String> {
        let m = msg::decode(bytes)?;
        // The link the other end just said hello on, in a group it hadn't said hello in on
        // this link before.
        let mut news = false;
        let link_hello = match (via, &m.body) {
            (Via::Link(conn, _), Body::Hello(h)) if self.sent_by_far_end(&m, via) => {
                Some((conn, h))
            }
            _ => None,
        };
        if let Some((conn, _)) = link_hello
            && let Some(l) = self.links.get_mut(&conn)
            && l.key.as_deref() != Some(m.g.as_str())
        {
            l.key = Some(m.g.clone());
            l.joined = false;
            news = true;
        }
        if !self.group.is_empty()
            && m.g != self.key
            && m.from != self.cfg.id
            && let Some((conn, _)) = link_hello
        {
            if news && self.links.get(&conn).is_some_and(|l| !l.greeted) {
                self.not_here(conn);
            }
            self.on_elsewhere(conn, &m.from);
            return Some(m.from.clone());
        }
        if self.group.is_empty() || m.g != self.key || m.from == self.cfg.id {
            return None;
        }
        let from = m.from.clone();
        let first_hand = m.rl.is_none();
        let hello = (first_hand && matches!(m.body, Body::Hello(_))).then(|| from.clone());
        let direct = self.proves(&m, via);
        let new = self.remember(&from, m.seq);
        let by_blocked = matches!(&m.body, Body::Stop { by, .. } if self.is_blocked(by));
        if self.is_blocked(&from) || by_blocked {
            if hello.is_some() && new {
                self.notice_blocked(now, &from, via);
            }
            return hello;
        }
        // Even a repeat of a message heard by another route first.
        let joined = match link_hello {
            Some((conn, h)) if self.links.get(&conn).is_some_and(|l| !l.joined) => {
                self.link_joined(now, conn, &from, h);
                true
            }
            _ => false,
        };
        if !new && !direct {
            // A repeat proves nothing new, though it may be the first copy that can be answered.
            if let Body::Hello(h) = &m.body
                && (h.q || h.j)
            {
                self.note_addrs(now, &from, &m);
                self.asked(now, &from, h, m.seq, via, false);
            }
            return hello;
        }
        if new && !m.local {
            self.relay(&m, via);
        }
        self.note(now, &m, via, new, direct);
        match m.body {
            Body::Hello(ref h) => {
                if new {
                    self.on_hello(now, &from, h, via, joined);
                    if let Some(addrs) = self.elsewhere.remove(&from) {
                        self.rejoined(&from, addrs, joined);
                    }
                }
                if h.q || h.j {
                    self.asked(now, &from, h, m.seq, via, direct);
                }
            }
            Body::Peer(ref info) if new => self.on_peer(now, &from, info.clone()),
            Body::Ringing { ref r } => {
                if new {
                    self.on_ringing(now, &from, r.clone(), m.seq, direct);
                } else if let Some(p) = self.peers.get_mut(&from) {
                    // A direct copy of a message already heard: the rings it first told of
                    // started while the two were together.
                    for n in p.ring_news.values_mut().filter(|n| n.0 == m.seq) {
                        n.1 = true;
                    }
                }
            }
            Body::Stop { ref by, at, ref to } => {
                self.on_stop(now, &from, by, at, to.as_deref(), new, direct)
            }
            Body::Block(ref e) if new => {
                self.hlc.observe(&e.s);
                self.merge_block(now, e.clone());
            }
            Body::Leave {} if new => self.peer_left(&from),
            Body::Forget { ref id } if new => self.on_forget(now, &from, id),
            Body::Item(ref it) if new => self.on_item(now, it.clone()),
            Body::Timer(ref t) if new => self.on_timer(now, t.clone()),
            Body::Applied {
                ref id,
                ref s,
                on,
                why,
                tm,
                goes,
            } if new => {
                let key = if tm { timer_key(id) } else { id.clone() };
                self.applied.entry(key).or_default().insert(
                    from.clone(),
                    Said {
                        s: s.clone(),
                        on,
                        why,
                        goes,
                    },
                );
                self.status_due = true;
            }
            _ => {}
        }
        hello
    }

    /// Forgets a device that left the group, with the alarms and timers it owns, so the copies of
    /// them here go too. A link to it stays open, and a device keeps linking to a link host
    /// that left, but nothing of this group's goes over the link: see [`Node::elsewhere`].
    fn peer_left(&mut self, from: &str) {
        if let Some(p) = self.peers.remove(from) {
            let host = p.link_host && !self.cfg.link_host;
            let linked = self.linked(from);
            if host || linked {
                let addrs = if host { p.addrs } else { vec![] };
                self.elsewhere.entry(from.to_string()).or_insert(addrs);
            }
        }
        self.book.items.retain(|_, it| it.o != from);
        self.timers.timers.retain(|_, t| t.o != from);
        self.save_due = true;
        self.status_due = true;
    }

    /// Notes that the device or link host at the other end of a link is in another group, from
    /// its hello on the link: one that was in this group has left it.
    ///
    /// * `conn` - The link.
    /// * `from` - The id of the device or link host at its other end.
    fn on_elsewhere(&mut self, conn: u64, from: &str) {
        if self.peers.contains_key(from) {
            let name = self.name_of(from);
            self.log(format!(
                "{name} is in another group now: it has left this one"
            ));
            self.peer_left(from);
        }
        if let Some(l) = self.links.get_mut(&conn) {
            l.end = Some(from.to_string());
        }
        self.elsewhere.entry(from.to_string()).or_default();
    }

    /// Takes in a device or link host that was in another group, as it says hello in this one:
    /// a link host keeps the addresses it had, and kaylee checks whether a device it links to
    /// is here. Each link to it joins by the hello it says on that link ([`Node::link_joined`]).
    ///
    /// * `from` - Its id.
    /// * `addrs` - A link host's addresses, as kept while it was in the other group; empty for
    ///   others.
    /// * `probed` - True if the hello came on a link that just joined, which checked already;
    ///   false otherwise.
    fn rejoined(&mut self, from: &str, addrs: Vec<String>, probed: bool) {
        self.save_due = true;
        if let Some(p) = self.peers.get_mut(from)
            && p.addrs.is_empty()
        {
            p.addrs = addrs;
        }
        if self.cfg.link_host && !probed && self.linked(from) {
            self.probe(from);
        }
    }

    /// Does what a link calls for once the device at its other end says hello on it in this
    /// group, the first time since this node or that device last moved: this node greets it if
    /// it hasn't yet, the end counts as linked, and a device tells a link host what its Clock
    /// holds.
    ///
    /// * `conn` - The link.
    /// * `from` - The id of the device at its other end.
    /// * `h` - Its hello.
    fn link_joined(&mut self, now: i64, conn: u64, from: &str, h: &Hello) {
        if let Some(l) = self.links.get_mut(&conn) {
            l.end = Some(from.to_string());
            l.joined = true;
        }
        self.greet(now, conn);
        if let Some(p) = self.peers.get_mut(from) {
            p.unlinked = None;
            p.unlinked_shown = false;
        }
        if h.l && self.cfg.clock {
            self.report_held(conn);
        }
    }

    /// Checks whether this copy of a message proves its maker is together with this device: it
    /// came first-hand, from one of the maker's own addresses on a network this device is on.
    /// A copy through a tunnel, a subnet router or a TCP link proves nothing. A message without
    /// addresses, an item, is checked against those the maker last gave.
    fn proves(&self, m: &Msg, via: Via) -> bool {
        if m.rl.is_some() {
            return false;
        }
        match via {
            Via::Udp(ip) => {
                let own = if m.a.is_empty() {
                    self.peers.get(&m.from).map_or(&[][..], |p| &p.addrs[..])
                } else {
                    &m.a[..]
                };
                own.iter().any(|a| a.parse::<IpAddr>() == Ok(ip))
                    && self.nets.iter().any(|n| n.shares(ip))
            }
            Via::Link(..) => false,
        }
    }

    /// Notes what this copy of a message tells about its maker: that it was heard (a new
    /// message), that it is together with this one (a direct copy), and its addresses.
    fn note(&mut self, now: i64, m: &Msg, via: Via, new: bool, direct: bool) {
        self.note_addrs(now, &m.from, m);
        let label = match &m.rl {
            Some(r) => format!("via {}", self.name_of(r)),
            None => route_label(via, direct),
        };
        let p = self.peers.entry(m.from.clone()).or_default();
        let was = (p.here, p.latest, p.direct / 1000);
        if new {
            p.heard = now;
            p.route = label.clone();
            p.routes.insert(label, now);
            self.forgotten.remove(&m.from);
        }
        // An answer saying an ask from here reached it directly proves it here too.
        let answer = match &m.body {
            Body::Hello(h) if m.rl.is_none() => h.h,
            _ => None,
        };
        let proved = direct || answer == Some(true);
        if proved {
            p.direct = now;
        }
        p.note_seq(m.seq, proved, !m.local || answer.is_some());
        // Kept between starts, so the list looks the same after one. Another copy of a message
        // already heard (each comes by several routes) is worth a save and a status only if it
        // changes whether the device is here, or when it was last heard directly, to the
        // second the screen shows.
        let changed = new || was != (p.here, p.latest, p.direct / 1000);
        if changed && (new || direct) {
            self.save_due = true;
        }
        if changed {
            self.status_due = true;
        }
    }

    /// Checks whether a message came from the peer at the other end of the link it arrived
    /// on, rather than being passed on or replayed by it. Before that peer's first hello, the
    /// link's only first-hand hello is that peer's.
    fn sent_by_far_end(&self, m: &Msg, via: Via) -> bool {
        let Via::Link(conn, _) = via else {
            return false;
        };
        m.rl.is_none()
            && match self.links.get(&conn) {
                Some(Link { end: Some(id), .. }) => *id == m.from,
                Some(_) => matches!(m.body, Body::Hello(_)),
                None => false,
            }
    }

    /// Notes the maker's addresses from a first-hand copy. A device follows kaylee to new ones.
    fn note_addrs(&mut self, now: i64, from: &str, m: &Msg) {
        if m.rl.is_some() || m.a.is_empty() {
            return;
        }
        let follows = !self.cfg.link_host;
        let p = self.peers.entry(from.to_string()).or_default();
        if p.addrs == m.a {
            return;
        }
        p.addrs = m.a.clone();
        self.save_due = true;
        if follows && p.link_host {
            self.want_link(now, from, m.a.clone());
        }
    }

    /// Asks the runtime for a link to a link host at those of these addresses this device can
    /// reach from where it is ([`Node::reachable`]), which it keeps open, noting since when
    /// there is none. With none, the runtime dials nothing until this device moves.
    fn want_link(&mut self, now: i64, id: &str, addrs: Vec<String>) {
        let addrs: Vec<String> = addrs.into_iter().filter(|a| self.reachable(a)).collect();
        let linked = self.linked(id);
        if let Some(p) = self.peers.get_mut(id)
            && !linked
            && p.unlinked.is_none()
        {
            p.unlinked = Some(now);
            p.unlinked_shown = false;
        }
        self.out.push(Action::Link {
            peer: id.to_string(),
            addrs,
        });
    }

    /// Takes in a device's hello, new to this node.
    ///
    /// * `joined` - True if it came on a link that it just joined ([`Node::link_joined`]);
    ///   false otherwise.
    fn on_hello(&mut self, now: i64, from: &str, h: &Hello, via: Via, joined: bool) {
        let mine = self.digest();
        let link_host_here = self.cfg.link_host;
        let p = self.peers.entry(from.to_string()).or_default();
        // Kept between starts: who the devices are and where (and, from `note`, when last heard).
        if p.name != h.n || p.link_host != h.l {
            self.save_due = true;
        }
        let link_news = h.l && !p.addrs.is_empty() && !p.link_host;
        let back_on = p.off && !h.off;
        let build = h.u;
        let build_news = build != p.build && build > 0;
        p.build = build;
        if h.r == 0 && !p.rings.is_empty() {
            p.rings.clear();
            p.ring_news.clear();
        }
        p.name = msg::name(&h.n);
        p.off = h.off;
        p.link_host = h.l;
        p.digest = h.d.clone();
        let push = p.digest != mine && now - p.pushed >= PUSH_MS;
        if push {
            p.pushed = now;
        }
        let addrs = p.addrs.clone();
        if build_news {
            // Shows on kaylee which build each device runs, as it relinks after an update.
            let verb = if h.l { "gives" } else { "runs" };
            self.log(format!("{} {verb} build {build}", msg::name(&h.n)));
            // A device's screen offers the build kaylee gives.
            self.status_due = true;
        }
        // A hello over a link proves nothing, so a link host checks whether a device on a new
        // link, or back to syncing, is here.
        if matches!(via, Via::Link(..)) && self.cfg.link_host && (joined || back_on) {
            self.probe(from);
        }
        if link_news && !link_host_here {
            self.want_link(now, from, addrs);
        }
        if push {
            self.push_state(from);
        }
        self.status_due = true;
    }

    /// Answers an ask (PING, or a link host's check on a new link) or a join, once per ask, and
    /// once more if a later copy arrives directly when the first didn't. The answer goes to the
    /// asker alone, and says whether the ask reached this device directly, so the asker learns
    /// who is here without hearing from them again; a link host also sends a joiner its list.
    fn asked(&mut self, now: i64, from: &str, h: &Hello, seq: u64, via: Via, direct: bool) {
        if !h.q && !h.j {
            return;
        }
        if let Some((s, said)) = self.answered.get(from)
            && *s == seq
            && (*said || !direct)
        {
            return;
        }
        let addrs = self
            .peers
            .get(from)
            .map(|p| p.addrs.clone())
            .unwrap_or_default();
        // Back on the link the ask came by only if the asker is at its other end, not a device
        // that passed the ask on.
        let back = match via {
            Via::Link(conn, _)
                if self
                    .links
                    .get(&conn)
                    .is_some_and(|l| l.end.as_deref() == Some(from)) =>
            {
                Some(conn)
            }
            _ => None,
        };
        if addrs.is_empty() && back.is_none() {
            // No way back yet: a later first-hand copy brings the asker's addresses.
            return;
        }
        let links = match back {
            Some(conn) => Links::Conn(conn),
            None => Links::Peer(from.to_string()),
        };
        let to = Route {
            broadcast: false,
            not_onto: None,
            addrs,
            links,
        };
        self.answered.insert(from.to_string(), (seq, direct));
        let hb = self.hello_body(false, false, Some(direct));
        let m = self.msg(Body::Hello(hb), true);
        self.send(m, to.clone());
        if h.j && self.cfg.link_host {
            for m in self.roster(now) {
                self.send(m, to.clone());
            }
        }
        let what = if h.j { "joined" } else { "asked who is here" };
        let line = format!("{} {what}", self.name_of(from));
        self.log(line);
    }

    fn on_peer(&mut self, now: i64, from: &str, info: PeerInfo) {
        if info.id == self.cfg.id || self.is_blocked(&info.id) {
            return;
        }
        let heard_at = now - info.age as i64 * 1000;
        if self.forgotten.get(&info.id).is_some_and(|f| heard_at <= *f) {
            return;
        }
        let link_host_here = self.cfg.link_host;
        let p = self.peers.entry(info.id.clone()).or_default();
        let mut keep = p.heard == 0 && p.told == 0;
        if p.heard == 0 || p.name.is_empty() {
            p.name = info.n;
        }
        if heard_at > p.told {
            p.told = heard_at;
            p.told_by = from.to_string();
        }
        let mut link = None;
        if now - p.heard > NOT_HEARD_MS {
            p.off = info.off;
            if !info.pa.is_empty() && p.addrs != info.pa {
                p.addrs = info.pa;
                keep = true;
                if info.l && !link_host_here {
                    link = Some(p.addrs.clone());
                }
            }
            p.link_host = info.l;
        }
        if let Some(addrs) = link {
            self.want_link(now, &info.id, addrs);
        }
        if keep {
            self.save_due = true;
        }
        self.status_due = true;
    }

    fn on_ringing(&mut self, now: i64, from: &str, r: Vec<Ring>, seq: u64, direct: bool) {
        let p = self.peers.entry(from.to_string()).or_default();
        let starts: BTreeSet<i64> = r.iter().map(|x| x.s).collect();
        p.ring_news.retain(|s, _| starts.contains(s));
        for s in starts {
            p.ring_news.entry(s).or_insert((seq, direct));
        }
        p.rings = r;
        if p.rings.is_empty() {
            self.banners.retain(|b| b.peer != from);
        } else if let Some(b) = self.banners.iter_mut().find(|b| b.peer == from) {
            b.text = format!("{} is still ringing", p.name);
        }
        self.resend_if_still_ringing(now, from);
        self.status_due = true;
    }

    #[allow(clippy::too_many_arguments)]
    fn on_stop(
        &mut self,
        now: i64,
        from: &str,
        by: &str,
        at: i64,
        to: Option<&str>,
        new: bool,
        direct: bool,
    ) {
        if by == self.cfg.id || !self.syncing() {
            return;
        }
        // A stop for the group counts only if it came straight from its maker, here and now: one
        // made elsewhere, or a while ago, mustn't silence a ring here. A stop aimed at this
        // device always counts.
        let counts = match to {
            Some(t) => new && t == self.cfg.id,
            None => by == from && direct && now - at <= FRESH_MS,
        };
        if counts {
            let why = format!("stop from {}", self.name_of(by));
            self.silence(now, at, &why);
        }
    }

    /// Presses Stop on every ring here that started no later than [`SKEW_MS`] after `at`, as
    /// Clock shows them now: those this node wasn't told of too. Any that starts in that window
    /// later is pressed as it starts. A second copy of the same stop presses nothing more.
    fn silence(&mut self, now: i64, at: i64, why: &str) {
        let by = at + SKEW_MS;
        self.window_until = self.window_until.max(by);
        if self
            .silenced
            .is_some_and(|(b, t)| b >= by && now - t < PRESS_RETRY_MS)
        {
            return;
        }
        self.silenced = Some((by, now));
        self.silenced_for = why.to_string();
        self.out.push(Action::Silence(by));
    }

    /// Called by the app as it presses Stop for an [`Action::Silence`], with the keys of the
    /// rings it presses: their ends are then the app's own, not a person's stop. Rings this node
    /// knows of are pressed again if they ring on.
    ///
    /// * `keys` - The keys of the notifications of the rings it presses.
    pub fn silencing(&mut self, now: i64, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        let why = std::mem::take(&mut self.silenced_for);
        self.log(format!("pressing Stop on {} ring(s): {why}", keys.len()));
        for k in keys {
            // A press while one is in flight uses up no try.
            let p = self.pressed.entry(k).or_insert((i64::MIN / 2, 0));
            if now - p.0 >= PRESS_RETRY_MS {
                *p = (now, p.1 + 1);
            }
        }
    }

    /// Presses Stop on these rings, remembering when, so that their ends count as the app's own.
    fn press(&mut self, now: i64, keys: Vec<String>) {
        for k in &keys {
            let p = self.pressed.entry(k.clone()).or_insert((now, 0));
            *p = (now, p.1 + 1);
        }
        self.out.push(Action::Press(keys));
    }

    /// Gets the keys of local rings that outlived a press on Stop and have tries left, the
    /// muted ones included.
    fn press_retries(&self, now: i64) -> Vec<String> {
        self.rings
            .iter()
            .map(|r| &r.key)
            .chain(&self.muted)
            .filter(|k| {
                self.pressed
                    .get(*k)
                    .is_some_and(|p| now - p.0 >= PRESS_RETRY_MS && p.1 < PRESS_TRIES)
            })
            .cloned()
            .collect()
    }

    /// Checks whether this device takes part in the group's stops: syncing is on, and the group
    /// hasn't blocked it.
    fn syncing(&self) -> bool {
        self.sync_on && self.blocked_notice.is_none()
    }

    /// Sets the local time zone, which the ledger needs to tell when an alarm rings. Called at
    /// the start and whenever the zone or the clock changes.
    ///
    /// * `zone` - The zone.
    pub fn set_zone(&mut self, _now: i64, zone: Zone) {
        self.zone = zone;
        self.due = true;
        self.status_due = true;
    }

    /// Called when Clock comes on screen with the device unlocked, or leaves it: only then can
    /// the app act on Clock's screen.
    ///
    /// * `open` - True if Clock came on screen unlocked; false if it left.
    pub fn clock_shown(&mut self, _now: i64, open: bool) {
        self.clock_open = open;
        if !open {
            self.alarms_shown = false;
            self.timers_shown = false;
            self.bringing = None;
        } else if self.bringing.is_none() {
            // Opened by a person: reset copies are deleted as they go to its timers.
            self.timers.tidy = false;
        }
        self.due = true;
    }

    /// Called with what Clock's screen shows, each time that changes while it is open: the app
    /// acts on alarm cards only while its alarm list shows, and on timer cards while they show.
    ///
    /// * `alarms` - True if it shows the alarm list.
    /// * `timers` - True if it shows timer cards.
    pub fn clock_view(&mut self, _now: i64, alarms: bool, timers: bool) {
        self.alarms_shown = alarms;
        self.timers_shown = timers;
        self.due = true;
    }

    /// Called with the alarm cards Clock's list shows, each time they change. Alarms switched
    /// on, off or made by hand are shared with the group.
    ///
    /// * `cards` - The cards, in the list's order.
    pub fn clock_cards(&mut self, now: i64, cards: &[Card]) {
        let changed = self.with_book(now, |b, hlc, ctx| b.cards_seen(ctx, hlc, cards));
        self.share(changed);
        self.save_due = true;
    }

    /// Called when an alarm's editor opens in Clock, with the alarm as it shows it and its
    /// "Pause alarm" line. A pause set or cancelled before the app could see it is shared.
    ///
    /// * `card` - The alarm as the editor shows it.
    /// * `pause` - The editor's "Pause alarm" line.
    pub fn clock_editor(&mut self, now: i64, card: &Card, pause: PauseLine) {
        let changed = self.with_book(now, |b, hlc, ctx| b.editor_seen(ctx, hlc, card, pause));
        self.share(changed.into_iter().collect());
        self.save_due = true;
    }

    /// Called when a person saves a change to an alarm in Clock's editor: its card as it was,
    /// and as it is, and the editor's "Pause alarm" line as it was saved.
    ///
    /// * `from` - The card as it was.
    /// * `to` - The card as it is.
    /// * `pause` - The editor's "Pause alarm" line as it was saved.
    pub fn clock_edited(&mut self, now: i64, from: &Card, to: &Card, pause: PauseLine) {
        let changed = self.with_book(now, |b, hlc, ctx| b.edited(ctx, hlc, from, to, pause));
        self.share(changed);
        self.save_due = true;
    }

    /// Called when a person deletes an alarm in Clock: its card before it went.
    ///
    /// * `card` - The alarm's card before it went.
    pub fn clock_deleted(&mut self, now: i64, card: &Card) {
        let changed = self.with_book(now, |b, hlc, ctx| b.deleted(ctx, hlc, card));
        self.share(changed.into_iter().collect());
        self.save_due = true;
    }

    /// Called by the runtime with the build of the app this node has: on a device the one it
    /// runs, at the start; on kaylee the newest in its folder, at the start and whenever that
    /// changes. kaylee sends nothing for it: a device hears of the build in kaylee's next hello
    /// to it, as it pings, its link opens or kaylee restarts (the owner, 2026-12-29: "new
    /// versions should happen naturally as other messages occur, or ping by devices").
    ///
    /// * `build` - The build, as the app's version code; 0 for none.
    pub fn set_build(&mut self, _now: i64, build: u32) {
        if build == self.updates.own {
            return;
        }
        self.updates.set_own(build);
        self.status_due = true;
        if build == 0 {
            return;
        }
        let built = update::built(build);
        if self.cfg.link_host {
            self.log(format!("giving build {build}, built {built}"));
        } else {
            self.log(format!("running build {build}, built {built}"));
        }
    }

    /// Called by the runtime when a fetch of the app finished, or at the start with a download
    /// kept from before: an update the owner asked for installs it once it is safe to.
    ///
    /// * `build` - The build.
    /// * `path` - Its file.
    pub fn fetched(&mut self, _now: i64, build: u32, path: String) {
        self.log(format!("fetched build {build}"));
        self.updates.fetched(build, path);
    }

    /// Called by the runtime when a fetch of the app failed: the update ends, the screen says
    /// so, and the owner may tap again.
    ///
    /// * `build` - The build.
    /// * `from` - The peer asked.
    /// * `why` - What went wrong, for the log.
    pub fn fetch_failed(&mut self, now: i64, build: u32, from: &str, why: &str) {
        self.log(format!(
            "fetching build {build} from {}: {why}",
            self.name_of(from)
        ));
        self.updates.fetch_failed();
        self.banners.retain(|b| b.peer != from);
        self.banners.push(Banner {
            peer: from.to_string(),
            text: format!("Couldn't get the new build from {}", self.name_of(from)),
            until: now + BANNER_MS,
        });
        self.status_due = true;
    }

    /// Called when the owner taps the update button: fetches the build the screen offers, unless
    /// its download is here, and installs it, at once or once nothing rings or is due within
    /// [`update::INSTALL_QUIET_MS`] and Clock is left alone.
    ///
    /// Returns what the tap does.
    pub fn install_update(&mut self, now: i64) -> UpdateTap {
        let (target, _) = self.update_offered();
        if target == 0 {
            return UpdateTap::Nothing;
        }
        if !self.updates.has(target) && !self.sources(now).iter().any(|s| s.build == target) {
            return UpdateTap::Unreachable;
        }
        self.updates.ask();
        self.due = true;
        self.status_due = true;
        if self.quiet(now) {
            UpdateTap::Now
        } else {
            UpdateTap::AfterRings
        }
    }

    /// Called by the app when the install [`Action::Install`] asked for didn't happen: Android
    /// or the owner turned it down. Its download is kept, so that the next tap installs it.
    ///
    /// * `build` - The build.
    /// * `why` - What happened, for the log.
    pub fn install_failed(&mut self, _now: i64, build: u32, why: &str) {
        self.log(format!("installing build {build}: {why}"));
        self.updates.install_failed(build);
        self.status_due = true;
    }

    /// Called by the app with the "Upcoming alarm" notifications Clock shows, each time they
    /// change, or with none while it can't read notifications. The app removes alarms by
    /// pressing "Dismiss alarm" on them, which shows nothing. One that goes before its ring, and
    /// not for a request of the app's own or a change on Clock's screen, a person dismissed:
    /// the ring is skipped everywhere, or a one-time alarm disarmed.
    ///
    /// * `shown` - The notifications; `None` while the app can't read notifications.
    pub fn upcoming_shown(&mut self, now: i64, shown: Option<Vec<Upcoming>>) {
        let gone: Vec<Upcoming> = match (&self.upcoming, &shown) {
            (Some(was), Some(is)) => was.iter().filter(|u| !is.contains(u)).cloned().collect(),
            _ => vec![],
        };
        self.upcoming = shown;
        self.due = true;
        let ours = self.clock_op.is_some() || now - self.clock_last < CLOCK_QUIET_MS;
        if ours || self.clock_open {
            return;
        }
        for u in gone.into_iter().filter(|u| u.at - now >= 60_000) {
            let changed = self.with_book(now, |b, hlc, ctx| b.dismissed(ctx, hlc, u.at, &u.label));
            if changed.is_some() {
                self.log("a ring was dismissed ahead of time".into());
            }
            self.share(changed.into_iter().collect());
            self.save_due = true;
        }
    }

    /// Called by the app when the request to Clock it was given took effect, or didn't. A
    /// request not taken is tried again 30 s later, three times in all; a removal that Clock
    /// can't find counts as done, and an alarm Clock's screen doesn't delete goes as it did before
    /// the screen could delete it. Bringing Clock forward and going back from it are made once.
    /// The app then tells Clock's timers again, as they are now.
    ///
    /// * `ok` - True if Clock took it; false otherwise.
    pub fn clock_done(&mut self, now: i64, ok: bool) {
        let Some((job, _, tries)) = self.clock_op.take() else {
            return;
        };
        self.clock_last = now;
        let key = job_key(&job);
        let stamp = self.stamp_of(&job);
        if let Job::Screen(req) = &job {
            self.screen_done(req, ok);
        } else if ok {
            self.clock_failed.remove(&key);
            match &job {
                Job::Alarm(op) => {
                    self.book.done(op);
                    self.tell_applied(now, &op.item, None);
                }
                Job::Timer(op) => {
                    self.timers.done(op, now);
                    self.tell_timer_applied(&op.timer, None);
                }
                Job::Screen(_) => {}
            }
        } else if let ClockRequest::DismissUpcoming { label, at } = job.req() {
            // Its notification went, or can't be pressed: the alarm may still be in Clock, so
            // the removal waits for what else can make it.
            self.log(format!(
                "couldn't press Dismiss alarm on the Upcoming alarm of {label:?}"
            ));
            if let Some(u) = self.upcoming.as_mut() {
                u.retain(|u| (u.at, &u.label) != (*at, label));
            }
        } else if tries + 1 < CLOCK_TRIES {
            self.clock_failed
                .insert(key, (tries + 1, now + CLOCK_RETRY_MS, stamp));
            self.log(format!("Clock didn't take {:?}: trying again", job.req()));
        } else {
            self.log(format!("Clock didn't take {:?}: giving up", job.req()));
            self.clock_failed
                .insert(key, (CLOCK_TRIES, i64::MAX, stamp));
            match &job {
                Job::Alarm(op) => {
                    if matches!(op.req, ClockRequest::DeleteAlarm { .. }) {
                        // It goes from the background instead, as before Clock's screen could
                        // delete it.
                        self.book.spare(op);
                    } else if matches!(
                        op.then,
                        After::DropCopy | After::Unorphan(_) | After::Unstale(_)
                    ) {
                        // Nothing to remove, as far as Clock can tell.
                        self.book.done(op);
                    }
                    self.tell_applied(now, &op.item, Some(Why::NoAnswer));
                }
                Job::Timer(op) => {
                    if matches!(&op.then, TimerAfter::Set(was, None) if was.reset()) {
                        // A reset copy left over that Clock's screen doesn't show: nothing to
                        // delete, as far as Clock can tell.
                        self.timers.done(op, now);
                    }
                    self.tell_timer_applied(&op.timer, Some(Why::NoAnswer));
                }
                Job::Screen(_) => {}
            }
        }
        self.save_due = true;
        self.status_due = true;
    }

    /// Takes note of how bringing Clock forward, or going back from it, went. Neither is made
    /// again for the same work: refused on a locked device, the work waits for Clock to be open.
    fn screen_done(&mut self, req: &ClockRequest, ok: bool) {
        if *req == ClockRequest::LeaveClock {
            if !ok {
                self.log("Clock didn't go back: it stays".into());
            }
            self.bringing = None;
            return;
        }
        if !ok {
            self.log(format!(
                "Clock's screen wasn't shown for {req:?}: what it is for waits for Clock to be open"
            ));
        }
        let Some(b) = self.bringing.as_mut() else {
            return;
        };
        if ok && self.clock_open {
            b.forward = true;
        } else if !b.forward {
            // Refused, or Clock didn't come: a Clock on screen now is a person's.
            self.bringing = None;
        }
    }

    /// Gets the stamp of what a request is for, so that a change to it lets a request given up
    /// on be tried again.
    fn stamp_of(&self, job: &Job) -> Option<Stamp> {
        match job {
            Job::Alarm(op) => self.book.items.get(&op.item).map(|it| it.s.clone()),
            Job::Timer(op) => self.timers.timers.get(&op.timer).map(|t| t.s.clone()),
            Job::Screen(_) => None,
        }
    }

    /// Called with Clock's timers, each time they change: as its notifications show them while
    /// Clock is off screen, or as its screen shows them while it is open. Timers a person
    /// started, paused, resumed, extended, reset or stopped here are shared with the group.
    ///
    /// Passed over while a request to Clock is under way: what Clock shows then may be from
    /// before the request took effect, and a copy just started, missing from it, would read as
    /// one a person reset (LESSONS.md). The app tells the timers again once the request is done.
    ///
    /// * `whole` - True if `seen` is every timer that runs, is paused or rings, from Clock's
    ///   notifications; false if it is the cards Clock's screen shows, which may be only some.
    pub fn timers_seen(&mut self, now: i64, seen: Vec<SeenTimer>, whole: bool) {
        if self.clock_op.is_some() {
            return;
        }
        let changed = self.with_timers(now, |b, hlc, ctx| b.seen(ctx, hlc, &seen, whole));
        if !changed.is_empty() {
            // What a person's change here was read from, to tell a misreading from a change.
            let read: Vec<String> = seen
                .iter()
                .map(|t| match t.state {
                    TimerState::Paused | TimerState::Reset => {
                        format!("{:?} {:?} {} s left", t.label, t.state, t.left / 1000)
                    }
                    _ => format!("{:?} {:?} ends {}", t.label, t.state, self.hms(t.end)),
                })
                .collect();
            self.log(format!(
                "Clock's timers, read from its {}: {}",
                if self.clock_open {
                    "screen"
                } else {
                    "notification"
                },
                read.join(", ")
            ));
        }
        self.share_timers(changed);
        self.save_due = true;
        self.due = true;
    }

    /// Called when a person deletes a timer's card on Clock's screen: the timer ends everywhere.
    ///
    /// * `seen` - The card, as the app read it last.
    pub fn timer_deleted(&mut self, now: i64, seen: SeenTimer) {
        self.log(format!(
            "a person deleted the timer card {:?} on Clock's screen",
            seen.label
        ));
        let ended = self.with_timers(now, |b, hlc, ctx| b.deleted(ctx, hlc, &seen));
        self.share_timers(ended.into_iter().collect());
        self.save_due = true;
        self.due = true;
    }

    /// Called when the device wakes by itself at the time of an [`Action::WakeAt`]: the ledger
    /// acts on what is due at the next tick.
    pub fn woke(&mut self, _now: i64) {
        self.log("woke for Clock".into());
        self.due = true;
    }

    /// Called when a ring starts on this device: the group hears of it, once.
    ///
    /// * `key` - Identifies the ring until it ends: the notification's key.
    /// * `kind` - Whether it is an alarm or a timer.
    /// * `label` - Its label, or empty.
    pub fn ring_started(&mut self, now: i64, key: String, kind: RingKind, label: String) {
        if self.rings.iter().any(|r| r.key == key) {
            return;
        }
        if kind == RingKind::Timer
            && self.with_timers(now, |b, _, ctx| b.must_silence(ctx, &label, now))
        {
            // A timer the app couldn't change in time: it stood for a timer that has moved on.
            self.log("a timer that no longer stands for a shared one rang: stopped".into());
            self.press(now, vec![key.clone()]);
            self.muted.insert(key);
            return;
        }
        // Kept whole: the ledger tells a copy by its label's tag. Messages cut it to fit.
        self.rings.push(LocalRing {
            key: key.clone(),
            kind,
            label,
            started: now,
        });
        self.log(match kind {
            RingKind::Alarm => "an alarm started ringing here".into(),
            RingKind::Timer => "a timer started ringing here".into(),
        });
        self.flood_ringing();
        if self.syncing() && now <= self.window_until {
            self.log("a ring started inside a silence window".into());
            self.press(now, vec![key]);
        }
        self.status_due = true;
    }

    /// Called when a ring on this device ends, by any cause: the group hears of it, once.
    ///
    /// * `key` - The key of the ring's notification.
    pub fn ring_ended(&mut self, now: i64, key: &str) {
        self.muted.remove(key);
        let Some(i) = self.rings.iter().position(|r| r.key == key) else {
            return;
        };
        let r = self.rings.remove(i);
        self.log("a ring ended here".into());
        self.flood_ringing();
        self.status_due = true;
        if r.kind == RingKind::Alarm {
            self.with_book(now, |b, _, ctx| b.rang(ctx, &r.label, r.started));
            self.save_due = true;
        }
        if self.pressed.get(key).is_some_and(|p| now - p.0 < OURS_MS) {
            return;
        }
        if r.kind == RingKind::Timer {
            self.timers.person_stopped(&r.label, r.started);
            self.save_due = true;
        } else {
            self.ended.retain(|e| now - e.2 < SNOOZE_FOLLOWS_MS);
            self.ended.push((r.label.clone(), r.started, now));
        }
        if r.kind == RingKind::Alarm && now.rem_euclid(60_000) < AUTO_WINDOW_MS {
            if now - self.last_auto <= AUTO_WAIT_MS {
                self.log("Clock silenced an alarm by itself: no stop".into());
            } else {
                self.pending.push((now, now + AUTO_WAIT_MS));
            }
            return;
        }
        self.person_stop(now, now);
    }

    /// Called when Clock posts a "Snoozed alarm" notification. If a person ended a ring of that
    /// alarm here just before, it was snoozed: the snooze is shared as an item, so that every
    /// device together with this one rings again at its minute too.
    ///
    /// * `label` - The snoozed alarm's label, as the notification names it; empty if none.
    /// * `h`, `mi` - The minute it rings again.
    pub fn snoozed(&mut self, now: i64, label: &str, h: u8, mi: u8) {
        self.ended.retain(|e| now - e.2 < SNOOZE_FOLLOWS_MS);
        let unnamed = |l: &str| l.is_empty() || l == NO_LABEL;
        let Some(i) = self
            .ended
            .iter()
            .rposition(|e| e.0 == label || (unnamed(&e.0) && unnamed(label)))
        else {
            return;
        };
        let (_, started, _) = self.ended.remove(i);
        let it = self.with_book(now, |b, hlc, ctx| {
            b.snoozed(ctx, hlc, label, started, h, mi)
        });
        if it.is_some() {
            self.log(format!("snoozed until {h:02}:{mi:02}"));
        }
        self.share(it.into_iter().collect());
        self.save_due = true;
    }

    /// Called when a "Snoozed alarm" notification goes: as its alarm rings again, or because a
    /// person or this app pressed its "Dismiss alarm". Ended ahead of its minute, the snooze is
    /// disarmed everywhere.
    ///
    /// * `label` - The snoozed alarm's label, as the notification named it; empty if none.
    pub fn snooze_gone(&mut self, now: i64, label: &str) {
        let it = self.with_book(now, |b, hlc, ctx| b.snooze_gone(ctx, hlc, label));
        if it.is_some() {
            self.log("a snooze was ended ahead of its minute".into());
        }
        self.share(it.into_iter().collect());
        self.save_due = true;
    }

    /// Sets an alarm on this node, as kaylee's `alarm-sync` command and MCP tools do: a new one,
    /// which belongs to this node so that the devices together with it hold it, or the one with
    /// this name (for no name, at this time) updated and armed. This node's own change, shared at
    /// once. Returns the alarm as set, and as it was if there was one.
    ///
    /// * `time` - Its hour, minute and days: days [`items::ONCE`] for one time, None to keep the
    ///   days it has.
    /// * `day` - For a one-time alarm, the local day it rings (days since 1970), if not the next
    ///   time the clock reads its time.
    /// * `label` - Its name; empty for none.
    pub fn make_alarm(
        &mut self,
        now: i64,
        time: (u8, u8, Option<u8>),
        day: Option<i64>,
        label: &str,
    ) -> (Item, Option<Item>) {
        let o = self.cfg.id.clone();
        let (it, was) = self.with_book(now, |b, hlc, ctx| b.make(ctx, hlc, &o, time, day, label));
        self.share(vec![it.clone()]);
        self.status_due = true;
        (it, was)
    }

    /// Arms, disarms or deletes an alarm, as this node's own change. Returns false if there is
    /// no such alarm, or nothing to change.
    ///
    /// * `on` - If true, arms it. If false, disarms it.
    /// * `rm` - If true, deletes it.
    pub fn set_alarm(&mut self, now: i64, id: &str, on: bool, rm: bool) -> bool {
        match self.with_book(now, |b, hlc, ctx| b.set(ctx, hlc, id, on, rm)) {
            Some(it) => {
                self.share(vec![it]);
                self.status_due = true;
                true
            }
            None => false,
        }
    }

    /// Starts a timer on this node, as [`Node::make_alarm`] sets an alarm: a new one, or the one
    /// with this name (for no name, of this length) started again. Returns the timer as started,
    /// and as it was if it hadn't ended.
    ///
    /// * `secs` - Its length, in seconds.
    /// * `label` - Its name; empty for none.
    pub fn make_timer(&mut self, now: i64, secs: u32, label: &str) -> (Timer, Option<Timer>) {
        let o = self.cfg.id.clone();
        let (t, was) = self.with_timers(now, |b, hlc, ctx| b.start(ctx, hlc, &o, label, secs));
        self.share_timers(vec![t.clone()]);
        self.status_due = true;
        (t, was)
    }

    /// Pauses, resumes or ends a timer, as this node's own change. Returns false if there is no
    /// such timer, or nothing to change.
    pub fn set_timer(&mut self, now: i64, id: &str, to: TimerChange) -> bool {
        match self.with_timers(now, |b, hlc, ctx| b.set(ctx, hlc, id, to)) {
            Some(t) => {
                self.share_timers(vec![t]);
                self.status_due = true;
                true
            }
            None => false,
        }
    }

    /// Called when Clock posts its "alarm automatically silenced" notification.
    pub fn auto_silenced(&mut self, now: i64) {
        self.last_auto = now;
        if !self.pending.is_empty() {
            self.pending.clear();
            self.log("Clock silenced an alarm by itself: no stop".into());
        }
    }

    /// Stops everything: every ring here, and, while syncing, every ring on a device together
    /// with this one. Called for STOP ALL on the screen, and by `alarm-sync stop` on kaylee.
    pub fn stop_all(&mut self, now: i64) {
        if self.syncing() {
            self.person_stop(now, now);
        } else {
            self.silence(now, now, "STOP ALL here");
        }
    }

    /// Stops every ring on one device, together or not, and no other device's: whatever its
    /// Clock shows ringing then, as that device reads it; nothing if nothing rings. Called for a
    /// swipe or STOP on a device's row; this device's own row stops this device alone. The stop
    /// is sent again while the device says it rings on.
    ///
    /// * `id` - The device's id.
    pub fn stop_device(&mut self, now: i64, id: &str) {
        if id == self.cfg.id {
            self.silence(now, now, "a stop for this device alone");
            return;
        }
        if !self.syncing() {
            return;
        }
        let m = self.msg(
            Body::Stop {
                by: self.cfg.id.clone(),
                at: now,
                to: Some(id.to_string()),
            },
            false,
        );
        self.flood(m);
        self.aimed.insert(id.to_string(), now);
        self.resent.remove(id);
        self.confirm_at = Some(now + CONFIRM_MS);
        self.log(format!("stop sent to {}", self.name_of(id)));
    }

    /// A person stopped a ring on this device at `at`: tells the group, silences the rest of
    /// this device, and checks after [`CONFIRM_MS`] that the others went quiet.
    fn person_stop(&mut self, now: i64, at: i64) {
        if !self.syncing() {
            return;
        }
        let m = self.msg(
            Body::Stop {
                by: self.cfg.id.clone(),
                at,
                to: None,
            },
            false,
        );
        self.flood(m);
        self.silence(now, at, "a stop here");
        self.my_stop = Some(at);
        self.confirm_at = Some(now + CONFIRM_MS);
        self.resent.clear();
        self.log("stop sent to the group".into());
        self.status_due = true;
    }

    /// Checks whether a device still rings a ring this node's latest stop was for: one that
    /// started by the stop, while the two were together.
    fn rings_on(&self, id: &str, at: i64) -> bool {
        let Some(p) = self.peers.get(id) else {
            return false;
        };
        p.rings
            .iter()
            .any(|r| r.s <= at + SKEW_MS && p.ring_news.get(&r.s).is_some_and(|n| n.1))
    }

    /// Checks whether a device still rings a ring that started by a stop aimed at it at `at`.
    fn rings_by(&self, id: &str, at: i64) -> bool {
        self.peers
            .get(id)
            .is_some_and(|p| p.rings.iter().any(|r| r.s <= at + SKEW_MS))
    }

    /// Gets the latest stop from here that a device still rings through: this node's latest
    /// person stop, or one aimed at that device.
    fn rung_through(&self, id: &str) -> Option<i64> {
        let person = self.my_stop.filter(|at| self.rings_on(id, *at));
        let aimed = self
            .aimed
            .get(id)
            .copied()
            .filter(|at| self.rings_by(id, *at));
        person.max(aimed)
    }

    /// Re-sends the latest stop from here that a device rings through, aimed at it, at most once
    /// a second and [`RESENDS`] times.
    fn resend_if_still_ringing(&mut self, now: i64, id: &str) {
        let Some(at) = self.rung_through(id) else {
            return;
        };
        if now - at > FOLLOW_MS {
            return;
        }
        let (last, count) = self.resent.get(id).copied().unwrap_or((i64::MIN / 2, 0));
        if now - last >= 1000 && count < RESENDS {
            self.resent.insert(id.to_string(), (now, count + 1));
            self.send_aimed(at, id);
        }
    }

    /// Sends a stop made at `at`, aimed at one device, which counts it wherever it is.
    fn send_aimed(&mut self, at: i64, id: &str) {
        let m = self.msg(
            Body::Stop {
                by: self.cfg.id.clone(),
                at,
                to: Some(id.to_string()),
            },
            true,
        );
        let to = self.dest_peer(id);
        self.send(m, to);
    }

    /// Turns syncing on or off on this device, and tells the group in one message: copies of
    /// this device's alarms leave the others, and theirs leave this one, at once.
    ///
    /// * `on` - If true, turns syncing on. If false, turns it off.
    pub fn set_sync(&mut self, _now: i64, on: bool) {
        if self.sync_on == on {
            return;
        }
        self.sync_on = on;
        self.save_due = true;
        self.status_due = true;
        if !self.cfg.link_host {
            let h = self.hello_body(false, false, None);
            let m = self.msg(Body::Hello(h), false);
            self.flood(m);
        }
    }

    /// Moves this device to another group, after telling the old one it is leaving, and
    /// announces it in the new one. A name that differs only in case names the same group: it
    /// is kept as typed, and the device stays.
    ///
    /// * `name` - The group's name, as typed.
    pub fn set_group(&mut self, _now: i64, name: &str) {
        let name = msg::group_name(name);
        if name == self.group || name.is_empty() {
            return;
        }
        if msg::same_group(&name, &self.group) {
            self.group = name;
            self.save_due = true;
            self.status_due = true;
            return;
        }
        if !self.group.is_empty() {
            let m = self.msg(Body::Leave {}, false);
            self.flood(m);
            // Every link stays open: the old group's devices and link hosts at their other
            // ends are elsewhere now. The join goes over the links that can take it (see
            // `tick`), so that those in the new group take this node in at once.
            let ids: Vec<String> = self.peers.keys().cloned().collect();
            for id in ids {
                self.peer_left(&id);
            }
        }
        for l in self.links.values_mut() {
            l.greeted = false;
            l.joined = false;
        }
        self.join_everywhere = true;
        self.key = msg::group_key(&name);
        self.group = name;
        // This device's own alarms join the new group; the copies of the old one's go, since
        // no item stands for them any more.
        let me = self.cfg.id.clone();
        self.book.items.retain(|_, it| it.o == me);
        self.timers.timers.retain(|_, t| t.o == me);
        self.applied.clear();
        self.peers.clear();
        self.blocked.clear();
        self.forgotten.clear();
        self.banners.clear();
        self.answered.clear();
        self.blocked_notice = None;
        self.my_stop = None;
        self.aimed.clear();
        self.pinged = 0;
        self.join_due = true;
        self.save_due = true;
        self.status_due = true;
    }

    /// Blocks a device across the group and returns true, or returns false if it can't be
    /// blocked (this device itself, or one unknown).
    pub fn block(&mut self, now: i64, id: &str) -> bool {
        if id == self.cfg.id {
            return false;
        }
        let name = match (self.peers.get(id), self.blocked.get(id)) {
            (Some(p), _) => p.name.clone(),
            (None, Some(e)) => e.n.clone(),
            _ => return false,
        };
        let e = BlockEntry {
            id: id.to_string(),
            n: msg::name(&name),
            on: true,
            s: self.hlc.stamp(now, &self.cfg.id),
            by: msg::name(&self.cfg.name),
        };
        self.merge_block(now, e.clone());
        let m = self.msg(Body::Block(e), false);
        self.flood(m);
        true
    }

    /// Unblocks a device across the group.
    ///
    /// * `id` - The device's id.
    pub fn unblock(&mut self, now: i64, id: &str) {
        let Some(old) = self.blocked.get(id).cloned() else {
            return;
        };
        let e = BlockEntry {
            on: false,
            s: self.hlc.stamp(now, &self.cfg.id),
            by: msg::name(&self.cfg.name),
            ..old
        };
        self.merge_block(now, e.clone());
        let m = self.msg(Body::Block(e), false);
        self.flood(m);
    }

    /// Forgets a device on every device in the group, for one that is gone, such as a phone
    /// reset or an app reinstalled under a new id. Each device drops it and its timers, and its
    /// alarms but for those it holds as its own alarm in Clock: it takes those over, so that
    /// their copies stay. A device still about says hello again, and is back. Returns false,
    /// sending nothing, if `id` is this device or one it knows nothing of.
    pub fn forget(&mut self, now: i64, id: &str) -> bool {
        if id == self.cfg.id || self.group.is_empty() {
            return false;
        }
        let forget = Body::Forget { id: id.to_string() };
        if !self.peers.contains_key(id) && !self.book.items.values().any(|it| it.o == id) {
            return false;
        }
        self.forget_here(now, id);
        let m = self.msg(forget, false);
        self.flood(m);
        true
    }

    /// Forgets a device on this one, for a forget made here or heard; see [`Node::forget`].
    fn forget_here(&mut self, now: i64, id: &str) {
        let name = self.name_of(id);
        let host = self.peers.remove(id).is_some_and(|p| p.link_host);
        if self.elsewhere.remove(id).is_some() || host {
            self.out.push(Action::Unlink(id.to_string()));
        }
        self.forgotten.insert(id.to_string(), now);
        self.together.remove(id);
        self.apart_since.remove(id);
        self.aimed.remove(id);
        self.banners.retain(|b| b.peer != id);
        for said in self.applied.values_mut() {
            said.remove(id);
        }
        self.timers.timers.retain(|_, t| t.o != id);
        let taken = self.with_book(now, |b, hlc, ctx| b.take_over(ctx, hlc, id));
        self.log(format!("forgot {name}"));
        self.share(taken);
        self.due = true;
        self.save_due = true;
        self.status_due = true;
    }

    /// Acts on a forget heard from the group: forgets the device, or, if it is this one, says
    /// hello again.
    fn on_forget(&mut self, now: i64, from: &str, id: &str) {
        if id == self.cfg.id {
            self.log(format!(
                "{} forgot this device: joining again",
                self.name_of(from)
            ));
            self.join_due = true;
        } else {
            self.forget_here(now, id);
        }
    }

    fn merge_block(&mut self, _now: i64, e: BlockEntry) {
        if self.blocked.get(&e.id).is_some_and(|o| o.s >= e.s) {
            return;
        }
        if e.id == self.cfg.id {
            let was = self.blocked_notice.is_some();
            self.blocked_notice =
                e.on.then(|| format!("Blocked from {} by {}", self.group, e.by));
            if was && !e.on {
                // Unblocked: the others forgot this device, so it joins again.
                self.join_due = true;
            }
        }
        if e.on {
            let host = self.peers.remove(&e.id).is_some_and(|p| p.link_host);
            if self.elsewhere.remove(&e.id).is_some() || host {
                self.out.push(Action::Unlink(e.id.clone()));
            }
        }
        self.blocked.insert(e.id.clone(), e);
        self.save_due = true;
        self.status_due = true;
    }

    fn is_blocked(&self, id: &str) -> bool {
        self.blocked.get(id).is_some_and(|e| e.on)
    }

    /// Sends a blocked device that said hello its own block entry, at most once a minute.
    fn notice_blocked(&mut self, now: i64, id: &str, via: Via) {
        if self.noticed.get(id).is_some_and(|t| now - t < 60_000) {
            return;
        }
        let Some(e) = self.blocked.get(id).cloned() else {
            return;
        };
        self.noticed.insert(id.to_string(), now);
        let m = self.msg(Body::Block(e), true);
        let to = match via {
            Via::Udp(ip) => Route {
                broadcast: false,
                not_onto: None,
                addrs: vec![ip.to_string()],
                links: Links::None,
            },
            Via::Link(conn, _) => Route::links(Links::Conn(conn)),
        };
        self.send(m, to);
    }

    /// Gets the next time [`Node::tick`] has work: joining, a ping's end, a stop's
    /// confirmation, a press to retry or a warning expiring. Events in between may bring it
    /// forward, so the runtime asks again after each. Nothing is due while nothing happens.
    pub fn next_due(&self) -> i64 {
        if self.save_due || self.status_due || self.due || !self.out.is_empty() {
            return i64::MIN;
        }
        if self.join_due && !self.group.is_empty() {
            return i64::MIN;
        }
        let soon = [
            (!self.ping_shown).then_some(self.pinged + PING_WAIT_MS),
            self.clock_op.as_ref().map(|c| c.1 + CLOCK_TIMEOUT_MS),
            (self.wake_at != i64::MAX).then_some(self.wake_at),
            self.apart_since.values().map(|t| t + COPY_GRACE_MS).min(),
            self.confirm_at,
            self.pending.iter().map(|p| p.1).min(),
            self.ended.iter().map(|e| e.2 + SNOOZE_FOLLOWS_MS).min(),
            self.banners.iter().map(|b| b.until).min(),
            self.peers
                .values()
                .filter(|p| !p.unlinked_shown)
                .filter_map(|p| p.unlinked)
                .map(|t| t + LINK_GRACE_MS)
                .min(),
            self.updates.next_due(),
            self.rings
                .iter()
                .filter_map(|r| {
                    self.pressed
                        .get(&r.key)
                        .filter(|p| p.1 < PRESS_TRIES)
                        .map(|p| p.0 + PRESS_RETRY_MS)
                })
                .min(),
        ];
        soon.into_iter().flatten().fold(i64::MAX, i64::min)
    }

    /// Runs what is due at this time: joining, stops after Clock's timeout window, the check
    /// after a stop, presses to retry, saving. The runtime calls it at [`Node::next_due`] and
    /// after every event.
    pub fn tick(&mut self, now: i64) {
        self.due = false;
        self.updates.expire(now);
        self.update_app(now);
        if self.join_due && !self.group.is_empty() {
            self.join_due = false;
            let h = self.hello_body(false, true, None);
            let m = self.msg(Body::Hello(h), false);
            if std::mem::take(&mut self.join_everywhere) {
                // The first join after a move: every link's other end is elsewhere now. The
                // join goes over each link this node dialed, and each whose other end last said
                // hello in the new group, so that those take this node in at once. Nothing of
                // the new group goes over the rest until their other end says hello in it.
                let key = self.key.clone();
                let conns: Vec<u64> = self
                    .links
                    .iter_mut()
                    .filter(|(_, l)| l.dialed || l.key.as_deref() == Some(key.as_str()))
                    .map(|(c, l)| {
                        l.greeted = true;
                        *c
                    })
                    .collect();
                self.remember(&m.from.clone(), m.seq);
                let mut to = self.dest_all();
                to.links = Links::None;
                self.send(m.clone(), to);
                for c in conns {
                    self.send(m.clone(), Route::links(Links::Conn(c)));
                }
            } else {
                self.flood(m);
            }
            let line = format!("joining {}", self.group);
            self.log(line);
        }
        let due: Vec<i64> = self
            .pending
            .iter()
            .filter(|p| p.1 <= now)
            .map(|p| p.0)
            .collect();
        if !due.is_empty() {
            self.pending.retain(|p| p.1 > now);
            for at in due {
                self.person_stop(now, at);
            }
        }
        if self.confirm_at.is_some_and(|t| now >= t) {
            self.confirm_at = None;
            self.confirm(now);
        }
        let again = self.press_retries(now);
        if !again.is_empty() {
            self.log(format!(
                "Stop didn't take on {} ring(s): pressing again",
                again.len()
            ));
            self.press(now, again);
            // Tell the group this device still rings, so the stopper's warning is right.
            self.flood_ringing();
        }
        let n = self.banners.len();
        self.banners.retain(|b| b.until > now);
        if self.banners.len() != n {
            self.status_due = true;
        }
        for p in self.peers.values_mut() {
            if !p.unlinked_shown && p.unlinked.is_some_and(|t| now >= t + LINK_GRACE_MS) {
                p.unlinked_shown = true;
                self.status_due = true;
            }
        }
        if !self.ping_shown && now >= self.pinged + PING_WAIT_MS {
            self.ping_shown = true;
            self.status_due = true;
        }
        let ringing: Vec<String> = self
            .rings
            .iter()
            .map(|r| r.key.clone())
            .chain(self.muted.iter().cloned())
            .collect();
        self.pressed
            .retain(|k, p| now - p.0 < 2 * OURS_MS || ringing.contains(k));
        let before = self.peers.len();
        self.peers
            .retain(|_, p| now - p.last_heard() < KEEP_PEER_MS);
        if self.peers.len() != before {
            self.save_due = true;
        }
        self.ended.retain(|e| now - e.2 < SNOOZE_FOLLOWS_MS);
        self.aimed.retain(|_, at| now - *at <= FOLLOW_MS);
        self.note_together(now);
        if self.book.expire(now) | self.timers.expire(now) {
            self.save_due = true;
        }
        // What devices said about alarms and timers that are gone.
        let (items, timers) = (&self.book.items, &self.timers.timers);
        self.applied.retain(|key, _| {
            items.contains_key(key)
                || key
                    .strip_prefix('t')
                    .is_some_and(|id| timers.contains_key(id))
        });
        // Requests Clock didn't take, for an item or timer that has since changed or gone: a
        // request for it starts afresh anyway.
        self.clock_failed.retain(|key, f| {
            let subject = key.split_once(':').map_or(key.as_str(), |(s, _)| s);
            let stamp = items.get(subject).map(|it| &it.s).or_else(|| {
                subject
                    .strip_prefix('t')
                    .and_then(|id| timers.get(id))
                    .map(|t| &t.s)
            });
            stamp == f.2.as_ref()
        });
        let ended = self.with_book(now, |b, hlc, ctx| b.end_snoozes(ctx, hlc));
        if !ended.is_empty() {
            self.log("a snoozed alarm was disarmed: its snooze ends".into());
            self.share(ended);
        }
        self.reconcile(now);
        if self.cfg.clock {
            let wake = self.wake_due(now);
            if wake != self.wake_at {
                self.wake_at = wake;
                self.out.push(Action::WakeAt(wake));
            }
        }
        if self.save_due {
            self.save_due = false;
            let json = serde_json::to_string(&self.saved()).expect("saved state serializes");
            self.out.push(Action::Save(json));
        }
        if self.status_due {
            self.status_due = false;
            self.out.push(Action::Status);
        }
    }

    fn confirm(&mut self, now: i64) {
        let ids: Vec<String> = self.peers.keys().cloned().collect();
        let mut found = Vec::new();
        for id in ids {
            let Some(at) = self.rung_through(&id) else {
                continue;
            };
            let p = &self.peers[&id];
            let text = if p.heard > at {
                format!("{} is still ringing", p.name)
            } else {
                format!("Can't reach {}: it may still be ringing", p.name)
            };
            found.push((id, text, at));
        }
        for (id, text, at) in found {
            self.log(text.clone());
            self.banners.retain(|b| b.peer != id);
            self.banners.push(Banner {
                peer: id.clone(),
                text,
                until: now + BANNER_MS,
            });
            self.send_aimed(at, &id);
        }
        self.status_due = true;
    }

    /// Gets this node's hello.
    ///
    /// * `asks` - If true, asks every device that gets it to answer.
    /// * `joins` - If true, announces this device joining the group.
    /// * `heard` - Whether it answers an ask, and whether that ask reached this device directly;
    ///   see [`Hello::h`].
    fn hello_body(&self, asks: bool, joins: bool, heard: Option<bool>) -> Hello {
        Hello {
            n: msg::name(&self.cfg.name),
            off: !self.sync_on,
            l: self.cfg.link_host,
            r: self.rings.len().min(255) as u8,
            q: asks,
            j: joins,
            h: heard,
            d: self.digest(),
            u: self.updates.own,
        }
    }

    /// Asks a device that just linked whether it is here: if one of its addresses is on a
    /// network this node is on, a hello goes there, and the device's answer says whether it
    /// arrived directly.
    fn probe(&mut self, id: &str) {
        let addrs: Vec<String> = self
            .peers
            .get(id)
            .map(|p| p.addrs.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|a| {
                a.parse::<IpAddr>()
                    .is_ok_and(|ip| self.nets.iter().any(|n| n.shares(ip)))
            })
            .collect();
        if addrs.is_empty() {
            return;
        }
        let h = self.hello_body(true, false, None);
        let m = self.msg(Body::Hello(h), true);
        let to = Route {
            broadcast: false,
            not_onto: None,
            addrs,
            links: Links::None,
        };
        self.send(m, to);
    }

    /// Gets the group's list as this node knows it, itself first: what a link host sends a
    /// device that joins or links.
    fn roster(&mut self, now: i64) -> Vec<Msg> {
        let mut infos = vec![PeerInfo {
            id: self.cfg.id.clone(),
            n: msg::name(&self.cfg.name),
            age: 0,
            dir: Some(0),
            t: true,
            off: !self.sync_on,
            l: self.cfg.link_host,
            pa: vec![],
        }];
        let ids: Vec<String> = self
            .peers
            .iter()
            .filter(|(id, p)| p.last_heard() > 0 && !self.is_blocked(id))
            .map(|(id, _)| id.clone())
            .collect();
        infos.extend(ids.iter().map(|id| self.report(now, id)));
        infos
            .into_iter()
            .map(|i| self.msg(Body::Peer(i), true))
            .collect()
    }

    /// Gets what this node knows about one device, as a report.
    fn report(&self, now: i64, id: &str) -> PeerInfo {
        let p = &self.peers[id];
        PeerInfo {
            id: id.to_string(),
            n: msg::name(&p.name),
            age: secs(now - p.last_heard()),
            dir: (p.direct > 0).then(|| secs(now - p.direct)),
            t: p.here,
            off: p.off,
            l: p.link_host,
            pa: p.addrs.iter().take(msg::MAX_ADDRS).cloned().collect(),
        }
    }

    /// Gets this device's rings as one message, room left for the mark of a device that passes
    /// it on: labels are cut until it fits, and if it still doesn't, the latest rings are left
    /// out. A stop follows up only rings that started before it, so the earliest matter most.
    fn ringing_msg(&mut self, local: bool) -> Msg {
        self.seq += 1;
        let mut rings: Vec<&LocalRing> = self.rings.iter().collect();
        rings.sort_by_key(|r| r.started);
        let mut room = msg::MAX_LABEL;
        let mut kept = rings.len();
        loop {
            let r = rings[..kept]
                .iter()
                .map(|r| Ring {
                    k: r.kind,
                    l: msg::text(&r.label, room),
                    s: r.started,
                })
                .collect();
            let m = self.envelope(Body::Ringing { r }, local);
            if kept == 0 || msg::encoded_len(&m) + RELAY_ROOM <= msg::MAX_BYTES {
                return m;
            }
            if room > 0 {
                room = room.saturating_sub(4);
            } else {
                kept -= 1;
            }
        }
    }

    fn flood_ringing(&mut self) {
        if self.group.is_empty() {
            return;
        }
        let m = self.ringing_msg(false);
        self.flood(m);
    }

    fn push_state(&mut self, to: &str) {
        let dest = self.dest_peer(to);
        let blocks: Vec<BlockEntry> = self.blocked.values().cloned().collect();
        for e in blocks {
            let m = self.msg(Body::Block(e), true);
            self.send(m, dest.clone());
        }
        let items: Vec<Item> = self.book.items.values().cloned().collect();
        for it in items {
            let m = self.msg(Body::Item(it), true);
            self.send(m, dest.clone());
        }
        let timers: Vec<Timer> = self.timers.timers.values().cloned().collect();
        for t in timers {
            let m = self.msg(Body::Timer(t), true);
            self.send(m, dest.clone());
        }
    }

    /// Gets a digest of the shared state: the block list, the items and the timers.
    fn digest(&self) -> String {
        let s = serde_json::to_string(&(&self.blocked, &self.book.items, &self.timers.timers))
            .expect("state serializes");
        format!("{:08x}", msg::fnv32(s.as_bytes()))
    }

    /// Runs `f` on the timers, with what they need to know about this device and the group now.
    fn with_timers<T>(
        &mut self,
        now: i64,
        f: impl FnOnce(&mut TimerBook, &mut Hlc, &Ctx) -> T,
    ) -> T {
        let sharing = self.sharing(now);
        let together = |id: &str| sharing.contains(id);
        let ctx = Ctx {
            me: &self.cfg.id,
            now,
            zone: &self.zone,
            syncing: self.sync_on && self.blocked_notice.is_none(),
            clock_open: self.clock_open,
            alarms_shown: self.clock_open && self.alarms_shown,
            timers_shown: self.clock_open && self.timers_shown,
            upcoming: self.upcoming.as_deref(),
            together: &together,
        };
        f(&mut self.timers, &mut self.hlc, &ctx)
    }

    /// Runs `f` on the book, with what it needs to know about this device and the group now.
    fn with_book<T>(&mut self, now: i64, f: impl FnOnce(&mut Book, &mut Hlc, &Ctx) -> T) -> T {
        let sharing = self.sharing(now);
        let together = |id: &str| sharing.contains(id);
        let ctx = Ctx {
            me: &self.cfg.id,
            now,
            zone: &self.zone,
            syncing: self.sync_on && self.blocked_notice.is_none(),
            clock_open: self.clock_open,
            alarms_shown: self.clock_open && self.alarms_shown,
            timers_shown: self.clock_open && self.timers_shown,
            upcoming: self.upcoming.as_deref(),
            together: &together,
        };
        f(&mut self.book, &mut self.hlc, &ctx)
    }

    /// Gets the devices whose items this device shares now: those together with it, and those
    /// that stopped being under [`COPY_GRACE_MS`] ago without turning syncing off.
    fn sharing(&self, now: i64) -> BTreeSet<String> {
        self.peers
            .iter()
            .filter(|(id, p)| !p.off && !self.is_blocked(id))
            .filter(|(id, _)| {
                self.together.contains(*id)
                    || self
                        .apart_since
                        .get(*id)
                        .is_some_and(|t| now - t < COPY_GRACE_MS)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Takes note of who is together now, and since when each device that was isn't.
    fn note_together(&mut self, now: i64) {
        let together: BTreeSet<String> = self
            .peers
            .iter()
            .filter(|(id, p)| {
                !self.is_blocked(id) && self.presence_of(now, p) == Presence::Together
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in self.together.difference(&together) {
            self.apart_since.insert(id.clone(), now);
        }
        for id in &together {
            self.apart_since.remove(id);
        }
        let peers = &self.peers;
        self.apart_since
            .retain(|id, t| peers.contains_key(id) && now - *t < COPY_GRACE_MS);
        self.together = together;
    }

    /// Tells the group about items this device changed: one message each.
    fn share(&mut self, items: Vec<Item>) {
        for it in items {
            self.log(format!(
                "alarm {} {:02}:{:02} {}",
                it.id,
                it.h,
                it.mi,
                if it.rm {
                    "deleted"
                } else if it.on {
                    "armed"
                } else {
                    "disarmed"
                }
            ));
            let m = self.msg(Body::Item(it), false);
            self.flood(m);
            self.save_due = true;
            self.status_due = true;
        }
    }

    /// Tells the group about timers this device changed: one message each.
    fn share_timers(&mut self, timers: Vec<Timer>) {
        for t in timers {
            let how = if t.rm {
                "ended".to_string()
            } else if t.paused() {
                format!("paused, {} s left", t.p / 1000)
            } else {
                format!("running, ends {}", self.hms(t.e))
            };
            self.log(format!("timer {} {how}", t.id));
            let m = self.msg(Body::Timer(t), false);
            self.flood(m);
            self.save_due = true;
            self.status_due = true;
            self.due = true;
        }
    }

    /// Merges a timer heard from another device.
    fn on_timer(&mut self, now: i64, t: Timer) {
        self.hlc.observe(&t.s);
        if self.timers.merge(now, t) {
            self.save_due = true;
            self.status_due = true;
            self.due = true;
        }
    }

    /// Tells the device that made a timer's latest change, if together with this one, and
    /// kaylee, what this device's Clock holds for it now.
    fn tell_timer_applied(&mut self, id: &str, why: Option<Why>) {
        let Some(t) = self.timers.timers.get(id) else {
            return;
        };
        let body = Body::Applied {
            id: id.to_string(),
            s: t.s.clone(),
            on: self.timers.holds(id, self.clock_last),
            why,
            tm: true,
            goes: None,
        };
        let changer = t.s.2.clone();
        self.send_applied(body, &changer);
    }

    /// Merges an item heard from another device. If it changed this device's own alarm, the
    /// alarm is replaced.
    fn on_item(&mut self, now: i64, it: Item) {
        self.hlc.observe(&it.s);
        let id = it.id.clone();
        let gone = it.o.clone();
        let since_forgotten = self.forgotten.get(&gone).is_some_and(|f| it.s.0 <= *f);
        if !self.book.merge(now, it) {
            return;
        }
        if since_forgotten {
            // From a device that hadn't heard of the forget: taken over if held here as an own
            // alarm, like the rest of the forgotten device's alarms, else dropped again.
            let taken = self.with_book(now, |b, hlc, ctx| b.take_over(ctx, hlc, &gone));
            self.share(taken);
            self.save_due = true;
            return;
        }
        self.book.changed_elsewhere(&id);
        let (goes, settled) = self.with_book(now, |b, _, ctx| {
            let asks = b.ops(ctx).iter().any(|op| op.item == id);
            (b.goes(ctx, &id), b.held.contains_key(&id) && !asks)
        });
        let asking = self
            .clock_op
            .as_ref()
            .is_some_and(|(j, ..)| j.subject() == id);
        if goes.is_some() || (settled && !asking) {
            // Clock can't let go of it yet, or holds it as the change wants already, as when an
            // alarm is set again before its copies went: no request to Clock will tell, so the
            // changer, waiting to hear, is told now.
            self.tell_applied(now, &id, None);
        }
        self.save_due = true;
        self.status_due = true;
    }

    /// Tells the device that made an item's latest change, if together with this one, and
    /// kaylee, what this device's Clock holds for it now, and when it lets go of it if it
    /// should no longer ring here.
    fn tell_applied(&mut self, now: i64, id: &str, why: Option<Why>) {
        let goes = self.with_book(now, |b, _, ctx| b.goes(ctx, id));
        let Some(it) = self.book.items.get(id) else {
            return;
        };
        let body = Body::Applied {
            id: id.to_string(),
            s: it.s.clone(),
            on: self.book.held.contains_key(id),
            why,
            tm: false,
            goes,
        };
        let changer = it.s.2.clone();
        self.send_applied(body, &changer);
    }

    /// Tells a link host, over a link just opened, what this device's Clock holds: one
    /// [`Body::Applied`] for each alarm and timer it holds. A link host keeps what devices say
    /// only in memory, so after either end restarts it would show every copy as unconfirmed
    /// until its next change. It goes over that link alone, and wakes no other device.
    fn report_held(&mut self, conn: u64) {
        let items = self
            .book
            .items
            .values()
            .filter(|it| it.active() && self.book.held.contains_key(&it.id))
            .map(|it| (it.id.clone(), it.s.clone(), false));
        let timers = self
            .timers
            .timers
            .values()
            .filter(|t| !t.rm && self.timers.holds(&t.id, self.clock_last))
            .map(|t| (t.id.clone(), t.s.clone(), true));
        let held: Vec<(String, Stamp, bool)> = items.chain(timers).collect();
        for (id, s, tm) in held {
            let body = Body::Applied {
                id,
                s,
                on: true,
                why: None,
                tm,
                goes: None,
            };
            let m = self.msg(body, true);
            self.send(m, Route::links(Links::Conn(conn)));
        }
    }

    /// Sends an [`Body::Applied`] to the device that made the change, if together with this
    /// one, and to kaylee, which shows which devices hold it.
    fn send_applied(&mut self, body: Body, changer: &str) {
        let near = changer != self.cfg.id && self.together.contains(changer);
        let to = Route {
            broadcast: false,
            not_onto: None,
            addrs: if near {
                self.peers
                    .get(changer)
                    .map(|p| p.addrs.clone())
                    .unwrap_or_default()
            } else {
                vec![]
            },
            links: Links::All,
        };
        let m = self.msg(body, true);
        self.send(m, to);
    }

    /// Hands the app the next request to Clock, if none is under way: the first the ledger
    /// wants that Clock hasn't refused, or that is due to be tried again.
    fn reconcile(&mut self, now: i64) {
        if let Some((_, at, _)) = &self.clock_op {
            if now - at >= CLOCK_TIMEOUT_MS {
                self.log("no word from the app on a request to Clock".into());
                self.clock_done(now, false);
            } else {
                return;
            }
        }
        if !self.cfg.clock || self.group.is_empty() {
            return;
        }
        // Timers first: a copy that waits, rings late.
        let timer_ops = self.with_timers(now, |b, _, ctx| b.ops(ctx));
        let mut alarm_ops = self.with_book(now, |b, _, ctx| b.ops(ctx));
        alarm_ops.retain(|op| !self.may_end_a_snooze(now, &op.req));
        let jobs = timer_ops
            .into_iter()
            .map(Job::Timer)
            .chain(alarm_ops.into_iter().map(Job::Alarm));
        let next = jobs.into_iter().find_map(|job| {
            let tries = match self.clock_failed.get(&job_key(&job)) {
                None => 0,
                Some((n, again, stamp)) => {
                    if *stamp != self.stamp_of(&job) {
                        0
                    } else if now >= *again {
                        *n
                    } else {
                        return None;
                    }
                }
            };
            Some((job, tries))
        });
        if let Some((job, tries)) = next {
            self.out.push(Action::Clock(job.req().clone()));
            self.clock_op = Some((job, now, tries));
        } else if let Some(req) = self.screen_next(now) {
            self.out.push(Action::Clock(req.clone()));
            self.clock_op = Some((Job::Screen(req), now, 0));
        }
    }

    /// Gets the request that brings Clock forward for work new since it last did, that only
    /// Clock's screen can do; while Clock is forward for the app, the next of its screens that
    /// work needs, or else going back, once. None if nothing is due. Clock comes forward at
    /// most once for the same work, [`BRING_GAP_MS`] apart and [`BRINGS_PER_HOUR`] times an
    /// hour, whatever goes wrong.
    fn screen_next(&mut self, now: i64) -> Option<ClockRequest> {
        if self.clock_open {
            let b = self.bringing.as_mut()?;
            if b.alarms && !b.asked_alarms {
                b.asked_alarms = true;
                if !self.alarms_shown {
                    return Some(ClockRequest::ShowAlarms);
                }
            }
            if b.timers && !b.asked_timers {
                b.asked_timers = true;
                if !self.timers_shown {
                    return Some(ClockRequest::ShowTimers);
                }
            }
            if b.leaving {
                return None;
            }
            b.leaving = true;
            return Some(ClockRequest::LeaveClock);
        }
        self.bring_at = None;
        let timers = self.timers.tidy && self.timers.clock.iter().any(ClockTimer::reset);
        let work = self.alarm_screen_work(now);
        self.brought_for
            .retain(|k, at| work.contains(k) || now - *at < BROUGHT_KEEP_MS);
        let fresh: Vec<String> = work
            .into_iter()
            .filter(|k| !self.brought_for.contains_key(k))
            .collect();
        if !timers && fresh.is_empty() {
            return None;
        }
        while self.brings.front().is_some_and(|&t| now - t >= HOUR_MS) {
            self.brings.pop_front();
        }
        if let Some(&last) = self.brings.back()
            && now - last < BRING_GAP_MS
        {
            self.bring_at = Some(last + BRING_GAP_MS);
            return None;
        }
        let what = if fresh.is_empty() {
            "the timer copies it reset".to_string()
        } else {
            fresh.join(", ")
        };
        let alarms = !fresh.is_empty();
        // Taken in hand now, whatever happens: refused, or past the limit, the work waits for
        // Clock to be open, or goes from the background.
        self.brought_for.extend(fresh.into_iter().map(|k| (k, now)));
        self.timers.tidy = false;
        if self.brings.len() >= BRINGS_PER_HOUR {
            self.log(format!(
                "Clock came forward {BRINGS_PER_HOUR} times this hour: {what} waits for it to be open"
            ));
            return None;
        }
        self.brings.push_back(now);
        self.log(format!("bringing Clock forward for {what}"));
        self.bringing = Some(Bring {
            timers,
            alarms,
            asked_timers: !alarms,
            asked_alarms: alarms,
            forward: false,
            leaving: false,
        });
        Some(if alarms {
            ClockRequest::ShowAlarms
        } else {
            ClockRequest::ShowTimers
        })
    }

    /// Gets the requests for alarms that only Clock's alarm list can make now, by
    /// [`job_key`]: those the ledger would make with the list shown that no request from the
    /// background does the same as. A request made from the background only because Clock is
    /// open anyway, such as `DISMISS_ALARM` a day ahead, isn't one.
    fn alarm_screen_work(&self, now: i64) -> BTreeSet<String> {
        let sharing = self.sharing(now);
        let together = |id: &str| sharing.contains(id);
        let ctx = |listed: bool| Ctx {
            me: &self.cfg.id,
            now,
            zone: &self.zone,
            syncing: self.sync_on && self.blocked_notice.is_none(),
            clock_open: self.clock_open,
            alarms_shown: listed,
            timers_shown: false,
            upcoming: self.upcoming.as_deref(),
            together: &together,
        };
        let listed = self.book.ops(&ctx(true));
        let closed = self.book.ops(&ctx(false));
        listed
            .into_iter()
            .filter(|op| {
                !closed
                    .iter()
                    .any(|c| c.item == op.item && c.then == op.then)
            })
            .filter(|op| !self.may_end_a_snooze(now, &op.req))
            .map(|op| job_key(&Job::Alarm(op)))
            .collect()
    }

    /// Checks whether a request to Clock could match an alarm whose ring a person ended here
    /// just now, by its label or its time. Until "Snoozed alarm" would have followed, the ring
    /// may have been snoozed, and such a request would end the snooze (LESSONS.md): for
    /// example tomorrow's copy of a repeating alarm, made as soon as today's ring ends.
    fn may_end_a_snooze(&self, now: i64, req: &ClockRequest) -> bool {
        let (label, hour, minutes) = match req {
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
            }
            | ClockRequest::Dismiss {
                label,
                hour,
                minutes,
            } => (label, i64::from(*hour), i64::from(*minutes)),
            _ => return false,
        };
        self.ended
            .iter()
            .filter(|e| now - e.2 < SNOOZE_FOLLOWS_MS)
            .any(|(l, started, _)| {
                let lm = self.zone.local_min(*started).rem_euclid(1_440);
                (!label.is_empty() && label == l) || (lm / 60, lm % 60) == (hour, minutes)
            })
    }

    /// Gets when this device must wake by itself next: for the ledger, for copies to leave once
    /// their device has been apart 5 minutes, or to try a request to Clock again.
    fn wake_due(&mut self, now: i64) -> i64 {
        let book = self.with_book(now, |b, _, ctx| b.next_wake(ctx));
        let held_from: BTreeSet<&str> = self
            .book
            .held
            .iter()
            .filter(|(_, h)| h.copy.is_some())
            .filter_map(|(id, _)| self.book.items.get(id).map(|it| it.o.as_str()))
            .chain(self.timers.copies_from())
            .collect();
        let grace = self
            .apart_since
            .iter()
            .filter(|(id, _)| held_from.contains(id.as_str()))
            .map(|(_, t)| t + COPY_GRACE_MS);
        let retry = self
            .clock_failed
            .values()
            .map(|f| f.1)
            .filter(|t| *t != i64::MAX);
        grace
            .chain(retry)
            .chain(self.bring_at)
            .chain(book)
            .filter(|t| *t > now)
            .fold(i64::MAX, i64::min)
    }

    /// Gets a time as the local clock reads it, to the second, for the log.
    fn hms(&self, at: i64) -> String {
        let m = self.zone.local_min(at).rem_euclid(1_440);
        format!(
            "{:02}:{:02}:{:02}",
            m / 60,
            m % 60,
            at.div_euclid(1000).rem_euclid(60)
        )
    }

    fn name_of(&self, id: &str) -> String {
        if id == self.cfg.id {
            return self.cfg.name.clone();
        }
        self.peers
            .get(id)
            .map(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.to_string())
    }

    /// Gets what this node keeps between starts.
    pub fn saved(&self) -> Saved {
        Saved {
            group: self.group.clone(),
            sync_on: self.sync_on,
            blocked: self.blocked.clone(),
            peers: self
                .peers
                .iter()
                .filter(|(_, p)| !p.name.is_empty())
                .map(|(id, p)| {
                    let s = SavedPeer {
                        name: p.name.clone(),
                        addrs: p.addrs.clone(),
                        link_host: p.link_host,
                        heard: p.heard,
                        direct: p.direct,
                        latest: p.latest,
                        here: p.here,
                    };
                    (id.clone(), s)
                })
                .collect(),
            forgotten: self.forgotten.clone(),
            book: self.book.clone(),
            timers: self.timers.clone(),
            hosts_elsewhere: self
                .elsewhere
                .iter()
                .filter(|(_, a)| !a.is_empty())
                .map(|(id, a)| (id.clone(), a.clone()))
                .collect(),
            lans: self.lans.clone(),
        }
    }

    /// Gets whether a device is together with this one, as of the last time it was heard.
    fn presence_of(&self, now: i64, p: &Peer) -> Presence {
        let unanswered =
            self.pinged > 0 && now >= self.pinged + PING_WAIT_MS && p.heard < self.pinged;
        if p.heard == 0 || unanswered {
            Presence::NotHeard
        } else if p.here && !p.off && self.syncing() {
            Presence::Together
        } else {
            Presence::Apart
        }
    }

    /// Gets everything the screen and the notification show.
    pub fn snapshot(&self, now: i64) -> Snapshot {
        let mut devices = Vec::new();
        devices.push(DeviceView {
            id: self.cfg.id.clone(),
            name: self.cfg.name.clone(),
            is_me: true,
            presence: Presence::Together,
            route: String::new(),
            routes: vec![],
            last_heard: 0,
            heard_directly: 0,
            sync_off: !self.sync_on,
            rings: self
                .rings
                .iter()
                .map(|r| RingView {
                    kind: r.kind,
                    label: r.label.clone(),
                    started: r.started,
                })
                .collect(),
            same_name: false,
            build: self.updates.own,
        });
        let mut others: Vec<DeviceView> = self
            .peers
            .iter()
            .filter(|(id, p)| !self.is_blocked(id) && !p.name.is_empty())
            .map(|(id, p)| self.view(now, id, p))
            .collect();
        others.sort_by(|a, b| (rank(a.presence), &a.name).cmp(&(rank(b.presence), &b.name)));
        devices.extend(others);
        let names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
        for d in devices.iter_mut() {
            d.same_name = names.iter().filter(|n| **n == d.name).count() > 1;
        }
        let ringing = !self.rings.is_empty()
            || devices
                .iter()
                .any(|d| !d.is_me && d.presence == Presence::Together && !d.rings.is_empty());
        let mut blocked: Vec<BlockedView> = self
            .blocked
            .values()
            .filter(|e| e.on)
            .map(|e| BlockedView {
                id: e.id.clone(),
                name: e.n.clone(),
                at: e.s.0,
                by: e.by.clone(),
            })
            .collect();
        blocked.sort_by_key(|b| std::cmp::Reverse(b.at));
        let sharing = self.sharing(now);
        let (update, update_from) = self.update_offered();
        Snapshot {
            group: self.group.clone(),
            me: self.cfg.id.clone(),
            sync_on: self.sync_on,
            devices,
            banners: self.banners.iter().map(|b| b.text.clone()).collect(),
            blocked,
            blocked_notice: self.blocked_notice.clone(),
            ringing,
            pinged: self.pinged,
            items: self.item_views(now, &sharing),
            timers: self.timer_views(now, &sharing),
            unreached: self.unreached(),
            update,
            update_from,
            updating: self.updates.updating(),
        }
    }

    /// Gets the build the screen offers to install, and the name of the link host that gives
    /// it: the newest a link host gives, as last heard, if newer than this device's own; 0 and
    /// no name if none.
    fn update_offered(&self) -> (u32, String) {
        if self.cfg.link_host {
            return (0, String::new());
        }
        self.peers
            .iter()
            .filter(|(id, p)| p.link_host && !self.is_blocked(id))
            .max_by_key(|(_, p)| p.build)
            .filter(|(_, p)| p.build > self.updates.own)
            .map_or((0, String::new()), |(_, p)| (p.build, p.name.clone()))
    }

    /// Gets the link hosts this device has had no link to for [`LINK_GRACE_MS`] or more, while
    /// it is at home.
    fn unreached(&self) -> Vec<UnreachedView> {
        // At home: together with a device of the group, or with the link host itself as of its
        // latest message. Away, being out of a link host's reach is expected, and says nothing.
        let home = self.peers.values().any(|p| p.here);
        if !home || self.group.is_empty() {
            return vec![];
        }
        self.peers
            .iter()
            .filter(|(_, p)| p.unlinked_shown)
            .filter_map(|(id, p)| {
                Some(UnreachedView {
                    id: id.clone(),
                    name: p.name.clone(),
                    since: p.unlinked?,
                })
            })
            .collect()
    }

    /// Gets the group's armed alarms as shown, soonest first.
    ///
    /// * `sharing` - The devices sharing with this one, from [`Node::sharing`].
    fn item_views(&self, now: i64, sharing: &BTreeSet<String>) -> Vec<ItemView> {
        let mut views: Vec<ItemView> = self
            .book
            .items
            .values()
            .filter(|it| it.active())
            .filter_map(|it| {
                let next = it.next_ring(now, &self.zone).unwrap_or(0);
                if it.dy == items::ONCE && next == 0 {
                    // A one-time alarm that has rung is done.
                    return None;
                }
                let mine = it.o == self.cfg.id;
                let held = self.book.held.contains_key(&it.id);
                // Copies are made for the next time the clock reads the alarm's time only.
                let later = (next != 0 && next != self.zone.next_hm(now, it.h, it.mi))
                    .then(|| self.zone.at(self.zone.day(next) - 1, it.h, it.mi));
                Some(ItemView {
                    id: it.id.clone(),
                    label: it.l.clone(),
                    hour: it.h,
                    minutes: it.mi,
                    days: it.dy,
                    next,
                    origin: self.origin_name(&it.o),
                    mine,
                    holders: self.holders(sharing, &it.o, &it.s, &it.id, held, later),
                    snooze: it.z,
                })
            })
            .collect();
        views.sort_by_key(|v| (v.next == 0, v.next, v.hour, v.minutes));
        views
    }

    /// Gets the group's timers that have yet to ring, as shown: soonest first, paused ones last.
    ///
    /// * `sharing` - The devices sharing with this one, from [`Node::sharing`].
    fn timer_views(&self, now: i64, sharing: &BTreeSet<String>) -> Vec<TimerView> {
        let mut views: Vec<TimerView> = self
            .timers
            .timers
            .values()
            .filter(|t| t.live(now))
            .map(|t| TimerView {
                id: t.id.clone(),
                label: t.l.clone(),
                length: t.n,
                end: t.e,
                left: t.p,
                origin: self.origin_name(&t.o),
                mine: t.o == self.cfg.id,
                holders: self.holders(
                    sharing,
                    &t.o,
                    &t.s,
                    &timer_key(&t.id),
                    self.timers.holds(&t.id, now),
                    None,
                ),
            })
            .collect();
        views.sort_by_key(|v| (v.end == 0, v.end, v.left));
        views
    }

    /// Gets the name of the device something belongs to, as shown.
    fn origin_name(&self, o: &str) -> String {
        if o == self.cfg.id {
            self.cfg.name.clone()
        } else {
            self.name_of(o)
        }
    }

    /// Gets the alarm with this key, armed or not, if the group has it.
    pub fn alarm(&self, id: &str) -> Option<&Item> {
        self.book.items.get(id).filter(|it| !it.rm)
    }

    /// Gets the timer with this key, if the group has it and it hasn't ended.
    pub fn timer(&self, id: &str) -> Option<&Timer> {
        self.timers.timers.get(id).filter(|t| !t.rm)
    }

    /// Gets the devices other than this one whose Clock holds an alarm, as each last said, and
    /// its own device while it is armed there: those that answer a change that takes it off
    /// them, which the `alarm-sync` command waits for after disarming or deleting it.
    pub fn holders_of(&self, id: &str) -> Vec<String> {
        let Some(it) = self.book.items.get(id) else {
            return Vec::new();
        };
        let said = self.applied.get(id);
        self.peers
            .iter()
            .filter(|(dev, p)| !p.link_host && !self.is_blocked(dev) && **dev != self.cfg.id)
            .filter(|(dev, _)| {
                let on = said.and_then(|said| said.get(*dev)).is_some_and(|d| d.on);
                on || (**dev == it.o && it.active())
            })
            .map(|(dev, _)| dev.clone())
            .collect()
    }

    /// Gets what each of `devices` has done with an alarm since its latest change, as it last
    /// said, by name, in the order of their names; a device not known here is left out.
    pub fn letting_go(&self, id: &str, devices: &[String]) -> Vec<(String, LetGo)> {
        let Some(it) = self.book.items.get(id) else {
            return Vec::new();
        };
        let said = self.applied.get(id);
        let mut out: Vec<(String, LetGo)> = devices
            .iter()
            .filter_map(|dev| {
                let p = self.peers.get(dev)?;
                let state = match said.and_then(|said| said.get(dev)) {
                    Some(d) if d.s >= it.s => match (d.on, d.goes) {
                        (false, _) => LetGo::Gone,
                        (true, Some(g)) => LetGo::Goes(g),
                        (true, None) if *dev == it.o => LetGo::Off,
                        (true, None) => LetGo::Holds,
                    },
                    _ => LetGo::Unconfirmed,
                };
                Some((p.name.clone(), state))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Gets the devices with Clock other than the origin, and whether each holds something the
    /// origin shares: an alarm or a timer.
    ///
    /// * `sharing` - The devices sharing with this one, from [`Node::sharing`].
    /// * `o` - The id of the device it belongs to.
    /// * `s` - Its stamp: a device's word counts only for this change or a later one.
    /// * `key` - The key the devices' words on it are kept under in `applied`.
    /// * `held` - True if this device's Clock holds it; false otherwise.
    /// * `later` - For an alarm whose copies are due later, when they are made; None otherwise.
    fn holders(
        &self,
        sharing: &BTreeSet<String>,
        o: &str,
        s: &Stamp,
        key: &str,
        held: bool,
        later: Option<i64>,
    ) -> Vec<HolderView> {
        let syncing = self.sync_on && self.blocked_notice.is_none();
        let mine = o == self.cfg.id;
        let with_origin = |id: &str, p: Option<&Peer>| -> bool {
            if id == o {
                // The origin holds its own wherever it is.
                true
            } else if mine {
                sharing.contains(id) && syncing
            } else if id == self.cfg.id {
                sharing.contains(o) && syncing
            } else {
                // Whether another device shares the origin's items isn't known here; only that
                // it is together with this device, which is near enough.
                p.is_some_and(|p| !p.off) && sharing.contains(o)
            }
        };
        let said = self.applied.get(key);
        // The origin is listed once it says what its Clock holds, or while it has yet to apply
        // a change made elsewhere (an alarm made on kaylee for it, say): its own changes are in
        // its Clock already.
        let origin_listed = |id: &str| said.is_some_and(|d| d.contains_key(id)) || s.2 != o;
        let mut holders: Vec<HolderView> = self
            .peers
            .iter()
            .filter(|(id, p)| {
                !p.link_host && !self.is_blocked(id) && (*id != o || origin_listed(id))
            })
            .map(|(id, p)| {
                let holding = match said.and_then(|d| d.get(id)) {
                    _ if !with_origin(id, Some(p)) => Holding::NotShared,
                    _ if let Some(from) = later
                        && id != o =>
                    {
                        Holding::Later { from }
                    }
                    Some(said) if said.s >= *s || !said.on => {
                        if said.on {
                            Holding::Holds
                        } else {
                            Holding::Not { why: said.why }
                        }
                    }
                    _ => Holding::Unconfirmed,
                };
                HolderView {
                    name: p.name.clone(),
                    holding,
                }
            })
            .collect();
        if !mine && self.cfg.clock {
            let holding = if held {
                Holding::Holds
            } else if !with_origin(&self.cfg.id, None) {
                Holding::NotShared
            } else if let Some(from) = later {
                Holding::Later { from }
            } else {
                Holding::Not { why: None }
            };
            holders.insert(
                0,
                HolderView {
                    name: self.cfg.name.clone(),
                    holding,
                },
            );
        }
        holders
    }

    /// Gets one device as shown.
    fn view(&self, now: i64, id: &str, p: &Peer) -> DeviceView {
        let mut routes: Vec<RouteView> = p
            .routes
            .iter()
            .map(|(r, t)| RouteView {
                route: r.clone(),
                last: *t,
            })
            .collect();
        routes.sort_by_key(|r| route_rank(&r.route));
        let route = if p.heard > 0 {
            p.route.clone()
        } else if p.told > 0 {
            format!("via {}", self.name_of(&p.told_by))
        } else {
            String::new()
        };
        DeviceView {
            id: id.to_string(),
            name: p.name.clone(),
            is_me: false,
            presence: self.presence_of(now, p),
            route,
            routes,
            last_heard: p.last_heard(),
            heard_directly: p.direct,
            sync_off: p.off,
            rings: p
                .rings
                .iter()
                .map(|r| RingView {
                    kind: r.k,
                    label: r.l.clone(),
                    started: r.s,
                })
                .collect(),
            same_name: false,
            build: p.build,
        }
    }

    /// Gets a message from this node with the next sequence number.
    fn msg(&mut self, body: Body, local: bool) -> Msg {
        self.seq += 1;
        self.envelope(body, local)
    }

    /// Gets a message from this node with the current sequence number. Every message but a
    /// report or an item carries this node's addresses: a report goes only to whoever linked or
    /// joined, and an item needs the room for its label.
    fn envelope(&self, body: Body, local: bool) -> Msg {
        let a = if matches!(body, Body::Peer(_) | Body::Item(_)) {
            vec![]
        } else {
            self.addrs.clone()
        };
        Msg {
            v: msg::VERSION,
            g: self.key.clone(),
            from: self.cfg.id.clone(),
            seq: self.seq,
            local,
            a,
            rl: None,
            body,
        }
    }

    /// Sends a message on the links given that carry the group ([`Link::carries`]), or on the
    /// one link named whatever it carries, and to those of the addresses given that this device
    /// can reach from where it is ([`Node::reachable`]). No link to a device or link host in
    /// another group carries it.
    fn send(&mut self, m: Msg, to: Route) {
        if self.group.is_empty() {
            return;
        }
        let carrying = |end: Option<&str>| -> Vec<u64> {
            self.links
                .iter()
                .filter(|(_, l)| {
                    l.carries(&self.key) && end.is_none_or(|e| l.end.as_deref() == Some(e))
                })
                .map(|(c, _)| *c)
                .collect()
        };
        let links = match &to.links {
            Links::None => vec![],
            Links::All => carrying(None),
            Links::Peer(id) => carrying(Some(id)),
            Links::Conn(c) => vec![*c],
            Links::Except(ids) => self
                .links
                .iter()
                .filter(|(_, l)| {
                    l.carries(&self.key) && !l.end.as_ref().is_some_and(|e| ids.contains(e))
                })
                .map(|(c, _)| *c)
                .collect(),
        };
        let addrs = to.addrs.into_iter().filter(|a| self.reachable(a)).collect();
        self.out.push(Action::Send {
            bytes: msg::encode(&m),
            to: Dest {
                broadcast: to.broadcast,
                not_onto: to.not_onto,
                addrs,
                links,
            },
        });
    }

    fn flood(&mut self, m: Msg) {
        self.remember(&m.from.clone(), m.seq);
        let to = self.dest_all();
        self.send(m, to);
    }

    /// Passes a message on to every route but its maker's addresses, marked as passed on by
    /// this node. Every message passed on goes by broadcast, so a copy that came by UDP from a
    /// LAN reached that LAN's devices already: it isn't broadcast there again.
    ///
    /// * `m` - The message.
    /// * `via` - How this copy arrived.
    fn relay(&mut self, m: &Msg, via: Via) {
        let mut copy = m.clone();
        copy.a.clear();
        copy.rl = Some(self.cfg.id.clone());
        // Not back, by unicast or link, to a device that has it: its maker, or the device that
        // passed it here. A broadcast still reaches them.
        let has: Vec<String> = std::iter::once(m.from.clone())
            .chain(m.rl.clone())
            .collect();
        let theirs: Vec<String> = has
            .iter()
            .filter_map(|id| self.peers.get(id))
            .flat_map(|p| p.addrs.iter().cloned())
            .chain(m.a.iter().cloned())
            .collect();
        let mut to = self.dest_all();
        to.addrs.retain(|a| !theirs.contains(a));
        to.links = Links::Except(has);
        if let Via::Udp(ip) = via {
            to.not_onto = Some(ip);
        }
        self.send(copy, to);
    }

    fn dest_all(&self) -> Route {
        Route {
            broadcast: true,
            not_onto: None,
            addrs: self.all_addrs(),
            links: Links::All,
        }
    }

    fn dest_peer(&self, id: &str) -> Route {
        let addrs = self
            .peers
            .get(id)
            .map(|p| p.addrs.clone())
            .unwrap_or_default();
        Route {
            broadcast: false,
            not_onto: None,
            addrs,
            links: Links::Peer(id.to_string()),
        }
    }

    fn all_addrs(&self) -> Vec<String> {
        let mut a: Vec<String> = self
            .peers
            .iter()
            .filter(|(id, _)| !self.is_blocked(id))
            .flat_map(|(_, p)| p.addrs.iter().cloned())
            .filter(|a| !self.addrs.contains(a))
            .collect();
        a.sort();
        a.dedup();
        a
    }

    /// Records a message id and returns true if it is new; false for a repeat.
    fn remember(&mut self, from: &str, seq: u64) -> bool {
        let k = (from.to_string(), seq);
        if !self.seen.insert(k.clone()) {
            return false;
        }
        self.seen_order.push_back(k);
        if self.seen_order.len() > SEEN_KEEP
            && let Some(old) = self.seen_order.pop_front()
        {
            self.seen.remove(&old);
        }
        true
    }

    fn log(&mut self, line: String) {
        self.out.push(Action::Log(line));
    }

    /// Gets the link hosts (kaylee) a device may fetch the app from now: those linked, or
    /// heard within [`update::HEARD_LATELY_MS`], as others are unlikely to answer.
    fn sources(&self, now: i64) -> Vec<Source> {
        self.peers
            .iter()
            .filter(|(id, p)| p.link_host && p.build > 0 && !self.is_blocked(id))
            .filter(|(id, p)| now - p.last_heard() < update::HEARD_LATELY_MS || self.linked(id))
            .map(|(id, p)| {
                // Addresses on a network this node is on first; a tunnel's after.
                let (mut addrs, other): (Vec<String>, Vec<String>) =
                    p.addrs.iter().cloned().partition(|a| {
                        a.parse::<IpAddr>()
                            .is_ok_and(|ip| self.nets.iter().any(|n| n.shares(ip)))
                    });
                addrs.extend(other);
                Source {
                    id: id.clone(),
                    build: p.build,
                    addrs,
                }
            })
            .collect()
    }

    /// Carries out an update the owner asked for: fetches the build the screen offers, then
    /// installs it once it is safe to. Only a device updates: kaylee's builds are put in its
    /// folder.
    fn update_app(&mut self, now: i64) {
        if self.cfg.link_host {
            return;
        }
        let (target, _) = self.update_offered();
        let sources = self.sources(now);
        if let Some(f) = self.updates.next_fetch(now, target, &sources) {
            self.log(format!(
                "fetching build {} from {}, built {}",
                f.build,
                self.name_of(&f.from),
                update::built(f.build)
            ));
            self.out.push(Action::Fetch {
                build: f.build,
                from: f.from,
                addrs: f.addrs,
            });
        }
        // Worked out only while an update waits on it: it looks at every alarm's next ring.
        let quiet = self.updates.updating() && self.quiet(now);
        if let Some((build, path)) = self.updates.install_now(now, quiet, target) {
            self.log(format!("installing build {build}"));
            self.out.push(Action::Install { build, path });
        }
    }

    /// Checks whether installing the app now is safe: nothing rings here, nothing is due to
    /// within [`update::INSTALL_QUIET_MS`], and Clock is neither on screen nor being asked
    /// something. Installing ends the app for a few seconds, in which it couldn't stop the
    /// others or see an edit in Clock.
    fn quiet(&self, now: i64) -> bool {
        if !self.rings.is_empty() || self.clock_open || self.clock_op.is_some() {
            return false;
        }
        let soon = now + update::INSTALL_QUIET_MS;
        // A ring due in the last 10 s counts too: Clock takes "Upcoming alarm" away as the
        // alarm fires, under half a second before the ring's own notification (LESSONS.md).
        let alarm_soon = self
            .book
            .items
            .values()
            .filter(|it| it.active())
            .filter_map(|it| it.next_ring(now - 10_000, &self.zone))
            .any(|at| at <= soon);
        let timer_soon = self
            .timers
            .timers
            .values()
            .filter(|t| t.live(now) && t.e > 0)
            .any(|t| t.e <= soon);
        !alarm_soon && !timer_soon
    }
}

/// Gets a duration in whole seconds, as messages carry it.
fn secs(ms: i64) -> u32 {
    (ms.max(0) / 1000).min(u32::MAX as i64) as u32
}

fn rank(p: Presence) -> u8 {
    match p {
        Presence::Together => 0,
        Presence::Apart => 1,
        Presence::NotHeard => 2,
    }
}

fn route_rank(r: &str) -> u8 {
    match r {
        "Wi-Fi" => 0,
        "Tailscale" => 1,
        _ => 2,
    }
}

/// Gets the name of the route a first-hand copy came by.
///
/// * `via` - How the copy arrived.
/// * `direct` - True if the copy proved its maker together with this device.
pub fn route_label(via: Via, direct: bool) -> String {
    match via {
        Via::Udp(ip) | Via::Link(_, ip) => match ip {
            _ if direct => "Wi-Fi".into(),
            IpAddr::V4(v4) if v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]) => {
                "Tailscale".into()
            }
            _ if matches!(via, Via::Link(..)) => "Wi-Fi".into(),
            // From a LAN address that isn't its maker's: through a subnet router.
            _ => "Tailscale".into(),
        },
    }
}

/// Gets the key a request's tries are counted under: what it is for, and the request. A timer's
/// start goes by its label alone, as its seconds shrink while the timer runs: tried again, it
/// is the same start.
fn job_key(job: &Job) -> String {
    match job.req() {
        ClockRequest::StartTimer { label, .. } => {
            format!("{}:StartTimer {label:?}", job.subject())
        }
        req => format!("{}:{req:?}", job.subject()),
    }
}
