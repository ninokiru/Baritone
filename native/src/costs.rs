//! Movement cost model, mirroring Baritone's ActionCosts + the simplified
//! packed-snapshot movement rules (traverse / diagonal / ascend / descend+fall /
//! pillar). Costs are in ticks, exactly like the Java side.

/// Mirrors `ActionCosts.WALK_ONE_BLOCK_COST = 20 / 4.317`
pub const WALK_ONE_BLOCK_COST: f64 = 20.0 / 4.317;
pub const WALK_ONE_IN_WATER_COST: f64 = 20.0 / 2.2;
pub const SPRINT_ONE_BLOCK_COST: f64 = 20.0 / 5.612;
pub const SPRINT_MULTIPLIER: f64 = SPRINT_ONE_BLOCK_COST / WALK_ONE_BLOCK_COST;
pub const WALK_OFF_BLOCK_COST: f64 = WALK_ONE_BLOCK_COST * 0.8;
pub const CENTER_AFTER_FALL_COST: f64 = WALK_ONE_BLOCK_COST - WALK_OFF_BLOCK_COST;
pub const SNEAK_ONE_BLOCK_COST: f64 = 20.0 / 1.3;
/// Mirrors `ActionCosts.LADDER_UP_ONE_COST = 20 / 2.35`
pub const LADDER_UP_ONE_COST: f64 = 20.0 / 2.35;
/// Mirrors `ActionCosts.LADDER_DOWN_ONE_COST = 20 / 3.0`
pub const LADDER_DOWN_ONE_COST: f64 = 20.0 / 3.0;
/// Mirrors `COST_INF = 1000000` (kept well below f64 overflow territory)
pub const COST_INF: f64 = 1_000_000.0;

/// Same fall simulation as `ActionCosts.velocity` / `distanceToTicks`.
pub fn velocity(ticks: i32) -> f64 {
    (0.98f64.powi(ticks) - 1.0) * -3.92
}

pub fn distance_to_ticks(distance: f64) -> f64 {
    if distance == 0.0 {
        return 0.0; // avoid 0/0 NaN
    }
    let mut tmp_distance = distance;
    let mut tick_count: i32 = 0;
    loop {
        let fall_distance = velocity(tick_count);
        if tmp_distance <= fall_distance {
            return tick_count as f64 + tmp_distance / fall_distance;
        }
        tmp_distance -= fall_distance;
        tick_count += 1;
    }
}

pub fn fall_n_blocks_cost(n: i32) -> f64 {
    distance_to_ticks(n as f64)
}

/// `FALL_1_25_BLOCKS_COST - FALL_0_25_BLOCKS_COST`
pub fn jump_one_block_cost() -> f64 {
    distance_to_ticks(1.25) - distance_to_ticks(0.25)
}

/// Mirrors `GoalXZ.calculate`: mixture of pythagorean and manhattan distance.
pub fn goal_xz_heuristic(x_diff: f64, z_diff: f64, cost_heuristic: f64) -> f64 {
    let x = x_diff.abs();
    let z = z_diff.abs();
    let (straight, diagonal) = if x < z { (z - x, x) } else { (x - z, z) };
    (diagonal * std::f64::consts::SQRT_2 + straight) * cost_heuristic
}

/// Mirrors `GoalYLevel.calculate` (single-argument variant).
pub fn goal_y_heuristic(y_diff: i32) -> f64 {
    if y_diff > 0 {
        // need to descend
        fall_n_blocks_cost(2) / 2.0 * y_diff as f64
    } else if y_diff < 0 {
        // need to ascend
        (-y_diff) as f64 * jump_one_block_cost()
    } else {
        0.0
    }
}

/// Mirrors `GoalBlock.calculate`.
pub fn goal_block_heuristic(x_diff: i32, y_diff: i32, z_diff: i32, cost_heuristic: f64) -> f64 {
    goal_y_heuristic(y_diff) + goal_xz_heuristic(x_diff as f64, z_diff as f64, cost_heuristic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_costs_match_java() {
        assert!((WALK_ONE_BLOCK_COST - 20.0 / 4.317).abs() < 1e-9);
        assert!((SPRINT_ONE_BLOCK_COST - 20.0 / 5.612).abs() < 1e-9);
        assert!((SPRINT_MULTIPLIER - (20.0 / 5.612) / (20.0 / 4.317)).abs() < 1e-9);
        assert!(WALK_ONE_BLOCK_COST > 4.0 && WALK_ONE_BLOCK_COST < 5.0);
    }

    #[test]
    fn fall_costs_monotonic() {
        let mut prev = 0.0;
        for n in 1..12 {
            let c = fall_n_blocks_cost(n);
            assert!(c > prev, "fall cost must increase with distance");
            prev = c;
        }
    }

    #[test]
    fn jump_cost_positive() {
        assert!(jump_one_block_cost() > 0.0);
        assert!(jump_one_block_cost() < 10.0);
    }

    #[test]
    fn heuristics_are_admissible_for_flat_walk() {
        // walking 100 blocks straight on flat ground: heuristic must not overestimate
        let h = goal_xz_heuristic(100.0, 0.0, 3.563);
        let real = 100.0 * WALK_ONE_BLOCK_COST;
        assert!(h < real, "heuristic {} must be < {}", h, real);
    }
}
