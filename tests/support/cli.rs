//! The binary as a user runs it, for the tests that start it: a throwaway
//! wallet in a temp dir, `CHAINTRACKS_URL=off` and the served loop off, the
//! settings of the person running the tests kept out, so nothing reaches
//! the network.

use std::process::{Child, Command};
use tempfile::TempDir;

/// `bsv-wallet` in `dir`, on no header service and no served loop.
pub fn wallet(dir: &TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"));
    cmd.current_dir(dir.path())
        .env_remove("ROOT_KEY")
        .env_remove("AUTH_TOKEN")
        .env_remove("BIND_ADDR")
        .env_remove("TLS_CERT_PATH")
        .env_remove("TLS_KEY_PATH")
        .env_remove("ARC_MODE")
        .env_remove("ARCADE")
        .env_remove("ARC_URL")
        .env("CHAINTRACKS_URL", "off")
        .env("BROADCAST_RECONCILE", "0")
        .env("RUST_LOG", "warn");
    cmd
}

/// A wallet made by `init` in `dir`.
pub fn init(dir: &TempDir) {
    let out = wallet(dir)
        .args(["--db", "wallet.db", "init"])
        .output()
        .expect("run init");
    assert!(
        out.status.success(),
        "init: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The child is killed by its own pid when the guard drops, pass or fail.
#[allow(dead_code)]
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
