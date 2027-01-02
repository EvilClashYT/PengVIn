
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{NonNull, null, null_mut};
use std::time::{Duration, Instant};

use super::pad::{Found, Kind};

pub mod dualsense;
pub mod feel;

pub fn usb_card(sys: &Path, pad: &Found) -> Option<u32> {
    if !pad.is_usb() || !matches!(pad.kind, Kind::DualSense | Kind::DualSenseEdge) {
        return None;
    }
    let input = sys
        .join("class/input")
        .join(pad.event.file_name()?)
        .join("device");
    let usb = usb_device(&input)?;
    std::fs::read_dir(sys.join("class/sound"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let card = name.to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
            (usb_device(&entry.path().join("device")).as_ref() == Some(&usb)).then_some(card)
        })
        .min()
}

fn usb_device(interface: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(interface)
        .ok()?
        .ancestors()
        .find(|path| path.join("idVendor").is_file() && path.join("idProduct").is_file())
        .map(Path::to_path_buf)
}

const FLOAT32LE: c_int = 5;
const CONTEXT_READY: c_int = 4;
const STREAM_READY: c_int = 2;
const OPERATION_RUNNING: c_int = 0;
const NOAUTOSPAWN: u32 = 0x1;
const NO_REMAP_CHANNELS: u32 = 0x10;
const DONT_MOVE: u32 = 0x200;
const ADJUST_LATENCY: u32 = 0x2000;
const QUAD: [c_int; 4] = [1, 2, 5, 6];
const AUX: [c_int; 4] = [12, 13, 14, 15];

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ChannelMap {
    channels: u8,
    positions: [c_int; 32],
}

impl ChannelMap {
    fn controller_layout(&self) -> bool {
        self.channels == 4 && [QUAD, AUX].iter().any(|map| map == &self.positions[..4])
    }
}

#[repr(C)]
struct Volume {
    channels: u8,
    values: [u32; 32],
}

#[repr(C)]
struct SinkInfo {
    name: *const c_char,
    index: u32,
    description: *const c_char,
    sample_spec: SampleSpec,
    channel_map: ChannelMap,
    owner_module: u32,
    volume: Volume,
    mute: c_int,
    monitor_source: u32,
    monitor_source_name: *const c_char,
    latency: u64,
    driver: *const c_char,
    flags: u32,
    proplist: *const c_void,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type SinkInfoCallback = unsafe extern "C" fn(*mut c_void, *const SinkInfo, c_int, *mut c_void);
type FreeCallback = unsafe extern "C" fn(*mut c_void);
type SuccessCallback = unsafe extern "C" fn(*mut c_void, c_int, *mut c_void);

macro_rules! pulse_api {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Backend {
            _library: Library,
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Backend {
            pub fn load() -> io::Result<Self> {
                let library = Library::open(c"libpulse.so.0")?;
                Ok(Self {
                    $($name: {
                        let symbol = library.symbol(concat!(stringify!($name), "\0").as_bytes())?;
                        // SAFETY: each symbol above is declared with its libpulse C signature.
                        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol.as_ptr()) }
                    },)*
                    _library: library,
                })
            }
        }
    };
}

pulse_api! {
    pa_mainloop_new() -> *mut c_void;
    pa_mainloop_get_api(*mut c_void) -> *mut c_void;
    pa_mainloop_iterate(*mut c_void, c_int, *mut c_int) -> c_int;
    pa_mainloop_free(*mut c_void);
    pa_context_new(*mut c_void, *const c_char) -> *mut c_void;
    pa_context_connect(*mut c_void, *const c_char, u32, *const c_void) -> c_int;
    pa_context_get_state(*const c_void) -> c_int;
    pa_context_disconnect(*mut c_void);
    pa_context_unref(*mut c_void);
    pa_context_get_sink_info_list(*mut c_void, SinkInfoCallback, *mut c_void) -> *mut c_void;
    pa_context_suspend_sink_by_index(*mut c_void, u32, c_int, Option<SuccessCallback>, *mut c_void) -> *mut c_void;
    pa_operation_get_state(*const c_void) -> c_int;
    pa_operation_cancel(*mut c_void);
    pa_operation_unref(*mut c_void);
    pa_proplist_gets(*const c_void, *const c_char) -> *const c_char;
    pa_stream_new(*mut c_void, *const c_char, *const SampleSpec, *const ChannelMap) -> *mut c_void;
    pa_stream_connect_playback(*mut c_void, *const c_char, *const BufferAttr, u32, *const Volume, *mut c_void) -> c_int;
    pa_stream_get_state(*const c_void) -> c_int;
    pa_stream_get_device_index(*const c_void) -> u32;
    pa_stream_writable_size(*const c_void) -> usize;
    pa_stream_write(*mut c_void, *const c_void, usize, Option<FreeCallback>, i64, c_int) -> c_int;
    pa_stream_disconnect(*mut c_void) -> c_int;
    pa_stream_unref(*mut c_void);
}

struct Library(NonNull<c_void>);

impl Library {
    fn open(name: &CStr) -> io::Result<Self> {
        // SAFETY: an installed library, with private symbol visibility.
        NonNull::new(unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) })
            .map(Self)
            .ok_or_else(|| io::Error::other(format!("{name:?} unavailable")))
    }

    fn symbol(&self, name: &[u8]) -> io::Result<NonNull<c_void>> {
        let name = CStr::from_bytes_with_nul(name).expect("library symbol");
        // SAFETY: the handle remains open and the symbol name is NUL-terminated.
        NonNull::new(unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) })
            .ok_or_else(|| io::Error::other(format!("symbol {name:?} unavailable")))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the last reference to the library and its symbols has been dropped.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

struct Sink {
    name: CString,
    index: u32,
    map: ChannelMap,
    raise: [f32; 2],
}

/// How often the sink's volume is looked at again. Until then a volume turned up is made up for twice.
const WATCH: Duration = Duration::from_millis(200);
const NORMAL_VOLUME: f32 = 65536.0;

/// A DualSense plugged in while the title runs takes the samples of its sink's first opening and plays none of them. It
/// plays from the second opening on, so every player closes and opens the sink's device once, soon after its start.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reopen {
    Close(Instant),
    Open(Instant),
    /// Under way until then.
    Settle(Instant),
    Done,
}
const PLAYS_FIRST: Duration = Duration::from_millis(500);
const STAYS_CLOSED: Duration = Duration::from_millis(150);
const SETTLES: Duration = Duration::from_millis(500);

/// What the actuators' samples are multiplied by to reach the pad at full. The desktop starts every new sink at 40 %,
/// which is a gain of 0.064, and hardly any of the haptics is felt through that. A silent side stays silent. Only
/// PipeWire is known to hold samples beyond full until the sink's volume is applied.
fn raise(volume: &Volume, pipewire: bool) -> [f32; 2] {
    [2, 3].map(|side| {
        let level = volume.values[side] as f32 / NORMAL_VOLUME;
        if pipewire && side < usize::from(volume.channels) && level > 0.0 && level < 1.0 { level.powi(-3).min(1e4) } else { 1.0 }
    })
}

struct Discovery<'a> {
    api: &'a Backend,
    card: u32,
    sink: Option<Sink>,
}

unsafe extern "C" fn sink_info(
    _context: *mut c_void,
    info: *const SinkInfo,
    end: c_int,
    data: *mut c_void,
) {
    if end != 0 || info.is_null() {
        return;
    }
    // SAFETY: libpulse lends the sink info for this call; discover owns data until cancellation.
    let (info, discovery) = unsafe { (&*info, &mut *data.cast::<Discovery<'_>>()) };
    if info.name.is_null()
        || info.proplist.is_null()
        || !info.channel_map.controller_layout()
        || info.sample_spec.channels != 4
    {
        return;
    }
    let card = [c"alsa.card", c"api.alsa.pcm.card"]
        .into_iter()
        .find_map(|key| {
            // SAFETY: the sink's property list and returned strings are live for this callback.
            let value = unsafe { (discovery.api.pa_proplist_gets)(info.proplist, key.as_ptr()) };
            if value.is_null() {
                return None;
            }
            // SAFETY: non-null, a NUL-terminated string owned by the proplist live for this callback.
            unsafe { CStr::from_ptr(value) }
                .to_str()
                .ok()?
                .parse::<u32>()
                .ok()
        });
    if card == Some(discovery.card) && discovery.sink.is_none() {
        // SAFETY: the sink name is a non-null C string owned by libpulse for this call.
        let name = unsafe { CStr::from_ptr(info.name) }.to_owned();
        // SAFETY: as above, where there is one.
        let pipewire = !info.driver.is_null() && unsafe { CStr::from_ptr(info.driver) } == c"PipeWire";
        discovery.sink = Some(Sink {
            raise: raise(&info.volume, pipewire),
            name,
            index: info.index,
            map: info.channel_map,
        });
    }
}

pub struct Player<'a> {
    api: &'a Backend,
    mainloop: *mut c_void,
    context: *mut c_void,
    stream: *mut c_void,
    sink_index: u32,
    card: u32,
    raise: [f32; 2],
    /// A look at the sink on its way, and where its callback writes. Both are this player's to free.
    look: Option<(NonNull<c_void>, NonNull<Discovery<'a>>)>,
    looked: Instant,
    reopen: Reopen,
}

impl<'a> Player<'a> {
    pub fn open(api: &'a Backend, card: u32, rate: u32) -> io::Result<Option<Self>> {
        let mut player = Self {
            api,
            mainloop: null_mut(),
            context: null_mut(),
            stream: null_mut(),
            sink_index: 0,
            card,
            raise: [1.0; 2],
            look: None,
            looked: Instant::now(),
            reopen: Reopen::Done,
        };
        // SAFETY: libpulse owns these handles. Player drops each allocated handle on error.
        unsafe {
            player.mainloop = (api.pa_mainloop_new)();
            if player.mainloop.is_null() {
                return Err(io::Error::other(
                    "could not allocate the pad audio mainloop",
                ));
            }
            player.context = (api.pa_context_new)(
                (api.pa_mainloop_get_api)(player.mainloop),
                c"PengVIn DualSense".as_ptr(),
            );
            if player.context.is_null()
                || (api.pa_context_connect)(player.context, null(), NOAUTOSPAWN, null()) < 0
            {
                return Err(io::Error::other("could not connect to the audio server"));
            }
            player.await_state(CONTEXT_READY, || (api.pa_context_get_state)(player.context))?;
            let Some(sink) = player.discover(card)? else {
                return Ok(None);
            };
            let spec = SampleSpec {
                format: FLOAT32LE,
                channels: 4,
                rate,
            };
            player.stream = (api.pa_stream_new)(
                player.context,
                c"Controller speaker and haptics".as_ptr(),
                &spec,
                &sink.map,
            );
            let attributes = BufferAttr {
                maxlength: u32::MAX,
                tlength: 1024 * 16,
                prebuf: 256 * 16,
                minreq: 256 * 16,
                fragsize: u32::MAX,
            };
            if player.stream.is_null()
                || (api.pa_stream_connect_playback)(
                    player.stream,
                    sink.name.as_ptr(),
                    &attributes,
                    NO_REMAP_CHANNELS | DONT_MOVE | ADJUST_LATENCY,
                    null(),
                    null_mut(),
                ) < 0
            {
                return Err(io::Error::other(
                    "could not open the controller audio stream",
                ));
            }
            player.sink_index = sink.index;
            player.set_raise(sink.raise);
            player.await_state(STREAM_READY, || (api.pa_stream_get_state)(player.stream))?;
        }
        player.check_target()?;
        player.reopen = Reopen::Close(Instant::now() + PLAYS_FIRST);
        Ok(Some(player))
    }

    fn iterate(&self) -> io::Result<c_int> {
        // SAFETY: the allocated mainloop is accessed only by its owning thread.
        let n = unsafe { (self.api.pa_mainloop_iterate)(self.mainloop, 0, null_mut()) };
        if n < 0 {
            return Err(io::Error::other("controller audio mainloop stopped"));
        }
        Ok(n)
    }

    fn drain_events(&self) -> io::Result<()> {
        while self.iterate()? != 0 {}
        Ok(())
    }

    fn await_state(&self, ready: c_int, state: impl Fn() -> c_int) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match state() {
                value if value == ready => return Ok(()),
                value if value > ready => {
                    return Err(io::Error::other("controller audio connection lost"));
                }
                _ if Instant::now() >= deadline => return Err(io::ErrorKind::TimedOut.into()),
                _ => {}
            }
            self.iterate()?;
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn discover(&self, card: u32) -> io::Result<Option<Sink>> {
        let api = self.api;
        let mut data = Discovery {
            api,
            card,
            sink: None,
        };
        // SAFETY: data remains live until the operation completes or is cancelled. All
        // callbacks run within iterate, on this thread.
        let op = unsafe {
            (api.pa_context_get_sink_info_list)(self.context, sink_info, (&raw mut data).cast())
        };
        if op.is_null() {
            return Err(io::Error::other("could not list controller audio sinks"));
        }
        // SAFETY: `op` is the non-null operation just returned, unreferenced only below.
        let result = self.await_state(1, || unsafe { (api.pa_operation_get_state)(op) });
        // SAFETY: still our operation; cancelling suppresses any outstanding callbacks.
        unsafe {
            if (api.pa_operation_get_state)(op) == OPERATION_RUNNING {
                (api.pa_operation_cancel)(op);
            }
            (api.pa_operation_unref)(op);
        }
        result.map(|()| data.sink)
    }

    fn set_raise(&mut self, raise: [f32; 2]) {
        if self.raise != raise {
            tracing::info!(left = raise[0], right = raise[1], "DualSense: haptics raised by what the desktop's volume takes");
            self.raise = raise;
        }
    }

    /// Follows the sink's volume without waiting for the server.
    fn watch_volume(&mut self) {
        if let Some((op, data)) = self.look {
            // SAFETY: our operation, unreferenced only in `end_look`.
            if unsafe { (self.api.pa_operation_get_state)(op.as_ptr()) } == OPERATION_RUNNING {
                return;
            }
            // SAFETY: the operation is over, so nothing else reaches its data.
            let raise = unsafe { &*data.as_ptr() }.sink.as_ref().map(|sink| sink.raise);
            self.end_look();
            if let Some(raise) = raise {
                self.set_raise(raise);
            }
        } else if self.looked.elapsed() >= WATCH {
            self.looked = Instant::now();
            let data = NonNull::from(Box::leak(Box::new(Discovery { api: self.api, card: self.card, sink: None })));
            // SAFETY: the data lives until `end_look`, and callbacks run within iterate, on this thread.
            let op = unsafe { (self.api.pa_context_get_sink_info_list)(self.context, sink_info, data.as_ptr().cast()) };
            match NonNull::new(op) {
                Some(op) => self.look = Some((op, data)),
                // SAFETY: leaked above, and no operation has it.
                None => drop(unsafe { Box::from_raw(data.as_ptr()) }),
            }
        }
    }

    /// Whether the sink's device is being opened again, during which it takes no samples.
    pub fn reopening(&self) -> bool {
        matches!(self.reopen, Reopen::Open(_) | Reopen::Settle(_))
    }

    fn reopen(&mut self) {
        let now = Instant::now();
        self.reopen = match self.reopen {
            Reopen::Close(at) if now >= at => {
                self.suspend(true);
                Reopen::Open(now + STAYS_CLOSED)
            }
            Reopen::Open(at) if now >= at => {
                self.suspend(false);
                Reopen::Settle(now + SETTLES)
            }
            Reopen::Settle(at) if now >= at => Reopen::Done,
            waiting => waiting,
        };
    }

    fn suspend(&self, suspend: bool) {
        // SAFETY: the context is live, and without a callback the operation needs nothing of ours.
        unsafe {
            let op = (self.api.pa_context_suspend_sink_by_index)(
                self.context,
                self.sink_index,
                c_int::from(suspend),
                None,
                null_mut(),
            );
            if !op.is_null() {
                (self.api.pa_operation_unref)(op);
            }
        }
    }

    fn end_look(&mut self) {
        if let Some((op, data)) = self.look.take() {
            // SAFETY: both are ours, and a cancelled operation makes no more callbacks.
            unsafe {
                if (self.api.pa_operation_get_state)(op.as_ptr()) == OPERATION_RUNNING {
                    (self.api.pa_operation_cancel)(op.as_ptr());
                }
                (self.api.pa_operation_unref)(op.as_ptr());
                drop(Box::from_raw(data.as_ptr()));
            }
        }
    }

    fn check_target(&self) -> io::Result<()> {
        // SAFETY: stream and context are both live handles.
        let ready = unsafe {
            (self.api.pa_context_get_state)(self.context) == CONTEXT_READY
                && (self.api.pa_stream_get_state)(self.stream) == STREAM_READY
                && (self.api.pa_stream_get_device_index)(self.stream) == self.sink_index
        };
        if ready {
            Ok(())
        } else {
            Err(io::Error::other(
                "controller audio sink disconnected or changed",
            ))
        }
    }

    pub fn play(
        &mut self,
        buffer: &mut [[f32; 4]],
        mut fill: impl FnMut(&mut [[f32; 4]]),
    ) -> io::Result<usize> {
        self.drain_events()?;
        self.check_target()?;
        self.watch_volume();
        self.reopen();
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut written = 0usize;
        for _ in 0..64 {
            // SAFETY: the stream is ready. With no free callback, libpulse copies these samples.
            unsafe {
                let bytes = (self.api.pa_stream_writable_size)(self.stream);
                if bytes == usize::MAX {
                    return Err(io::Error::other("controller audio stream is unwritable"));
                }
                let frames = (bytes / size_of::<[f32; 4]>()).min(buffer.len());
                if frames == 0 {
                    break;
                }
                let data = &mut buffer[..frames];
                fill(data);
                for frame in data.iter_mut() {
                    frame[2] *= self.raise[0];
                    frame[3] *= self.raise[1];
                }
                if (self.api.pa_stream_write)(
                    self.stream,
                    data.as_ptr().cast(),
                    size_of_val(data),
                    None,
                    0,
                    0,
                ) < 0
                {
                    return Err(io::Error::other("controller audio stream write failed"));
                }
                written += frames;
            }
        }
        Ok(written)
    }
}

impl Drop for Player<'_> {
    fn drop(&mut self) {
        self.end_look();
        if matches!(self.reopen, Reopen::Open(_)) {
            // Other programs may play on it too.
            self.suspend(false);
            let _ = self.drain_events();
        }
        // SAFETY: handles were allocated in order and have no other owners.
        unsafe {
            if !self.stream.is_null() {
                (self.api.pa_stream_disconnect)(self.stream);
                (self.api.pa_stream_unref)(self.stream);
            }
            if !self.context.is_null() {
                (self.api.pa_context_disconnect)(self.context);
                (self.api.pa_context_unref)(self.context);
            }
            if !self.mainloop.is_null() {
                (self.api.pa_mainloop_free)(self.mainloop);
            }
        }
    }
}
