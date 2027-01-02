use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use pengvin_linux::card_power::{self, Said};
use pengvin_runtime::mods;

use crate::run::driver::{Driver, Gpu, gpus};
use crate::run::nouveau;
use crate::settings::{self, PowerMode, RAISED_POWER, Settings};

const TOO_MUCH: u8 = 1;
const REFUSED: u8 = 2;
const RESTING: u8 = 3;

static UNSAID: AtomicU8 = AtomicU8::new(0);
static RESTED: AtomicBool = AtomicBool::new(false);

/// Whether `card` is a laptop's whose driver can raise its power limit. The launcher shows the setting only then.
pub fn raises(card: &Gpu) -> bool {
    card.sysfs.join("gpu_power_raised_mw").exists()
}

/// Asks for the raise if the player wants it, until the title ends.
pub fn ask(settings: &Settings) {
    if !settings.driver.raised_power {
        return;
    }
    let gpus = gpus();
    let Some(card) = Driver::choose(settings, &gpus).selected_gpu(settings, &gpus).filter(|card| raises(card)) else {
        tracing::info!("raised power limit: not asked for, the title's card cannot do that with this driver");
        return;
    };
    let asked = nouveau::card(card)
        .ok_or_else(|| std::io::Error::other("the card's file does not open"))
        .and_then(|card| card_power::raise(card, settings.driver.power_mode == PowerMode::Aggressive, heard));
    if let Err(error) = asked {
        heard(Said::Refused(error.to_string()));
    }
}

fn heard(said: Said) {
    match said {
        Said::Raised { limit_mw } => {
            tracing::info!(watts = limit_mw / 1000, "raised power limit: on");
            // The pause is over before it could be said.
            if UNSAID.compare_exchange(RESTING, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                RESTED.store(false, Ordering::Relaxed);
            }
        }
        Said::Resting => {
            tracing::info!("raised power limit: back to the usual limit until the processor has cooled down");
            // Said once, as it can happen again every few minutes.
            if !RESTED.swap(true, Ordering::Relaxed) {
                UNSAID.store(RESTING, Ordering::Relaxed);
            }
        }
        Said::TooMuch => {
            tracing::warn!("raised power limit: the card drew more than the laptop has for it, so it is off");
            turn_off();
            UNSAID.store(TOO_MUCH, Ordering::Relaxed);
        }
        Said::Refused(why) => {
            tracing::warn!(why, "raised power limit: off");
            UNSAID.store(REFUSED, Ordering::Relaxed);
        }
    }
}

/// Only the launcher's question turns it on again.
fn turn_off() {
    let Some(run) = settings::written() else { return };
    if let Err(error) = settings::turn_off(&run.file, RAISED_POWER) {
        tracing::warn!(%error, "raised power limit: the setting stays on");
    }
}

/// Once the start screen no longer covers it.
pub fn say() {
    if UNSAID.load(Ordering::Relaxed) == 0 || !pengvin_gpu::splash::closed() {
        return;
    }
    let lines: &[&str] = match UNSAID.swap(0, Ordering::Relaxed) {
        TOO_MUCH => &["Your graphics card went above your laptop’s maximum.", "Raised Power Limit is now off."],
        RESTING => &["Raised Power Limit is paused until your processor cools down."],
        _ => &["Raised Power Limit didn’t work this time."],
    };
    lines.iter().for_each(|line| mods::notice(line, 15_000));
}
