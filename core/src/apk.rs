//! The app's builds as files: kaylee giving them over HTTP on [`APP_PORT`], a device fetching
//! one, and the folders they are kept in. [`crate::update`] decides which build to fetch and
//! when.
//!
//! A build is asked for by its version code, and the answer is the APK, or 404 if kaylee
//! doesn't have that build:
//!
//! ```text
//! $ curl -o app.apk http://192.168.0.10:47802/app/29974060.apk
//! ```
//!
//! Anyone who can reach the port can fetch the app: it holds no secret. Android installs a
//! fetched build only if it is signed with the same key as the app it replaces, so whoever answers
//! can't make a device install anything else.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::runtime::{Platform, household};

/// The TCP port builds are given on.
pub const APP_PORT: u16 = 47802;
/// The largest build fetched, in bytes: the app is about 4 MB.
pub const MAX_APK: u64 = 32 << 20;
/// How many builds are given at once; a request past that gets 503 and is tried again later.
const MAX_GIVING: usize = 4;
/// How many connections are taken at once, their requests still being read included; one past
/// that is closed unanswered.
const MAX_OPEN: usize = 16;
/// How long a request may take to arrive, however slowly the other end sends it.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// The most header lines read from an answer.
const MAX_HEADERS: usize = 64;
/// How many builds kaylee keeps: the newest, and the one before in case it fails to install.
const STORE_KEEPS: usize = 2;
/// How long to try each address when fetching.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a fetch or a give may wait for the other end, between reads or writes.
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest a fetch may take in all, however slowly the other end sends.
pub const FETCH_LIMIT: Duration = Duration::from_secs(600);

/// Where a node's builds of the app are.
#[derive(Clone, Debug, PartialEq)]
pub enum AppFiles {
    /// A device: it fetches newer builds from kaylee into `downloads` to install them, and
    /// gives none.
    Device {
        /// The build it runs, as its version code.
        build: u32,
        /// The folder fetched builds go to.
        downloads: PathBuf,
    },
    /// kaylee: it gives the builds in `dir`, named `<build>.apk`, which `app/publish.sh` puts
    /// there, and fetches none.
    Store {
        /// The folder.
        dir: PathBuf,
    },
}

impl AppFiles {
    /// Gets the newest build this node has, or 0 if none.
    pub fn newest(&self) -> u32 {
        match self {
            AppFiles::Device { build, .. } => *build,
            AppFiles::Store { dir } => builds(dir).into_iter().max().unwrap_or(0),
        }
    }

    /// Gets the folder fetched builds go to, on a device.
    pub fn downloads(&self) -> Option<&Path> {
        match self {
            AppFiles::Device { downloads, .. } => Some(downloads),
            AppFiles::Store { .. } => None,
        }
    }

    /// Tidies the folder at the start: on a device, removes unfinished downloads; then
    /// [`AppFiles::prune`]s it. kaylee's unfinished files are `app/publish.sh`'s, and stay.
    pub fn tidy(&self) {
        if let Some(Ok(entries)) = self.downloads().map(fs::read_dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".apk.part") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        self.prune();
    }

    /// Gets the newest download kept from before, if newer than the build the device runs,
    /// with its file: the node takes it back at the start, so that a tap needn't fetch it
    /// again. None on kaylee.
    pub fn downloaded(&self) -> Option<(u32, PathBuf)> {
        match self {
            AppFiles::Device { build, downloads } => builds(downloads)
                .into_iter()
                .filter(|b| b > build)
                .max()
                .map(|b| (b, downloads.join(file_name(b)))),
            AppFiles::Store { .. } => None,
        }
    }

    /// Removes the builds no longer needed. A device keeps only its newest download, and only
    /// if newer than the build it runs; kaylee keeps `STORE_KEEPS`. One being given goes on
    /// being read to its end.
    pub fn prune(&self) {
        let (dir, gone): (&Path, Vec<u32>) = match self {
            AppFiles::Device { build, downloads } => {
                let have = builds(downloads);
                let newest = have.iter().copied().max().unwrap_or(0);
                let gone = have.into_iter().filter(|b| b <= build || *b < newest);
                (downloads, gone.collect())
            }
            AppFiles::Store { dir } => {
                let mut have = builds(dir);
                have.sort_unstable_by(|a, b| b.cmp(a));
                (dir, have.into_iter().skip(STORE_KEEPS).collect())
            }
        };
        for b in gone {
            let _ = fs::remove_file(dir.join(file_name(b)));
        }
    }
}

/// Gets the name of a build's file: `<build>.apk`.
fn file_name(build: u32) -> String {
    format!("{build}.apk")
}

/// Gets the builds in a folder, from its files' names.
fn builds(dir: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".apk")?.parse().ok()
        })
        .filter(|b| *b > 0)
        .collect()
}

/// Gives kaylee's builds to whoever asks on this listener, each request on its own thread.
///
/// * `l` - The listener, on [`APP_PORT`].
/// * `dir` - The folder of builds, named `<build>.apk`.
/// * `platform` - Where to log each build given.
pub fn give(l: TcpListener, dir: PathBuf, platform: Arc<dyn Platform>) {
    let open = Arc::new(AtomicUsize::new(0));
    let giving = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else { continue };
            if !s.peer_addr().is_ok_and(|a| household(a.ip())) {
                continue;
            }
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (dir, platform) = (dir.clone(), platform.clone());
            let (open, giving) = (open.clone(), giving.clone());
            thread::spawn(move || {
                let who = s
                    .peer_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_default();
                match answer(s, &dir, &giving) {
                    Ok(Some(line)) => platform.log(format!("{line} to {who}")),
                    Ok(None) => {}
                    Err(e) => platform.log(format!("giving the app to {who}: {e}")),
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// A connection whose reads end at a deadline, however slowly the other end sends, and each
/// within [`IO_TIMEOUT`].
struct Until {
    s: TcpStream,
    end: Instant,
}

impl Read for Until {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self
            .end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "out of time"))?;
        self.s.set_read_timeout(Some(left.min(IO_TIMEOUT)))?;
        self.s.read(buf)
    }
}

/// Answers one request: the build asked for, or why not, and gets what to log, if anything.
///
/// * `s` - The connection.
/// * `dir` - kaylee's folder of builds.
/// * `giving` - How many builds are being given: past [`MAX_GIVING`], the answer is 503.
fn answer(mut s: TcpStream, dir: &Path, giving: &AtomicUsize) -> io::Result<Option<String>> {
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    let until = Until {
        s: s.try_clone()?,
        end: Instant::now() + REQUEST_WAIT,
    };
    let mut r = BufReader::new(until.take(8192));
    let mut line = String::new();
    r.read_line(&mut line)?;
    // The headers aren't needed, but are read so that the request is whole before the answer.
    let mut header = String::new();
    while r.read_line(&mut header)? > 2 {
        header.clear();
    }
    let build = line
        .strip_prefix("GET /app/")
        .and_then(|rest| rest.split_once(".apk "))
        .and_then(|(b, _)| b.parse::<u32>().ok());
    let Some(build) = build else {
        s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(None);
    };
    if giving.fetch_add(1, Ordering::SeqCst) >= MAX_GIVING {
        giving.fetch_sub(1, Ordering::SeqCst);
        s.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(Some(format!("too busy to give build {build}")));
    }
    let given = give_file(&mut s, dir, build);
    giving.fetch_sub(1, Ordering::SeqCst);
    given
}

/// Sends a build's file, or 404 if kaylee doesn't keep it, and gets what to log.
fn give_file(s: &mut TcpStream, dir: &Path, build: u32) -> io::Result<Option<String>> {
    let Some((mut f, len)) = File::open(dir.join(file_name(build)))
        .ok()
        .and_then(|f| Some((f.metadata().ok()?.len(), f)))
        .map(|(len, f)| (f, len))
    else {
        s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(Some(format!("no build {build} to give")));
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.android.package-archive\r\n\
         Content-Length: {len}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(head.as_bytes())?;
    let sent = io::copy(&mut (&mut f).take(len), s)?;
    if sent != len {
        return Err(io::Error::other(format!("sent {sent} of {len} bytes")));
    }
    Ok(Some(format!("gave build {build} ({} MB)", len >> 20)))
}

/// Fetches a build from a peer into a folder, trying each of its addresses in turn, and gets
/// its file.
///
/// * `build` - The build.
/// * `addrs` - The peer's addresses, best first: IP addresses, or `ip:port`.
/// * `dir` - The folder: the build lands as `<build>.apk`, whole or not at all.
///
/// Returns an error saying why, for each address, if none gave the build.
pub fn fetch(build: u32, addrs: &[String], dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut why = Vec::new();
    for a in addrs {
        let at = match a.parse::<SocketAddr>() {
            Ok(at) => at,
            Err(_) => match a.parse::<IpAddr>() {
                Ok(ip) => SocketAddr::new(ip, APP_PORT),
                Err(_) => {
                    why.push(format!("{a}: not an address"));
                    continue;
                }
            },
        };
        match fetch_from(at, build, dir) {
            Ok(p) => return Ok(p),
            Err(e) => why.push(format!("{a}: {e}")),
        }
    }
    Err(why.join("; "))
}

fn fetch_from(at: SocketAddr, build: u32, dir: &Path) -> io::Result<PathBuf> {
    let mut s = TcpStream::connect_timeout(&at, CONNECT_TIMEOUT)?;
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    let request = format!(
        "GET /app/{} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n",
        file_name(build)
    );
    s.write_all(request.as_bytes())?;
    let mut r = BufReader::new(Until {
        s,
        end: Instant::now() + FETCH_LIMIT,
    });
    let mut line = String::new();
    (&mut r).take(1024).read_line(&mut line)?;
    let status = line.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(io::Error::other(format!("answer {}", line.trim())));
    }
    let mut len = None;
    for n in 0.. {
        if n == MAX_HEADERS {
            return Err(io::Error::other("too many headers"));
        }
        line.clear();
        (&mut r).take(8192).read_line(&mut line)?;
        let l = line.trim();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse::<u64>().ok();
        }
    }
    let len = len.ok_or_else(|| io::Error::other("no length"))?;
    if len > MAX_APK {
        return Err(io::Error::other(format!("{len} bytes is too large")));
    }
    let part = dir.join(format!("{}.part", file_name(build)));
    let got = (|| {
        let mut f = File::create(&part)?;
        let mut body = (&mut r).take(len);
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0u64;
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n])?;
            got += n as u64;
        }
        f.sync_all()?;
        Ok::<u64, io::Error>(got)
    })();
    match got {
        Ok(got) if got == len => {
            let done = dir.join(file_name(build));
            fs::rename(&part, &done)?;
            Ok(done)
        }
        Ok(got) => {
            let _ = fs::remove_file(&part);
            Err(io::Error::other(format!("got {got} of {len} bytes")))
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::ClockRequest;
    use crate::node::Snapshot;
    use std::sync::Mutex;

    /// A platform that keeps the lines logged.
    #[derive(Default)]
    struct Lines(Mutex<Vec<String>>);

    impl Platform for Lines {
        fn press(&self, _: Vec<String>) {}
        fn silence(&self, _: i64) {}
        fn save(&self, _: String) {}
        fn status(&self, _: Snapshot) {}
        fn log(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }
        fn clock(&self, _: ClockRequest) {}
        fn wake_at(&self, _: i64) {}
        fn install(&self, _: u32, _: String) {}
        fn fetching(&self, _: bool) {}
    }

    /// A folder of its own for one test, removed when dropped.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let p =
                std::env::temp_dir().join(format!("alarm-sync-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Starts giving the builds in this folder on a free port of 127.0.0.1, and gets its
    /// address.
    fn giver(dir: PathBuf) -> (String, Arc<Lines>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        let lines = Arc::new(Lines::default());
        give(l, dir, lines.clone());
        (at, lines)
    }

    #[test]
    fn a_store_gives_its_builds_and_a_device_fetches_one_whole() {
        let store = Dir::new("store");
        let into = Dir::new("into");
        let apk: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(store.0.join("300.apk"), &apk).unwrap();
        fs::write(store.0.join("200.apk"), b"older").unwrap();
        let files = AppFiles::Store {
            dir: store.0.clone(),
        };
        assert_eq!(files.newest(), 300);
        let (at, lines) = giver(store.0.clone());
        let got = fetch(300, &["127.0.0.1:1".into(), at.clone()], &into.0).unwrap();
        assert_eq!(got, into.0.join("300.apk"));
        assert_eq!(fs::read(&got).unwrap(), apk);
        let err = fetch(400, &[at], &into.0).unwrap_err();
        assert!(err.contains("404"), "{err}");
        assert!(!into.0.join("400.apk").exists());
        assert!(!into.0.join("400.apk.part").exists());
        // The giving thread logs once the answer is sent, so maybe after the fetch ends.
        let logged = |p: &str| lines.0.lock().unwrap().iter().any(|l| l.starts_with(p));
        for _ in 0..200 {
            if logged("gave build 300") && logged("no build 400") {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let lines = lines.0.lock().unwrap().clone();
        assert!(
            lines.iter().any(|l| l.starts_with("gave build 300")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.starts_with("no build 400")),
            "{lines:?}"
        );
    }

    #[test]
    fn idle_connections_neither_keep_a_build_from_a_device_nor_stay_long() {
        let store = Dir::new("idle-store");
        let into = Dir::new("idle-into");
        fs::write(store.0.join("300.apk"), b"build").unwrap();
        let (at, _) = giver(store.0.clone());
        // More idle connections than builds given at once: none of them counts as giving.
        let idle: Vec<TcpStream> = (0..MAX_GIVING + 1)
            .map(|_| TcpStream::connect(&at).unwrap())
            .collect();
        thread::sleep(Duration::from_millis(100));
        let got = fetch(300, &[at], &into.0).unwrap();
        assert_eq!(fs::read(got).unwrap(), b"build");
        // One that never finishes its request is closed once its time is up.
        let mut s = &idle[0];
        s.write_all(b"GET /app/300.apk HTTP/1.1\r\n").unwrap();
        let _ = s.set_read_timeout(Some(REQUEST_WAIT + Duration::from_secs(2)));
        let mut rest = Vec::new();
        let started = Instant::now();
        let _ = s.read_to_end(&mut rest);
        assert!(started.elapsed() < REQUEST_WAIT + Duration::from_secs(1));
        assert!(
            rest.is_empty(),
            "answered: {:?}",
            String::from_utf8_lossy(&rest)
        );
    }

    #[test]
    fn a_short_answer_leaves_no_build() {
        let into = Dir::new("short");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 512];
            while !got.ends_with(b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nonly this")
                .unwrap();
        });
        let err = fetch(300, &[at], &into.0).unwrap_err();
        assert!(err.contains("got 9 of 1000"), "{err}");
        assert!(fs::read_dir(&into.0).unwrap().next().is_none());
    }

    #[test]
    fn a_build_too_large_is_refused_unread() {
        let into = Dir::new("large");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 512];
            while !got.ends_with(b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", MAX_APK + 1);
            let _ = s.write_all(head.as_bytes());
        });
        let err = fetch(300, &[at], &into.0).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(fs::read_dir(&into.0).unwrap().next().is_none());
    }

    #[test]
    fn tidying_keeps_what_each_node_needs() {
        let d = Dir::new("tidy");
        for f in ["100.apk", "200.apk", "300.apk", "400.apk.part", "notes.txt"] {
            fs::write(d.0.join(f), b"x").unwrap();
        }
        let left = || {
            let mut l: Vec<String> = fs::read_dir(&d.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            l.sort();
            l
        };
        // kaylee keeps its two newest, and a copy publish.sh hasn't finished.
        AppFiles::Store { dir: d.0.clone() }.tidy();
        assert_eq!(left(), ["200.apk", "300.apk", "400.apk.part", "notes.txt"]);
        // A device drops what it runs or is newer than, and a download it didn't finish.
        let device = AppFiles::Device {
            build: 200,
            downloads: d.0.clone(),
        };
        device.tidy();
        assert_eq!(
            left(),
            ["300.apk", "notes.txt"],
            "newer than it runs: still to install"
        );
        assert_eq!(device.downloaded(), Some((300, d.0.join("300.apk"))));
        // Of two downloads, it keeps the newer.
        fs::write(d.0.join("500.apk"), b"x").unwrap();
        device.tidy();
        assert_eq!(left(), ["500.apk", "notes.txt"]);
        let running = AppFiles::Device {
            build: 500,
            downloads: d.0.clone(),
        };
        assert_eq!(running.downloaded(), None, "it runs that build");
        assert_eq!(AppFiles::Store { dir: d.0.clone() }.downloaded(), None);
    }
}
