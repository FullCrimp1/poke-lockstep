//! Players' answers to decisions.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One player's answer to a [`Decision`](crate::Decision).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// Team preview: team indices (into the submitted team) in the order to bring them. The first
    /// two lead. Only as many as the format brings are used.
    Team(TeamOrder),
    /// One action per active slot, left slot first. Singles uses only the first slot and passes
    /// the second.
    Slots([SlotAction; 2]),
}

/// What one active Pokémon does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotAction {
    /// Use the move in `index` (0 to 3).
    ///
    /// `target` follows Showdown's convention: `1` and `2` are the opponent's left and right
    /// slots, `-1` and `-2` are the user's own side, and `0` means the move picks its own targets
    /// (spread moves, self-targeting moves).
    Move {
        index: u8,
        target: i8,
        gimmick: Gimmick,
    },
    /// Switch in the Pokémon at this index of the submitted team.
    Switch { team_index: u8 },
    /// Do nothing: used for an empty or fainted slot, or a slot that does not need replacing.
    Pass,
}

/// A once-per-battle transformation used alongside a move.
///
/// Champions has only Mega Evolution; Terastallization is gen 9's, Dynamax gen 8's, Z-Moves
/// and Ultra Burst gen 7's on (the all-formats engine).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gimmick {
    #[default]
    None,
    Mega,
    Tera,
    /// Dynamax with this move (`move N dynamax`): the move is used as its Max Move, and so are
    /// the Pokémon's moves for the next turns while it stays Dynamaxed.
    Dynamax,
    /// The move as its Z-Move (`move N zmove`), once per side.
    ZMove,
    /// Ultra Burst before the move (`move N ultra`): Necrozma-Dusk-Mane or -Dawn-Wings holding
    /// Ultranecrozium Z becomes Necrozma-Ultra, once per side.
    UltraBurst,
}

impl Choice {
    /// A team preview choice from a slice of team indices.
    ///
    /// # Panics
    ///
    /// If `order` holds more than [`TeamOrder::CAPACITY`] indices.
    pub fn team(order: &[u8]) -> Self {
        Choice::Team(TeamOrder::from_slice(order))
    }
}

/// Up to six team indices, stored inline: a team preview order without a heap allocation.
///
/// It reads as a `[u8]` slice (through `Deref`), and it hashes, compares, prints and serializes
/// as that slice does (a JSON array of numbers), so it behaves as the `Vec<u8>` it replaced.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct TeamOrder {
    len: u8,
    /// The indices; those past `len` are always 0, so the derived equality compares the slice.
    indices: [u8; TeamOrder::CAPACITY],
}

impl TeamOrder {
    /// The most indices an order holds: the largest team Showdown's formats submit.
    pub const CAPACITY: usize = 6;

    /// An empty order.
    pub const fn new() -> Self {
        TeamOrder {
            len: 0,
            indices: [0; TeamOrder::CAPACITY],
        }
    }

    /// The order of these indices, or `None` if there are more than [`TeamOrder::CAPACITY`].
    pub fn try_from_slice(order: &[u8]) -> Option<Self> {
        if order.len() > Self::CAPACITY {
            return None;
        }
        let mut out = Self::new();
        out.indices[..order.len()].copy_from_slice(order);
        out.len = order.len() as u8;
        Some(out)
    }

    /// The order of these indices.
    ///
    /// # Panics
    ///
    /// If there are more than [`TeamOrder::CAPACITY`].
    pub fn from_slice(order: &[u8]) -> Self {
        Self::try_from_slice(order).unwrap_or_else(|| {
            panic!(
                "a team order holds at most {} indices, not {}",
                Self::CAPACITY,
                order.len()
            )
        })
    }

    /// Adds an index at the end.
    ///
    /// # Panics
    ///
    /// If the order is full.
    pub fn push(&mut self, index: u8) {
        assert!(
            usize::from(self.len) < Self::CAPACITY,
            "a team order holds at most {} indices",
            Self::CAPACITY
        );
        self.indices[usize::from(self.len)] = index;
        self.len += 1;
    }

    /// Removes and returns the last index.
    pub fn pop(&mut self) -> Option<u8> {
        let last = usize::from(self.len.checked_sub(1)?);
        self.len -= 1;
        Some(std::mem::take(&mut self.indices[last]))
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.indices[..usize::from(self.len)]
    }
}

impl Deref for TeamOrder {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl AsRef<[u8]> for TeamOrder {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<const N: usize> From<[u8; N]> for TeamOrder {
    /// # Panics
    ///
    /// If `N` is more than [`TeamOrder::CAPACITY`].
    fn from(order: [u8; N]) -> Self {
        Self::from_slice(&order)
    }
}

impl FromIterator<u8> for TeamOrder {
    /// # Panics
    ///
    /// If the iterator yields more than [`TeamOrder::CAPACITY`] indices.
    fn from_iter<I: IntoIterator<Item = u8>>(iter: I) -> Self {
        let mut out = Self::new();
        for index in iter {
            out.push(index);
        }
        out
    }
}

impl<'a> IntoIterator for &'a TeamOrder {
    type Item = &'a u8;
    type IntoIter = std::slice::Iter<'a, u8>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl PartialEq<[u8]> for TeamOrder {
    fn eq(&self, other: &[u8]) -> bool {
        self.as_slice() == other
    }
}

impl Hash for TeamOrder {
    /// As the slice hashes (its length, then its bytes), so maps keyed by choices keep the
    /// order they had with `Vec<u8>`.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl fmt::Debug for TeamOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_slice().fmt(f)
    }
}

impl Serialize for TeamOrder {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TeamOrder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let order = Vec::<u8>::deserialize(deserializer)?;
        Self::try_from_slice(&order).ok_or_else(|| {
            serde::de::Error::invalid_length(order.len(), &"at most six team indices")
        })
    }
}

impl SlotAction {
    pub fn plain_move(index: u8, target: i8) -> Self {
        SlotAction::Move {
            index,
            target,
            gimmick: Gimmick::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_json_shape_is_stable() {
        // The Showdown driver reads this format, so its shape is part of the interface.
        let c = Choice::Slots([
            SlotAction::plain_move(0, 1),
            SlotAction::Switch { team_index: 4 },
        ]);
        assert_eq!(
            serde_json::to_string(&c).unwrap(),
            r#"{"slots":[{"move":{"index":0,"target":1,"gimmick":"none"}},{"switch":{"team_index":4}}]}"#
        );
        assert_eq!(
            serde_json::to_string(&Choice::team(&[2, 0, 1, 3])).unwrap(),
            r#"{"team":[2,0,1,3]}"#
        );
        assert_eq!(
            serde_json::to_string(&SlotAction::Pass).unwrap(),
            r#""pass""#
        );
    }

    #[test]
    fn team_order_behaves_as_the_vec_it_replaced() {
        use std::hash::BuildHasher;
        let hasher = std::collections::hash_map::RandomState::new();
        for order in [vec![], vec![3], vec![2, 0, 1, 3], vec![5, 4, 3, 2, 1, 0]] {
            let inline = TeamOrder::from_slice(&order);
            assert_eq!(&*inline, &order[..]);
            assert_eq!(format!("{inline:?}"), format!("{order:?}"));
            assert_eq!(hasher.hash_one(inline), hasher.hash_one(&order));
            let json = serde_json::to_string(&inline).unwrap();
            assert_eq!(json, serde_json::to_string(&order).unwrap());
            assert_eq!(serde_json::from_str::<TeamOrder>(&json).unwrap(), inline);
            assert_eq!(order.iter().copied().collect::<TeamOrder>(), inline);
        }
        let mut built = TeamOrder::new();
        built.push(4);
        built.push(1);
        assert_eq!(built.pop(), Some(1));
        assert_eq!(
            built,
            TeamOrder::from([4]),
            "a pop clears the slot it leaves"
        );
        assert!(TeamOrder::try_from_slice(&[0; 7]).is_none());
        assert!(serde_json::from_str::<TeamOrder>("[0,1,2,3,4,5,6]").is_err());
        assert!(serde_json::from_str::<Choice>(r#"{"team":[0,1,2,3,4,5,6]}"#).is_err());
    }
}
