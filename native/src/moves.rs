//! Per-movement cost calculation over the packed snapshot. Each function mirrors
//! the corresponding Java movement class in simplified form; the Java executor
//! re-validates every move at execution time and falls back to the Java engine
//! when a Rust path can't be assembled, so this model only needs to be
//! *conservative*, not byte-identical.

use crate::costs::*;
use crate::world::*;

#[derive(Clone, Copy)]
pub struct MoveParams {
    pub allow_place: bool,
    pub allow_break: bool,
    pub can_sprint: bool,
    pub assume_walk_on_lava: bool,
    pub max_fall: i32,
    pub lava_radius: i32,
    pub lava_penalty: f64,
    pub place_cost: f64,
    pub break_additional: f64,
    pub jump_penalty: f64,
}

/// Break duration cost for a solid cell, or COST_INF if it can't/shouldn't be broken.
fn mining_cost(world: &World, x: i32, y: i32, z: i32, p: &MoveParams) -> f64 {
    if !p.allow_break {
        return COST_INF;
    }
    let cell = world.get_or_wall(x, y, z);
    if cell & CLASS_MASK != SOLID {
        return 0.0; // passable or water: nothing to mine
    }
    let ticks = world.break_ticks(x, y, z);
    if ticks == 0 {
        return COST_INF; // unbreakable (bedrock, obsidian without the tool, ...)
    }
    if world.danger_adjacent(x, y, z) {
        return COST_INF; // breaking this would let lava in
    }
    ticks as f64 + p.break_additional
}

/// Soft penalty for ending a move near lava. Mirrors MovementHelper.lavaProximityPenalty.
fn lava_penalty(world: &World, x: i32, y: i32, z: i32, p: &MoveParams) -> f64 {
    if p.assume_walk_on_lava || p.lava_penalty <= 0.0 || p.lava_radius <= 0 {
        return 0.0;
    }
    let radius = p.lava_radius;
    for r in 1..=radius {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs().max(dz.abs()) != r {
                    continue;
                }
                if world.get_or_wall(x + dx, y, z + dz) & CLASS_MASK == DANGER {
                    return p.lava_penalty * (radius - r + 1) as f64 / radius as f64;
                }
            }
        }
        if r == 1 {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    if world.get_or_wall(x + dx, y - 1, z + dz) & CLASS_MASK == DANGER {
                        return p.lava_penalty;
                    }
                }
            }
        }
    }
    0.0
}

/// Walk/bridge one block horizontally: (x+dx, y, z+dz). Mirrors MovementTraverse (walk + bridge).
pub fn traverse(world: &World, x: i32, y: i32, z: i32, dx: i32, dz: i32, p: &MoveParams) -> f64 {
    let nx = x + dx;
    let nz = z + dz;
    if !world.contains(nx, y, nz) {
        return COST_INF;
    }
    let feet = world.get_or_wall(nx, y, nz);
    let head = world.get_or_wall(nx, y + 1, nz);
    if feet & CLASS_MASK == DANGER || head & CLASS_MASK == DANGER {
        return COST_INF;
    }
    let in_water = feet & CLASS_MASK == WATER;
    let mut wc = if in_water { WALK_ONE_IN_WATER_COST } else { WALK_ONE_BLOCK_COST };

    if world.walkable_ground(nx, y - 1, nz) {
        // walk: break feet/head blocks in the way if needed
        let h1 = mining_cost(world, nx, y, nz, p);
        if h1 >= COST_INF {
            return COST_INF;
        }
        let h2 = mining_cost(world, nx, y + 1, nz, p);
        if h2 >= COST_INF {
            return COST_INF;
        }
        if !in_water && p.can_sprint && h1 == 0.0 && h2 == 0.0 {
            wc *= SPRINT_MULTIPLIER;
        }
        wc + h1 + h2 + lava_penalty(world, nx, y, nz, p)
    } else if feet & CLASS_MASK == AIR && head & CLASS_MASK == AIR && !world.walkable_ground(nx, y - 1, nz) {
        // bridge: need to place a block below the destination
        if !p.allow_place || world.get_or_wall(nx, y - 1, nz) & CLASS_MASK == WATER {
            return COST_INF; // no bridging over water/void without solid support logic
        }
        // we can back-place against the block we're standing on (mirrors the common case)
        if !world.walkable_ground(x, y - 1, z) {
            return COST_INF;
        }
        wc * (SNEAK_ONE_BLOCK_COST / WALK_ONE_BLOCK_COST) + p.place_cost + lava_penalty(world, nx, y, nz, p)
    } else {
        COST_INF
    }
}

/// Jump up one block: (x+dx, y+1, z+dz), axis-aligned only. Mirrors MovementAscend (simplified).
pub fn ascend(world: &World, x: i32, y: i32, z: i32, dx: i32, dz: i32, p: &MoveParams) -> f64 {
    let nx = x + dx;
    let nz = z + dz;
    if !world.contains(nx, y + 1, nz) {
        return COST_INF;
    }
    // destination: stand on solid at (nx, y), clear at (nx, y+1) and (nx, y+2)
    if !world.walkable_ground(nx, y, nz) {
        return COST_INF;
    }
    if !world.passable(nx, y + 1, nz) || !world.passable(nx, y + 2, nz) {
        return COST_INF;
    }
    // headroom above the source
    if !world.passable(x, y + 2, z) {
        return COST_INF;
    }
    // can't jump from water
    if world.get_or_wall(x, y, z) & CLASS_MASK == WATER {
        return COST_INF;
    }
    jump_one_block_cost() + p.jump_penalty + lava_penalty(world, nx, y + 1, nz, p)
}

/// Diagonal (x+dx, y, z+dz), flat only. Mirrors the flat walk case of MovementDiagonal:
/// the destination must be walk-through (no diagonal mining), the ground below must be
/// solid, at least one of the two shared corner columns must be fully passable (the body
/// clips a corner), and "edging" around a mined corner costs roughly two cardinal blocks.
pub fn diagonal(world: &World, x: i32, y: i32, z: i32, dx: i32, dz: i32, p: &MoveParams) -> f64 {
    let nx = x + dx;
    let nz = z + dz;
    if !world.contains(nx, y, nz) {
        return COST_INF;
    }
    // the two shared corner blocks below must not be danger
    if world.get_or_wall(x, y - 1, nz) & CLASS_MASK == DANGER
        || world.get_or_wall(nx, y - 1, z) & CLASS_MASK == DANGER
    {
        return COST_INF;
    }
    // destination: walk-through at feet and head (flat diagonals never mine), solid ground
    if !world.passable(nx, y, nz) || !world.passable(nx, y + 1, nz) {
        return COST_INF;
    }
    if !world.walkable_ground(nx, y - 1, nz) {
        return COST_INF;
    }
    // corner columns shared with the source: at least one must be fully passable
    let a_clear = world.passable(x, y, nz) && world.passable(x, y + 1, nz);
    let b_clear = world.passable(nx, y, z) && world.passable(nx, y + 1, z);
    if !a_clear && !b_clear {
        return COST_INF;
    }
    let in_water = world.get_or_wall(nx, y, nz) & CLASS_MASK == WATER;
    let mut wc = if in_water { WALK_ONE_IN_WATER_COST } else { WALK_ONE_BLOCK_COST };
    if !a_clear || !b_clear {
        // edge around the obstructed corner: roughly two cardinal blocks of walking
        wc *= std::f64::consts::SQRT_2 - 0.001;
    } else if p.can_sprint && !in_water {
        wc *= SPRINT_MULTIPLIER;
    }
    wc * std::f64::consts::SQRT_2 + lava_penalty(world, nx, y, nz, p)
}

/// Walk off an edge and fall: (x+dx, y-k, z+dz), k >= 1. Mirrors MovementDescend/MovementFall.
pub fn descend(world: &World, x: i32, y: i32, z: i32, dx: i32, dz: i32, p: &MoveParams) -> f64 {
    let nx = x + dx;
    let nz = z + dz;
    if !world.contains(nx, y - 1, nz) {
        return COST_INF;
    }
    // need headroom above the destination to walk off
    if !world.passable(nx, y, nz) || !world.passable(nx, y + 1, nz) {
        return COST_INF;
    }
    let mut cost = WALK_OFF_BLOCK_COST;
    let mut k: i32 = 1;
    loop {
        if k > p.max_fall {
            return COST_INF;
        }
        let cell = world.get_or_wall(nx, y - k, nz);
        match cell & CLASS_MASK {
            AIR => {
                // keep falling; need something below eventually
                let below = world.get_or_wall(nx, y - k - 1, nz);
                if below & CLASS_MASK == SOLID {
                    cost += fall_n_blocks_cost(k) + CENTER_AFTER_FALL_COST;
                    cost += lava_penalty(world, nx, y - k, nz, p);
                    return cost;
                }
                if below & CLASS_MASK == DANGER {
                    return COST_INF; // falling onto lava/fire/cactus
                }
                k += 1;
            }
            WATER => {
                // land in water: walk-through and supported below
                let below = world.get_or_wall(nx, y - k - 1, nz);
                if below & CLASS_MASK == SOLID {
                    cost += fall_n_blocks_cost(k);
                    cost += lava_penalty(world, nx, y - k, nz, p);
                    return cost;
                }
                return COST_INF; // deep water we'd sink through: too complex for the snapshot model
            }
            _ => return COST_INF,
        }
    }
}

/// Straight-up pillar: jump and place a block beneath. Mirrors MovementPillar (simplified).
pub fn pillar(world: &World, x: i32, y: i32, z: i32, p: &MoveParams) -> f64 {
    if !p.allow_place {
        return COST_INF;
    }
    // can't pillar out of water or from inside danger
    let standing = world.get_or_wall(x, y, z) & CLASS_MASK;
    if standing == WATER || standing == DANGER {
        return COST_INF;
    }
    // must currently stand on something solid
    if !world.walkable_ground(x, y - 1, z) {
        return COST_INF;
    }
    // headroom: dest (x, y+1) and (x, y+2) must be passable
    if !world.passable(x, y + 1, z) || !world.passable(x, y + 2, z) {
        return COST_INF;
    }
    // the cell we jump out of must be free to place into... it's where we stand; fine.
    jump_one_block_cost() + p.jump_penalty + p.place_cost + lava_penalty(world, x, y + 1, z, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 32;

    #[inline]
    fn set(w: &mut [u8], x: usize, y: usize, z: usize, v: u8) {
        w[(x * N + y) * N + z] = v;
    }

    #[inline]
    fn get(w: &[u8], x: usize, y: usize, z: usize) -> u8 {
        w[(x * N + y) * N + z]
    }

    /// 32x32x32, solid floor at y=8 (break in 5 ticks), unbreakable layer below, air above.
    fn flat_world() -> Vec<u8> {
        let mut w = vec![0u8; N * N * N];
        for x in 0..N {
            for z in 0..N {
                set(&mut w, x, 8, z, SOLID | (5 << 2));
                set(&mut w, x, 7, z, SOLID); // below floor: unbreakable
            }
        }
        w
    }

    fn world_of(w: &[u8]) -> World<'_> {
        World { data: w, min_x: 0, min_y: 0, min_z: 0, size_x: N as i32, size_y: N as i32, size_z: N as i32 }
    }

    fn params() -> MoveParams {
        MoveParams {
            allow_place: true,
            allow_break: true,
            can_sprint: true,
            assume_walk_on_lava: false,
            max_fall: 11,
            lava_radius: 1,
            lava_penalty: 30.0,
            place_cost: 20.0,
            break_additional: 2.0,
            jump_penalty: 2.0,
        }
    }

    #[test]
    fn traverse_flat_ground_sprints() {
        let w = flat_world();
        let world = world_of(&w);
        let c = traverse(&world, 10, 9, 10, 1, 0, &params());
        assert!((c - WALK_ONE_BLOCK_COST * SPRINT_MULTIPLIER).abs() < 1e-9, "got {}", c);
    }

    #[test]
    fn traverse_through_wall_costs_breaking() {
        let mut w = flat_world();
        // wall: solid at feet+head level at x=20, breaks in 10 ticks
        set(&mut w, 20, 9, 10, SOLID | (10 << 2));
        set(&mut w, 20, 10, 10, SOLID | (10 << 2));
        let world = world_of(&w);
        let c = traverse(&world, 19, 9, 10, 1, 0, &params());
        // breaking blocks means no sprint multiplier (mirrors Java: sprint only when h1==0 && h2==0)
        let expected = WALK_ONE_BLOCK_COST + 10.0 + 2.0 + 10.0 + 2.0;
        assert!((c - expected).abs() < 1e-9, "got {}", c);
    }

    #[test]
    fn diagonal_blocked_by_both_corners() {
        let mut w = flat_world();
        // both shared corner columns are solid: no way to pass diagonally
        set(&mut w, 15, 9, 10, SOLID | (5 << 2));
        set(&mut w, 14, 9, 11, SOLID | (5 << 2));
        let world = world_of(&w);
        assert!(diagonal(&world, 15, 9, 11, -1, -1, &params()) >= COST_INF);
    }

    #[test]
    fn diagonal_clear_runs_at_sqrt2() {
        let w = flat_world();
        let world = world_of(&w);
        let c = diagonal(&world, 10, 9, 10, 1, 1, &params());
        let expected = WALK_ONE_BLOCK_COST * SPRINT_MULTIPLIER * std::f64::consts::SQRT_2;
        assert!((c - expected).abs() < 1e-9, "got {}", c);
    }

    #[test]
    fn traverse_unbreakable_wall_is_inf() {
        let mut w = flat_world();
        set(&mut w, 20, 9, 10, SOLID); // 0 break ticks = unbreakable
        set(&mut w, 20, 10, 10, SOLID);
        let world = world_of(&w);
        assert!(traverse(&world, 19, 9, 10, 1, 0, &params()) >= COST_INF);
    }

    #[test]
    fn ascend_costs_jump_plus_penalty() {
        let mut w = flat_world();
        // step up: solid block at (15, 9)
        set(&mut w, 15, 9, 10, SOLID | (5 << 2));
        let world = world_of(&w);
        let c = ascend(&world, 14, 9, 10, 1, 0, &params());
        assert!((c - (jump_one_block_cost() + 2.0)).abs() < 1e-9, "got {}", c);
    }

    #[test]
    fn descend_walks_off_edge() {
        let mut w = flat_world();
        // pit at x=15: clear floor y=8 down to y=5, landing solid at y=4
        for y in 5..=8 {
            set(&mut w, 15, y, 10, AIR);
        }
        set(&mut w, 15, 4, 10, SOLID | (5 << 2));
        let world = world_of(&w);
        let c = descend(&world, 14, 9, 10, 1, 0, &params());
        // stand at y=9, land feet at y=5 => a 4-block fall
        let expected = WALK_OFF_BLOCK_COST + fall_n_blocks_cost(4) + CENTER_AFTER_FALL_COST;
        assert!((c - expected).abs() < 1e-9, "got {} vs {}", c, expected);
    }

    #[test]
    fn descend_into_lava_is_inf() {
        let mut w = flat_world();
        for y in 5..=8 {
            set(&mut w, 15, y, 10, AIR);
        }
        set(&mut w, 15, 4, 10, DANGER);
        let world = world_of(&w);
        assert!(descend(&world, 14, 9, 10, 1, 0, &params()) >= COST_INF);
    }

    #[test]
    fn pillar_costs_jump_place_penalty() {
        let w = flat_world();
        let world = world_of(&w);
        let c = pillar(&world, 10, 9, 10, &params());
        let expected = jump_one_block_cost() + 2.0 + 20.0;
        assert!((c - expected).abs() < 1e-9, "got {}", c);
    }

    #[test]
    fn diagonal_no_cutting_over_danger() {
        let mut w = flat_world();
        // corner block under (nx=14, z=11): the cut-over cell for the (-1,-1) diagonal
        set(&mut w, 14, 8, 11, DANGER);
        let world = world_of(&w);
        assert!(diagonal(&world, 15, 9, 11, -1, -1, &params()) >= COST_INF);
    }
}
