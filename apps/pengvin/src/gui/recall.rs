//! The launcher hides while the title runs. Opening PengVIn again brings that window back.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

fn socket() -> PathBuf {
    pengvin_core::paths::state_home().join("launcher.sock")
}

/// Answers other launchers until dropped.
pub(super) struct Recall {
    listener: UnixListener,
    path: PathBuf,
}

impl Recall {
    pub(super) fn listen() -> Option<Self> {
        let path = socket();
        // A launcher that was killed leaves its socket behind.
        if UnixStream::connect(&path).is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused) {
            let _ = std::fs::remove_file(&path);
        }
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let bound = UnixListener::bind(&path).and_then(|listener| Ok((listener.try_clone()?, listener)));
        let (incoming, listener) = bound.inspect_err(|error| tracing::warn!(%error, "the hidden launcher can't be reopened")).ok()?;
        std::thread::spawn(move || {
            while let Ok((mut other, _)) = incoming.accept() {
                super::post(move |app| {
                    let _ = other.write_all(&[u8::from(app.come_back())]);
                });
            }
        });
        Some(Self { listener, path })
    }
}

impl Drop for Recall {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        // The thread above holds a copy: this ends its wait.
        unsafe { libc::shutdown(self.listener.as_raw_fd(), libc::SHUT_RDWR) };
    }
}

/// Whether a launcher was hidden behind its title and came back.
pub(super) fn ask() -> bool {
    let mut answer = [0];
    UnixStream::connect(socket())
        .and_then(|mut other| {
            other.set_read_timeout(Some(Duration::from_secs(2)))?;
            other.read_exact(&mut answer)
        })
        .is_ok()
        && answer == [1]
}
