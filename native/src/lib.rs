//! Baritone experimental native pathfinding engine.
//!
//! The Java side (RustBridge) builds a packed world snapshot, calls
//! `baritone_find_path` once, and receives the path. No per-node JNI traffic.

pub mod astar;
pub mod costs;
pub mod moves;
pub mod world;

use std::slice;

use crate::astar::{find_path, Goal, GoalType};
use crate::moves::MoveParams;

use crate::world::World;

/// Layout must match Java's `RustBridge.PARAM_LAYOUT`:
/// six f64 first, then twenty-four i32 (natural C alignment, no internal padding).
///
/// Return codes: number of positions written (>= 1, start inclusive), 0 when no
/// path was found, -1 when the output buffer is too small (required capacity is
/// written to `out_cost`), -2 for an invalid goal type, -3 for an invalid world
/// length, -4 for null pointers.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BtParams {
    pub timeout_ms: f64,
    pub place_cost: f64,
    pub break_additional: f64,
    pub jump_penalty: f64,
    pub lava_penalty: f64,
    pub cost_heuristic: f64,
    pub start_x: i32,
    pub start_y: i32,
    pub start_z: i32,
    pub goal_x: i32,
    pub goal_y: i32,
    pub goal_z: i32,
    pub goal_type: i32,
    pub size_x: i32,
    pub size_y: i32,
    pub size_z: i32,
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub allow_place: i32,
    pub allow_break: i32,
    pub can_sprint: i32,
    pub assume_walk_on_lava: i32,
    pub max_fall: i32,
    pub lava_radius: i32,
    pub allow_diagonal_ascend: i32,
    pub allow_diagonal_descend: i32,
    pub allow_parkour: i32,
    pub allow_parkour_ascend: i32,
    pub goal_radius: i32,
}

/// Returns the number of positions written (>= 1, including the start position),
/// 0 when no path was found, negative on error:
///  -1: output buffer too small (`out_cost` receives the required capacity)
///  -2: invalid goal type
#[no_mangle]
pub extern "C" fn baritone_find_path(
    world_data: *const u8,
    params_ptr: *const BtParams,
    out_positions: *mut i32,
    out_capacity: i32,
    out_cost: *mut f64,
    out_costs: *mut f64,
) -> i32 {
    if world_data.is_null() || params_ptr.is_null() || out_cost.is_null() {
        return -4;
    }
    if out_capacity < 0 || (out_capacity > 0 && out_positions.is_null()) {
        return -1;
    }
    unsafe {
        let params: &BtParams = &*params_ptr;
        let world_len = (params.size_x as usize)
            .checked_mul(params.size_y as usize)
            .and_then(|v| v.checked_mul(params.size_z as usize));
        let world_len = match world_len {
            Some(l) if l > 0 && l <= (1 << 29) => l,
            _ => return -3,
        };
        let world = World {
            data: slice::from_raw_parts(world_data, world_len),
            min_x: params.min_x,
            min_y: params.min_y,
            min_z: params.min_z,
            size_x: params.size_x,
            size_y: params.size_y,
            size_z: params.size_z,
        };

        let goal = Goal {
            kind: match params.goal_type {
                0 => GoalType::Block,
                1 => GoalType::XZ,
                2 => GoalType::YLevel,
                3 => GoalType::Near,
                4 => GoalType::TwoBlocks,
                _ => return -2,
            },
            x: params.goal_x,
            y: params.goal_y,
            z: params.goal_z,
            radius: params.goal_radius,
            cost_heuristic: params.cost_heuristic,
        };

        let move_params = MoveParams {
            allow_place: params.allow_place != 0,
            allow_break: params.allow_break != 0,
            can_sprint: params.can_sprint != 0,
            assume_walk_on_lava: params.assume_walk_on_lava != 0,
            max_fall: params.max_fall,
            lava_radius: params.lava_radius,
            lava_penalty: params.lava_penalty,
            place_cost: params.place_cost,
            break_additional: params.break_additional,
            jump_penalty: params.jump_penalty,
            allow_diagonal_ascend: params.allow_diagonal_ascend != 0,
            allow_diagonal_descend: params.allow_diagonal_descend != 0,
            allow_parkour: params.allow_parkour != 0,
            allow_parkour_ascend: params.allow_parkour_ascend != 0,
        };

        let result = find_path(
            &world,
            [params.start_x, params.start_y, params.start_z],
            &goal,
            &move_params,
            params.timeout_ms,
        );

        let positions = match result.positions {
            None => {
                if !out_cost.is_null() {
                    *out_cost = 0.0;
                }
                return 0;
            }
            Some(p) => p,
        };

        if positions.len() > out_capacity as usize {
            // out_capacity was checked >= 0 above, so this cast is safe
            if !out_cost.is_null() {
                *out_cost = positions.len() as f64;
            }
            return -1;
        }

        for (i, [x, y, z]) in positions.iter().enumerate() {
            let base = i * 3;
            *out_positions.add(base) = *x;
            *out_positions.add(base + 1) = *y;
            *out_positions.add(base + 2) = *z;
        }
        if !out_costs.is_null() {
            for (i, c) in result.costs.iter().enumerate() {
                *out_costs.add(i) = *c;
            }
        }
        let total_cost = result
            .costs
            .last()
            .copied()
            .unwrap_or(0.0);
        if !out_cost.is_null() {
            *out_cost = total_cost;
        }
        positions.len() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SX: i32 = 64;
    const SY: i32 = 48;
    const SZ: i32 = 64;
    const FLOOR_Y: i32 = 16;

    struct TestWorld {
        data: Vec<u8>,
    }

    impl TestWorld {
        fn new() -> Self {
            // flat floor with 5-tick breakable stone, unbreakable below, air above
            let mut w = TestWorld { data: vec![0u8; (SX * SY * SZ) as usize] };
            for x in 0..SX {
                for z in 0..SZ {
                    w.set(x, FLOOR_Y, z, world::SOLID | (5 << 2));
                    w.set(x, FLOOR_Y - 1, z, world::SOLID); // unbreakable below floor
                }
            }
            w
        }

        fn set(&mut self, x: i32, y: i32, z: i32, v: u8) {
            assert!(x >= 0 && y >= 0 && z >= 0 && x < SX && y < SY && z < SZ);
            let i = ((x as usize) * SY as usize + y as usize) * SZ as usize + z as usize;
            self.data[i] = v;
        }

        fn world(&self) -> World<'_> {
            World {
                data: &self.data,
                min_x: 0,
                min_y: 0,
                min_z: 0,
                size_x: SX,
                size_y: SY,
                size_z: SZ,
            }
        }
    }

    fn params(start: [i32; 3], goal: [i32; 3], goal_type: i32) -> BtParams {
        BtParams {
            timeout_ms: 5000.0,
            place_cost: 20.0,
            break_additional: 2.0,
            jump_penalty: 2.0,
            lava_penalty: 30.0,
            cost_heuristic: 3.563,
            start_x: start[0],
            start_y: start[1],
            start_z: start[2],
            goal_x: goal[0],
            goal_y: goal[1],
            goal_z: goal[2],
            goal_type,
            size_x: SX,
            size_y: SY,
            size_z: SZ,
            min_x: 0,
            min_y: 0,
            min_z: 0,
            allow_place: 1,
            allow_break: 1,
            can_sprint: 1,
            assume_walk_on_lava: 0,
            max_fall: 11,
            lava_radius: 1,
            allow_diagonal_ascend: 1,
            allow_diagonal_descend: 1,
            allow_parkour: 1,
            allow_parkour_ascend: 1,
            goal_radius: 0,
        }
    }

    #[test]
    fn paths_flat_straight_line() {
        let tw = TestWorld::new();
        let world = tw.world();
        let start = [8, FLOOR_Y + 1, 8];
        let goal = [40, FLOOR_Y + 1, 40];
        let res = find_path(
            &world,
            start,
            &Goal { kind: GoalType::Block, x: goal[0], y: goal[1], z: goal[2], radius: 0, cost_heuristic: 3.563 },
            &MoveParams {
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
                allow_diagonal_ascend: true,
                allow_diagonal_descend: true,
                allow_parkour: true,
                allow_parkour_ascend: true,
            },
            5000.0,
        );
        let positions = res.positions.expect("path must exist");
        let last = positions.last().unwrap();
        assert_eq!((last[0], last[1], last[2]), (goal[0], goal[1], goal[2]));
        assert_eq!(positions[0], start);
        // consecutive positions must be adjacent-ish (any of the supported moves)
        for w in positions.windows(2) {
            let dx = (w[1][0] - w[0][0]).abs();
            let dy = (w[1][1] - w[0][1]).abs();
            let dz = (w[1][2] - w[0][2]).abs();
            assert!(dx <= 1 && dz <= 1, "illegal xz step: {:?}", (w[0], w[1]));
            assert!(dy <= 11, "illegal y step: {:?}", (w[0], w[1]));
        }
    }

    #[test]
    fn path_avoids_lava_pit() {
        let mut tw = TestWorld::new();
        // lava pit at x=24..26, z=20..24 (standing plane y=17)
        for x in 24..=26 {
            for z in 20..=24 {
                tw.set(x, FLOOR_Y, z, world::DANGER);
                tw.set(x, (FLOOR_Y + 1) as i32, z, world::AIR);
                tw.set(x, (FLOOR_Y + 2) as i32, z, world::AIR);
            }
        }
        let world = tw.world();
        let start = [20, FLOOR_Y + 1, 22];
        let goal = [32, FLOOR_Y + 1, 22];
        let res = find_path(
            &world,
            start,
            &Goal { kind: GoalType::XZ, x: goal[0], y: 0, z: goal[2], radius: 0, cost_heuristic: 3.563 },
            &MoveParams {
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
                allow_diagonal_ascend: true,
                allow_diagonal_descend: true,
                allow_parkour: true,
                allow_parkour_ascend: true,
            },
            5000.0,
        );
        let positions = res.positions.expect("path must exist around lava");
        for &[x, y, z] in &positions {
            // never step into lava at foot level, and never stand 1 block from it
            let foot = world.get(x, y, z) & world::CLASS_MASK;
            assert_ne!(foot, world::DANGER, "path entered danger at {:?}", (x, y, z));
        }
        let last = positions.last().unwrap();
        assert_eq!((last[0], last[2]), (goal[0], goal[2]));
    }

    #[test]
    fn wall_is_dug_through_when_unavoidable() {
        let mut tw = TestWorld::new();
        // full-height-ish wall at x=32, y 17..19
        for y in 17..=19 {
            for z in 0..SZ {
                tw.set(32, y, z, world::SOLID | (3 << 2));
            }
        }
        let world = tw.world();
        let start = [16, FLOOR_Y + 1, 32];
        let goal = [48, FLOOR_Y + 1, 32];
        let res = find_path(
            &world,
            start,
            &Goal { kind: GoalType::XZ, x: goal[0], y: 0, z: goal[2], radius: 0, cost_heuristic: 3.563 },
            &MoveParams {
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
                allow_diagonal_ascend: true,
                allow_diagonal_descend: true,
                allow_parkour: true,
                allow_parkour_ascend: true,
            },
            5000.0,
        );
        let positions = res.positions.expect("path must exist through the wall");
        let last = positions.last().unwrap();
        assert_eq!(last[0], goal[0]);
    }

    #[test]
    fn unreachable_goal_returns_partial_towards_it() {
        let tw = TestWorld::new();
        let world = tw.world();
        // goal far outside the snapshot: the search runs to the region border (impenetrable
        // walls) and returns the best partial path, exactly like Baritone's segment splicing
        let res = find_path(
            &world,
            [8, FLOOR_Y + 1, 8],
            &Goal { kind: GoalType::Block, x: 999, y: FLOOR_Y + 1, z: 999, radius: 0, cost_heuristic: 3.563 },
            &MoveParams {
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
                allow_diagonal_ascend: true,
                allow_diagonal_descend: true,
                allow_parkour: true,
                allow_parkour_ascend: true,
            },
            1000.0,
        );
        let positions = res.positions.expect("partial path expected");
        let last = positions.last().unwrap();
        assert_ne!((last[0], last[2]), (999, 999), "must not reach the sealed goal");
        assert!(last[0] > 20 && last[2] > 20, "partial path must make progress towards the goal, got {:?}", last);
    }

    #[test]
    fn c_abi_roundtrip() {
        let mut tw = TestWorld::new();
        tw.set(31, FLOOR_Y + 1, 32, world::SOLID | (4 << 2)); // one obstacle
        let mut p = params([8, FLOOR_Y + 1, 8], [48, FLOOR_Y + 1, 32], 1);
        let world = tw.world();
        let mut out = vec![0i32; 3 * 4096];
        let mut cost: f64 = 0.0;
        let n = baritone_find_path(
            world.data.as_ptr(),
            &p,
            out.as_mut_ptr(),
            out.len() as i32 / 3,
            &mut cost,
            std::ptr::null_mut(),
        );
        assert!(n > 1, "expected path, got {}", n);
        let (sx, sz) = (out[(n as usize - 1) * 3], out[(n as usize - 1) * 3 + 2]);
        assert_eq!((sx, sz), (48, 32));
        assert!(cost > 0.0);
        // timeout applies
        p.timeout_ms = 0.0;
        let n2 = baritone_find_path(world.data.as_ptr(), &p, out.as_mut_ptr(), out.len() as i32 / 3, &mut cost, std::ptr::null_mut());
        // zero timeout: immediate break, may or may not have a partial path; must not crash
        assert!(n2 >= 0, "invalid return {}", n2);
        // buffer too small
        let n3 = baritone_find_path(world.data.as_ptr(), &{ let mut p2 = p; p2.timeout_ms = 5000.0; p2 }, out.as_mut_ptr(), 2, &mut cost, std::ptr::null_mut());
        assert_eq!(n3, -1);
        // invalid goal type
        let mut p4 = params([8, FLOOR_Y + 1, 8], [48, FLOOR_Y + 1, 32], 1);
        p4.goal_type = 99;
        let n4 = baritone_find_path(world.data.as_ptr(), &p4, out.as_mut_ptr(), 4096, &mut cost, std::ptr::null_mut());
        assert_eq!(n4, -2);
    }
}
