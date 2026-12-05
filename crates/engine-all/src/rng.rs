//! Random draws with exactly Showdown's semantics (`sim/prng.ts`).
//!
//! Every draw is built from one 32-bit value, scaled the way Showdown scales it, so the forced
//! modes ([`ChanceMode::Min`] and [`ChanceMode::Max`]) produce the same outcomes as the Showdown
//! driver's forced generator. Seeded mode is Showdown's Gen 5 generator (`Gen5RNG`), seeded the
//! way the driver seeds it, so a seeded battle draws exactly the numbers Showdown draws.

use poke_lockstep_api::ChanceMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rng {
    source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Constant(u32),
    /// The Gen 5 linear congruential generator's 64-bit state.
    Gen5(u64),
    /// Each draw takes its branch from the thread's [`script`], to list a turn's outcomes
    /// (`Battle::outcomes`).
    Scripted,
}

/// `Gen5RNG.nextFrame`: `x * A + C` modulo 2^64.
const GEN5_A: u64 = 0x5D58_8B65_6C07_8965;
const GEN5_C: u64 = 0x0026_9EC3;

impl Rng {
    pub fn new(mode: ChanceMode) -> Rng {
        let source = match mode {
            ChanceMode::Min => Source::Constant(0),
            ChanceMode::Max => Source::Constant(u32::MAX),
            ChanceMode::Seeded { seed } => {
                // The driver passes the seed's 16-bit words, lowest first, as Showdown's four
                // seed words, which Gen5RNG reads highest first.
                let words = [0, 16, 32, 48].map(|shift| (seed >> shift) & 0xffff);
                Source::Gen5(words[0] << 48 | words[1] << 32 | words[2] << 16 | words[3])
            }
        };
        Rng { source }
    }

    /// A generator whose draws follow the thread's [`script`].
    pub fn scripted() -> Rng {
        Rng {
            source: Source::Scripted,
        }
    }

    /// Whether this is a seeded generator (not a forced mode's constant).
    pub fn is_seeded(&self) -> bool {
        matches!(self.source, Source::Gen5(_))
    }

    #[track_caller]
    fn next_u32(&mut self) -> u32 {
        let value = match &mut self.source {
            Source::Constant(value) => *value,
            Source::Gen5(state) => {
                *state = state.wrapping_mul(GEN5_A).wrapping_add(GEN5_C);
                (*state >> 32) as u32
            }
            Source::Scripted => unreachable!("scripted draws go through random and chance"),
        };
        #[cfg(feature = "trace-rng")]
        eprintln!("rng {value} {}", std::panic::Location::caller());
        value
    }

    /// Showdown's `random(n)`: an integer in `0..n`.
    #[track_caller]
    pub fn random(&mut self, n: u32) -> u32 {
        if self.source == Source::Scripted {
            return script::uniform(n);
        }
        ((u64::from(self.next_u32()) * u64::from(n)) >> 32) as u32
    }

    /// Showdown's `random(from, to)`: an integer in `from..to`.
    #[track_caller]
    pub fn random_range(&mut self, from: u32, to: u32) -> u32 {
        from + self.random(to - from)
    }

    /// `randomChance(1, 2 ** 32)`: the next draw is 0.
    #[track_caller]
    pub fn one_in_2_32(&mut self) -> bool {
        if self.source == Source::Scripted {
            return script::binary(1, u32::MAX);
        }
        self.next_u32() == 0
    }

    /// Showdown's `randomChance(numerator, denominator)`.
    #[track_caller]
    pub fn chance(&mut self, numerator: u32, denominator: u32) -> bool {
        if self.source == Source::Scripted {
            return script::binary(numerator, denominator);
        }
        self.random(denominator) < numerator
    }

    /// `random(n) < count`: a roll compared with a chance (accuracy, a secondary effect). One
    /// binary draw when scripted.
    #[track_caller]
    pub fn roll_below(&mut self, n: u32, count: u32) -> bool {
        if self.source == Source::Scripted {
            return script::binary(count.min(n), n);
        }
        self.random(n) < count
    }

    /// A draw Showdown makes but nothing reads (a secondary effect without a chance): drawn
    /// when seeded, so the sequence matches, and no branch when scripted.
    #[track_caller]
    pub fn skip(&mut self, n: u32) {
        if self.source != Source::Scripted {
            self.random(n);
        }
    }

    /// `random(n)` sorted into bands: the index of the first cut above it, or `cuts.len()`
    /// (Effect Spore's 0-99: sleep, paralysis, poison, nothing). One branch per band when
    /// scripted.
    #[track_caller]
    pub fn interval(&mut self, n: u32, cuts: &[u32]) -> usize {
        if self.source == Source::Scripted {
            return script::intervals(n, cuts);
        }
        let r = self.random(n);
        cuts.iter().position(|&c| r < c).unwrap_or(cuts.len())
    }

    /// Showdown's `sample`: an index into a list of `len` items.
    #[track_caller]
    pub fn sample(&mut self, len: usize) -> usize {
        self.random(len as u32) as usize
    }

    /// Showdown's Fisher-Yates `shuffle(items, start, end)`.
    #[track_caller]
    pub fn shuffle<T>(&mut self, items: &mut [T], mut start: usize, end: usize) {
        while start + 1 < end {
            let next = self.random_range(start as u32, end as u32) as usize;
            items.swap(start, next);
            start += 1;
        }
    }
}

/// The branches a scripted generator takes, one per draw that can vary, kept per thread so a
/// `Battle` holding a scripted [`Rng`] stays `Copy`.
pub mod script {
    use std::cell::RefCell;

    /// A draw that can vary.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Draw {
        /// `random(n)`: n equally likely branches.
        Uniform(u32),
        /// `chance(num, den)`: branch 0 succeeds (num/den), branch 1 fails.
        Binary(u32, u32),
        /// `random(n)` in bands below each cut (up to 3 cuts, `len` of them), branch i the
        /// i-th band.
        Intervals { n: u32, cuts: [u32; 3], len: u8 },
    }

    impl Draw {
        pub fn branches(self) -> u32 {
            match self {
                Draw::Uniform(n) => n,
                Draw::Binary(..) => 2,
                Draw::Intervals { len, .. } => u32::from(len) + 1,
            }
        }

        pub fn probability(self, branch: u32) -> f64 {
            match self {
                Draw::Uniform(n) => 1.0 / f64::from(n),
                Draw::Binary(num, den) if branch == 0 => f64::from(num) / f64::from(den),
                Draw::Binary(num, den) => f64::from(den - num) / f64::from(den),
                Draw::Intervals { n, cuts, len } => {
                    let i = branch as usize;
                    let low = if i == 0 { 0 } else { cuts[i - 1] };
                    let high = if i == usize::from(len) { n } else { cuts[i] };
                    f64::from(high - low) / f64::from(n)
                }
            }
        }
    }

    #[derive(Default)]
    struct Script {
        /// The branches to take, in order; branch 0 after they run out.
        prefix: Vec<u32>,
        /// Every draw made so far, with the branch taken.
        made: Vec<(Draw, u32)>,
        /// Damage rolls in this many bands (1, 2 or 4), 0 for every roll its own branch.
        rolls: u32,
        /// A yes-or-no draw less likely than one in this many goes the likely way without a
        /// branch; 0 for a branch at every draw.
        rare: u32,
    }

    thread_local! {
        static SCRIPT: RefCell<Script> = RefCell::new(Script::default());
    }

    /// Starts a replay that takes the branches in `prefix`, then branch 0.
    pub fn start(prefix: &[u32]) {
        start_grouped(prefix, 0, 0);
    }

    /// [`start`] with the damage roll (`random(16)`) taken in `rolls` equal bands (1, 2 or
    /// 4; 0: all sixteen), each band one branch that rolls its middle: for a caller whose
    /// values are smooth in HP, where sixteen rolls a hit tell no more than a few.
    /// With `rare` above 0, a yes-or-no draw whose yes (or no) is no likelier than one in
    /// `rare` goes the other way without a branch: at 16, no critical hits (1 in 24) and no
    /// 1-in-16 events, their share of the probability given to the likely side.
    pub fn start_grouped(prefix: &[u32], rolls: u32, rare: u32) {
        assert!(
            matches!(rolls, 0 | 1 | 2 | 4),
            "damage rolls in 1, 2 or 4 bands"
        );
        SCRIPT.with(|s| {
            let mut s = s.borrow_mut();
            s.prefix.clear();
            s.prefix.extend_from_slice(prefix);
            s.made.clear();
            s.rolls = rolls;
            s.rare = rare;
        });
    }

    /// The draws the replay made, with the branch each took.
    pub fn made() -> Vec<(Draw, u32)> {
        SCRIPT.with(|s| s.borrow().made.clone())
    }

    fn take(draw: Draw) -> u32 {
        SCRIPT.with(|s| {
            let mut s = s.borrow_mut();
            let i = s.made.len();
            let branch = s.prefix.get(i).copied().unwrap_or(0);
            assert!(
                branch < draw.branches(),
                "the script's branch fits its draw"
            );
            s.made.push((draw, branch));
            branch
        })
    }

    pub(super) fn uniform(n: u32) -> u32 {
        if n <= 1 {
            return 0;
        }
        let rolls = SCRIPT.with(|s| s.borrow().rolls);
        if n == 16 && rolls > 0 {
            // The damage roll in bands: the band's two middle rolls in turn, so the bands'
            // rolls average the sixteen's (7.5).
            let width = 16 / rolls;
            let band = match rolls {
                1 => 0,
                2 => take(Draw::Intervals {
                    n: 16,
                    cuts: [8, 0, 0],
                    len: 1,
                }),
                _ => take(Draw::Intervals {
                    n: 16,
                    cuts: [4, 8, 12],
                    len: 3,
                }),
            };
            return band * width + width / 2 - 1 + band % 2;
        }
        take(Draw::Uniform(n))
    }

    pub(super) fn intervals(n: u32, cuts: &[u32]) -> usize {
        assert!(cuts.len() <= 3, "at most three cuts");
        let mut padded = [0; 3];
        padded[..cuts.len()].copy_from_slice(cuts);
        take(Draw::Intervals {
            n,
            cuts: padded,
            len: cuts.len() as u8,
        }) as usize
    }

    pub(super) fn binary(numerator: u32, denominator: u32) -> bool {
        if numerator == 0 {
            return false;
        }
        if numerator >= denominator {
            return true;
        }
        let rare = SCRIPT.with(|s| s.borrow().rare);
        if rare > 0 && numerator * rare <= denominator {
            return false;
        }
        if rare > 0 && (denominator - numerator) * rare <= denominator {
            return true;
        }
        take(Draw::Binary(numerator, denominator)) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_mode_draws_the_bottom_of_every_range() {
        let mut rng = Rng::new(ChanceMode::Min);
        assert_eq!(rng.random(16), 0);
        assert_eq!(rng.random_range(3, 7), 3);
        assert!(rng.chance(1, 24));
        assert!(!rng.chance(0, 1));
        let mut items = [1, 2, 3];
        rng.shuffle(&mut items, 0, 3);
        assert_eq!(items, [1, 2, 3], "ties keep their order");
    }

    #[test]
    fn max_mode_draws_the_top_of_every_range() {
        let mut rng = Rng::new(ChanceMode::Max);
        assert_eq!(rng.random(16), 15);
        assert_eq!(rng.random_range(3, 7), 6);
        assert!(!rng.chance(1, 24));
        assert!(!rng.chance(99, 100));
        assert!(rng.chance(100, 100));
        // Each step swaps the current item with the last.
        let mut items = [1, 2, 3];
        rng.shuffle(&mut items, 0, 3);
        assert_eq!(items, [3, 1, 2]);
    }

    #[test]
    fn seeded_mode_draws_what_showdown_draws() {
        // Values from Showdown's PRNG seeded by the driver with the same 64-bit seed.
        let seed = ChanceMode::Seeded {
            seed: 0x0123_4567_89ab_cdef,
        };
        let mut rng = Rng::new(seed);
        let raw: Vec<u32> = (0..5).map(|_| rng.next_u32()).collect();
        assert_eq!(
            raw,
            [3748513489, 3492207196, 267760141, 3983750699, 2706551079]
        );
        let mut rng = Rng::new(seed);
        assert_eq!(
            [
                rng.random(16),
                rng.random(100),
                rng.random_range(2, 6),
                rng.random(24)
            ],
            [13, 81, 2, 22]
        );
    }

    #[test]
    fn seeded_mode_is_reproducible_and_in_range() {
        let mut a = Rng::new(ChanceMode::Seeded { seed: 42 });
        let mut b = Rng::new(ChanceMode::Seeded { seed: 42 });
        for _ in 0..1000 {
            let x = a.random(16);
            assert_eq!(x, b.random(16));
            assert!(x < 16);
        }
    }
}
