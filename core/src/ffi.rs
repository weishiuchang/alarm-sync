//! What the Android app calls, through the UniFFI bindings (package `alarmsync.core`).
//!
//! ```kotlin
//! val core = SyncCore(id, "Pixel 7 Pro", savedJson, zone, App(29974060u, downloads), platform)
//! core.ringStarted(sbn.key, RingKind.ALARM, "Bins")
//! core.stopAll()
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use crate::apk::AppFiles;
use crate::items::{Card, PauseLine, Upcoming, Zone};
use crate::msg::{self, RingKind};
use crate::node::{Node, Saved, Snapshot, UpdateTap};
use crate::runtime::{Platform, Runtime, RuntimeConfig};
use crate::timers::SeenTimer;

/// Gets the longest group name, in characters, as every device and the `alarm-sync` command keep
/// it: longer names are cut.
#[uniffi::export]
pub fn group_max() -> u32 {
    msg::MAX_GROUP as u32
}

/// Gets this device's id from Android's `ANDROID_ID` for the app, as [`msg::device_id`] does.
///
/// * `android_id` - `Settings.Secure.ANDROID_ID`.
#[uniffi::export]
pub fn device_id(android_id: String) -> String {
    msg::device_id(&android_id)
}

/// The app's own build and the folder for its updates from kaylee.
#[derive(uniffi::Record)]
pub struct App {
    /// The build it runs: its version code.
    pub build: u32,
    /// The folder fetched builds go to before they are installed.
    pub downloads: String,
}

/// A device's node, running on every route the app gives it.
#[derive(uniffi::Object)]
pub struct SyncCore {
    rt: Runtime,
}

#[uniffi::export]
impl SyncCore {
    /// Creates the device's node and starts it.
    ///
    /// * `id` - The device's id, from [`device_id`].
    /// * `name` - The device's name, for example "Pixel 7 Pro".
    /// * `saved` - The JSON last given to [`Platform::save`], or empty on the first start.
    /// * `zone` - The local time zone, from Android's zone rules.
    /// * `app` - The app's own build and files.
    /// * `platform` - What the app does for the node.
    #[uniffi::constructor]
    pub fn new(
        id: String,
        name: String,
        saved: String,
        zone: Zone,
        app: App,
        platform: Arc<dyn Platform>,
    ) -> Arc<SyncCore> {
        let state: Saved = if saved.is_empty() {
            Saved::default()
        } else {
            serde_json::from_str(&saved).unwrap_or_else(|e| {
                platform.log(format!("saved state unreadable, starting afresh: {e}"));
                Saved::default()
            })
        };
        let mut cfg = RuntimeConfig::device(&id, &name, false);
        cfg.names_interfaces = true;
        cfg.watched = false;
        cfg.node.clock = true;
        cfg.app = Some(AppFiles::Device {
            build: app.build,
            downloads: PathBuf::from(app.downloads),
        });
        let rt = Runtime::start(cfg, state, platform);
        rt.call(move |n, now| n.set_zone(now, zone));
        Arc::new(SyncCore { rt })
    }

    /// Sets the local time zone again: called when the zone or the clock changes.
    ///
    /// * `zone` - The zone, from the device's time zone rules.
    pub fn set_zone(&self, zone: Zone) {
        self.rt.call(move |n, now| n.set_zone(now, zone));
    }

    /// Called by the accessibility service when Clock comes on screen unlocked, or leaves it.
    ///
    /// * `open` - True if Clock came on screen unlocked; false if it left.
    pub fn clock_shown(&self, open: bool) {
        self.rt.call(move |n, now| n.clock_shown(now, open));
    }

    /// Tells the node what Clock's screen shows, each time that changes while it is open.
    ///
    /// * `alarms` - True if it shows the alarm list.
    /// * `timers` - True if it shows timer cards.
    pub fn clock_view(&self, alarms: bool, timers: bool) {
        self.rt
            .call(move |n, now| n.clock_view(now, alarms, timers));
    }

    /// Called by the accessibility service with the alarm cards Clock's list shows, each time
    /// they change.
    ///
    /// * `cards` - The cards, in the list's order.
    pub fn clock_cards(&self, cards: Vec<Card>) {
        self.rt.call(move |n, now| n.clock_cards(now, &cards));
    }

    /// Called by the accessibility service when an alarm's editor opens in Clock.
    ///
    /// * `card` - The alarm, as the editor shows it.
    /// * `pause` - What its "Pause alarm" line says.
    pub fn clock_editor(&self, card: Card, pause: PauseLine) {
        self.rt
            .call(move |n, now| n.clock_editor(now, &card, pause));
    }

    /// Called by the accessibility service when a person saves a change to an alarm in Clock's
    /// editor: its time, label, days, date or pause.
    ///
    /// * `from` - The card as it was.
    /// * `to` - The card as it is.
    /// * `pause` - What the editor's "Pause alarm" line said as it was saved.
    pub fn clock_edited(&self, from: Card, to: Card, pause: PauseLine) {
        self.rt
            .call(move |n, now| n.clock_edited(now, &from, &to, pause));
    }

    /// Called by the accessibility service when a person deletes an alarm.
    ///
    /// * `card` - Its card before it went.
    pub fn clock_deleted(&self, card: Card) {
        self.rt.call(move |n, now| n.clock_deleted(now, &card));
    }

    /// Called by the notification listener with the "Upcoming alarm" notifications Clock
    /// shows, each time they change.
    ///
    /// * `shown` - The notifications; null while notifications can't be read.
    pub fn upcoming_shown(&self, shown: Option<Vec<Upcoming>>) {
        self.rt.call(move |n, now| n.upcoming_shown(now, shown));
    }

    /// Reports on the request [`Platform::clock`] gave.
    ///
    /// * `ok` - True if Clock took it; false otherwise.
    pub fn clock_done(&self, ok: bool) {
        self.rt.call(move |n, now| n.clock_done(now, ok));
    }

    /// Called when the owner taps the update button: fetches the build the screen offers, unless
    /// its download is here, and installs it, at once or once nothing rings or is about to.
    ///
    /// Returns what the tap does; [`UpdateTap::Nothing`] if the node didn't answer.
    pub fn install_update(&self) -> UpdateTap {
        self.rt
            .ask(Node::install_update)
            .unwrap_or(UpdateTap::Nothing)
    }

    /// Called by the app when the install [`Platform::install`] asked for didn't happen:
    /// Android or the owner turned it down.
    ///
    /// * `build` - The build.
    /// * `why` - What happened, for the log.
    pub fn install_failed(&self, build: u32, why: String) {
        self.rt
            .call(move |n, now| n.install_failed(now, build, &why));
    }

    /// Called when the device wakes at the time [`Platform::wake_at`] gave.
    pub fn woke(&self) {
        self.rt.call(Node::woke);
    }

    /// Waits, up to 5 s, until the node has acted on every call before this one: any request
    /// to Clock it made has been given to [`Platform::clock`] by then. Called after a wake, to
    /// keep the device awake no longer than needed. Returns true if the node acted in time;
    /// false otherwise.
    pub fn settle(&self) -> bool {
        self.rt.settle()
    }

    /// Called by the notification listener when a ring starts.
    ///
    /// * `key` - The notification's key.
    /// * `kind` - Whether it is an alarm or a timer.
    /// * `label` - Its label, or empty.
    pub fn ring_started(&self, key: String, kind: RingKind, label: String) {
        self.rt
            .call(move |n, now| n.ring_started(now, key, kind, label));
    }

    /// Called by the notification listener when a ring ends, by any cause.
    ///
    /// * `key` - The key of the ring's notification.
    pub fn ring_ended(&self, key: String) {
        self.rt.call(move |n, now| n.ring_ended(now, &key));
    }

    /// Called with Clock's timers whenever they change.
    ///
    /// * `seen` - The timers, as the app sees them.
    /// * `whole` - True if from Clock's notifications while Clock is off screen: every timer
    ///   that runs, is paused or rings. False if from Clock's screen while it is open: the
    ///   cards it shows, which may be only some.
    pub fn timers_seen(&self, seen: Vec<SeenTimer>, whole: bool) {
        self.rt.call(move |n, now| n.timers_seen(now, seen, whole));
    }

    /// Called when a person deletes a timer's card on Clock's screen.
    ///
    /// * `seen` - The card, as the app read it last.
    pub fn timer_deleted(&self, seen: SeenTimer) {
        self.rt.call(move |n, now| n.timer_deleted(now, seen));
    }

    /// Called by the notification listener when Clock posts a "Snoozed alarm" notification.
    ///
    /// * `label` - The alarm's label, as the notification names it; empty if none.
    /// * `hour`, `minutes` - The minute it rings again, as the notification names it.
    pub fn snoozed(&self, label: String, hour: u8, minutes: u8) {
        self.rt
            .call(move |n, now| n.snoozed(now, &label, hour, minutes));
    }

    /// Called by the notification listener when a "Snoozed alarm" notification goes.
    ///
    /// * `label` - The alarm's label, as the notification named it.
    pub fn snooze_gone(&self, label: String) {
        self.rt.call(move |n, now| n.snooze_gone(now, &label));
    }

    /// Called by the notification listener when Clock posts "alarm automatically silenced".
    pub fn auto_silenced(&self) {
        self.rt.call(Node::auto_silenced);
    }

    /// Stops every ring here and on every device together with this one.
    pub fn stop_all(&self) {
        self.rt.call(Node::stop_all);
    }

    /// Stops every ring on one device, together or not, and no other device's; on this
    /// device's own id, this device's alone. A device where nothing rings does nothing.
    ///
    /// * `id` - The device's id.
    pub fn stop_device(&self, id: String) {
        self.rt.call(move |n, now| n.stop_device(now, &id));
    }

    /// Tells the node which rings the app presses Stop on for [`Platform::silence`], before it
    /// presses them.
    ///
    /// * `keys` - The rings' keys; empty if nothing rings.
    pub fn silencing(&self, keys: Vec<String>) {
        self.rt.call(move |n, now| n.silencing(now, keys));
    }

    /// Turns syncing on or off.
    ///
    /// * `on` - If true, this device shares stops with the devices together with it. If false,
    ///   it is together with none.
    pub fn set_sync(&self, on: bool) {
        self.rt.call(move |n, now| n.set_sync(now, on));
    }

    /// Moves this device to the group with this name.
    ///
    /// * `name` - The group's name, as the owner typed it.
    pub fn set_group(&self, name: String) {
        self.rt.call(move |n, now| n.set_group(now, &name));
    }

    /// Blocks a device across the group.
    ///
    /// * `id` - The device's id.
    pub fn block(&self, id: String) {
        self.rt.call(move |n, now| {
            n.block(now, &id);
        });
    }

    /// Unblocks a device across the group.
    ///
    /// * `id` - The device's id.
    pub fn unblock(&self, id: String) {
        self.rt.call(move |n, now| n.unblock(now, &id));
    }

    /// Forgets a device on every device in the group; it reappears if heard again. Each device
    /// takes over the device's alarms it holds as its own.
    ///
    /// * `id` - The device's id.
    pub fn forget(&self, id: String) {
        self.rt.call(move |n, now| {
            n.forget(now, &id);
        });
    }

    /// Called by the app's network callback when a network appears, goes or changes.
    ///
    /// * `interfaces` - The names of the interfaces of the networks the app can use, for example
    ///   "wlan0" and "tun2". A tunnel's address is announced only if it is named here, which
    ///   leaves out a work profile's VPN.
    pub fn network_changed(&self, interfaces: Vec<String>) {
        self.rt.network_changed(Some(interfaces));
    }

    /// Asks every device to answer now, to this device only. Called for PING on the screen.
    pub fn ping(&self) {
        self.rt.ping();
    }

    /// Called by the screen as it shows or hides. While it is hidden, the node makes no
    /// snapshot for [`Platform::status`]; it gives one as the screen shows.
    ///
    /// * `shown` - True if the screen shows; false otherwise.
    pub fn watching(&self, shown: bool) {
        self.rt.watching(shown);
    }

    /// Gets the latest snapshot without waiting: as of the last one given to
    /// [`Platform::status`]. Safe to call from it.
    pub fn snapshot(&self) -> Snapshot {
        self.rt.snapshot()
    }
}
