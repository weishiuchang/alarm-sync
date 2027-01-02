//! The wire format: small JSON messages, the same on every route.
//!
//! Each message stays within [`MAX_BYTES`], so that it fits one UDP datagram on every route. A
//! first-hand copy carries its maker's addresses (`a`), but for a report or an item; a copy
//! passed on carries, instead, the id of the device that passed it on (`rl`). Illustrative, a
//! stop as the Tab sends it in the group "Home Alarms", whose key is that of "home alarms":
//!
//! ```text
//! {"v":1,"g":"7df083fe","from":"tb9x2m","seq":1798367356715001,"a":["192.168.0.13"],"k":"stop","by":"tb9x2m","at":1798367356715}
//! ```

use serde::{Deserialize, Serialize};

use crate::items::Item;
use crate::timers::Timer;

/// The protocol version every message carries.
pub const VERSION: u8 = 1;

/// The largest encoded message, in bytes: one UDP datagram that no route splits. Tailscale's
/// tunnel is the narrowest, with 1280-byte packets, 28 bytes of them IP and UDP headers.
pub const MAX_BYTES: usize = 1200;

/// The longest device name, in characters. Longer names are cut by [`name`].
pub const MAX_NAME: usize = 64;

/// The longest group name, in characters. Longer names are cut. A group's name never travels:
/// messages carry its key ([`group_key`]).
pub const MAX_GROUP: usize = 32;

/// The longest label of an alarm, a timer or a ring, in characters. Longer labels are cut by
/// [`label`]; a ring's are cut more when many rings at once would not fit one message otherwise.
pub const MAX_LABEL: usize = 100;

/// The most addresses a message lists for one device.
pub const MAX_ADDRS: usize = 3;

/// One message: who made it, in which group, and what it says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Msg {
    /// The protocol version, [`VERSION`].
    pub v: u8,
    /// The group's key, [`group_key`] of its name. Messages for another group are ignored.
    pub g: String,
    /// The id of the device that made the message.
    pub from: String,
    /// The maker's sequence number. With `from`, it identifies the message for deduplication.
    pub seq: u64,
    /// True if receivers must not pass the message on; false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local: bool,
    /// The maker's addresses when it sent this copy, on a first-hand copy; empty on a copy
    /// passed on, and where the receiver needs none: kaylee's list entries, and kaylee's hellos
    /// on a link. A copy that arrives from one of them, on a network the receiver is on,
    /// proves the two are together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub a: Vec<String>,
    /// The id of the device that passed this copy on, or `None` on a first-hand copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rl: Option<String>,
    /// What the message says.
    #[serde(flatten)]
    pub body: Body,
}

/// The kinds of message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Body {
    /// A sender announcing itself: as it joins the group (passed on), as it pings (passed on), in
    /// answer to a ping, and when a link opens (never passed on).
    Hello(Hello),
    /// What the sender knows about another device: kaylee's list of the group. Never passed on.
    Peer(PeerInfo),
    /// Everything ringing on the sender now; an empty list when it goes quiet.
    Ringing {
        /// The rings.
        r: Vec<Ring>,
    },
    /// A stop: silence every ring that started no later than 2 s after `at`.
    Stop {
        /// The device the stop was made on.
        by: String,
        /// When it was made, in milliseconds since 1970 by that device's clock.
        at: i64,
        /// The one device the stop is aimed at, if any. Without it, the stop is for every device
        /// together with `by`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// One entry of the group's block list. A blocked device that keeps saying hello is sent its
    /// own entry, so it learns that the group blocked it.
    Block(BlockEntry),
    /// The sender is leaving the group.
    Leave {},
    /// A person forgot a device: every device drops it, and takes over the alarms of its that it
    /// holds as its own. The device itself, if it is still about, says hello again.
    Forget {
        /// The device's id.
        id: String,
    },
    /// One shared alarm as it is now: sent on each change, and when catching up. It carries no
    /// addresses, to leave room for its label.
    Item(Item),
    /// One shared timer as it is now: sent on each change, and when catching up. Like an item,
    /// it carries no addresses.
    Timer(Timer),
    /// What the sender's Clock holds for an item or timer, once a request for it took effect or
    /// failed, or once it hears of a change that takes an alarm off it that it can't make yet:
    /// for the device that made the item's latest change, and kaylee.
    Applied {
        /// The item's id.
        id: String,
        /// The item's stamp the sender acted on.
        s: Stamp,
        /// True if the sender's Clock holds the item now; false otherwise.
        #[serde(default, skip_serializing_if = "is_false")]
        on: bool,
        /// Why it couldn't, if it couldn't.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<Why>,
        /// True if `id` names a timer; false for an alarm.
        #[serde(default, skip_serializing_if = "is_false")]
        tm: bool,
        /// When the sender's Clock still has the alarm armed though it should no longer ring
        /// there, when it lets go of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goes: Option<Goes>,
    },
}

/// The contents of a hello. The sender's addresses are the message's own, [`Msg::a`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// The sender's name, for example "Pixel 7 Pro".
    pub n: String,
    /// True if the sender's syncing is off; false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub off: bool,
    /// True if devices should keep a TCP link open to the sender, and if it keeps the group's
    /// list (kaylee); false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub l: bool,
    /// How many rings the sender has now. A zero clears rings left from a lost message.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub r: u8,
    /// True if the sender asks every device that gets this hello to answer it, as PING does;
    /// false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub q: bool,
    /// True if the sender is joining the group; false otherwise. Every device that gets it
    /// answers, and kaylee adds the group's list.
    #[serde(default, skip_serializing_if = "is_false")]
    pub j: bool,
    /// Whether this hello answers an ask, and how the ask arrived: `Some(true)` if it reached
    /// the sender directly, which proves the two are together; `Some(false)` if it came another
    /// way, which shows they are apart; `None` if this hello answers no ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<bool>,
    /// A digest of the sender's shared state.
    pub d: String,
    /// A build of the Android app, as its version code (minutes since 1970 when built): the one
    /// a device runs; from kaylee, the newest it keeps, which every device may fetch; 0 if none.
    /// See [`crate::update`].
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub u: u32,
}

/// What a sender knows about another device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeerInfo {
    /// The device's id.
    pub id: String,
    /// The device's name.
    pub n: String,
    /// Seconds since the sender last heard from the device.
    pub age: u32,
    /// Seconds since the sender last heard the device directly, if it ever did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<u32>,
    /// True if the sender ranks the device as together with it, as `Presence::Together`
    /// describes; false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub t: bool,
    /// True if the device's syncing is off; false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub off: bool,
    /// True if devices should keep a TCP link open to the device; false otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub l: bool,
    /// The device's addresses. Not `a`, which is the message's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pa: Vec<String>,
}

/// Whether a ring is an alarm or a timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum RingKind {
    /// An alarm.
    #[serde(rename = "a")]
    Alarm,
    /// A timer.
    #[serde(rename = "t")]
    Timer,
}

/// One ring on one device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ring {
    /// Whether it is an alarm or a timer.
    pub k: RingKind,
    /// Its label, cut by [`label`], and more if many rings at once need the room.
    pub l: String,
    /// When it started, in milliseconds since 1970 by the ringing device's clock.
    pub s: i64,
}

/// A hybrid logical clock stamp: wall time in milliseconds, a counter, and the device that made
/// it. Stamps sort by time, then counter, then device.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Stamp(pub i64, pub u32, pub String);

/// One entry of the block list. An unblocked device keeps its entry, with `on` false, so that
/// the unblock wins over the older block wherever the two meet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockEntry {
    /// The blocked device's id.
    pub id: String,
    /// The blocked device's name.
    pub n: String,
    /// True while the device is blocked; false once unblocked.
    pub on: bool,
    /// When the entry was last changed.
    pub s: Stamp,
    /// The name of the device that last changed it.
    pub by: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// Gets the key that stands for a group's name in every message: eight hex digits of an FNV-1a
/// hash of the name in lower case, so that "Home Alarms" and "home alarms" are one group. Two
/// names share a key once in four billion.
///
/// * `name` - The group's name.
pub fn group_key(name: &str) -> String {
    format!("{:08x}", fnv32(name.to_lowercase().as_bytes()))
}

/// Checks whether two group names name the same group: whether they differ at most in case.
///
/// * `a`, `b` - The two names.
pub fn same_group(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The letters and digits of device ids: no `l`, `o`, `0` or `1`, which read alike.
pub const ID_ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

/// Gets a device's id from a value that stays with the app on that device, Android's
/// `ANDROID_ID`: six of [`ID_ALPHABET`], from a hash of the value, so that a reinstalled app
/// comes back as the device it was. Two devices share an id once in a billion.
///
/// ```
/// assert_eq!(alarm_sync_core::msg::device_id("8f2c4a1b9d3e5f60"), "fqrj2u");
/// ```
///
/// * `seed` - The value: on Android, `ANDROID_ID`, which is unique to the app's signing key,
///   the user and the device, and kept when the app is reinstalled.
pub fn device_id(seed: &str) -> String {
    let h = fnv32(format!("alarm-sync device {seed}").as_bytes());
    (0..6)
        .map(|i| ID_ALPHABET[(h >> (5 * i) & 31) as usize] as char)
        .collect()
}

/// Gets a 64-bit FNV-1a hash.
///
/// * `b` - The bytes.
pub fn fnv64(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b {
        h ^= *x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Gets a 32-bit FNV-1a hash, folded from the 64-bit one.
///
/// * `b` - The bytes.
pub fn fnv32(b: &[u8]) -> u32 {
    let h = fnv64(b);
    (h ^ (h >> 32)) as u32
}

/// Gets an alarm's or timer's name as its key knows it: as [`label`] cuts it, trimmed, in lower
/// case. Empty for a label of nothing but spaces, which is no name.
///
/// * `label` - The label, as typed or as Clock shows it.
pub fn name_of(label: &str) -> String {
    self::label(label).trim().to_lowercase()
}

/// Gets the part of an alarm's or timer's key that its name gives: 16 hex digits of a hash of
/// [`name_of`] the label, so that a name in any capitals gives the same key and a message stays
/// small whatever the name. Empty for no name.
///
/// * `label` - The label, as typed or as Clock shows it.
pub fn name_key(label: &str) -> String {
    let n = name_of(label);
    if n.is_empty() {
        String::new()
    } else {
        format!("{:016x}", fnv64(n.as_bytes()))
    }
}

/// When a device lets go of an alarm its Clock still has armed, though it should no longer ring
/// there: deleted, disarmed, or no longer shared with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Goes {
    /// Before its ring at this time, in milliseconds since 1970: once Clock shows it as upcoming
    /// ([`crate::items::UPCOMING_MS`] before), or [`crate::items::LAST_RESORT_MS`] before at the
    /// latest, or as soon as Clock is opened there.
    Before(i64),
    /// Once Clock is opened there: no request can reach it while Clock is closed.
    Open,
}

/// Why a device's Clock couldn't hold an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// Clock didn't take the request, three times.
    NoAnswer,
}

/// Cuts a string to at most `n` characters.
///
/// * `s` - The string.
/// * `n` - The most characters kept.
pub fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Gets a string's first `n` characters, control characters left out. Names and labels are cut
/// this way on every device, so that each holds the same text.
///
/// * `s` - The string.
/// * `n` - The most characters kept.
pub fn text(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// Gets a device's name as messages carry it: [`text`] cut to [`MAX_NAME`] characters.
///
/// * `s` - The name, as typed.
pub fn name(s: &str) -> String {
    text(s, MAX_NAME)
}

/// Gets an alarm's or timer's label as messages carry it: [`text`] cut to [`MAX_LABEL`]
/// characters. A label in Clock is matched to an item's by this cut, so it is the same
/// everywhere.
///
/// * `s` - The label, as typed or as Clock shows it.
pub fn label(s: &str) -> String {
    text(s, MAX_LABEL)
}

/// Gets a group's name as every device keeps it: trimmed, cut to [`MAX_GROUP`] characters, and
/// trimmed again, so that the same typed name gives the same group however often it is passed
/// on. Empty if there is nothing but spaces.
///
/// * `s` - The name, as typed or heard.
pub fn group_name(s: &str) -> String {
    cut(s.trim(), MAX_GROUP).trim_end().to_string()
}

/// Gets the length of a message's JSON, which may be over [`MAX_BYTES`]: for fitting a message
/// to the limit before encoding it.
pub fn encoded_len(m: &Msg) -> usize {
    serde_json::to_vec(m)
        .expect("messages always serialize")
        .len()
}

/// Encodes a message as JSON and returns the bytes.
///
/// Debug builds panic when the message is over [`MAX_BYTES`]: callers keep names, labels and
/// address lists within the limits above, so that would be a bug.
pub fn encode(m: &Msg) -> Vec<u8> {
    let b = serde_json::to_vec(m).expect("messages always serialize");
    debug_assert!(
        b.len() <= MAX_BYTES,
        "message over {MAX_BYTES} bytes: {}",
        String::from_utf8_lossy(&b)
    );
    b
}

/// Decodes a message and returns it, or `None` if the bytes aren't a message this version reads.
///
/// * `b` - The bytes: one datagram, or one line of a link.
pub fn decode(b: &[u8]) -> Option<Msg> {
    let m: Msg = serde_json::from_slice(b).ok()?;
    (m.v == VERSION).then_some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(body: Body) -> Msg {
        Msg {
            v: VERSION,
            g: group_key(&"x".repeat(MAX_GROUP)),
            from: "p7k2ab".into(),
            seq: 1_798_367_356_715_001,
            local: false,
            a: vec![
                "192.168.100.200".to_string(),
                "100.122.185.160".into(),
                "172.31.255.255".into(),
            ],
            rl: None,
            body,
        }
    }

    /// Gets the same message as a device passes it on: without addresses, with its own id.
    fn passed_on(mut m: Msg) -> Msg {
        m.a.clear();
        m.rl = Some("k3c9xy".into());
        m
    }

    #[test]
    fn every_kind_round_trips_first_hand_and_passed_on() {
        let addrs = vec!["192.168.0.13".to_string()];
        let bodies = [
            Body::Hello(Hello {
                n: "Tab S9".into(),
                off: true,
                l: true,
                r: 2,
                q: true,
                j: true,
                h: Some(false),
                d: "0123abcd".into(),
                u: 29_974_060,
            }),
            Body::Peer(PeerInfo {
                id: "tb9x2m".into(),
                n: "Tab S9".into(),
                age: 7,
                dir: Some(9),
                t: true,
                off: true,
                l: true,
                pa: addrs.clone(),
            }),
            Body::Ringing {
                r: vec![Ring {
                    k: RingKind::Timer,
                    l: "Bins".into(),
                    s: 1_798_367_356_715,
                }],
            },
            Body::Stop {
                by: "p7k2ab".into(),
                at: 1_798_367_356_715,
                to: Some("tb9x2m".into()),
            },
            Body::Block(BlockEntry {
                id: "q2x8ab".into(),
                n: "Old Tab".into(),
                on: true,
                s: Stamp(1_798_367_356_715, 3, "p7k2ab".into()),
                by: "Pixel 7 Pro".into(),
            }),
            Body::Leave {},
            Body::Item(Item {
                id: "n2f1a46d2713ec102".into(),
                o: "p7k2ab".into(),
                h: 6,
                mi: 45,
                dy: 31,
                nx: 29_972_789,
                sk: 29_972_790,
                pz: Some(crate::items::Pause(20_814, 20_815)),
                l: "Wake up".into(),
                on: true,
                rm: false,
                z: false,
                of: String::new(),
                s: Stamp(1_798_367_356_715, 2, "tb9x2m".into()),
            }),
            Body::Timer(Timer {
                id: "l600".into(),
                o: "p7k2ab".into(),
                l: String::new(),
                n: 600,
                e: 1_798_367_956_715,
                p: 0,
                rm: false,
                d: false,
                s: Stamp(1_798_367_356_715, 2, "tb9x2m".into()),
            }),
            Body::Applied {
                id: "t06:45".into(),
                s: Stamp(1_798_367_356_715, 2, "tb9x2m".into()),
                on: true,
                why: Some(Why::NoAnswer),
                tm: true,
                goes: None,
            },
            Body::Applied {
                id: "t06:45".into(),
                s: Stamp(1_798_367_356_715, 3, "tb9x2m".into()),
                on: true,
                why: None,
                tm: false,
                goes: Some(Goes::Before(1_798_566_300_000)),
            },
            Body::Applied {
                id: "t06:45".into(),
                s: Stamp(1_798_367_356_715, 4, "tb9x2m".into()),
                on: true,
                why: None,
                tm: false,
                goes: Some(Goes::Open),
            },
            Body::Forget {
                id: "5pix9x".into(),
            },
        ];
        for body in bodies {
            // The message's own addresses differ from any in its body, so a field that two of
            // them shared in the JSON would show.
            let m = Msg {
                a: vec!["10.0.0.1".into()],
                ..msg(body)
            };
            assert_eq!(decode(&encode(&m)), Some(m.clone()));
            let p = passed_on(m);
            assert_eq!(decode(&encode(&p)), Some(p));
        }
    }

    #[test]
    fn a_group_name_is_the_same_however_often_it_is_passed_on() {
        let typed = format!("{} b", "a".repeat(MAX_GROUP - 1));
        let once = group_name(&typed);
        assert_eq!(once, "a".repeat(MAX_GROUP - 1), "a trailing space was kept");
        assert_eq!(group_name(&once), once);
        assert_eq!(group_name("  Home Alarms "), "Home Alarms");
        assert_eq!(group_name("   "), "");
        assert_eq!(
            group_name(&"é".repeat(MAX_GROUP + 1)),
            "é".repeat(MAX_GROUP)
        );
    }

    #[test]
    fn names_and_labels_keep_their_characters_whatever_they_are() {
        assert_eq!(name("Galaxy Tab S9"), "Galaxy Tab S9");
        let long = "Take the bins out before the lorry comes at seven";
        assert_eq!(label(long), long);
        assert_eq!(name(&"x".repeat(MAX_NAME + 1)), "x".repeat(MAX_NAME));
        // An emoji counts as one character, as a letter does, though it takes four bytes.
        assert_eq!(name(&"😀".repeat(MAX_NAME + 1)), "😀".repeat(MAX_NAME));
        assert_eq!(label(&"⏰".repeat(MAX_LABEL + 1)), "⏰".repeat(MAX_LABEL));
        assert_eq!(name("Tab\u{7}\nS9"), "TabS9");
        for t in worst_texts() {
            let n = name(&t);
            assert_eq!(name(&n), n, "cutting again changed {n:?}");
            let l = label(&t);
            assert_eq!(label(&l), l, "cutting again changed {l:?}");
        }
    }

    /// Text that takes the most bytes of JSON for its characters, or for its bytes, longer than
    /// any name or label.
    fn worst_texts() -> Vec<String> {
        ["x", "é", "⏰", "😀", "\"", "\\", "\u{1}", "é\"⏰x"]
            .iter()
            .map(|c| c.repeat(MAX_LABEL + 1))
            .collect()
    }

    #[test]
    fn worst_cases_fit_one_datagram() {
        for t in worst_texts() {
            let name = name(&t);
            let l = label(&t);
            // Each kind of hello as kaylee sends it: a ping and a join for the group, an
            // answer to one device, and a link's hello, without addresses.
            let hello = |q: bool, j: bool, h: Option<bool>, link: bool| Msg {
                local: h.is_some() || link,
                a: if link { vec![] } else { msg(Body::Leave {}).a },
                ..msg(Body::Hello(Hello {
                    n: name.clone(),
                    off: true,
                    l: true,
                    r: 3,
                    q,
                    j,
                    h,
                    d: "0123abcd".into(),
                    // The largest build: ten digits.
                    u: u32::MAX,
                }))
            };
            // A report goes only to the device that asked, so it carries no
            // addresses of its own.
            let peer = Msg {
                local: true,
                a: vec![],
                ..msg(Body::Peer(PeerInfo {
                    id: "tb9x2m".into(),
                    n: name.clone(),
                    age: u32::MAX,
                    dir: Some(u32::MAX),
                    t: true,
                    off: true,
                    l: true,
                    pa: msg(Body::Leave {}).a,
                }))
            };
            // Rings' labels are cut until the message fits, as the node's tests check; here,
            // the most that fit uncut.
            let ring = Ring {
                k: RingKind::Alarm,
                l: l.clone(),
                s: 1_798_367_356_715,
            };
            let ringing = msg(Body::Ringing {
                r: vec![ring.clone(), ring],
            });
            let block = msg(Body::Block(BlockEntry {
                id: "q2x8ab".into(),
                n: name.clone(),
                on: true,
                s: Stamp(1_798_367_356_715, 999, "p7k2ab".into()),
                by: name.clone(),
            }));
            let stop = msg(Body::Stop {
                by: "p7k2ab".into(),
                at: 1_798_367_356_715,
                to: Some("tb9x2m".into()),
            });
            // An item carries no addresses, to leave room for its label: the label must fit
            // whoever sends it, so it can't be cut to fit as a ring's is.
            let item = |local: bool| Msg {
                local,
                a: vec![],
                ..msg(Body::Item(Item {
                    id: crate::items::alarm_key(&l, 23, 59),
                    o: "p7k2ab".into(),
                    h: 23,
                    mi: 59,
                    // A repeating alarm, which has no one-time ring but may be skipped and
                    // paused.
                    dy: crate::items::EVERY_DAY,
                    nx: 0,
                    sk: 29_972_790,
                    pz: Some(crate::items::Pause(99_999, 99_999)),
                    l: l.clone(),
                    on: true,
                    rm: false,
                    z: false,
                    of: String::new(),
                    s: Stamp(1_798_367_356_715, 999, "tb9x2m".into()),
                }))
            };
            // A snooze is one-time: it has a ring, but nothing to skip or pause.
            let snooze = |local: bool| Msg {
                local,
                a: vec![],
                ..msg(Body::Item(Item {
                    id: crate::items::snooze_key(&crate::items::alarm_key(&l, 23, 59)),
                    o: "p7k2ab".into(),
                    h: 23,
                    mi: 59,
                    dy: crate::items::ONCE,
                    nx: 29_972_790,
                    sk: 0,
                    pz: None,
                    l: l.clone(),
                    on: false,
                    rm: true,
                    z: true,
                    of: crate::items::alarm_key(&l, 23, 59),
                    s: Stamp(1_798_367_356_715, 999, "tb9x2m".into()),
                }))
            };
            // A timer likewise; a paused one carries both its ends' fields at their widest.
            let timer = |local: bool| Msg {
                local,
                a: vec![],
                ..msg(Body::Timer(Timer {
                    id: crate::timers::timer_key(&l, 86_400),
                    o: "p7k2ab".into(),
                    l: l.clone(),
                    n: 86_400,
                    e: 1_798_367_956_715,
                    p: 86_400_000,
                    rm: true,
                    d: true,
                    s: Stamp(1_798_367_356_715, 999, "tb9x2m".into()),
                }))
            };
            let applied = msg(Body::Applied {
                id: crate::items::snooze_key(&crate::items::alarm_key(&l, 23, 59)),
                s: Stamp(1_798_367_356_715, 999, "tb9x2m".into()),
                on: true,
                why: Some(Why::NoAnswer),
                tm: true,
                goes: Some(Goes::Before(1_798_566_300_000)),
            });
            let any_route = [
                hello(true, false, None, false),
                hello(false, true, None, false),
                hello(false, false, Some(false), false),
                hello(false, false, None, true),
                peer,
                ringing,
                block,
                stop,
                item(false),
                item(true),
                snooze(false),
                snooze(true),
                timer(false),
                timer(true),
                applied,
            ];
            // A message for this route alone (`local`) is never passed on.
            for m in any_route.iter().cloned().chain(
                any_route
                    .iter()
                    .filter(|m| !m.local)
                    .cloned()
                    .map(passed_on),
            ) {
                let n = encode(&m).len();
                assert!(n <= MAX_BYTES, "{n} bytes: {m:?}");
            }
        }
    }

    #[test]
    fn device_ids_are_stable_short_and_differ_by_seed() {
        // Fixed: a device whose id changed would show twice in its group.
        let id = device_id("8f2c4a1b9d3e5f60");
        assert_eq!(id, "fqrj2u");
        assert_eq!(id.len(), 6);
        assert!(id.bytes().all(|b| ID_ALPHABET.contains(&b)), "{id}");
        assert_ne!(id, device_id("8f2c4a1b9d3e5f61"));
    }

    #[test]
    fn group_keys_are_short_stable_and_ignore_case() {
        // Fixed: devices with different keys for one name would be in different groups.
        assert_eq!(group_key("home alarms"), "7df083fe");
        assert_eq!(group_key("Home Alarms"), group_key("home alarms"));
        assert_eq!(group_key("ÉTÉ"), group_key("été"));
        assert_ne!(group_key("Home Alarms"), group_key("Home Alarm"));
        assert!(same_group("Home Alarms", "HOME alarms"));
        assert!(!same_group("Home Alarms", "Home Alarm"));
    }

    #[test]
    fn name_keys_are_stable_and_ignore_case_and_outer_spaces() {
        // Fixed: devices with different keys for one name would keep two alarms of that name.
        assert_eq!(name_key("Pills"), "2536d36620367223");
        assert_eq!(name_key(" PILLS "), name_key("pills"));
        assert_eq!(name_key("ÉTÉ"), name_key("été"));
        assert_ne!(name_key("Pills"), name_key("Pill"));
        assert_eq!(name_key(""), "");
        assert_eq!(name_key("   "), "");
        // Cut as a label is: the same 100 characters are the same name.
        let long = "a".repeat(MAX_LABEL);
        assert_eq!(name_key(&format!("{long}b")), name_key(&long));
    }

    #[test]
    fn ignores_other_versions_and_junk() {
        let mut m = msg(Body::Leave {});
        m.v = 2;
        assert_eq!(decode(&encode(&m)), None);
        assert_eq!(decode(b"PING pixel 1"), None);
    }
}
