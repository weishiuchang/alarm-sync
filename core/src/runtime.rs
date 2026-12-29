//! Runs a [`Node`] on real sockets: UDP unicast and broadcast, and TCP links.
//!
//! One thread owns the node. Every event (a datagram, a line on a link, a call from the app)
//! goes to it through a channel, so the node needs no locks and its rules run in order. Reader
//! threads, one per socket, only read and forward. What the platform does (pressing Stop,
//! saving, the screen) goes through [`Platform`].
//!
//! ```no_run
//! use std::sync::Arc;
//! use alarm_sync_core::runtime::{Runtime, RuntimeConfig};
//! # struct Quiet;
//! # impl alarm_sync_core::runtime::Platform for Quiet {
//! #     fn press(&self, _: Vec<String>) {}
//! #     fn silence(&self, _: i64) {}
//! #     fn save(&self, _: String) {}
//! #     fn status(&self, _: alarm_sync_core::node::Snapshot) {}
//! #     fn log(&self, _: String) {}
//! #     fn clock(&self, _: alarm_sync_core::items::ClockRequest) {}
//! #     fn wake_at(&self, _: i64) {}
//! #     fn install(&self, _: u32, _: String) {}
//! #     fn fetching(&self, _: bool) {}
//! # }
//! let cfg = RuntimeConfig::device("k3c9", "kaylee", true);
//! let rt = Runtime::start(cfg, Default::default(), Arc::new(Quiet));
//! rt.call(|node, now| node.stop_all(now));
//! ```

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::apk::{self, APP_PORT, AppFiles};
use crate::items::ClockRequest;
use crate::msg;
use crate::node::{Action, Config, Dest, Net, Node, Saved, Snapshot, Via, is_tailscale};

/// The UDP port for unicast and broadcast.
pub const UDP_PORT: u16 = 47800;
/// The TCP port for links.
pub const TCP_PORT: u16 = 47801;
/// How long to try each address when opening a link.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// The longest line accepted on a link, in bytes: one message and its newline.
const MAX_LINE: usize = msg::MAX_BYTES + 1;
/// How often the device's own addresses are read again, in case no network callback came.
const ADDRS_EVERY_MS: i64 = 30_000;
/// How long a link opened from elsewhere may go without a first-hand hello before it is closed.
const HELLO_WAIT_MS: i64 = 10_000;
/// The most links open from one address at once: a device that reconnects replaces its old
/// link once it says hello.
const MAX_LINKS_FROM: usize = 4;
/// The most links open at once.
const MAX_LINKS: usize = 32;
/// The most events taken in before a tick: a burst (a state pushed, a message's copies by
/// every route) costs one tick, one save and one status.
const BATCH: usize = 64;
/// The most datagrams and link lines waiting for the node; more are dropped, so that a flood
/// of them can't pile up.
const MAX_PENDING: usize = 1024;
/// The longest a runtime whose platform names its interfaces waits for the first list before
/// reading its addresses anyway.
const NAMES_WAIT_MS: i64 = 3_000;

/// What the platform does for the runtime. On Android, the app implements it in Kotlin.
#[uniffi::export(with_foreign)]
pub trait Platform: Send + Sync {
    /// Presses Stop on the rings with these keys.
    ///
    /// * `keys` - The rings' keys: their notifications' keys on Android.
    fn press(&self, keys: Vec<String>);
    /// Presses Stop on every ring Clock shows that started no later than a time, whether the
    /// node knows of it or not, after telling the node which with `silencing`. Nothing rings:
    /// nothing is pressed.
    ///
    /// * `by` - The time, in milliseconds since 1970.
    fn silence(&self, by: i64);
    /// Saves the node's state, to give back at the next start.
    ///
    /// * `state` - The state, as JSON.
    fn save(&self, state: String);
    /// Called by the runtime when what the screen shows has changed, while it is watched
    /// ([`Runtime::watching`]).
    ///
    /// * `snapshot` - What the screen shows now.
    fn status(&self, snapshot: Snapshot);
    /// Logs a line.
    ///
    /// * `line` - The line.
    fn log(&self, line: String);
    /// Makes a request to Google Clock, then reports with `clock_done`: one at a time.
    ///
    /// * `req` - The request.
    fn clock(&self, req: ClockRequest);
    /// Wakes the device by itself at a time, replacing the time given before, and then calls
    /// `woke`.
    ///
    /// * `at` - The time, in milliseconds since 1970; `i64::MAX` for never.
    fn wake_at(&self, at: i64);
    /// Installs a build of the app, replacing the running app. If it doesn't happen, the app
    /// calls `install_failed`.
    ///
    /// * `build` - The build.
    /// * `path` - Its file.
    fn install(&self, build: u32, path: String);
    /// Called as a fetch of the app starts, and once the node has acted on its end: the device
    /// stays awake meanwhile, as a sleeping phone would stall the download.
    ///
    /// * `on` - True as the fetch starts; false once the node has acted on its end.
    fn fetching(&self, on: bool);
}

/// Which routes a runtime uses, and who it is.
#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    /// Who the node is.
    pub node: Config,
    /// The UDP port to bind, or `None` for no UDP.
    pub udp_port: Option<u16>,
    /// The TCP port to listen on, or `None` to accept no links.
    pub tcp_port: Option<u16>,
    /// True if the platform names the interfaces its networks use ([`Runtime::network_changed`]),
    /// as Android does: the runtime waits for the first list, up to 3 s, before reading its
    /// addresses and opening links, so that it never announces a tunnel the app can't use.
    pub names_interfaces: bool,
    /// The builds of the app: those kaylee gives on [`APP_PORT`], or the one a device runs and
    /// the folder it fetches newer ones into; `None` for none.
    pub app: Option<AppFiles>,
    /// True if the node's status is watched from the start, as kaylee's command and MCP watch
    /// it; false for a device, whose screen says when it shows ([`Runtime::watching`]). While
    /// nothing watches, no snapshot is made for [`Platform::status`].
    pub watched: bool,
}

impl RuntimeConfig {
    /// Creates the config of a device: every route, on the standard ports. Only a link host
    /// listens for links; other devices dial it.
    ///
    /// * `id` - The device's id.
    /// * `name` - The device's name.
    /// * `link_host` - If true, other devices keep a TCP link open to this one, as to kaylee.
    pub fn device(id: &str, name: &str, link_host: bool) -> RuntimeConfig {
        RuntimeConfig {
            node: Config {
                id: id.into(),
                name: name.into(),
                link_host,
                clock: false,
            },
            udp_port: Some(UDP_PORT),
            tcp_port: link_host.then_some(TCP_PORT),
            names_interfaces: false,
            app: None,
            watched: true,
        }
    }
}

type Call = Box<dyn FnOnce(&mut Node, i64) + Send>;

enum Event {
    Datagram(Vec<u8>, SocketAddr),
    Line(u64, Vec<u8>),
    Opened(u64, TcpStream, IpAddr, String),
    Closed(u64),
    ConnectFailed(String),
    NetworkChanged(Option<Vec<String>>),
    Fetched(u32, String, Result<String, String>),
    Watching(bool),
    Settle(Sender<()>),
    Call(Call),
    Shutdown,
}

/// A running node. Dropping it doesn't stop it; call [`Runtime::shutdown`].
pub struct Runtime {
    tx: Sender<Event>,
    last: Arc<Mutex<Snapshot>>,
}

impl Runtime {
    /// Starts a node on its routes and returns its handle. A route that can't open (a port in
    /// use, no network) is logged and left out; the rest still run.
    ///
    /// * `cfg` - Its routes, and who it is.
    /// * `saved` - What it saved last time, or [`Saved::default`] on the first start.
    /// * `platform` - What the platform does for it.
    ///
    /// # Panics
    ///
    /// If the system can't start the node's thread.
    pub fn start(cfg: RuntimeConfig, saved: Saved, platform: Arc<dyn Platform>) -> Runtime {
        let (tx, rx) = mpsc::channel();
        let now = now_ms();
        let node = Node::new(cfg.node.clone(), saved, now);
        let last = Arc::new(Mutex::new(node.snapshot(now)));
        let actor = Actor::open(cfg, node, platform, tx.clone(), last.clone());
        thread::Builder::new()
            .name("alarm-sync".into())
            .spawn(move || actor.run(rx))
            .expect("thread starts");
        Runtime { tx, last }
    }

    /// Runs `f` on the node, in order with every other event. Returns at once.
    pub fn call(&self, f: impl FnOnce(&mut Node, i64) + Send + 'static) {
        let _ = self.tx.send(Event::Call(Box::new(f)));
    }

    /// Runs `f` on the node and returns its result, waiting for it.
    pub fn ask<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Node, i64) -> T + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        self.call(move |n, now| {
            let _ = tx.send(f(n, now));
        });
        rx.recv_timeout(Duration::from_secs(5)).ok()
    }

    /// Called by the platform as the node's status starts or stops being watched, as a
    /// device's screen shows or hides: while nothing watches, no snapshot is made, and one is
    /// given to [`Platform::status`] as watching starts.
    ///
    /// * `on` - True if the status is watched now; false otherwise.
    pub fn watching(&self, on: bool) {
        let _ = self.tx.send(Event::Watching(on));
    }

    /// Waits, up to 5 s, until the node has acted on every event sent before this call: for a
    /// platform that keeps the device awake until then, as after a wake. Any request to Clock
    /// the node made has been given to [`Platform::clock`] by the time it returns. Returns true
    /// if the node acted in time; false otherwise.
    pub fn settle(&self) -> bool {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Event::Settle(tx));
        rx.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    /// Gets the latest snapshot, without waiting for the node: as of the last one given to
    /// [`Platform::status`]. Safe to call from it.
    ///
    /// # Panics
    ///
    /// If the node's thread panicked while it held the snapshot.
    pub fn snapshot(&self) -> Snapshot {
        self.last.lock().expect("snapshot lock").clone()
    }

    /// Called by the platform when the network changes: the node reads its addresses again. If
    /// it gained an address, or lost the one a link runs from, it reopens its link to kaylee.
    ///
    /// * `interfaces` - The names of the interfaces the app's own networks use, if the platform
    ///   knows them. A tunnel (an interface with no broadcast address, as a VPN's) is announced
    ///   only if named: on Android this leaves out a work profile's VPN, which the app can't
    ///   use. A LAN's interface is announced named or not, a hotspot's included. `None` keeps
    ///   the names last given.
    pub fn network_changed(&self, interfaces: Option<Vec<String>>) {
        let _ = self.tx.send(Event::NetworkChanged(interfaces));
    }

    /// Asks every device to answer now, to this node only.
    pub fn ping(&self) {
        self.call(Node::ping);
    }

    /// Stops the node and closes its sockets.
    pub fn shutdown(&self) {
        let _ = self.tx.send(Event::Shutdown);
    }
}

struct Link {
    stream: TcpStream,
    /// The address at the other end, as the link opened.
    ip: IpAddr,
    /// The device at the other end, once it says hello.
    peer: Option<String>,
    /// The key of the wanted link this one fulfils, if this end opened it.
    wanted: Option<String>,
    /// When it opened.
    opened: i64,
}

struct Wanted {
    addrs: Vec<String>,
    connecting: bool,
    retry_at: i64,
    backoff_ms: i64,
}

struct Actor {
    cfg: RuntimeConfig,
    node: Node,
    platform: Arc<dyn Platform>,
    tx: Sender<Event>,
    last: Arc<Mutex<Snapshot>>,
    udp: Option<UdpSocket>,
    links: BTreeMap<u64, Link>,
    /// The number of the next link, shared with the thread accepting incoming links.
    next_conn: Arc<AtomicU64>,
    wanted: BTreeMap<String, Wanted>,
    /// The device's LANs: its interfaces with a broadcast address.
    lans: Vec<Interface>,
    /// How many datagrams and link lines wait for the node, shared with the threads reading
    /// them.
    pending: Arc<AtomicUsize>,
    /// The device's own addresses, as last read.
    own: Vec<String>,
    /// The interfaces the platform says the app's own networks use, if it said: tunnels not
    /// among them are left out.
    named: Option<Vec<String>>,
    /// When to read them again; 0 reads them at the start.
    addrs_due: i64,
    /// Until when to wait for the platform's first list of interfaces; 0 if it gives none.
    names_due: i64,
    /// True if the node's status is watched ([`Runtime::watching`]).
    watched: bool,
    /// Those waiting for the node to act on what came before them ([`Runtime::settle`]).
    settling: Vec<Sender<()>>,
}

impl Actor {
    fn open(
        cfg: RuntimeConfig,
        node: Node,
        platform: Arc<dyn Platform>,
        tx: Sender<Event>,
        last: Arc<Mutex<Snapshot>>,
    ) -> Actor {
        let watched = cfg.watched;
        let mut a = Actor {
            cfg,
            node,
            platform,
            tx,
            last,
            udp: None,
            links: BTreeMap::new(),
            next_conn: Arc::new(AtomicU64::new(1)),
            wanted: BTreeMap::new(),
            lans: vec![],
            pending: Arc::new(AtomicUsize::new(0)),
            own: vec![],
            named: None,
            watched,
            settling: vec![],
            addrs_due: 0,
            names_due: 0,
        };
        if a.cfg.names_interfaces {
            a.names_due = now_ms() + NAMES_WAIT_MS;
        }
        if let Some(port) = a.cfg.udp_port {
            match bind_udp(port) {
                Ok(s) => {
                    spawn_udp_reader(&s, a.tx.clone(), a.pending.clone());
                    a.udp = Some(s);
                }
                Err(e) => a.platform.log(format!("UDP {port}: {e}")),
            }
        }
        if let Some(port) = a.cfg.tcp_port {
            match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
                Ok(l) => spawn_acceptor(l, a.tx.clone(), a.next_conn.clone(), a.pending.clone()),
                Err(e) => a.platform.log(format!("TCP {port}: {e}")),
            }
        }
        if let Some(files) = a.cfg.app.clone() {
            files.tidy();
            let now = now_ms();
            a.node.set_build(now, files.newest());
            if let Some((build, path)) = files.downloaded() {
                a.node
                    .fetched(now, build, path.to_string_lossy().into_owned());
            }
            if let AppFiles::Store { dir } = files {
                match TcpListener::bind((Ipv4Addr::UNSPECIFIED, APP_PORT)) {
                    Ok(l) => apk::give(l, dir, a.platform.clone()),
                    Err(e) => a.platform.log(format!("TCP {APP_PORT}: {e}")),
                }
            }
        }
        a
    }

    fn run(mut self, rx: Receiver<Event>) {
        loop {
            let now = now_ms();
            let waiting = self.named.is_none() && now < self.names_due;
            if !waiting {
                if now >= self.addrs_due {
                    self.read_addrs(now);
                    self.read_store(now);
                }
                self.connect_wanted(now);
            }
            self.close_silent(now);
            self.node.tick(now);
            self.act(now);
            for s in self.settling.drain(..) {
                let _ = s.send(());
            }
            let due = if waiting {
                self.node.next_due().min(self.names_due)
            } else {
                self.node
                    .next_due()
                    .min(self.next_retry())
                    .min(self.addrs_due)
            }
            .min(self.next_silent());
            // Saturating: `next_due` gives `i64::MIN` for "at once", which mustn't wrap around.
            let wait = Duration::from_millis(due.saturating_sub(now_ms()).clamp(0, 60_000) as u64);
            let ev = match rx.recv_timeout(wait) {
                Ok(ev) => ev,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // What else has arrived meanwhile is taken in before the next tick.
            let mut ev = Some(ev);
            let mut taken = 0;
            while let Some(e) = ev.take() {
                if !self.handle(now_ms(), e) {
                    return;
                }
                taken += 1;
                if taken < BATCH {
                    ev = rx.try_recv().ok();
                }
            }
        }
    }

    /// Handles one event, and returns false once the runtime should stop.
    fn handle(&mut self, now: i64, ev: Event) -> bool {
        if matches!(ev, Event::Datagram(..) | Event::Line(..)) {
            self.pending.fetch_sub(1, Ordering::Relaxed);
        }
        match ev {
            Event::Datagram(b, from) => {
                self.node.receive(now, &b, Via::Udp(from.ip()));
            }
            Event::Line(conn, b) => {
                let Some(ip) = self.links.get(&conn).map(|l| l.ip) else {
                    return true;
                };
                if let Some(id) = self.node.receive(now, &b, Via::Link(conn, ip)) {
                    // A device that reconnects replaces its old link, which may be dead
                    // without either end knowing.
                    let older: Vec<u64> = self
                        .links
                        .iter()
                        .filter(|(c, l)| **c != conn && l.peer.as_deref() == Some(&id))
                        .map(|(c, _)| *c)
                        .collect();
                    if let Some(l) = self.links.get_mut(&conn) {
                        l.peer = Some(id);
                    }
                    for c in older {
                        self.close(now, c);
                    }
                }
            }
            Event::Opened(conn, stream, ip, wanted) => {
                let wanted = (!wanted.is_empty()).then_some(wanted);
                let dialed = wanted.is_some();
                let from_there = self.links.values().filter(|l| l.ip == ip).count();
                if !dialed && (self.links.len() >= MAX_LINKS || from_there >= MAX_LINKS_FROM) {
                    self.platform
                        .log(format!("refused a link from {ip}: too many open"));
                    let _ = stream.shutdown(Shutdown::Both);
                    return true;
                }
                if let Some(w) = wanted.as_ref().and_then(|k| self.wanted.get_mut(k)) {
                    w.connecting = false;
                    w.backoff_ms = 1000;
                }
                self.platform.log(format!("link {conn} open with {ip}"));
                self.links.insert(
                    conn,
                    Link {
                        stream,
                        ip,
                        peer: None,
                        wanted,
                        opened: now,
                    },
                );
                self.node.link_opened(now, conn, dialed);
            }
            Event::Closed(conn) => self.close(now, conn),
            Event::ConnectFailed(key) => {
                if let Some(w) = self.wanted.get_mut(&key) {
                    w.connecting = false;
                    w.retry_at = now + w.backoff_ms;
                    self.platform.log(format!(
                        "no link to {key} at {}: trying again in {} s",
                        w.addrs.join(", "),
                        w.backoff_ms / 1000
                    ));
                    w.backoff_ms = (w.backoff_ms * 2).min(60_000);
                }
            }
            Event::NetworkChanged(named) => {
                if named.is_some() {
                    self.named = named;
                }
                self.read_addrs(now);
            }
            Event::Fetched(build, from, got) => {
                match got {
                    Ok(path) => self.node.fetched(now, build, path),
                    Err(why) => self.node.fetch_failed(now, build, &from, &why),
                }
                // The install, if it is safe now, starts before the device may sleep.
                self.node.tick(now);
                self.act(now);
                self.platform.fetching(false);
            }
            Event::Settle(s) => self.settling.push(s),
            Event::Watching(on) => {
                self.watched = on;
                if on {
                    self.status(now);
                }
            }
            Event::Call(f) => f(&mut self.node, now),
            Event::Shutdown => {
                for l in self.links.values() {
                    let _ = l.stream.shutdown(Shutdown::Both);
                }
                return false;
            }
        }
        true
    }

    /// Closes each link opened from elsewhere that has gone [`HELLO_WAIT_MS`] without a
    /// first-hand hello: whatever is at the other end isn't a device.
    fn close_silent(&mut self, now: i64) {
        let silent: Vec<u64> = self
            .links
            .iter()
            .filter(|(_, l)| l.wanted.is_none() && l.peer.is_none())
            .filter(|(_, l)| now - l.opened >= HELLO_WAIT_MS)
            .map(|(c, _)| *c)
            .collect();
        for c in silent {
            self.platform.log(format!(
                "link {c} said no hello within {} s",
                HELLO_WAIT_MS / 1000
            ));
            self.close(now, c);
        }
    }

    /// Gets when the next link opened from elsewhere runs out of time for its hello.
    fn next_silent(&self) -> i64 {
        self.links
            .values()
            .filter(|l| l.wanted.is_none() && l.peer.is_none())
            .map(|l| l.opened + HELLO_WAIT_MS)
            .min()
            .unwrap_or(i64::MAX)
    }

    fn act(&mut self, now: i64) {
        for a in self.node.take_actions() {
            match a {
                Action::Send { bytes, to } => self.send(&bytes, &to),
                Action::Press(keys) => self.platform.press(keys),
                Action::Silence(by) => self.platform.silence(by),
                Action::Link { peer, addrs } => {
                    let w = self.wanted.entry(peer).or_insert(Wanted {
                        addrs: vec![],
                        connecting: false,
                        retry_at: 0,
                        backoff_ms: 1000,
                    });
                    w.addrs = addrs;
                }
                Action::Unlink(peer) => {
                    self.wanted.remove(&peer);
                    let conns: Vec<u64> = self
                        .links
                        .iter()
                        .filter(|(_, l)| l.wanted.as_ref() == Some(&peer))
                        .map(|(c, _)| *c)
                        .collect();
                    for c in conns {
                        self.close(now, c);
                    }
                }
                Action::Save(json) => self.platform.save(json),
                Action::Status if self.watched => self.status(now),
                Action::Status => {}
                Action::Log(line) => self.platform.log(line),
                Action::Clock(req) => self.platform.clock(req),
                Action::WakeAt(at) => self.platform.wake_at(at),
                Action::Fetch { build, from, addrs } => self.fetch(build, from, addrs),
                Action::Install { build, path } => self.platform.install(build, path),
            }
        }
    }

    /// Gives the node's snapshot to the platform, and keeps it for [`Runtime::snapshot`].
    fn status(&self, now: i64) {
        let s = self.node.snapshot(now);
        *self.last.lock().expect("snapshot lock") = s.clone();
        self.platform.status(s);
    }

    /// Fetches a build of the app on a thread of its own, and reports to the node.
    fn fetch(&mut self, build: u32, from: String, addrs: Vec<String>) {
        let Some(dir) = self
            .cfg
            .app
            .as_ref()
            .and_then(|f| f.downloads())
            .map(Path::to_path_buf)
        else {
            return;
        };
        self.platform.fetching(true);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let got = apk::fetch(build, &addrs, &dir).map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(Event::Fetched(build, from, got));
        });
    }

    /// Reads kaylee's folder of builds again, so that one put there is given and announced.
    fn read_store(&mut self, now: i64) {
        if let Some(files @ AppFiles::Store { .. }) = &self.cfg.app {
            files.prune();
            self.node.set_build(now, files.newest());
        }
    }

    fn send(&mut self, bytes: &[u8], to: &Dest) {
        if let Some(udp) = &self.udp {
            let port = self.cfg.udp_port.unwrap_or(UDP_PORT);
            if to.broadcast {
                // One broadcast for each LAN, to its own broadcast address, which goes out of its
                // interface; to every address only if no LAN's is known. A relay leaves out the
                // LAN its copy came from, which had it by broadcast already.
                let mut lans = self.lans.iter().peekable();
                if lans.peek().is_none() {
                    let _ = udp.send_to(bytes, (Ipv4Addr::BROADCAST, port));
                }
                for l in lans.filter(|l| to.not_onto.is_none_or(|ip| !l.contains(ip))) {
                    if let Some(b) = l.broadcast {
                        let _ = udp.send_to(bytes, (b, port));
                    }
                }
            }
            for a in &to.addrs {
                if let Ok(ip) = a.parse::<IpAddr>() {
                    let _ = udp.send_to(bytes, (ip, port));
                }
            }
        }
        let mut failed = vec![];
        for &c in &to.links {
            let Some(l) = self.links.get_mut(&c) else {
                continue;
            };
            let mut line = Vec::with_capacity(bytes.len() + 1);
            line.extend_from_slice(bytes);
            line.push(b'\n');
            if l.stream.write_all(&line).is_err() {
                failed.push(c);
            }
        }
        for c in failed {
            self.close(now_ms(), c);
        }
    }

    fn close(&mut self, now: i64, conn: u64) {
        let Some(l) = self.links.remove(&conn) else {
            return;
        };
        let _ = l.stream.shutdown(Shutdown::Both);
        self.node.link_closed(now, conn);
        self.platform.log(format!("link {conn} closed"));
        if let Some(w) = l.wanted.and_then(|k| self.wanted.get_mut(&k)) {
            w.retry_at = now + w.backoff_ms;
        }
    }

    /// Closes the links this end opened and opens them again at once: a VPN coming up cuts them
    /// without either end noticing (LESSONS.md).
    fn relink(&mut self, now: i64) {
        let mine: Vec<u64> = self
            .links
            .iter()
            .filter(|(_, l)| l.wanted.is_some())
            .map(|(c, _)| *c)
            .collect();
        for c in mine {
            self.close(now, c);
        }
        for w in self.wanted.values_mut() {
            w.retry_at = now;
            w.backoff_ms = 1000;
        }
    }

    fn next_retry(&self) -> i64 {
        self.wanted
            .iter()
            .filter(|(k, w)| {
                !w.connecting && !self.links.values().any(|l| l.wanted.as_ref() == Some(*k))
            })
            .map(|(_, w)| w.retry_at)
            .min()
            .unwrap_or(i64::MAX)
    }

    fn connect_wanted(&mut self, now: i64) {
        let open: Vec<String> = self
            .links
            .values()
            .filter_map(|l| l.wanted.clone())
            .collect();
        let linked: Vec<String> = self.links.values().filter_map(|l| l.peer.clone()).collect();
        for (key, w) in self.wanted.iter_mut() {
            if w.connecting
                || now < w.retry_at
                || open.contains(key)
                || linked.contains(key)
                || w.addrs.is_empty()
            {
                continue;
            }
            w.connecting = true;
            let conn = self.next_conn.fetch_add(1, Ordering::Relaxed);
            let (key, addrs, tx, pending) = (
                key.clone(),
                w.addrs.clone(),
                self.tx.clone(),
                self.pending.clone(),
            );
            thread::spawn(move || connect(conn, key, addrs, tx, pending));
        }
    }

    /// Reads the device's own addresses again, and reopens links if one was gained, or the one a
    /// link runs from was lost.
    fn read_addrs(&mut self, now: i64) {
        self.addrs_due = now + ADDRS_EVERY_MS;
        let ifs = announced(interfaces(), self.named.as_deref());
        let addrs: Vec<String> = ifs.iter().map(|i| i.ip.to_string()).collect();
        let moved = addrs != self.own;
        // A new address may be a better route, and the new link tells kaylee where the device
        // is now. A lost one matters only if a link runs from it.
        let added = addrs.iter().any(|a| !self.own.contains(a));
        let stranded = self.links.values().any(|l| {
            l.wanted.is_some()
                && l.stream
                    .local_addr()
                    .is_ok_and(|la| !la.ip().is_loopback() && !addrs.contains(&la.ip().to_string()))
        });
        if !self.own.is_empty() && (added || stranded) {
            self.relink(now);
        }
        self.own = addrs;
        self.lans = ifs
            .iter()
            .filter(|i| i.broadcast.is_some())
            .cloned()
            .collect();
        let nets = ifs
            .iter()
            .map(|i| Net {
                ip: IpAddr::V4(i.ip),
                prefix: i.prefix,
            })
            .collect();
        self.node.set_addrs(now, nets);
        // Only a change of address counts: Android reports a network change for small things
        // too, such as new DNS servers or mobile data's details.
        if moved {
            self.node.network_changed(now);
        }
    }
}

fn bind_udp(port: u16) -> std::io::Result<UdpSocket> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
    s.set_broadcast(true)?;
    Ok(s)
}

/// Checks whether an address is one a device of the household can have: loopback, a private or
/// link-local LAN's, or a tailnet's.
///
/// * `ip` - The address, IPv4 or IPv6; an IPv4 address mapped into IPv6 counts as IPv4.
pub fn nearby(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            a.is_loopback() || a.is_private() || a.is_link_local() || is_tailscale(&IpAddr::V4(a))
        }
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

/// Checks whether a connection may come from an address: one [`nearby`], or on one of this
/// machine's own networks, such as a LAN's public IPv6 prefix. kaylee's listeners (links,
/// builds and MCP) take connections from these alone, so that none comes from the internet,
/// should a router ever let one through.
///
/// * `ip` - The address the connection comes from.
pub fn household(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    nearby(ip)
        || if_addrs::get_if_addrs()
            .unwrap_or_default()
            .iter()
            .any(|i| match (&i.addr, ip) {
                (if_addrs::IfAddr::V4(a), IpAddr::V4(b)) => {
                    let m = u32::MAX
                        .checked_shl(32 - u32::from(a.prefixlen))
                        .unwrap_or(0);
                    u32::from(a.ip) & m == u32::from(b) & m
                }
                (if_addrs::IfAddr::V6(a), IpAddr::V6(b)) => {
                    let m = u128::MAX
                        .checked_shl(128 - u32::from(a.prefixlen))
                        .unwrap_or(0);
                    u128::from(a.ip) & m == u128::from(b) & m
                }
                _ => false,
            })
}

/// Hands the node a datagram or a link's line, unless [`MAX_PENDING`] already wait, and
/// returns false once the node is gone.
fn hand_on(tx: &Sender<Event>, pending: &AtomicUsize, ev: Event) -> bool {
    if pending.fetch_add(1, Ordering::Relaxed) >= MAX_PENDING {
        pending.fetch_sub(1, Ordering::Relaxed);
        return true;
    }
    tx.send(ev).is_ok()
}

fn spawn_udp_reader(s: &UdpSocket, tx: Sender<Event>, pending: Arc<AtomicUsize>) {
    let Ok(s) = s.try_clone() else { return };
    thread::spawn(move || {
        let mut buf = [0u8; 2048];
        while let Ok((n, from)) = s.recv_from(&mut buf) {
            if !hand_on(&tx, &pending, Event::Datagram(buf[..n].to_vec(), from)) {
                return;
            }
        }
    });
}

fn spawn_acceptor(
    l: TcpListener,
    tx: Sender<Event>,
    next_conn: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
) {
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else { continue };
            let Ok(ip) = s.peer_addr().map(|a| a.ip()) else {
                continue;
            };
            if !household(ip) {
                continue;
            }
            let conn = next_conn.fetch_add(1, Ordering::Relaxed);
            if start_link(conn, s, ip, String::new(), &tx, pending.clone()).is_err() {
                return;
            }
        }
    });
}

fn connect(
    conn: u64,
    key: String,
    addrs: Vec<String>,
    tx: Sender<Event>,
    pending: Arc<AtomicUsize>,
) {
    for a in addrs {
        let Ok(ip) = a.parse::<IpAddr>() else {
            continue;
        };
        if let Ok(s) = TcpStream::connect_timeout(&SocketAddr::new(ip, TCP_PORT), CONNECT_TIMEOUT) {
            let _ = start_link(conn, s, ip, key, &tx, pending);
            return;
        }
    }
    let _ = tx.send(Event::ConnectFailed(key));
}

fn start_link(
    conn: u64,
    s: TcpStream,
    ip: IpAddr,
    wanted: String,
    tx: &Sender<Event>,
    pending: Arc<AtomicUsize>,
) -> Result<(), ()> {
    let _ = s.set_nodelay(true);
    // No read timeout: a link carries nothing while nothing happens. A dead one shows when
    // something is next sent on it, and a device that reconnects replaces its old link.
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(reader) = s.try_clone() else {
        return Ok(());
    };
    tx.send(Event::Opened(conn, s, ip, wanted))
        .map_err(|_| ())?;
    let tx = tx.clone();
    thread::spawn(move || {
        let mut r = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            line.clear();
            match r
                .by_ref()
                .take(MAX_LINE as u64)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(_) if line.last() != Some(&b'\n') => break,
                Ok(_) => {
                    line.pop();
                    if !hand_on(&tx, &pending, Event::Line(conn, line.clone())) {
                        return;
                    }
                }
            }
        }
        let _ = tx.send(Event::Closed(conn));
    });
    Ok(())
}

/// One of the device's own IPv4 interfaces.
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    /// The interface's name, for example "wlan0".
    pub name: String,
    /// Its address.
    pub ip: Ipv4Addr,
    /// The length of its network's prefix: 32 for a tunnel such as Tailscale's.
    pub prefix: u8,
    /// Its broadcast address, if it has one: a LAN does, a VPN tunnel doesn't.
    pub broadcast: Option<Ipv4Addr>,
}

impl Interface {
    /// Checks whether an address is on its network: true if it is; false otherwise.
    ///
    /// * `ip` - The address.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let IpAddr::V4(a) = ip else {
            return false;
        };
        let mask = u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0);
        u32::from(a) & mask == u32::from(self.ip) & mask
    }
}

/// Gets the device's IPv4 interfaces that other devices can reach: Wi-Fi and Ethernet first,
/// then Tailscale. Loopback, containers and mobile data are left out.
pub fn interfaces() -> Vec<Interface> {
    let mut v: Vec<Interface> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a)
                if !a.ip.is_loopback() && !a.ip.is_link_local() && !skip_interface(&i.name) =>
            {
                let broadcast = a
                    .broadcast
                    .filter(|b| !b.is_unspecified() && !is_tailscale(&IpAddr::V4(a.ip)));
                Some(Interface {
                    name: i.name,
                    ip: a.ip,
                    prefix: a.prefixlen,
                    broadcast,
                })
            }
            _ => None,
        })
        .collect();
    v.sort_by_key(|i| (is_tailscale(&IpAddr::V4(i.ip)), i.name.clone()));
    v.dedup_by(|a, b| a.ip == b.ip);
    v
}

/// Gets the interfaces whose addresses a device announces: every LAN's, and the tunnels the
/// platform names, or every tunnel if it names none.
///
/// * `ifs` - The device's interfaces, from [`interfaces`].
/// * `named` - The interfaces the app's own networks use, if the platform said.
pub fn announced(ifs: Vec<Interface>, named: Option<&[String]>) -> Vec<Interface> {
    ifs.into_iter()
        .filter(|i| i.broadcast.is_some() || named.is_none_or(|n| n.contains(&i.name)))
        .collect()
}

fn skip_interface(name: &str) -> bool {
    [
        "docker", "br-", "veth", "virbr", "rmnet", "ccmni", "dummy", "p2p",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// Gets the wall time, in milliseconds since 1970.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_come_from_the_household_and_this_machines_networks_alone() {
        assert!(household("127.0.0.1".parse().unwrap()));
        assert!(household("::ffff:192.168.0.13".parse().unwrap()));
        assert!(household("100.64.0.60".parse().unwrap()));
        // Each of this machine's own addresses, a public IPv6 one included, is on its network.
        for i in if_addrs::get_if_addrs().unwrap() {
            assert!(household(i.ip()), "{}", i.ip());
        }
        assert!(!household("8.8.8.8".parse().unwrap()));
        assert!(!household("2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn only_the_households_addresses_are_nearby() {
        for ip in [
            "127.0.0.1",
            "192.168.0.13",
            "10.20.30.1",
            "172.17.0.2",
            "169.254.1.1",
            "100.64.0.60",
            "::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "::ffff:192.168.0.13",
        ] {
            assert!(nearby(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "100.128.0.1",
            "2a00:1450:4009::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!nearby(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_lan_holds_the_addresses_of_its_network_alone() {
        let wifi = Interface {
            name: "wlan0".into(),
            ip: "192.168.0.160".parse().unwrap(),
            prefix: 24,
            broadcast: Some("192.168.0.255".parse().unwrap()),
        };
        assert!(wifi.contains("192.168.0.10".parse().unwrap()));
        assert!(!wifi.contains("192.168.1.10".parse().unwrap()));
        assert!(!wifi.contains("100.64.0.60".parse().unwrap()));
        assert!(!wifi.contains("::1".parse().unwrap()));
    }

    #[test]
    fn only_a_link_host_listens_for_links() {
        assert_eq!(
            RuntimeConfig::device("k", "kaylee", true).tcp_port,
            Some(TCP_PORT)
        );
        assert_eq!(RuntimeConfig::device("p", "Pixel", false).tcp_port, None);
    }

    #[test]
    fn announces_lans_and_only_the_tunnels_the_app_uses() {
        let i = |name: &str, ip: &str, prefix: u8, broadcast: Option<&str>| Interface {
            name: name.into(),
            ip: ip.parse().unwrap(),
            prefix,
            broadcast: broadcast.map(|b| b.parse().unwrap()),
        };
        // The Pixel's Wi-Fi, Tailscale and work-profile VPN, as `ip addr` showed them
        // (LESSONS.md), plus a hotspot, which is made up: never measured.
        let pixel = vec![
            i("wlan0", "192.168.0.160", 24, Some("192.168.0.255")),
            i("swlan0", "10.20.30.1", 24, Some("10.20.30.255")),
            i("tun2", "100.64.0.60", 32, None),
            i("tun1", "100.96.0.115", 32, None),
        ];
        let named = ["tun2".to_string(), "wlan0".to_string()];
        let names = |v: Vec<Interface>| v.into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(
            names(announced(pixel.clone(), Some(&named))),
            ["wlan0", "swlan0", "tun2"]
        );
        assert_eq!(names(announced(pixel, None)).len(), 4);
    }

    #[test]
    fn leaves_out_containers_and_mobile_data() {
        assert!(skip_interface("docker0") && skip_interface("rmnet_data0"));
        assert!(
            !skip_interface("wlan0") && !skip_interface("tailscale0") && !skip_interface("enp3s0")
        );
    }
}

/// The runtime on real sockets, on this machine: a link host, and a program that links to it.
#[cfg(test)]
mod live {
    use super::*;

    struct Quiet(Mutex<Vec<Snapshot>>);

    impl Platform for Quiet {
        fn press(&self, _: Vec<String>) {}
        fn silence(&self, _: i64) {}
        fn save(&self, _: String) {}
        fn status(&self, s: Snapshot) {
            self.0.lock().unwrap().push(s);
        }
        fn log(&self, _: String) {}
        fn clock(&self, _: ClockRequest) {}
        fn wake_at(&self, _: i64) {}
        fn install(&self, _: u32, _: String) {}
        fn fetching(&self, _: bool) {}
    }

    /// Starts a device that only takes links, on `port`, in group "Test".
    fn device(port: u16) -> Runtime {
        let mut cfg = RuntimeConfig::device("dev1", "Device", true);
        cfg.udp_port = None;
        cfg.tcp_port = Some(port);
        let saved = Saved {
            group: "Test".into(),
            ..Saved::default()
        };
        Runtime::start(cfg, saved, Arc::new(Quiet(Mutex::new(vec![]))))
    }

    #[test]
    fn a_status_nobody_watches_is_given_once_watching_starts() {
        let mut cfg = RuntimeConfig::device("dev1", "Device", false);
        cfg.udp_port = None;
        cfg.watched = false;
        let seen = Arc::new(Quiet(Mutex::new(vec![])));
        let rt = Runtime::start(cfg, Saved::default(), seen.clone());
        let count = || seen.0.lock().unwrap().len();
        rt.call(|n, now| n.set_group(now, "Test"));
        thread::sleep(Duration::from_millis(300));
        assert_eq!(count(), 0, "a snapshot made while nobody watched");
        rt.watching(true);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(count(), 1);
        assert_eq!(seen.0.lock().unwrap()[0].group, "Test");
        rt.call(|n, now| n.set_group(now, "Other"));
        thread::sleep(Duration::from_millis(300));
        assert!(count() > 1, "a change while watched gave no snapshot");
        rt.shutdown();
    }

    #[test]
    fn settling_waits_for_the_node_to_act() {
        let mut cfg = RuntimeConfig::device("dev1", "Device", false);
        cfg.udp_port = None;
        let seen = Arc::new(Quiet(Mutex::new(vec![])));
        let rt = Runtime::start(cfg, Saved::default(), seen.clone());
        assert!(rt.settle());
        let before = seen.0.lock().unwrap().len();
        rt.call(|n, now| n.set_group(now, "Test"));
        assert!(rt.settle());
        // The snapshot for the change was given before `settle` returned.
        assert!(seen.0.lock().unwrap().len() > before);
        assert_eq!(seen.0.lock().unwrap().last().unwrap().group, "Test");
        rt.shutdown();
    }

    #[test]
    fn reads_its_own_addresses_at_the_start() {
        let rt = device(47911);
        thread::sleep(Duration::from_millis(300));
        let mine = rt.ask(|n, _| n.addrs().to_vec()).unwrap();
        let expect: Vec<String> = interfaces()
            .iter()
            .take(crate::msg::MAX_ADDRS)
            .map(|i| i.ip.to_string())
            .collect();
        assert_eq!(mine, expect);
        rt.shutdown();
    }

    /// Gets one hello as a line of a link, from `from` in group `group`.
    fn hello_line(group: &str, from: &str) -> Vec<u8> {
        let m = msg::Msg {
            v: msg::VERSION,
            g: msg::group_key(group),
            from: from.into(),
            seq: 1,
            local: true,
            a: vec![],
            rl: None,
            body: msg::Body::Hello(msg::Hello {
                n: "Stranger".into(),
                ..msg::Hello::default()
            }),
        };
        let mut line = msg::encode(&m);
        line.push(b'\n');
        line
    }

    /// Reads the messages that arrive on a link within `ms`.
    fn heard(r: &mut BufReader<TcpStream>, ms: u64) -> Vec<msg::Msg> {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        let mut got = vec![];
        let mut line = Vec::new();
        while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
            let _ = r
                .get_ref()
                .set_read_timeout(Some(left.max(Duration::from_millis(1))));
            line.clear();
            match r.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => got.extend(msg::decode(line.trim_ascii_end())),
            }
        }
        got
    }

    /// Checks whether the far end closed a link within `ms`: true if it did; false otherwise.
    fn closed_within(s: &TcpStream, ms: u64) -> bool {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let _ = s.set_read_timeout(Some(Duration::from_millis(ms)));
        let mut line = Vec::new();
        loop {
            line.clear();
            match r.read_until(b'\n', &mut line) {
                Ok(0) => return true,
                Ok(_) => continue,
                Err(e) => return e.kind() == std::io::ErrorKind::ConnectionReset,
            }
        }
    }

    #[test]
    fn a_link_that_says_no_hello_is_closed_and_one_address_opens_few() {
        let rt = device(47913);
        let silent = TcpStream::connect("127.0.0.1:47913").unwrap();
        thread::sleep(Duration::from_millis(100));
        // Up to MAX_LINKS_FROM from one address are taken; the next is closed at once.
        let mut more: Vec<TcpStream> = (1..MAX_LINKS_FROM)
            .map(|_| TcpStream::connect("127.0.0.1:47913").unwrap())
            .collect();
        thread::sleep(Duration::from_millis(100));
        let refused = TcpStream::connect("127.0.0.1:47913").unwrap();
        assert!(
            closed_within(&refused, 1_000),
            "a link too many stayed open"
        );
        // One that says hello stays; the silent ones go once their time is up.
        more[0].write_all(&hello_line("Test", "zz2222")).unwrap();
        assert!(closed_within(&silent, HELLO_WAIT_MS as u64 + 2_000));
        assert!(
            !closed_within(&more[0], 500),
            "a link that said hello was closed"
        );
        more.clear();
        rt.shutdown();
    }

    #[test]
    fn a_link_hears_nothing_of_the_group_until_it_says_hello_in_it() {
        let rt = device(47912);
        let s = TcpStream::connect("127.0.0.1:47912").unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut w = s;
        thread::sleep(Duration::from_millis(100));
        // Silent: not even a ping of the group reaches it.
        rt.ping();
        assert_eq!(heard(&mut r, 400), vec![], "a silent link heard the group");
        // A hello in another group gets a hello in none, and nothing of the group after it.
        w.write_all(&hello_line("Other", "zz1111")).unwrap();
        let got = heard(&mut r, 400);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].g, "", "it named a group: {got:?}");
        assert!(matches!(got[0].body, msg::Body::Hello(_)), "{got:?}");
        rt.ping();
        w.write_all(&hello_line("Other", "zz1111")).unwrap();
        assert_eq!(
            heard(&mut r, 400),
            vec![],
            "heard the group, or a second answer"
        );
        // A hello in the group: the link host's hello and the group's list, at once.
        w.write_all(&hello_line("Test", "zz1111")).unwrap();
        let got = heard(&mut r, 400);
        let key = msg::group_key("Test");
        assert!(
            got.iter()
                .any(|m| m.g == key && m.from == "dev1" && matches!(m.body, msg::Body::Hello(_))),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|m| matches!(&m.body, msg::Body::Peer(p) if p.id == "dev1")),
            "no list: {got:?}"
        );
        rt.ping();
        let got = heard(&mut r, 400);
        assert!(
            got.iter()
                .any(|m| matches!(&m.body, msg::Body::Hello(h) if h.q)),
            "no ping: {got:?}"
        );
        rt.shutdown();
    }
}
