use std::ffi::{c_char, c_int, c_void};
use std::io;
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd, RawFd};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};

use pengvin_linux::imports::Imports;
use pengvin_linux::programs::{receive, send, socket_pair};

pub const HELPER: &str = "steam-overlay-sockets";

const LIBRARY: &str = "gameoverlayrenderer.so";
const QUEUED_ALREADY: c_int = 0;

static HOST: OnceLock<Mutex<OwnedFd>> = OnceLock::new();

pub fn keep_sockets_on_host() {
    let Some(overlay) = Imports::of(LIBRARY) else {
        return;
    };
    let slots = overlay.slots(c"socket");
    if slots.is_empty() {
        tracing::warn!("Steam overlay makes no sockets of its own: Steam can't record the title");
        return;
    }
    let helper = match start_helper() {
        Ok(helper) => helper,
        Err(error) => {
            tracing::warn!(%error, "Steam can't record the title: no socket helper");
            return;
        }
    };
    if HOST.set(Mutex::new(helper)).is_err() {
        return;
    }
    let hook: unsafe extern "C" fn(c_int, c_int, c_int) -> c_int = host_socket;
    match unsafe { overlay.point(&slots, hook as usize) } {
        Ok(()) => tracing::info!("Steam overlay sockets reach Steam outside the title's network"),
        Err(error) => {
            tracing::warn!(%error, "Steam can't record the title: overlay sockets unchanged")
        }
    }
}

fn start_helper() -> io::Result<OwnedFd> {
    let [ours, theirs] = socket_pair()?;
    Command::new("/proc/self/exe")
        .arg(HELPER)
        .stdin(Stdio::from(theirs))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("LD_PRELOAD")
        .spawn()?;
    Ok(ours)
}

pub fn serve() -> ! {
    let mut kind = [0u8; size_of::<c_int>()];
    while let Ok((got, _)) = receive(libc::STDIN_FILENO, &mut kind, 0)
        && got == kind.len()
    {
        let made = unsafe { libc::socket(libc::AF_UNIX, c_int::from_ne_bytes(kind), 0) };
        let sent = send(
            libc::STDIN_FILENO,
            &[u8::from(made >= 0)],
            (made >= 0).then_some(made),
        );
        if made >= 0 {
            unsafe { libc::close(made) };
        }
        if sent.is_err() {
            break;
        }
    }
    std::process::exit(0)
}

unsafe extern "C" fn host_socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int {
    if domain == libc::AF_UNIX
        && let Some(fd) = from_host(kind)
    {
        return fd;
    }
    unsafe { libc::socket(domain, kind, protocol) }
}

fn from_host(kind: c_int) -> Option<RawFd> {
    let helper = HOST.get()?.lock().unwrap_or_else(PoisonError::into_inner);
    send(helper.as_raw_fd(), &kind.to_ne_bytes(), None).ok()?;
    let (_, fds) = receive(helper.as_raw_fd(), &mut [0], 1).ok()?;
    fds.into_iter().next().map(IntoRawFd::into_raw_fd)
}

struct Pump {
    events_queued: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    display: *mut c_void,
}

unsafe impl Send for Pump {}
unsafe impl Sync for Pump {}

impl Pump {
    fn open() -> Option<Pump> {
        if std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some() {
            return None;
        }
        let overlay = Imports::of(LIBRARY)?;
        let library =
            unsafe { libc::dlopen(overlay.path.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
        if library.is_null() {
            return None;
        }
        let events_queued = unsafe { libc::dlsym(library, c"XEventsQueued".as_ptr()) };
        if events_queued.is_null() {
            return None;
        }
        let x11 =
            unsafe { libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        let open_display = if x11.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { libc::dlsym(x11, c"XOpenDisplay".as_ptr()) }
        };
        if open_display.is_null() {
            tracing::warn!("Steam can't record the title: no libX11");
            return None;
        }
        let open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void =
            unsafe { std::mem::transmute(open_display) };
        let display = unsafe { open_display(std::ptr::null()) };
        if display.is_null() {
            tracing::warn!("Steam can't record the title: no X server");
            return None;
        }
        Some(Pump {
            events_queued: unsafe { std::mem::transmute::<*mut c_void, _>(events_queued) },
            display,
        })
    }
}

pub fn answer_recording() {
    static PUMP: OnceLock<Option<Pump>> = OnceLock::new();
    if let Some(pump) = PUMP.get_or_init(Pump::open) {
        unsafe { (pump.events_queued)(pump.display, QUEUED_ALREADY) };
    }
}
