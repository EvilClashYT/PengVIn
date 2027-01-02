//! The connected screens and how they are connected, as far as Linux shows it. Only chosen fields leave the EDID:
//! never a serial number, a date of manufacture or a descriptor's free text.

use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};

use super::{
    ActiveMode, DRM_MODE_OBJECT_CONNECTOR, DRM_MODE_OBJECT_CRTC, connector_vrr_capable, each_connected, edid_text, encoder_crtc,
    encoder_mode, object_property,
};

/// `_IOWR('d', 0xac, struct drm_mode_get_blob)` from `<drm/drm.h>`.
const DRM_IOCTL_MODE_GETPROPBLOB: libc::c_ulong = 0xc010_64ac;
/// `_IOWR('d', 0xce, struct drm_mode_fb_cmd2)`.
const DRM_IOCTL_MODE_GETFB2: libc::c_ulong = 0xc068_64ce;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// The kernel's name for the connector, such as `DP-1`.
    pub connector: String,
    pub model: Option<Model>,
    /// `None` while the screen is off or its card asleep.
    pub mode: Option<ActiveMode>,
    pub vrr_capable: Option<bool>,
    pub route: Route,
    pub adapter: Option<Adapter>,
    /// The kernel links the connector to a USB-C socket.
    pub usb_c: bool,
    /// The PCI vendor of the card it is plugged into.
    pub vendor: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The driver doesn't say.
    Unknown,
    /// Not behind a DisplayPort hub. A dock that passes on a single screen looks the same.
    Direct,
    /// Behind a DisplayPort hub, dock or another screen.
    Hub(HubPath),
    /// A DisplayLink dock or adapter, which gets its picture over USB.
    DisplayLink,
}

/// The socket on the card and the output taken at each hub on the way, the last one being the screen's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubPath {
    socket: u32,
    outputs: Vec<u8>,
}

impl HubPath {
    /// From the kernel's `mst:<socket>-<output>-<output>...`.
    pub fn parse(path: &str) -> Option<Self> {
        let mut numbers = path.trim_end_matches('\0').strip_prefix("mst:")?.split('-');
        let socket = numbers.next()?.parse().ok()?;
        let outputs = numbers.map(|output| output.parse().ok()).collect::<Option<Vec<u8>>>()?;
        (1..=15).contains(&outputs.len()).then_some(Self { socket, outputs })
    }

    pub fn hubs(&self) -> usize {
        self.outputs.len()
    }

    pub fn same_socket(&self, other: &Self) -> bool {
        self.socket == other.socket
    }

    /// DisplayPort numbers a hub's sockets from 0 to 7, and from 8 what is built into the same device.
    fn built_in(&self) -> bool {
        self.outputs.last().is_some_and(|&output| output >= 8)
    }

    /// Whether this screen hangs on the hub inside the screen `first`.
    pub fn chained_behind(&self, first: &Self) -> bool {
        let Some((_, hub)) = first.outputs.split_last() else { return false };
        first.built_in()
            && self.same_socket(first)
            && self.outputs.starts_with(hub)
            && self.outputs.get(hub.len()).is_some_and(|&output| output < 8)
    }
}

/// What the DisplayPort output is converted to on the way, by the driver's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    None,
    Vga,
    Dvi,
    Hdmi,
    Wireless,
}

impl Adapter {
    /// From `enum drm_mode_subconnector`.
    fn of(subconnector: u64) -> Option<Self> {
        Some(match subconnector {
            1 => Self::Vga,
            3 => Self::Dvi,
            10 | 15 => Self::None,
            11 => Self::Hdmi,
            18 => Self::Wireless,
            _ => return None,
        })
    }
}

/// What a screen says about its model. Every screen of the model says the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// Three letters, registered for each maker.
    pub maker: String,
    pub product: u16,
    pub name: Option<String>,
    /// The fastest HDMI link without HDMI 2.1's, in MHz.
    pub hdmi_mhz: Option<u32>,
    /// The fastest of HDMI 2.1's links, in Gbit/s.
    pub hdmi_gbit: Option<u32>,
}

impl Model {
    pub fn parse(edid: &[u8]) -> Option<Self> {
        if edid.len() < 128 || edid[..8] != [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
            return None;
        }
        let id = u16::from_be_bytes([edid[8], edid[9]]);
        let maker = [10, 5, 0]
            .map(|shift| ((id >> shift) & 31) as u8)
            .map(|letter| (1..=26).contains(&letter).then(|| char::from(b'A' - 1 + letter)))
            .into_iter()
            .collect::<Option<String>>()?;
        let (hdmi_mhz, hdmi_gbit) = hdmi(edid);
        Some(Self { maker, product: u16::from_le_bytes([edid[10], edid[11]]), name: name(edid), hdmi_mhz, hdmi_gbit })
    }
}

/// The model's name, unless it holds the screen's serial number or anything a maker wouldn't write.
fn name(edid: &[u8]) -> Option<String> {
    let name = edid_text(edid, 0xfc)?;
    let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b" -+/()_.".contains(&b));
    let number = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
    let serials = [edid_text(edid, 0xff), (number > 9999).then(|| number.to_string()), (number > 0xffff).then(|| format!("{number:x}"))];
    let lower = name.to_ascii_lowercase();
    // A name can also hold only a part of the serial number.
    let held = |part: &[u8]| part.iter().any(u8::is_ascii_digit) && std::str::from_utf8(part).is_ok_and(|part| lower.contains(part));
    let serial = serials.into_iter().flatten().map(|serial| serial.to_ascii_lowercase())
        .any(|serial| (serial.len() > 3 && lower.contains(&serial)) || serial.as_bytes().windows(6).any(held));
    (plain && !serial).then_some(name)
}

/// The most the screen takes over HDMI, in MHz without HDMI 2.1's link and in Gbit/s with it.
fn hdmi(edid: &[u8]) -> (Option<u32>, Option<u32>) {
    let (mut mhz, mut gbit) = (0, None);
    for block in edid[128..].as_chunks::<128>().0.iter().filter(|block| block[0] == 0x02) {
        let end = usize::from(block[2]).min(127);
        let mut at = 4;
        while at < end {
            let (kind, len) = (block[at] >> 5, usize::from(block[at] & 31));
            let Some(data) = block.get(at + 1..at + 1 + len).filter(|_| at + 1 + len <= end) else { break };
            at += 1 + len;
            let byte = |index: usize| u32::from(data.get(index).copied().unwrap_or(0));
            match (kind, data) {
                (3, [0x03, 0x0c, 0x00, ..]) => mhz = mhz.max(byte(6) * 5),
                (3, [0xd8, 0x5d, 0xc4, ..]) | (7, [0x79, ..]) => {
                    mhz = mhz.max(byte(4) * 5);
                    gbit = [None, Some(9), Some(18), Some(24), Some(32), Some(40), Some(48)]
                        .get(byte(6) as usize >> 4).copied().flatten().max(gbit);
                }
                _ => {}
            }
        }
    }
    ((mhz > 0).then_some(mhz), gbit)
}

#[derive(Default)]
struct Live {
    mode: Option<ActiveMode>,
    vrr_capable: Option<bool>,
    path: Option<HubPath>,
    adapter: Option<Adapter>,
}

/// The screens Linux lists as connected, from what it already knows: no screen is asked, and no sleeping card woken.
pub fn screens() -> Vec<Screen> {
    let mut cards: HashMap<u32, HashMap<String, Live>> = HashMap::new();
    let mut found = Vec::new();
    for (card, connector) in connected() {
        let dir = folder(card, &connector);
        let live = cards.entry(card).or_insert_with(|| live(card)).remove(&connector).unwrap_or_default();
        let driver = std::fs::read_link(dir.join("device/device/driver")).ok();
        let driver = driver.as_deref().and_then(Path::file_name).and_then(|name| name.to_str());
        let model = std::fs::read(dir.join("edid")).ok().and_then(|edid| Model::parse(&edid));
        let route = match (live.path, driver) {
            (Some(path), _) => Route::Hub(path),
            (None, Some("evdi" | "udl")) => Route::DisplayLink,
            // These give each connector behind a hub its path.
            (None, Some("amdgpu" | "i915" | "xe" | "nouveau")) if live.mode.is_some() => Route::Direct,
            _ => Route::Unknown,
        };
        found.push(Screen {
            usb_c: dir.join("typec_connector").exists(),
            vendor: super::card_pci_id(Path::new(&format!("card{card}")), "vendor"),
            connector, model, mode: live.mode, vrr_capable: live.vrr_capable, route, adapter: live.adapter,
        });
    }
    found
}

/// How a screen is driven right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub connector: String,
    pub mode: Option<ActiveMode>,
    /// `None` where the driver has no such switch.
    pub hdr: Option<bool>,
    pub vrr: Option<bool>,
    /// Bits for each color of the picture the desktop or the title hands over.
    pub bits: Option<u8>,
    /// The most bits for each color the desktop allows on the cable.
    pub most_bits: Option<u8>,
}

/// The screens that show a picture now, read like `screens`.
pub fn pictures() -> Vec<Picture> {
    let mut cards: Vec<u32> = connected().into_iter().map(|(card, _)| card).collect();
    cards.dedup();
    let mut found = Vec::new();
    for file in cards.into_iter().filter_map(open) {
        let fd = file.as_raw_fd();
        each_connected(fd, |connector, id, encoder| {
            let Some(crtc) = encoder_crtc(fd, encoder) else { return };
            let (mut hdr, mut most_bits) = (None, None);
            object_property(fd, DRM_MODE_OBJECT_CONNECTOR, id, |name, value| {
                match name {
                    b"HDR_OUTPUT_METADATA" => hdr = Some(blob(fd, value).is_some_and(|metadata| is_hdr(&metadata))),
                    b"max bpc" => most_bits = u8::try_from(value).ok(),
                    _ => {}
                }
                None::<()>
            });
            let vrr = object_property(fd, DRM_MODE_OBJECT_CRTC, crtc.crtc_id, |name, value| (name == b"VRR_ENABLED").then_some(value != 0));
            found.push(Picture { connector, mode: encoder_mode(fd, encoder), hdr, vrr, bits: picture_bits(fd, crtc.fb_id), most_bits });
        });
    }
    found
}

/// Whether a `struct hdr_output_metadata` asks for HDR: its curve follows the four bytes of its type, and 0 is SDR's.
fn is_hdr(metadata: &[u8]) -> bool {
    metadata.get(4).is_some_and(|&curve| curve != 0)
}

fn picture_bits(fd: RawFd, id: u32) -> Option<u8> {
    #[repr(C)]
    #[derive(Default)]
    struct Framebuffer {
        id: u32,
        width: u32,
        height: u32,
        format: u32,
        flags: u32,
        handles: [u32; 4],
        pitches: [u32; 4],
        offsets: [u32; 4],
        modifier: [u64; 4],
    }
    const _: () = assert!(size_of::<Framebuffer>() == 104);
    let mut framebuffer = Framebuffer { id, ..Default::default() };
    // SAFETY: `framebuffer` is the `struct drm_mode_fb_cmd2` the ioctl reads and writes. Handles it may give go with `fd`.
    if id == 0 || unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_GETFB2 as _, &raw mut framebuffer) } < 0 {
        return None;
    }
    format_bits(framebuffer.format)
}

fn format_bits(format: u32) -> Option<u8> {
    match &format.to_le_bytes() {
        b"XR24" | b"AR24" | b"XB24" | b"AB24" => Some(8),
        b"XR30" | b"AR30" | b"XB30" | b"AB30" => Some(10),
        b"XR4H" | b"AR4H" | b"XB4H" | b"AB4H" | b"XR48" | b"AR48" | b"XB48" | b"AB48" => Some(16),
        _ => None,
    }
}

/// The card and connector of each screen Linux lists as connected, without opening a card.
pub fn connected() -> Vec<(u32, String)> {
    let mut ports: Vec<(u32, String)> = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| port(entry.file_name().to_str()?))
        .filter(|(card, connector)| {
            std::fs::read_to_string(folder(*card, connector).join("status")).is_ok_and(|status| status.trim() == "connected")
        })
        .collect();
    ports.sort();
    ports
}

fn folder(card: u32, connector: &str) -> PathBuf {
    Path::new("/sys/class/drm").join(format!("card{card}-{connector}"))
}

/// The card and connector of a folder such as `card1-HDMI-A-1`.
fn port(folder: &str) -> Option<(u32, String)> {
    let (card, connector) = folder.strip_prefix("card")?.split_once('-')?;
    let (kind, number) = connector.rsplit_once('-')?;
    let known = (1..=20).filter_map(|kind| super::connector_name(kind, 0)).any(|name| name.strip_suffix("-0") == Some(kind));
    number.parse::<u32>().ok()?;
    (known && kind != "Writeback").then(|| Some((card.parse().ok()?, connector.to_owned())))?
}

/// The card's file, unless the card sleeps: opening it would wake it.
fn open(card: u32) -> Option<File> {
    let power = std::fs::read_to_string(format!("/sys/class/drm/card{card}/device/power/runtime_status"));
    if power.is_ok_and(|status| status.trim().starts_with("suspend")) {
        return None;
    }
    File::open(format!("/dev/dri/card{card}")).ok()
}

fn live(card: u32) -> HashMap<String, Live> {
    let mut found = HashMap::new();
    let Some(file) = open(card) else { return found };
    let fd = file.as_raw_fd();
    each_connected(fd, |name, connector, encoder| {
        let display_port = name.starts_with("DP-");
        let mut live = Live { mode: encoder_mode(fd, encoder), vrr_capable: connector_vrr_capable(fd, connector), ..Live::default() };
        if display_port {
            object_property(fd, DRM_MODE_OBJECT_CONNECTOR, connector, |name, value| {
                match name {
                    b"PATH" => live.path = blob(fd, value).and_then(|path| HubPath::parse(std::str::from_utf8(&path).ok()?)),
                    b"subconnector" => live.adapter = Adapter::of(value),
                    _ => {}
                }
                None::<()>
            });
        }
        found.insert(name, live);
    });
    found
}

/// The bytes of a short property.
fn blob(fd: RawFd, id: u64) -> Option<Vec<u8>> {
    #[repr(C)]
    struct Blob {
        id: u32,
        length: u32,
        data: u64,
    }
    const _: () = assert!(size_of::<Blob>() == 16);
    let mut text = [0u8; 128];
    let mut blob = Blob { id: u32::try_from(id).ok().filter(|&id| id != 0)?, length: text.len() as u32, data: text.as_mut_ptr() as u64 };
    // The kernel copies nothing unless the length is exact, so it is asked for first.
    for _ in 0..2 {
        // SAFETY: `blob` is the `struct drm_mode_get_blob` the ioctl reads and writes, and `text` holds `length` bytes.
        if unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_GETPROPBLOB as _, &raw mut blob) } < 0 || blob.length as usize > text.len() {
            return None;
        }
    }
    text.get(..blob.length as usize).map(<[u8]>::to_vec)
}
