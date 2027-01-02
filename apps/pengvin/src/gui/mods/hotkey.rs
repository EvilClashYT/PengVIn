//! The hotkeys of PengVIn's own on a mod's page, bound by pressing them as in the title.

use std::path::Path;
use std::rc::Rc;

use anyhow::Result;
use pengvin_gui::locale::en;
use pengvin_gui::slint::winit_030::winit;
use pengvin_gui::slint::{Model, ModelRc, SharedString};
use pengvin_gui::{ModSetting, ModSettingKind};
use pengvin_runtime::mods::{HotkeyDevice, SavedHotkey, TvHotkeyCapture, reset_tv_hotkey, saved_tv_hotkey, used_tv};
use winit::event::{ElementState, TouchPhase, WindowEvent};
use winit::platform::scancode::PhysicalKeyExtScancode;

use super::super::{App, s, worded};

/// The TV's Full Screen on each device: the key of its row, and what the row says.
const TV_ROWS: [(&str, HotkeyDevice, &str); 2] = [
    (".tv:fill keyboard", HotkeyDevice::Keyboard, en("TV full screen on the keyboard")),
    (".tv:fill controller", HotkeyDevice::Controller, en("TV full screen on a controller")),
];

pub(super) struct Listening {
    capture: TvHotkeyCapture,
    /// The keys that were down when it began: the window still hears them come up.
    before: Vec<u32>,
}

/// The TV's hotkeys, for a mod with a game or channel on it; for another none.
pub(super) fn saved(root: &Path, id: &str) -> Vec<SavedHotkey> {
    if !used_tv(root, id) {
        return Vec::new();
    }
    TV_ROWS.iter().map_while(|(_, device, _)| saved_tv_hotkey(root, *device)).collect()
}

pub(super) fn rows(hotkeys: Vec<SavedHotkey>) -> impl Iterator<Item = ModSetting> {
    TV_ROWS.iter().zip(hotkeys).map(|((key, _, label), hotkey)| ModSetting {
        key: s(*key),
        label: s(*label),
        kind: ModSettingKind::Hotkey,
        bound: if hotkey.bound == "Unbound" { s(en("Unbound")) } else { s(hotkey.bound) },
        changed: !hotkey.default,
        ..ModSetting::default()
    })
}

fn device(key: &str) -> Option<HotkeyDevice> {
    TV_ROWS.iter().find(|(row, ..)| *row == key).map(|(_, device, _)| *device)
}

impl App {
    pub(super) fn wire_hotkeys(self: &Rc<Self>) {
        let ui = self.mods_ui();
        let me = self.clone();
        ui.on_bind_hotkey(move |key| me.listen(&key));
        let me = self.clone();
        ui.on_reset_hotkey(move |key| {
            let Some(device) = device(&key) else { return };
            if !me.app().get_free() || me.mods_ui().get_busy() {
                return;
            }
            me.change_hotkey(|root| reset_tv_hotkey(root, device).map(|()| true));
        });
    }

    /// Waits for what the hotkey `key` is to be bound to.
    fn listen(self: &Rc<Self>, key: &str) {
        self.stop_listening();
        if !self.app().get_free() || self.mods_ui().get_busy() {
            return;
        }
        let Some((device, root)) = device(key).zip(self.mods.borrow().root.clone()) else { return };
        let before = self.keys_down.borrow().clone();
        let capture = match TvHotkeyCapture::new(&root, device, &before) {
            Ok(capture) => capture,
            Err(why) => return self.hotkey_refused(&why),
        };
        self.mods.borrow_mut().listening = Some(Listening { capture, before });
        self.app().set_message(SharedString::default());
        let options = self.mods_ui().get_chosen().options;
        if let Some((at, mut row)) = options.iter().enumerate().find(|(_, row)| row.key == key) {
            row.waiting = true;
            (row.bound, row.help) = match device {
                HotkeyDevice::Keyboard => (s(en("Press a key…")), s(en("Esc cancels, Backspace or Delete clears."))),
                HotkeyDevice::Controller => (s(en("Press buttons…")), s(en("Esc cancels, Backspace or Delete clears."))),
            };
            options.set_row_data(at, row);
        }
        // A button on the controller can also put off a wait for a key.
        let me = Rc::downgrade(self);
        pengvin_gui::controller::listen(Some(Rc::new(move |buttons| {
            if let Some(me) = me.upgrade() {
                me.heard(|capture| capture.pad(buttons));
            }
        })));
    }

    pub(super) fn stop_listening(&self) {
        if self.mods.borrow().listening.is_some() {
            self.mods.borrow_mut().listening = None;
            pengvin_gui::controller::listen(None);
            self.show_hotkeys();
        }
    }

    /// Passes on what was pressed. The wait is over once `press` says so or fails.
    fn heard(&self, press: impl FnOnce(&mut TvHotkeyCapture) -> Result<bool>) {
        let Some(mut listening) = self.mods.borrow_mut().listening.take() else { return };
        let done = self.change_hotkey(|_| press(&mut listening.capture));
        if done {
            pengvin_gui::controller::listen(None);
        } else {
            self.mods.borrow_mut().listening = Some(listening);
        }
    }

    /// Runs `change` while the title cannot start, and shows what the hotkeys are once it is through or failed.
    fn change_hotkey(&self, change: impl FnOnce(&Path) -> Result<bool>) -> bool {
        let Some(root) = self.mods.borrow().root.clone() else { return true };
        self.app().set_message(SharedString::default());
        match crate::run::session::take_run_lock(&pengvin_core::paths::state_home(), "pengvin gui", None) {
            Ok(_lock) => match change(&root) {
                Ok(false) => return false,
                Ok(true) => (),
                Err(why) => self.hotkey_refused(&why),
            },
            Err(why) => self.app().set_message(s(why.message())),
        }
        self.show_hotkeys();
        true
    }

    fn hotkey_refused(&self, why: &anyhow::Error) {
        self.app().set_message(s(worded(&self.ui, en("Couldn’t save the setting: {error}"), &[("error", &format!("{why:#}"))])));
    }

    /// Reads the hotkeys again for the page of every mod that shows them.
    fn show_hotkeys(&self) {
        let chosen = self.mods_ui().get_chosen();
        let shelf = self.mods.borrow();
        let Some(root) = shelf.root.as_deref() else { return };
        let show = |id: &str, options: &ModelRc<ModSetting>| {
            for new in rows(saved(root, id)) {
                if let Some(at) = options.iter().position(|row| row.key == new.key) {
                    options.set_row_data(at, new);
                }
            }
        };
        for entry in &shelf.all {
            show(&entry.id, &entry.options);
        }
        show(&chosen.id, &chosen.options);
    }

    /// Keeps track of the keys that are down, and takes what is pressed while a hotkey waits for it.
    pub(crate) fn hotkey_event(&self, event: &WindowEvent) -> bool {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && let Some(code) = event.physical_key.to_scancode()
        {
            let mut down = self.keys_down.borrow_mut();
            down.retain(|&key| key != code);
            if event.state == ElementState::Pressed {
                down.push(code);
            }
        }
        if matches!(event, WindowEvent::Focused(false)) {
            self.keys_down.borrow_mut().clear();
        }
        if self.mods.borrow().listening.is_none() {
            return false;
        }
        match event {
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                self.stop_listening();
                false
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } => {
                self.stop_listening();
                true
            }
            WindowEvent::Touch(touch) if touch.phase == TouchPhase::Started => {
                self.stop_listening();
                true
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let mut late = false;
                if let Some(listening) = self.mods.borrow_mut().listening.as_mut()
                    && event.state == ElementState::Released
                    && let Some(code) = event.physical_key.to_scancode()
                {
                    let was = listening.before.len();
                    listening.before.retain(|&key| key != code);
                    late = listening.before.len() != was;
                }
                let down = self.keys_down.borrow().clone();
                self.heard(|capture| capture.keys(&down));
                !late
            }
            _ => false,
        }
    }
}
