//! kaylee's always-on peer (`alarm-sync serve`), its MCP tools for agents ([`mcp`]), and the
//! `alarm-sync` command other programs on kaylee use to see, set and stop the group's alarms
//! and timers. The command asks the peer through its control socket ([`control`]), which only
//! the peer's user can open; the verbs themselves, which the command and MCP share, are in
//! [`verbs`].
//!
//! ```text
//! alarm-sync serve --group "Home Alarms"   # kaylee's peer; --group names only its first group
//! alarm-sync group                         # the group kaylee's peer is in
//! alarm-sync group "Upstairs"              # move kaylee's peer to another group
//! alarm-sync status                        # the group as kaylee's peer last heard it
//! alarm-sync ping                          # ask every device to answer, then show the group
//! alarm-sync watch                         # one JSON line per change, until Ctrl-C
//! alarm-sync alarm 06:45 --days mon-fri --label "Wake up"   # every phone at home holds it
//! alarm-sync alarm 07:30 --label Taxi --device "Pixel 7 Pro" # the Pixel's own, wherever it is
//! alarm-sync off k7q                       # disarm; `on` arms again, `delete` removes it
//! alarm-sync timer 10m --label Pasta       # `pause`, `resume` or `cancel` it by its id
//! alarm-sync stop                          # stop every ring on the devices together
//! alarm-sync stop --device "Tab S9"        # stop everything ringing on one device
//! alarm-sync forget 5pix9x                 # forget a device gone for good, on every device
//! ```

mod control;
mod mcp;
#[cfg(test)]
mod testing;
mod verbs;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use alarm_sync_core::apk::{APP_PORT, AppFiles};
use alarm_sync_core::items::{ClockRequest, Zone};
use alarm_sync_core::msg;
use alarm_sync_core::node::{Saved, Snapshot};
use alarm_sync_core::runtime::{Platform, Runtime, RuntimeConfig, TCP_PORT, now_ms};
use alarm_sync_core::tzif;

use verbs::{Hub, USAGE};

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let Some(line) = verbs::read_line(&words) else {
        eprintln!("{USAGE}");
        return ExitCode::from(verbs::MISREAD);
    };
    if line.verb.as_deref() == Some("serve") && line.arg.is_none() {
        let opt = |name: &str| line.opts.get(name).cloned();
        return serve(opt("--group"), opt("--name"));
    }
    if verbs::Request::read(&line).is_none() {
        eprintln!("{USAGE}");
        return ExitCode::from(verbs::MISREAD);
    }
    let code = control::ask(
        &control_socket(&state_dir()),
        &words,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    ExitCode::from(code)
}

/// Gets this machine's time zone, from `/etc/localtime`; UTC if it can't be read.
fn local_zone() -> Zone {
    let now = now_ms();
    match fs::read("/etc/localtime") {
        Ok(data) => tzif::zone(&data, now, tzif::AHEAD_MS).unwrap_or_else(|| {
            eprintln!("/etc/localtime isn't a time zone file: using UTC");
            Zone::default()
        }),
        Err(e) => {
            eprintln!("/etc/localtime: {e}: using UTC");
            Zone::default()
        }
    }
}

/// Where kaylee's peer keeps its id, its state and its control socket:
/// `$XDG_STATE_HOME/alarm-sync`, or `~/.local/state/alarm-sync`. Only its user can open it.
fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    base.join("alarm-sync")
}

/// Where kaylee's peer keeps the app's builds to give the devices: `$XDG_DATA_HOME/alarm-sync/app`,
/// or `~/.local/share/alarm-sync/app`. `app/publish.sh` puts a new build there.
fn app_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("alarm-sync/app")
}

/// Gets the peer's control socket in its state folder.
fn control_socket(state: &Path) -> PathBuf {
    state.join("control.sock")
}

/// Makes a random id of six letters and digits, as devices use.
fn new_id() -> String {
    let mut b = [0u8; 6];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("/dev/urandom");
    b.iter()
        .map(|x| msg::ID_ALPHABET[*x as usize % msg::ID_ALPHABET.len()] as char)
        .collect()
}

/// The peer's side of its node: it keeps the state, logs each change of the group to the
/// journal, and gives each snapshot to the verbs waiting for one.
struct Service {
    /// The saves for the thread that writes them ([`saver`]).
    saves: mpsc::Sender<String>,
    last: std::sync::Mutex<String>,
    hub: Arc<Hub>,
}

/// Starts the thread that writes the peer's state to its file, so that the node never waits
/// on the disk, and returns where to send each save. Of the saves waiting, only the latest is
/// written.
///
/// * `path` - The state's file.
fn saver(path: PathBuf) -> mpsc::Sender<String> {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("save".into())
        .spawn(move || {
            while let Ok(mut state) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    state = newer;
                }
                let tmp = path.with_extension("tmp");
                if let Err(e) = private_file(&tmp)
                    .and_then(|mut f| f.write_all(state.as_bytes()))
                    .and_then(|()| fs::rename(&tmp, &path))
                {
                    eprintln!("saving {}: {e}", path.display());
                }
            }
        })
        .expect("thread starts");
    tx
}

impl Platform for Service {
    fn press(&self, _: Vec<String>) {}
    fn silence(&self, _: i64) {}

    fn clock(&self, _: ClockRequest) {}

    fn wake_at(&self, _: i64) {}

    fn save(&self, state: String) {
        let _ = self.saves.send(state);
    }

    fn status(&self, s: Snapshot) {
        if !s.group.is_empty() {
            let line = verbs::summary(&s);
            let mut last = self.last.lock().expect("lock");
            if *last != line {
                eprintln!("{line}");
                *last = line;
            }
        }
        self.hub.publish(&s);
    }

    fn log(&self, line: String) {
        eprintln!("{line}");
    }

    fn install(&self, _: u32, _: String) {}

    fn fetching(&self, _: bool) {}
}

/// Makes a panic on any thread but MCP's end the peer at once, as if it were built to abort:
/// a fault in the node mustn't leave it half working, and systemd starts it again. The peer is
/// built to unwind only so that a panic on an MCP thread ends that request alone, and a
/// request no one should be able to send can't keep the peer down.
fn abort_on_panic_outside_mcp() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        if aborts(std::thread::current().name()) {
            std::process::abort();
        }
    }));
}

/// Checks whether a panic on a thread ends the peer: on any thread but MCP's.
///
/// * `thread` - The thread's name, if it has one.
fn aborts(thread: Option<&str>) -> bool {
    thread != Some(mcp::THREAD)
}

/// Creates (or empties) a file only its user can read or write.
fn private_file(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

fn serve(group: Option<String>, name: Option<String>) -> ExitCode {
    let dir = state_dir();
    // Only the peer's user may reach its state and its control socket.
    if let Err(e) = fs::create_dir_all(&dir)
        .and_then(|_| fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)))
    {
        eprintln!("{}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    let id_file = dir.join("id");
    let id = match fs::read_to_string(&id_file) {
        Ok(id) => id.trim().to_string(),
        Err(_) => {
            let id = new_id();
            if let Err(e) = private_file(&id_file).and_then(|mut f| f.write_all(id.as_bytes())) {
                eprintln!("{}: {e}", id_file.display());
                return ExitCode::FAILURE;
            }
            id
        }
    };
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default();
    let name = name.unwrap_or_else(|| match hostname.as_str() {
        "" => "kaylee".into(),
        h => h.into(),
    });
    abort_on_panic_outside_mcp();
    let state = dir.join("state.json");
    let saved: Saved = match fs::read_to_string(&state) {
        Err(_) => Saved::default(),
        Ok(json) => serde_json::from_str(&json).unwrap_or_else(|e| {
            eprintln!("{} unreadable, starting afresh: {e}", state.display());
            Saved::default()
        }),
    };
    if saved.group.is_empty() && group.is_none() {
        eprintln!("no group yet: run `alarm-sync serve --group NAME` once");
        return ExitCode::from(2);
    }
    // --group names the first group only: a move made since (`alarm-sync group NAME`) stands.
    let first = group.filter(|_| saved.group.is_empty());
    let hub = Arc::new(Hub::default());
    let platform = Arc::new(Service {
        saves: saver(state),
        last: Default::default(),
        hub: hub.clone(),
    });
    let mut cfg = RuntimeConfig::device(&id, &name, true);
    let app = app_dir();
    if let Err(e) = fs::create_dir_all(&app) {
        eprintln!("{}: {e}", app.display());
    }
    cfg.app = Some(AppFiles::Store { dir: app });
    let rt = Arc::new(Runtime::start(cfg, saved, platform));
    if let Some(g) = first {
        rt.call(move |n, now| n.set_group(now, &g));
    }
    let socket = control_socket(&dir);
    let peer = verbs::Peer {
        rt: rt.clone(),
        hub,
    };
    if let Err(e) = control::serve(&socket, peer.clone()) {
        eprintln!("{}: {e}", socket.display());
        return ExitCode::FAILURE;
    }
    // Without MCP the devices still sync, so a port taken costs only the agents' tools.
    let agents = match mcp::serve(peer, mcp::PORT, mcp::hosts(&hostname), mcp::LIMITS) {
        Ok(port) => format!("MCP on TCP {port}"),
        Err(e) => format!("no MCP: TCP {}: {e}", mcp::PORT),
    };
    eprintln!(
        "alarm-sync peer {name} ({id}) on UDP 47800, TCP {TCP_PORT}; \
         the app on TCP {APP_PORT}; the command on {}; {agents}",
        socket.display()
    );
    // The runtime's own threads do the work until the service is stopped. The zone's changes
    // are known a year ahead, so they are read again each day.
    loop {
        let zone = local_zone();
        rt.call(move |n, now| n.set_zone(now, zone));
        std::thread::sleep(Duration::from_secs(86_400));
    }
}
