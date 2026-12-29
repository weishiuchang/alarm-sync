//! A peer for tests: a node of its own with no network at all, never kaylee's, so that no test
//! can reach the devices.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use alarm_sync_core::node::Saved;
use alarm_sync_core::runtime::{Runtime, RuntimeConfig};

use crate::verbs::{Hub, Peer};

/// A peer named "Test peer", in the group "Before", with its files in a folder of its own
/// under the system's temporary folder. Dropping it stops its node and removes the folder.
pub struct TestPeer {
    /// Its folder.
    pub dir: PathBuf,
    /// The peer, as the verbs reach it.
    pub peer: Peer,
}

impl TestPeer {
    /// Starts a test peer.
    ///
    /// * `name` - A name for its folder, unique among the tests.
    pub fn start(name: &str) -> TestPeer {
        let dir =
            std::env::temp_dir().join(format!("alarm-sync-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = RuntimeConfig::device("dev9", "Test peer", true);
        cfg.udp_port = None;
        cfg.tcp_port = None;
        let saved = Saved {
            group: "Before".into(),
            ..Saved::default()
        };
        let hub = Arc::new(Hub::default());
        let platform = Arc::new(crate::Service {
            saves: crate::saver(dir.join("state.json")),
            last: Default::default(),
            hub: hub.clone(),
        });
        let rt = Arc::new(Runtime::start(cfg, saved, platform));
        TestPeer {
            dir,
            peer: Peer { rt, hub },
        }
    }
}

impl Drop for TestPeer {
    fn drop(&mut self) {
        self.peer.rt.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}
