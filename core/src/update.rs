//! Updating the Android app from kaylee: which build to fetch, and when to install it.
//!
//! kaylee keeps the builds `app/publish.sh` puts in its folder and says in its hellos which is
//! the newest (`Hello::u`). A device's screen offers a newer build than its own once it hears
//! of one, and nothing is fetched until the owner taps its update button (the owner,
//! 2026-12-29: "download on demand rather than preemptively"). The tap fetches the build from
//! kaylee over kaylee's TCP port, unless its download is kept from before, and installs it once
//! nothing rings or is about to. A build is the app's version code: the minutes since 1970 at
//! which it was built, so a later build is always the larger.
//!
//! ```
//! use alarm_sync_core::update::{Source, Updates};
//!
//! let mut u = Updates::new(29_970_000);
//! let addrs = vec!["192.168.0.10".into()];
//! let kaylee = Source { id: "7kay9x".into(), build: 29_970_060, addrs };
//! assert_eq!(u.next_fetch(0, 29_970_060, &[kaylee.clone()]), None, "nobody asked");
//! // The owner taps the update button.
//! u.ask();
//! let f = u.next_fetch(0, 29_970_060, &[kaylee]).unwrap();
//! assert_eq!((f.build, f.from.as_str()), (29_970_060, "7kay9x"));
//! let file = "/cache/updates/29970060.apk".to_string();
//! u.fetched(f.build, file.clone());
//! assert_eq!(u.install_now(2_000, true, 29_970_060), Some((29_970_060, file)));
//! ```

/// How lately a link host must have been heard, unless a link to it is open, for a device to
/// fetch from it: one heard of longer ago is unlikely to answer.
pub const HEARD_LATELY_MS: i64 = 10 * 60_000;
/// How long a fetch may go without a report before it counts as failed: longer than
/// [`crate::apk::FETCH_LIMIT`], so that a fetch always ends before another starts.
pub const FETCH_TIMEOUT_MS: i64 = 15 * 60_000;
/// How long before a ring a device won't install: installing restarts the app, which then
/// can't stop the others for a few seconds.
pub const INSTALL_QUIET_MS: i64 = 2 * 60_000;
/// How often a device waiting to install checks again that nothing rings or is about to.
pub const INSTALL_CHECK_MS: i64 = 60_000;
/// How long an install may go without a report before the owner may tap again. A good install
/// ends the app, so no report comes.
pub const INSTALL_TIMEOUT_MS: i64 = 10 * 60_000;

/// A link host (kaylee) that gives a build of the app to this device.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// Its id.
    pub id: String,
    /// The build it gives this device.
    pub build: u32,
    /// Its addresses, to fetch from.
    pub addrs: Vec<String>,
}

/// A fetch to start: a build, from a peer at these addresses.
#[derive(Clone, Debug, PartialEq)]
pub struct Fetch {
    /// The build.
    pub build: u32,
    /// The peer's id.
    pub from: String,
    /// The peer's addresses.
    pub addrs: Vec<String>,
}

/// One node's progress towards the build the owner asked for: fetched, then installed.
#[derive(Clone, Debug, Default)]
pub struct Updates {
    /// The build this node has: the one a device runs, or the newest kaylee keeps; 0 if none.
    pub own: u32,
    /// True once the owner asked to update, until the install starts or the fetch fails.
    asked: bool,
    /// The fetch under way, if any: its build, its peer, and when it started.
    fetching: Option<(u32, String, i64)>,
    /// The newest download kept, if newer than this node's own: its build and file.
    fetched: Option<(u32, String)>,
    /// The install under way, if any: its build, and when it was asked for.
    installing: Option<(u32, i64)>,
    /// When an install the owner asked for was last found unsafe, to check again
    /// [`INSTALL_CHECK_MS`] later.
    deferred: Option<i64>,
}

impl Updates {
    /// Creates the progress of a node that has this build (0 for none).
    ///
    /// * `own` - The build: the one a device runs, or the newest kaylee keeps.
    pub fn new(own: u32) -> Updates {
        Updates {
            own,
            ..Updates::default()
        }
    }

    /// Sets the build this node has: on a device, the one it runs, at the start; on kaylee, the
    /// newest in its folder.
    ///
    /// * `build` - The build.
    pub fn set_own(&mut self, build: u32) {
        self.own = build;
    }

    /// Checks whether this build's download is here: true if it is; false otherwise.
    pub fn has(&self, build: u32) -> bool {
        self.fetched.as_ref().is_some_and(|f| f.0 == build)
    }

    /// Notes that the owner asked to update: [`Updates::next_fetch`] and
    /// [`Updates::install_now`] then fetch the build and install it.
    pub fn ask(&mut self) {
        self.asked = true;
    }

    /// Checks whether an update the owner asked for is under way: true while it is fetched,
    /// waits to be installed, or is being installed; false otherwise.
    pub fn updating(&self) -> bool {
        self.asked || self.installing.is_some()
    }

    /// Gets the fetch to start now, if any: the owner asked for build `target`, its download
    /// isn't here, no fetch is under way, and a source gives it.
    pub fn next_fetch(&mut self, now: i64, target: u32, sources: &[Source]) -> Option<Fetch> {
        if !self.asked || self.installing.is_some() || self.has(target) {
            return None;
        }
        if self
            .fetching
            .as_ref()
            .is_some_and(|f| now - f.2 < FETCH_TIMEOUT_MS)
        {
            return None;
        }
        self.fetching = None;
        let s = sources
            .iter()
            .find(|s| s.build == target && target > self.own && !s.addrs.is_empty())?;
        self.fetching = Some((s.build, s.id.clone(), now));
        Some(Fetch {
            build: s.build,
            from: s.id.clone(),
            addrs: s.addrs.clone(),
        })
    }

    /// Records a fetch that finished, or a download kept from before the app started: the
    /// build is in this file.
    ///
    /// * `build` - The build.
    /// * `path` - Its file.
    pub fn fetched(&mut self, build: u32, path: String) {
        self.fetching = None;
        if build > self.own {
            self.fetched = Some((build, path));
        }
    }

    /// Records a fetch that failed: the update ends, and the owner may tap again.
    pub fn fetch_failed(&mut self) {
        self.fetching = None;
        self.asked = false;
    }

    /// Gets the download to install now, if the owner asked, it is build `target`, and `quiet`
    /// (nothing rings or is about to) allows; otherwise notes to check again later.
    pub fn install_now(&mut self, now: i64, quiet: bool, target: u32) -> Option<(u32, String)> {
        if !self.asked || self.installing.is_some() || target <= self.own {
            return None;
        }
        let f = self.fetched.clone().filter(|f| f.0 == target)?;
        if !quiet {
            self.deferred = Some(now);
            return None;
        }
        self.deferred = None;
        self.asked = false;
        self.installing = Some((f.0, now));
        Some(f)
    }

    /// Records an install that didn't happen: Android or the owner turned it down. Its download
    /// is kept, so that the next tap installs it without fetching it again. A report on another
    /// build leaves the install under way.
    ///
    /// * `build` - The build Android reported on.
    pub fn install_failed(&mut self, build: u32) {
        if self.installing.is_some_and(|i| i.0 == build) {
            self.installing = None;
        }
    }

    /// Gets the next time something here is due: a fetch or an install to time out, an
    /// install to check.
    pub fn next_due(&self) -> Option<i64> {
        [
            self.fetching.as_ref().map(|f| f.2 + FETCH_TIMEOUT_MS),
            self.deferred.map(|t| t + INSTALL_CHECK_MS),
            self.installing.map(|i| i.1 + INSTALL_TIMEOUT_MS),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Ends a fetch or an install that went unanswered, so that the owner may tap again.
    pub fn expire(&mut self, now: i64) {
        if self.deferred.is_some_and(|t| now - t >= INSTALL_CHECK_MS) {
            self.deferred = None;
        }
        if self
            .fetching
            .as_ref()
            .is_some_and(|f| now - f.2 >= FETCH_TIMEOUT_MS)
        {
            self.fetch_failed();
        }
        if self
            .installing
            .is_some_and(|i| now - i.1 >= INSTALL_TIMEOUT_MS)
        {
            self.installing = None;
        }
    }
}

/// Gets when a build was made, for logs: "2026-12-28 09:40 UTC".
///
/// * `build` - The build.
pub fn built(build: u32) -> String {
    let mins = build as i64;
    let (days, rest) = (mins.div_euclid(1440), mins.rem_euclid(1440));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: &str, build: u32) -> Source {
        Source {
            id: id.into(),
            build,
            addrs: vec!["192.168.0.10".into()],
        }
    }

    #[test]
    fn nothing_is_fetched_until_the_owner_asks() {
        let mut u = Updates::new(100);
        let all = [source("kaylee", 300)];
        assert_eq!(u.next_fetch(0, 300, &all), None);
        assert!(!u.updating());
        u.ask();
        assert!(u.updating());
        let f = u.next_fetch(0, 300, &all).unwrap();
        assert_eq!((f.build, f.from.as_str()), (300, "kaylee"));
        // One fetch at a time, until it times out; then the owner may tap again.
        assert_eq!(u.next_fetch(1_000, 300, &all), None);
        assert_eq!(u.next_due(), Some(FETCH_TIMEOUT_MS));
        u.expire(FETCH_TIMEOUT_MS);
        assert!(!u.updating());
        assert_eq!(u.next_fetch(FETCH_TIMEOUT_MS, 300, &all), None);
    }

    #[test]
    fn only_the_build_offered_is_fetched_from_a_source_that_gives_it() {
        let mut u = Updates::new(100);
        u.ask();
        // The source gives another build than the screen offered, or has no address.
        assert_eq!(u.next_fetch(0, 300, &[source("kaylee", 200)]), None);
        let mut far = source("kaylee", 300);
        far.addrs.clear();
        assert_eq!(u.next_fetch(0, 300, &[far]), None);
        // A build no newer than its own is never fetched.
        assert_eq!(u.next_fetch(0, 100, &[source("kaylee", 100)]), None);
        assert!(u.next_fetch(0, 300, &[source("kaylee", 300)]).is_some());
    }

    #[test]
    fn a_failed_fetch_ends_the_update() {
        let mut u = Updates::new(100);
        u.ask();
        u.next_fetch(0, 300, &[source("kaylee", 300)]).unwrap();
        u.fetch_failed();
        assert!(!u.updating());
        assert_eq!(u.next_fetch(1_000, 300, &[source("kaylee", 300)]), None);
        u.ask();
        assert!(u.next_fetch(2_000, 300, &[source("kaylee", 300)]).is_some());
    }

    #[test]
    fn a_download_installs_once_it_is_quiet_and_is_kept_if_turned_down() {
        let mut u = Updates::new(100);
        u.ask();
        u.next_fetch(0, 300, &[source("kaylee", 300)]).unwrap();
        u.fetched(300, "/c/300.apk".into());
        assert_eq!(u.install_now(1_000, false, 300), None);
        assert_eq!(u.next_due(), Some(1_000 + INSTALL_CHECK_MS));
        assert!(u.updating(), "it waits");
        assert_eq!(
            u.install_now(2_000, true, 300),
            Some((300, "/c/300.apk".into()))
        );
        assert_eq!(u.install_now(3_000, true, 300), None, "asked once");
        assert!(u.updating(), "being installed");
        // A report on another build changes nothing.
        u.install_failed(200);
        assert!(u.updating());
        // Turned down: the next tap installs the same download, unfetched.
        u.install_failed(300);
        assert!(!u.updating());
        u.ask();
        assert_eq!(u.next_fetch(4_000, 300, &[source("kaylee", 300)]), None);
        assert!(u.install_now(4_000, true, 300).is_some());
        // No report at all: the owner may tap again after the timeout.
        u.expire(4_000 + INSTALL_TIMEOUT_MS);
        assert!(!u.updating());
    }

    #[test]
    fn a_download_of_another_build_isnt_installed() {
        let mut u = Updates::new(100);
        u.fetched(300, "/c/300.apk".into());
        u.ask();
        // kaylee now gives 400: that is fetched, not 300 installed.
        assert_eq!(u.install_now(0, true, 400), None);
        assert_eq!(
            u.next_fetch(0, 400, &[source("kaylee", 400)])
                .unwrap()
                .build,
            400
        );
        // A download no newer than its own isn't kept.
        let mut v = Updates::new(300);
        v.fetched(200, "/c/200.apk".into());
        assert!(!v.has(200));
    }

    #[test]
    fn a_build_reads_as_its_time() {
        // 2026-12-28 09:40 UTC is 1798450800 s since 1970.
        assert_eq!(built((1_798_450_800 / 60) as u32), "2026-12-28 09:40 UTC");
        assert_eq!(built(0), "1970-01-01 00:00 UTC");
    }
}
