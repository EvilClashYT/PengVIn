//! Asks Nouveau for a laptop card's raised power limit, for as long as the title runs and its processor stays cool enough.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use crate::drm::{self, CardPower};
use crate::thread::{self, Class};

/// Nouveau gives the card its own limit back 30 seconds after the last time it was asked, or once the file is closed.
const ASK_AGAIN: Duration = Duration::from_secs(2);
/// A title that is still closing may have the raise for that long.
const PATIENCE: Duration = Duration::from_secs(40);
const SENSORS: &str = "/sys/class/hwmon";
const MODEL: &str = "/proc/cpuinfo";
/// The processor is too hot at 95 °C, or 5 °C below where it slows itself down if that is less.
const HOT_MC: i32 = 95_000;
const BELOW_ITS_OWN_MC: i32 = 5_000;
const COOLER_MC: i32 = 10_000;
const STILL_HOT_MC: i32 = 3_000;
/// AMD's sensor does not say where the processor slows itself down. This one for laptops does so well before 95 °C.
const EARLY: (&str, i32) = ("7945HX3D", 89_000);
/// It gets that hot for moments whenever it works hard.
const HOT_FOR: Duration = Duration::from_secs(10);
const REST: Duration = Duration::from_secs(60);
const BLIND: u32 = 3;

/// What came of asking for the raise.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    Raised { limit_mw: u32 },
    /// The processor is too hot, so the card has its own limit until that has cooled down.
    Resting,
    /// The card drew more than the laptop has for it, or more than 175 W, so its driver gave it its own limit back.
    TooMuch,
    Refused(String),
}

/// The laptop's processor, which shares its cooling with the card.
struct Processor {
    sensor: File,
    limit_mc: i32,
    hot: Option<Instant>,
    /// When it was last too hot, until it has cooled down.
    resting: Option<Instant>,
    blind: u32,
}

impl Processor {
    fn here() -> Option<Self> {
        fs::read_dir(SENSORS).into_iter().flatten().flatten().find_map(|chip| {
            let says = |name: &str| fs::read_to_string(chip.path().join(name)).unwrap_or_default();
            if !["coretemp", "k10temp", "zenpower"].contains(&says("name").trim()) {
                return None;
            }
            let named = says("temp1_crit").trim().parse::<i32>().ok().filter(|&own| own >= 80_000);
            let own = named.or_else(|| fs::read_to_string(MODEL).is_ok_and(|model| model.contains(EARLY.0)).then_some(EARLY.1));
            // The first one is for the whole processor.
            let sensor = File::open(chip.path().join("temp1_input")).ok()?;
            Some(Self { sensor, limit_mc: own.map_or(HOT_MC, |own| HOT_MC.min(own - BELOW_ITS_OWN_MC)), hot: None, resting: None, blind: 0 })
        })
    }

    fn temperature_mc(&self) -> Option<i32> {
        let mut said = [0; 16];
        let got = self.sensor.read_at(&mut said, 0).ok()?;
        std::str::from_utf8(said.get(..got)?).ok()?.trim().parse().ok().filter(|&now| now > 0)
    }

    /// Whether the card has to do with its own limit for now.
    fn too_hot(&mut self, raised: bool) -> Result<bool, String> {
        let Some(now) = self.temperature_mc() else {
            self.blind += 1;
            let before = raised || self.resting.is_some();
            return if before && self.blind < BLIND { Ok(!raised) } else { Err("the processor does not say how hot it is".into()) };
        };
        self.blind = 0;
        if now < self.limit_mc - if self.hot.is_some() { STILL_HOT_MC } else { 0 } {
            self.hot = None;
        } else if !raised || self.hot.get_or_insert_with(Instant::now).elapsed() >= HOT_FOR {
            self.resting = Some(Instant::now());
        }
        if self.resting.is_some_and(|at| at.elapsed() >= REST) && now <= self.limit_mc - COOLER_MC {
            self.resting = None;
        }
        Ok(self.resting.is_some())
    }
}

/// The raise is over once this is dropped, as that closes the card's file.
struct Raise {
    card: File,
    mode: CardPower,
    processor: Processor,
    /// Whether it has to do without for now, once that is known.
    resting: Option<bool>,
    /// Since when somebody else has it.
    waiting: Option<Instant>,
}

impl Raise {
    fn ask(&self, mode: CardPower) -> Result<u32, i32> {
        drm::nouveau_card_power(self.card.as_raw_fd(), mode)
    }

    /// Something to say, or nothing new.
    fn go_on(&mut self) -> Option<Said> {
        let was = self.resting == Some(false);
        let hot = match self.processor.too_hot(was) {
            Ok(hot) => hot,
            Err(why) => return Some(Said::Refused(why)),
        };
        let done = match (hot, was) {
            (false, _) => self.ask(self.mode),
            // Says so too if the card drew too much since the last time.
            (true, true) => self.ask(CardPower::Usual),
            (true, false) => Ok(0),
        };
        match done {
            Ok(limit_mw) => {
                self.waiting = None;
                let news = self.resting.replace(hot) != Some(hot);
                news.then_some(if hot { Said::Resting } else { Said::Raised { limit_mw } })
            }
            Err(libc::EBUSY) if !was && self.waiting.get_or_insert_with(Instant::now).elapsed() < PATIENCE => None,
            Err(libc::EOVERFLOW) => Some(Said::TooMuch),
            Err(error) => Some(Said::Refused(io::Error::from_raw_os_error(error).to_string())),
        }
    }
}

/// Raises the power limit of `card`, an open file of Nouveau, and keeps `tell` informed. An aggressive raise leaves the
/// processor nothing of the power that the laptop has for both.
pub fn raise(card: File, aggressive: bool, tell: fn(Said)) -> io::Result<()> {
    let processor = Processor::here().ok_or_else(|| io::Error::other("the processor does not say how hot it is"))?;
    let mode = if aggressive { CardPower::Aggressive } else { CardPower::Raised };
    let mut raise = Raise { card, mode, processor, resting: None, waiting: None };
    thread::spawn(Class::Background, "card power", 0, move || loop {
        if let Some(said) = raise.go_on() {
            let over = matches!(said, Said::TooMuch | Said::Refused(_));
            tell(said);
            if over {
                break;
            }
        }
        std::thread::sleep(ASK_AGAIN);
    })
    .map(drop)
}
