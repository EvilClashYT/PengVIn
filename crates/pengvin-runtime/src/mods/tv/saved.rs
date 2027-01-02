//! The TV's Full Screen as the title starts with it, for the launcher's Mods page: read, bound
//! anew and refused by the registry and the capture the title itself uses.

use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use pengvin_linux::input::icons::Family;
use pengvin_mod::actions::ActionId;
use pengvin_win32::keys::held_evdev;

use super::super::HotkeyDevice;
use super::super::actions::ActionRegistry;
use super::super::input::modifiers_from_keys;
use super::super::menu::HotkeyCapture;

/// What Full Screen is bound to on one device.
pub struct SavedHotkey {
    pub bound: String,
    /// It is what the title comes with.
    pub default: bool,
}

fn registry(folder: &Path) -> Result<(ActionRegistry, ActionId)> {
    let actions = ActionRegistry::new(folder);
    let id = super::register_fill(&actions, None, 0);
    ensure!(id != 0, "the TV's hotkey was refused");
    Ok((actions, id))
}

/// Whether the next start of the title reads what `actions` binds `id` to.
fn kept(folder: &Path, actions: &ActionRegistry, id: ActionId) -> Result<()> {
    let (read, read_id) = registry(folder)?;
    ensure!(read.get_binding(read_id) == actions.get_binding(id), "hotkeys.toml could not be written");
    Ok(())
}

/// What Full Screen is bound to on `device` when the title starts with the mods of `folder`.
pub fn saved_tv_hotkey(folder: &Path, device: HotkeyDevice) -> Option<SavedHotkey> {
    let (actions, _) = registry(folder).ok()?;
    let info = actions.snapshot().pop()?;
    Some(match device {
        HotkeyDevice::Keyboard => {
            SavedHotkey { bound: ActionRegistry::format_key(info.key), default: info.key == info.default_key }
        }
        HotkeyDevice::Controller => SavedHotkey {
            bound: ActionRegistry::format_pad_for_family(info.pad, Family::Xbox, false),
            default: info.pad == info.default_pad,
        },
    })
}

/// Binds it to its default again from the title's next start on. The other device keeps what it has.
pub fn reset_tv_hotkey(folder: &Path, device: HotkeyDevice) -> Result<()> {
    let (actions, id) = registry(folder)?;
    actions.reset_action_device(id, device);
    kept(folder, &actions, id)
}

/// Full Screen while the player presses what it is to be bound to, as in the title's Mods page.
pub struct TvHotkeyCapture {
    folder: PathBuf,
    capture: HotkeyCapture,
    /// The keys that are down, by their virtual-key codes.
    keys: Vec<u8>,
}

impl TvHotkeyCapture {
    /// `held` are the evdev codes of the keys that are down already: none of them is taken.
    pub fn new(folder: &Path, device: HotkeyDevice, held: &[u32]) -> Result<Self> {
        let (_, id) = registry(folder)?;
        let capture = HotkeyCapture::default();
        capture.start(id, device);
        Ok(Self { folder: folder.to_owned(), capture, keys: held_evdev(held.iter().copied()) })
    }

    /// Takes the keys that are down now. True once it is bound, cleared or left as it was.
    pub fn keys(&mut self, held: &[u32]) -> Result<bool> {
        let (actions, id) = registry(&self.folder)?;
        let now = held_evdev(held.iter().copied());
        let modifiers = modifiers_from_keys(&now);
        let before = std::mem::replace(&mut self.keys, now);
        for &vk in before.iter().filter(|vk| !self.keys.contains(vk)) {
            self.capture.handle_key(vk, false, modifiers, &actions, None);
        }
        for &vk in self.keys.iter().filter(|vk| !before.contains(vk)) {
            if self.capture.target().is_some() {
                self.capture.handle_key(vk, true, modifiers, &actions, None);
            }
        }
        self.finished(&actions, id)
    }

    /// The same for the buttons that are down on the controllers.
    pub fn pad(&mut self, buttons: u32) -> Result<bool> {
        let (actions, id) = registry(&self.folder)?;
        self.capture.handle_pad(buttons, &actions);
        self.finished(&actions, id)
    }

    fn finished(&self, actions: &ActionRegistry, id: ActionId) -> Result<bool> {
        if self.capture.target().is_some() {
            return Ok(false);
        }
        kept(&self.folder, actions, id)?;
        Ok(true)
    }
}
