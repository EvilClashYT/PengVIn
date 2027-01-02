use std::rc::Rc;

use super::App;
use crate::settings::{POWER_MODE, PowerMode, RAISED_POWER};

impl App {
    /// The setting stays as it is until the question is answered.
    pub(super) fn ask_power(&self, aggressive: bool) {
        self.bump_settings_reset();
        self.app().set_power_aggressive(aggressive);
        self.app().set_power_open(true);
    }

    /// Turning the raise on starts with the default mode, also when it was aggressive before.
    fn raise_power(&self, aggressive: bool) {
        let state = self.state.borrow();
        let Some(snapshot) = state.editable() else { return };
        let file = snapshot.file();
        let was = snapshot.loaded.as_ref().is_ok_and(|loaded| loaded.resolved.settings.driver.power_mode == PowerMode::Aggressive);
        drop(state);
        let (on, mode) = (toml::Value::Boolean(true), toml::Value::String(if aggressive { "aggressive" } else { "default" }.to_owned()));
        let mut changes = vec![(RAISED_POWER, Some(&on))];
        if aggressive != was {
            changes.push((POWER_MODE, Some(&mode)));
        }
        self.wrote(self.save(&file, &changes));
    }

    pub(super) fn wire_power(self: &Rc<Self>) {
        let me = self.clone();
        self.app().on_raise_power(move || me.raise_power(me.app().get_power_aggressive()));
    }
}
