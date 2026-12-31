//! The peer's control socket: how the `alarm-sync` command on kaylee asks the peer to do a verb.
//! A Unix socket in the peer's state folder, which only its user can open, so that nothing else
//! on kaylee or the network reaches it.
//!
//! The command sends its words as one JSON line; the peer answers with one JSON line per piece
//! of output, then the exit code:
//!
//! ```text
//! → ["alarm","06:45","--label","Wake up"]
//! ← {"out":"k7q: set on Pixel 7 Pro, Galaxy Tab S9\n"}
//! ← {"exit":0}
//! ```

use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::verbs::{self, MISREAD, Peer, Request, Sink, USAGE};

/// The longest request line the peer reads, in bytes: a command line with a long label.
const MAX_REQUEST: u64 = 16 * 1024;

/// Listens on the control socket at `path`, in a thread of its own, and does each request it
/// reads on `peer`. Replaces a socket left by an earlier run.
pub fn serve(path: &Path, peer: Peer) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new()
        .name("control".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let peer = peer.clone();
                let _ = std::thread::Builder::new()
                    .name("control request".into())
                    .spawn(move || answer(stream, &peer));
            }
        })?;
    Ok(())
}

/// Reads one request from the command and does it, saying its output as it comes.
fn answer(stream: UnixStream, peer: &Peer) {
    let Ok(reader) = stream.try_clone() else {
        return;
    };
    let mut line = Vec::new();
    if BufReader::new(reader.take(MAX_REQUEST))
        .read_until(b'\n', &mut line)
        .is_err()
    {
        return;
    }
    let mut to = Frames(stream);
    let words: Option<Vec<String>> = serde_json::from_slice(&line).ok();
    let req = words
        .as_deref()
        .and_then(verbs::read_line)
        .as_ref()
        .and_then(Request::read);
    let code = match req {
        Some(req) => verbs::run(peer, req, &mut to),
        None => {
            let _ = to.err(&format!("{USAGE}\n"));
            MISREAD
        }
    };
    let _ = to.send(json!({ "exit": code }));
}

/// The command's output, as JSON lines on its socket.
struct Frames(UnixStream);

impl Frames {
    fn send(&mut self, v: Value) -> io::Result<()> {
        let mut line = v.to_string();
        line.push('\n');
        self.0.write_all(line.as_bytes())
    }
}

impl Sink for Frames {
    fn out(&mut self, text: &str) -> io::Result<()> {
        self.send(json!({ "out": text }))
    }

    fn err(&mut self, text: &str) -> io::Result<()> {
        self.send(json!({ "err": text }))
    }

    fn gone(&mut self) -> bool {
        // The command sends nothing after its request: the socket reads as ended once it has
        // gone.
        let _ = self.0.set_read_timeout(Some(Duration::from_millis(1)));
        let mut b = [0u8; 1];
        match self.0.read(&mut b) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(
                e.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ),
        }
    }
}

/// Asks the peer listening at `path` to do what `words` say, printing its output as the
/// command's own, and returns the exit code it gives. Says so, and returns 1, if no peer
/// listens there.
pub fn ask(path: &Path, words: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let mut stream = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(
                err,
                "no alarm-sync peer on this machine ({}: {e}): is `alarm-sync serve` running?",
                path.display()
            );
            return verbs::FAILED;
        }
    };
    let mut request = json!(words).to_string();
    request.push('\n');
    if stream.write_all(request.as_bytes()).is_err() {
        let _ = writeln!(err, "the alarm-sync peer closed the connection");
        return verbs::FAILED;
    }
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(text) = v["out"].as_str() {
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
        } else if let Some(text) = v["err"].as_str() {
            let _ = err.write_all(text.as_bytes());
        } else if let Some(code) = v["exit"].as_u64() {
            return u8::try_from(code).unwrap_or(verbs::FAILED);
        }
    }
    let _ = writeln!(err, "the alarm-sync peer closed the connection");
    verbs::FAILED
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestPeer;

    /// A test peer with its control socket open.
    struct Socketed(TestPeer);

    impl Socketed {
        fn start(name: &str) -> Socketed {
            let p = TestPeer::start(name);
            serve(&p.dir.join("control.sock"), p.peer.clone()).unwrap();
            Socketed(p)
        }

        /// Runs the command with these words, and gets its output, errors and exit code.
        fn command(&self, words: &[&str]) -> (String, String, u8) {
            let words: Vec<String> = words.iter().map(ToString::to_string).collect();
            let (mut out, mut err) = (vec![], vec![]);
            let code = ask(&self.0.dir.join("control.sock"), &words, &mut out, &mut err);
            (
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
                code,
            )
        }
    }

    #[test]
    fn the_command_shows_and_moves_the_peers_group() {
        let p = Socketed::start("group");
        let mode = fs::metadata(p.0.dir.join("control.sock"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "others can open the socket");
        assert_eq!(p.command(&["group"]), ("Before\n".into(), String::new(), 0));
        assert_eq!(
            p.command(&["group", "Before"]).0,
            "the peer is in Before already\n"
        );
        assert_eq!(p.command(&["group", " "]).2, MISREAD);
        assert_eq!(
            p.command(&["group", "--", "After"]),
            (
                "moved the peer from Before to After\n".into(),
                String::new(),
                0
            )
        );
        assert_eq!(
            p.command(&["group", "after"]).0,
            "the peer now names its group after: the same group\n"
        );
        assert_eq!(
            p.0.peer.rt.ask(|n, _| n.saved().group).as_deref(),
            Some("after")
        );
    }

    #[test]
    fn the_command_shows_the_group_and_changes_its_alarms() {
        let p = Socketed::start("alarms");
        let (out, _, code) = p.command(&["status"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("Before  ·  syncing on"), "{out}");
        assert!(
            out.contains("Test peer  together     this machine"),
            "{out}"
        );
        // Alone in its group: the peer holds the alarm, and no device shares it.
        let (out, err, code) = p.command(&["alarm", "07:30", "--name", "Taxi"]);
        assert_eq!((code, err.as_str()), (1, ""), "{out}");
        assert!(
            out.starts_with("alarm \"Taxi\" 07:30 once: set, but on no device yet; rings 07:30"),
            "{out}"
        );
        assert!(
            p.command(&["status"])
                .0
                .contains("\n  \"Taxi\"  07:30 once  ·  next 07:30")
        );
        assert_eq!(
            p.command(&["delete", "taxi"]).0,
            "alarm \"Taxi\" 07:30 once: deleted\n"
        );
        let (_, err, code) = p.command(&["off", "Taxi"]);
        assert_eq!(code, 1);
        assert_eq!(err, "no alarm named \"Taxi\"; there are no alarms\n");
        // One with no name goes by its time.
        p.command(&["alarm", "6:15 am", "--days", "weekdays"]);
        assert_eq!(
            p.command(&["delete", "06:15"]).0,
            "alarm 06:15 mon,tue,wed,thu,fri: deleted\n"
        );
        assert_eq!(
            p.command(&["alarm", "07:30", "--device", "Pixel 8"]).2,
            MISREAD
        );
        assert_eq!(p.command(&["alarm", "07:30", "--name", "7pm"]).2, MISREAD);
        assert_eq!(p.command(&["alarm", "7.30"]).2, MISREAD);
        assert_eq!(p.command(&["serve"]).2, MISREAD, "serve over the socket");
    }

    #[test]
    fn watch_ends_when_its_reader_goes() {
        let p = Socketed::start("watch");
        let mut s = UnixStream::connect(p.0.dir.join("control.sock")).unwrap();
        s.write_all(b"[\"watch\"]\n").unwrap();
        let mut first = String::new();
        BufReader::new(s.try_clone().unwrap())
            .read_line(&mut first)
            .unwrap();
        assert!(first.contains(r#"\"event\":\"device\""#), "{first}");
        assert_eq!(p.0.peer.hub.held(), 1);
        drop(s);
        // The verb notices within a second, and lets its receiver go.
        std::thread::sleep(Duration::from_millis(1_500));
        p.0.peer.hub.publish(&p.0.peer.rt.snapshot());
        assert_eq!(p.0.peer.hub.held(), 0, "watching a reader that went");
    }

    #[test]
    fn the_command_says_when_no_peer_listens() {
        let (mut out, mut err) = (vec![], vec![]);
        let path = std::env::temp_dir().join("alarm-sync-test-none/control.sock");
        let code = ask(&path, &["status".into()], &mut out, &mut err);
        assert_eq!(code, 1);
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.starts_with("no alarm-sync peer on this machine"),
            "{err}"
        );
    }
}
