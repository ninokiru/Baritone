//! Packed world snapshot accessor.
//!
//! The Java side builds a `u8` snapshot with one byte per block:
//!   - low 2 bits: cell class (AIR / SOLID / WATER / DANGER)
//!   - bit 2: climbable flag (ladder / vine columns)
//!   - high 5 bits: block break duration in ticks (0 = unbreakable), only meaningful for SOLID
//!
//! Indexing: `((x - min_x) * size_y + (y - min_y)) * size_z + (z - min_z)` — z fastest,
//! then y, then x, so that column scans (y) walk backwards by `size_z` and horizontal
//! neighbor scans stay within a chunk-sized stride.

pub const CLASS_MASK: u8 = 0b0000_0011;
/// Set on passable climbable cells (ladders, vines): entering the column lets the
/// bot climb up or down one block per move.
pub const CLIMB_FLAG: u8 = 0b0000_0100;

pub const AIR: u8 = 0;
pub const SOLID: u8 = 1;
pub const WATER: u8 = 2;
pub const DANGER: u8 = 3;

#[derive(Clone, Copy)]
pub struct World<'a> {
    pub data: &'a [u8],
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub size_x: i32,
    pub size_y: i32,
    pub size_z: i32,
}

impl<'a> World<'a> {
    pub fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x
            && y >= self.min_y
            && z >= self.min_z
            && x < self.min_x + self.size_x
            && y < self.min_y + self.size_y
            && z < self.min_z + self.size_z
    }

    #[inline]
    pub fn idx(&self, x: i32, y: i32, z: i32) -> usize {
        (((x - self.min_x) as usize) * self.size_y as usize + (y - self.min_y) as usize)
            * self.size_z as usize
            + (z - self.min_z) as usize
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> u8 {
        self.data[self.idx(x, y, z)]
    }

    /// Position is outside the snapshot: treat as an impenetrable wall so the search
    /// doesn't try to path through unknown space. The Java side splices paths that
    /// end at the region border, exactly like it handles the edge of loaded chunks.
    #[inline]
    pub fn get_or_wall(&self, x: i32, y: i32, z: i32) -> u8 {
        if self.contains(x, y, z) {
            self.data[self.idx(x, y, z)]
        } else {
            SOLID // a wall of unbreakable stone
        }
    }

    #[inline]
    pub fn class(&self, x: i32, y: i32, z: i32) -> u8 {
        self.get_or_wall(x, y, z) & CLASS_MASK
    }

    /// Break duration in ticks for a SOLID cell; 0 = unbreakable.
    #[inline]
    pub fn break_ticks(&self, x: i32, y: i32, z: i32) -> u8 {
        (self.get_or_wall(x, y, z) >> 3) & 0x1F
    }

    /// Is this cell a climbable column block (ladder / vine)?
    #[inline]
    pub fn climbable(&self, x: i32, y: i32, z: i32) -> bool {
        self.get_or_wall(x, y, z) & CLIMB_FLAG != 0
    }

    /// Walk-through (head/feet level): air or water. Mirrors MovementHelper.canWalkThrough
    /// on the packed representation.
    #[inline]
    pub fn passable(&self, x: i32, y: i32, z: i32) -> bool {
        matches!(self.get_or_wall(x, y, z) & CLASS_MASK, AIR | WATER)
    }

    /// Stand-on-able ground. Mirrors MovementHelper.canWalkOn on the packed representation.
    #[inline]
    pub fn walkable_ground(&self, x: i32, y: i32, z: i32) -> bool {
        self.get_or_wall(x, y, z) & CLASS_MASK == SOLID
    }

    /// Is there lava/danger within the given Chebyshev radius at foot level or one below?
    /// Mirrors MovementHelper.lavaProximityPenalty's scan (y and y-1 rings).
    pub fn lava_near(&self, x: i32, y: i32, z: i32, radius: i32) -> bool {
        for r in 1..=radius {
            for dx in -r..=r {
                for dz in -r..=r {
                    if dx.abs().max(dz.abs()) != r {
                        continue; // ring perimeter only
                    }
                    if self.get_or_wall(x + dx, y, z + dz) & CLASS_MASK == DANGER {
                        return true;
                    }
                }
            }
            if r == 1 {
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        if self.get_or_wall(x + dx, y - 1, z + dz) & CLASS_MASK == DANGER {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Breaking a block adjacent to DANGER is forbidden (it would let liquids flow /
    /// burns the player). Mirrors MovementHelper.avoidAdjacentBreaking, which checks the
    /// 4 horizontal neighbors plus the block above — never down.
    pub fn danger_adjacent(&self, x: i32, y: i32, z: i32) -> bool {
        self.get_or_wall(x, y + 1, z) & CLASS_MASK == DANGER
            || self.get_or_wall(x + 1, y, z) & CLASS_MASK == DANGER
            || self.get_or_wall(x - 1, y, z) & CLASS_MASK == DANGER
            || self.get_or_wall(x, y, z + 1) & CLASS_MASK == DANGER
            || self.get_or_wall(x, y, z - 1) & CLASS_MASK == DANGER
    }
}


