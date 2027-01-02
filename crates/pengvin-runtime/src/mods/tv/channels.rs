//! Our channels among the title's, and which channel its TVs show.
//!
//! The title asks a native for the channel after or before another, and one for a channel's details.
//! Ours lie before [`Ring::join`], the title's channel with the lowest number, and have its details.
//! A channel's name on the screen is the title's text of its number, so ours are numbers of texts of
//! PengVIn's. What a TV shows is told by the movies: the title looks up a film by its channel, makes a
//! movie of it or queues that behind another of the same channel, and puts it on a TV. Often it cannot
//! queue it yet, and makes it once the other has ended, when other TVs have looked for theirs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `channel_weazel`, which the title itself falls back to: where the search for the join starts.
const WEAZEL: u32 = 0x63B3_7718;
/// More channels than any place has.
const MOST_STEPS: usize = 64;
/// A TV without a movie for this long shows nothing: the next one of a channel comes sooner.
const GONE_AFTER: Duration = Duration::from_secs(3);
/// How often a film under one of ours starts over: well before the title's shortest, 5 seconds, ends.
const OVER_AFTER: Duration = Duration::from_secs(3);
/// The title's volumes below this many decibels are silence.
const SILENCE: f32 = -45.0;
/// The title's number for no movie.
const NO_MOVIE: u32 = u32::MAX;
/// More films than ever wait for the movie before them to end.
const MOST_WAIT: usize = 32;

/// The numbers of our channels in the title's order of them.
#[derive(Clone)]
pub(super) struct Ring {
    ours: Vec<u32>,
    /// Channels of programs that are gone: a TV may still show one.
    gone: Vec<u32>,
    /// The title's channel ours lie before.
    join: u32,
}

impl Default for Ring {
    fn default() -> Self {
        Self { ours: Vec::new(), gone: Vec::new(), join: WEAZEL }
    }
}

impl Ring {
    pub fn add(&mut self, id: u32) {
        self.gone.retain(|&gone| gone != id);
        self.ours.push(id);
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(at) = self.ours.iter().position(|&ours| ours == id) {
            self.gone.push(self.ours.remove(at));
        }
    }

    /// Takes over the join `walked`, a copy of it, came to.
    pub fn found_join(&mut self, walked: &Self) {
        self.join = walked.join;
    }

    pub fn is_live(&self, id: u32) -> bool {
        self.ours.contains(&id)
    }

    fn known(&self, id: u32) -> bool {
        self.is_live(id) || self.gone.contains(&id)
    }

    /// The channel of the title's that `from` leads to with the lowest number: the same from every
    /// channel of a place. `next` is the title's own answer.
    fn find_join(from: u32, next: &mut impl FnMut(u32) -> Option<u32>) -> Option<u32> {
        let mut seen = vec![from];
        for _ in 0..MOST_STEPS {
            let id = next(*seen.last()?).filter(|&id| id != 0)?;
            if let Some(at) = seen.iter().position(|&s| s == id) {
                return seen[at..].iter().min().copied();
            }
            seen.push(id);
        }
        None
    }

    /// The channel after `from`; `None` for the title's own answer. The title walks on until it is
    /// back at one of its own channels, so every one of ours leads there.
    pub fn next(&mut self, from: u32, mut next: impl FnMut(u32) -> Option<u32>) -> Option<u32> {
        if self.known(from) {
            self.join = Self::find_join(self.join, &mut next).unwrap_or(self.join);
            let at = self.ours.iter().position(|&id| id == from);
            return Some(at.and_then(|at| self.ours.get(at + 1)).copied().unwrap_or(self.join));
        }
        let first = *self.ours.first()?;
        let id = next(from).filter(|&id| id != 0)?;
        self.join = Self::find_join(id, &mut next)?;
        Some(if id == self.join { first } else { id })
    }

    /// The channel before `from`, likewise.
    pub fn previous(
        &mut self,
        from: u32,
        mut next: impl FnMut(u32) -> Option<u32>,
        mut previous: impl FnMut(u32) -> Option<u32>,
    ) -> Option<u32> {
        if self.known(from) {
            self.join = Self::find_join(self.join, &mut next).unwrap_or(self.join);
            return match self.ours.iter().position(|&id| id == from) {
                Some(at) if at > 0 => Some(self.ours[at - 1]),
                _ => previous(self.join).filter(|&id| id != 0).or(Some(self.join)),
            };
        }
        let last = *self.ours.last()?;
        let join = Self::find_join(from, &mut next)?;
        (from == join).then(|| {
            self.join = join;
            last
        })
    }

    /// The channel of the title's whose details `id`, one of ours, has.
    pub fn stands_for(&self, id: u32) -> Option<u32> {
        self.known(id).then_some(self.join)
    }
}

struct Movie {
    channel: Option<u32>,
    /// When it last started over.
    over: Option<Instant>,
    /// How loud the title wants it.
    volume: f32,
    silent: bool,
}

/// A film the title could not make a movie of yet.
struct Waits {
    film: u32,
    channel: Option<u32>,
    /// The movie it is to follow, until that has ended.
    after: Option<u32>,
}

struct OnTv {
    /// The title's number for the TV, in two words.
    tv: [u64; 2],
    movie: Option<u32>,
    channel: Option<u32>,
    /// Since when it is without a movie.
    since: Instant,
    decibels: f32,
    /// The title has it no more, or not now.
    gone: bool,
}

/// What the title's movies tell of its TVs.
#[derive(Default)]
pub(super) struct Watching {
    /// The channel of the film that was just looked up.
    asked: Option<u32>,
    waits: Vec<Waits>,
    movies: HashMap<u32, Movie>,
    /// The TVs that are on.
    tvs: Vec<OnTv>,
    /// Movies we silence, whatever their channel.
    all_silent: bool,
}

impl Watching {
    /// The title found a film of `channel`, and makes or queues it next.
    pub fn looked_up(&mut self, channel: u32) {
        self.asked = Some(channel);
    }

    /// The title made `movie` of `film`: what it just looked up, or else one that waited.
    pub fn made(&mut self, film: u32, movie: u32) {
        let channel = self.asked.take().or_else(|| {
            let ended = self.waits.iter().rposition(|w| w.film == film && w.after.is_none());
            let at = ended.or_else(|| self.waits.iter().rposition(|w| w.film == film))?;
            self.waits.remove(at).channel
        });
        if movie == NO_MOVIE {
            self.wait(Waits { film, channel, after: None });
        }
        self.put(movie, channel);
    }

    /// `movie`, of `film`, is to follow `after`.
    pub fn queued(&mut self, after: u32, film: u32, movie: u32) {
        let channel = self.asked.take().or_else(|| self.movies.get(&after).and_then(|m| m.channel));
        self.waits.retain(|w| w.after != Some(after));
        if movie == NO_MOVIE && film != 0 {
            self.wait(Waits { film, channel, after: Some(after) });
        }
        self.put(movie, channel);
    }

    fn wait(&mut self, film: Waits) {
        if self.waits.len() >= MOST_WAIT {
            self.waits.remove(0);
        }
        self.waits.push(film);
    }

    fn put(&mut self, movie: u32, channel: Option<u32>) {
        if movie != NO_MOVIE {
            self.movies.insert(movie, Movie { channel, over: None, volume: 0.0, silent: false });
        }
    }

    /// The title puts `movie` on `tv`, or turns that off.
    pub fn shown(&mut self, tv: [u64; 2], movie: u32, now: Instant) {
        let was = self.tvs.iter().position(|t| t.tv == tv).map(|at| self.tvs.remove(at));
        if movie == NO_MOVIE {
            return;
        }
        let channel = self.movies.get(&movie).and_then(|m| m.channel);
        let decibels = was.map_or(f32::NEG_INFINITY, |t| t.decibels);
        self.tvs.push(OnTv { tv, movie: Some(movie), channel, since: now, decibels, gone: false });
    }

    pub fn released(&mut self, movie: u32, now: Instant) {
        self.movies.remove(&movie);
        for waits in self.waits.iter_mut().filter(|w| w.after == Some(movie)) {
            waits.after = None;
        }
        for tv in self.tvs.iter_mut().filter(|t| t.movie == Some(movie)) {
            (tv.movie, tv.since) = (None, now);
        }
    }

    /// The movies on TVs under a channel of ours that are to start over now. One that ended would
    /// leave its TV black until the title has made the next.
    pub fn start_over(&mut self, ring: &Ring, now: Instant) -> Vec<u32> {
        let mut over = Vec::new();
        for id in self.tvs.iter().filter(|t| !t.gone).filter_map(|t| t.movie) {
            if let Some(movie) = self.movies.get_mut(&id)
                && movie.channel.is_some_and(|c| ring.is_live(c))
                && movie.over.is_none_or(|at| now.saturating_duration_since(at) >= OVER_AFTER)
            {
                movie.over = Some(now);
                over.push(id);
            }
        }
        over
    }

    /// How loud `movie` is on `tv`.
    pub fn heard(&mut self, tv: [u64; 2], movie: u32, decibels: f32) {
        if let Some(on) = self.tvs.iter_mut().find(|t| t.tv == tv && t.movie == Some(movie)) {
            on.decibels = decibels;
        }
    }

    /// The TVs that are on.
    pub fn tvs(&mut self, now: Instant) -> impl Iterator<Item = [u64; 2]> {
        self.tvs.retain(|t| t.movie.is_some() || now.saturating_duration_since(t.since) < GONE_AFTER);
        self.tvs.iter().filter(|t| !t.gone).map(|t| t.tv)
    }

    /// Those, and the ones that are gone.
    pub fn all(&self) -> Vec<[u64; 2]> {
        self.tvs.iter().map(|t| t.tv).collect()
    }

    /// Whether the title has `tv`.
    pub fn found(&mut self, tv: [u64; 2], there: bool) {
        if let Some(on) = self.tvs.iter_mut().find(|t| t.tv == tv) {
            on.gone = !there;
        }
    }

    /// The channel `tv` shows, and the gain it plays at.
    pub fn channel(&self, tv: [u64; 2]) -> Option<(u32, f32)> {
        let tv = self.tvs.iter().find(|t| t.tv == tv)?;
        let gain = if tv.decibels > SILENCE { 10f32.powf(tv.decibels / 20.0).min(1.0) } else { 0.0 };
        tv.channel.map(|channel| (channel, gain))
    }

    fn is_silent(&self, movie: &Movie, ring: &Ring) -> bool {
        self.all_silent || movie.channel.is_some_and(|c| ring.is_live(c))
    }

    /// The title sets `movie`'s volume: whether it is to stay silent.
    pub fn volume(&mut self, movie: u32, volume: f32, ring: &Ring) -> bool {
        let Some(silent) = self.movies.get(&movie).map(|m| self.is_silent(m, ring)) else {
            return false;
        };
        if let Some(movie) = self.movies.get_mut(&movie) {
            (movie.volume, movie.silent) = (volume, silent);
        }
        silent && volume > 0.0
    }

    /// The movies whose volume changes now that the mods' programs are as in `ring`, and `all`
    /// movies are silent or not.
    pub fn settle(&mut self, ring: &Ring, all: bool) -> Vec<(u32, f32)> {
        self.all_silent = all;
        let changed: Vec<_> = self
            .movies
            .iter()
            .map(|(&id, m)| (id, self.is_silent(m, ring)))
            .filter(|(id, silent)| self.movies[id].silent != *silent)
            .collect();
        let mut volumes = Vec::new();
        for (id, silent) in changed {
            if let Some(movie) = self.movies.get_mut(&id) {
                movie.silent = silent;
                if movie.volume > 0.0 {
                    volumes.push((id, if silent { 0.0 } else { movie.volume }));
                }
            }
        }
        volumes
    }
}
