use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::pad::SteamClient;
use crate::thread::{self, Class};

pub mod grips;

const HIDIOCGRAWINFO: u64 = 0x8008_4803;
const HIDIOCSFEATURE_64: u64 = 0xc040_4806;
const MODE_INTERVAL: Duration = Duration::from_secs(3);
const MODE_RETRY: Duration = Duration::from_millis(100);
const RUMBLE_INTERVAL: Duration = Duration::from_millis(40);
const SILENCE: Duration = Duration::from_secs(2);
const LIVE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub struct Report {
    pub buttons: u32,
    pub triggers: [i16; 2],
    pub sticks: [i16; 4],
}

impl Report {
    fn parse(data: &[u8]) -> Option<Self> {
        match (data.first()?, data.len()) {
            (0x42, 54) | (0x45 | 0x47, 46) => {}
            _ => return None,
        }
        let axis = |i| i16::from_le_bytes([data[i], data[i + 1]]);
        Some(Self {
            buttons: u32::from_le_bytes(data[2..6].try_into().unwrap()),
            triggers: [axis(6), axis(8)],
            sticks: [axis(10), axis(12), axis(14), axis(16)],
        })
    }
}

pub struct Controller {
    native: Arc<grips::Native>,
    input: File,
    last: Option<Report>,
    opened: Instant,
    received: Option<Instant>,
    check_after: Option<Instant>,
    present: bool,
    worker: Option<(SyncSender<()>, JoinHandle<()>)>,
}

impl SteamClient {
    fn open_verified(&self) -> io::Result<File> {
        let input = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&self.node)?;
        let mut id = [0u16; 4];
        // SAFETY: HIDIOCGRAWINFO writes the 8 bytes `id` holds.
        if unsafe { libc::ioctl(input.as_raw_fd(), HIDIOCGRAWINFO, id.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if id != [self.bus, 0, self.vendor, self.product] {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(input)
    }
}

impl Controller {
    pub fn open(client: &SteamClient, present: bool) -> io::Result<Self> {
        let input = client.open_verified()?;
        let mut controller = Self {
            native: Arc::new(grips::Native::new(client)),
            input,
            last: None,
            opened: Instant::now(),
            received: None,
            check_after: None,
            present,
            worker: None,
        };
        if present && !client.generic {
            controller.start()?;
        }
        Ok(controller)
    }

    fn start(&mut self) -> io::Result<()> {
        let output = self.input.try_clone()?;
        let (changed, rx) = mpsc::sync_channel(1);
        let native = Arc::clone(&self.native);
        let class = if native.client.grips {
            Class::Audio
        } else {
            Class::Io
        };
        let worker = thread::spawn(class, "pengvin-steam", 0, move || {
            drive(output, rx, &native);
        })?;
        tracing::info!(path = %self.client().node.display(), "Steam Controller connected");
        self.worker = Some((changed, worker));
        Ok(())
    }

    pub(super) fn needs_scan(&self) -> bool {
        self.check_after.is_some_and(|at| Instant::now() >= at)
    }

    pub(super) fn state(
        &mut self,
        scanned: Option<Instant>,
        grace: Duration,
    ) -> io::Result<Option<Report>> {
        if self
            .worker
            .as_ref()
            .is_some_and(|(_, worker)| worker.is_finished())
        {
            return Err(io::Error::other("Steam Controller output worker stopped"));
        }
        let mut buf = [0u8; 64];
        for _ in 0..64 {
            let len = match self.input.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::NotConnected.into()),
                Ok(len) => len,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if matches!(&buf[..len], [0x79 | 0x46, 1]) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            if let Some(report) = Report::parse(&buf[..len]) {
                let now = Instant::now();
                // Empty Puck slots can sit open indefinitely. Give Steam time to
                // claim each live connection before switching it to gamepad mode.
                if self.client().generic
                    && self.worker.is_none()
                    && self
                        .received
                        .is_none_or(|last| now.duration_since(last) > LIVE)
                {
                    self.check_after = Some(now + grace);
                }
                self.last = Some(report);
                self.received = Some(now);
            } else {
                self.native.receive(&buf[..len]);
            }
        }
        let Some(received) = self.received else {
            if self.present && self.opened.elapsed() > SILENCE {
                return Err(io::ErrorKind::TimedOut.into());
            }
            return Ok(None);
        };
        let age = received.elapsed();
        if age > SILENCE {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if age > LIVE {
            self.check_after = None;
            if self.last.take().is_some() {
                self.rumble(0, 0);
            }
            return Ok(None);
        }
        if self.worker.is_none() {
            if self
                .check_after
                .is_some_and(|at| scanned.is_none_or(|scan| scan < at))
            {
                return Ok(None);
            }
            self.check_after = None;
            self.start()?;
        }
        Ok(self.last)
    }

    pub fn has_input_node(&self) -> bool {
        self.present
    }

    pub fn client(&self) -> &SteamClient {
        &self.native.client
    }

    pub(super) fn can_play_grips(&self) -> bool {
        self.client().grips && self.last.is_some() && self.worker.is_some()
    }

    pub(super) fn route_grips(&self, strength: f32) -> bool {
        self.native.route(strength, || {
            if let Some((changed, _)) = &self.worker {
                let _ = changed.try_send(());
            }
        })
    }

    pub fn reported(&self) -> bool {
        self.received.is_some()
    }

    pub(super) fn active(&self) -> bool {
        self.worker.is_some()
    }

    pub fn rumble(&self, low: u16, high: u16) {
        let levels = u32::from(low) | (u32::from(high) << 16);
        if self.native.rumble.swap(levels, Ordering::Relaxed) != levels
            && let Some((changed, _)) = &self.worker
        {
            let _ = changed.try_send(());
        }
    }
}

fn send_rumble(output: &File, levels: u32) -> io::Result<()> {
    const HAPTIC_RUMBLE: u8 = 0x80;
    let [ll, lh, hl, hh] = levels.to_le_bytes();
    grips::report(output, &[HAPTIC_RUMBLE, 0, 0, 0, ll, lh, 0, hl, hh, 0])
}

fn refresh_gamepad_mode(output: &File) -> io::Result<()> {
    const SET_SETTINGS: u8 = 0x87;
    const LIZARD_MODE: u8 = 9;
    let mut gamepad = [0u8; 64];
    gamepad[..6].copy_from_slice(&[1, SET_SETTINGS, 3, LIZARD_MODE, 0, 0]);
    // SAFETY: HIDIOCSFEATURE_64 takes a 64-byte report, which `gamepad` is.
    let written = unsafe { libc::ioctl(output.as_raw_fd(), HIDIOCSFEATURE_64, gamepad.as_ptr()) };
    match written {
        64 => Ok(()),
        ..0 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(format!(
            "wrote {written} of 64 mode report bytes"
        ))),
    }
}

fn drive(output: File, changed: Receiver<()>, native: &grips::Native) {
    let mut refresh = Instant::now();
    let mut retry = Duration::ZERO;
    let mut can_rumble = true;
    let mut playback = grips::Playback::default();
    let mut next_rumble = refresh;
    let mut previous = 0;
    while !grips::shutting_down() {
        let now = Instant::now();
        if now >= refresh {
            // A failed mode refresh says nothing about incoming reports. Retry
            // on this worker's clock so input and grip playback can continue.
            if let Err(error) = refresh_gamepad_mode(&output) {
                if retry.is_zero() {
                    tracing::warn!(path = %native.client.node.display(), %error, "Steam Controller mode refresh failed, retrying");
                }
                retry = (retry * 2).clamp(MODE_RETRY, MODE_INTERVAL);
                refresh = Instant::now() + retry;
            } else {
                if !retry.is_zero() {
                    tracing::info!(path = %native.client.node.display(), "Steam Controller mode refresh recovered");
                    retry = Duration::ZERO;
                }
                refresh = Instant::now() + MODE_INTERVAL;
            }
        }
        let pcm = playback.tick(native, &output, Instant::now(), || {
            if previous != 0 && can_rumble {
                send_rumble(&output, 0)?;
                previous = 0;
            }
            Ok(())
        });
        if grips::shutting_down() {
            return;
        }
        let levels = if native.playing() {
            0
        } else {
            native.rumble.load(Ordering::Relaxed)
        };
        let active = levels != 0;
        if can_rumble && (levels != previous || (active && now >= next_rumble)) {
            if let Err(e) = send_rumble(&output, levels) {
                can_rumble = matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                );
            }
            previous = levels;
            next_rumble = now + RUMBLE_INTERVAL;
        }
        let mut deadline = pcm.map_or(refresh, |next| refresh.min(next));
        if active && can_rumble {
            deadline = deadline.min(next_rumble);
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        if let Err(RecvTimeoutError::Disconnected) = changed.recv_timeout(wait) {
            return;
        }
    }
}
