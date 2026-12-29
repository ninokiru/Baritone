//! A* over the packed snapshot. Mirrors the Java engine's important behaviors:
//! binary-min-heap open set, equal-cost tie-breaking that prefers deeper nodes
//! (higher g), minimum-improvement repropagation, and periodic timeout checks.

use std::collections::HashMap;

use crate::costs::*;
use crate::moves::{ascend, descend, diagonal, pillar, traverse, MoveParams};
use crate::world::World;

const MIN_IMPROVEMENT: f64 = 0.01;

#[derive(Clone, Copy)]
struct Node {
    x: i32,
    y: i32,
    z: i32,
    g: f64, // cost from start
    f: f64, // g + h
    prev: u32,
    heap_pos: i32,
}

pub struct BinaryHeap {
    items: Vec<u32>, // node indices
}

impl BinaryHeap {
    fn new() -> Self {
        BinaryHeap { items: Vec::new() }
    }

    fn len(&self) -> usize {
        self.items.len()
    }

    fn cheaper(a: &Node, b: &Node) -> bool {
        if a.f != b.f {
            a.f < b.f
        } else {
            a.g > b.g // tie-break: deeper node first, same as the Java engine
        }
    }

    fn sift_up(&mut self, pos: &mut Vec<Node>, mut index: usize) {
        let node_idx = self.items[index];
        while index > 0 {
            let parent = (index - 1) / 2;
            let parent_idx = self.items[parent];
            if Self::cheaper(&pos[node_idx], &pos[parent_idx]) {
                self.items[index] = parent_idx;
                self.items[parent] = node_idx;
                pos[node_idx].heap_pos = index as i32;
                pos[parent_idx].heap_pos = parent as i32;
                index = parent;
            } else {
                break;
            }
        }
    }

    fn insert(&mut self, pos: &mut Vec<Node>, node_idx: u32) {
        self.items.push(node_idx);
        let index = self.items.len() - 1;
        pos[node_idx].heap_pos = index as i32;
        self.sift_up(pos, index);
    }

    fn remove_lowest(&mut self, pos: &mut Vec<Node>) -> u32 {
        let result = self.items[0];
        pos[result].heap_pos = -1;
        let last = self.items.pop().unwrap();
        if !self.items.is_empty() {
            self.items[0] = last;
            pos[last].heap_pos = 0;
            // sift down
            let n = self.items.len();
            let mut index = 0usize;
            loop {
                let left = 2 * index + 1;
                let right = 2 * index + 2;
                let mut smallest = index;
                if left < n && Self::cheaper(&pos[self.items[left]], &pos[self.items[smallest]]) {
                    smallest = left;
                }
                if right < n && Self::cheaper(&pos[self.items[right]], &pos[self.items[smallest]]) {
                    smallest = right;
                }
                if smallest == index {
                    break;
                }
                self.items.swap(index, smallest);
                pos[self.items[index]].heap_pos = index as i32;
                pos[self.items[smallest]].heap_pos = smallest as i32;
                index = smallest;
            }
        }
        result
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum GoalType {
    Block = 0,
    XZ = 1,
    YLevel = 2,
}

pub struct Goal {
    pub kind: GoalType,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub cost_heuristic: f64,
}

impl Goal {
    fn heuristic(&self, x: i32, y: i32, z: i32) -> f64 {
        match self.kind {
            GoalType::Block => {
                goal_block_heuristic(x - self.x, y - self.y, z - self.z, self.cost_heuristic)
            }
            GoalType::XZ => goal_xz_heuristic((x - self.x) as f64, (z - self.z) as f64, self.cost_heuristic),
            GoalType::YLevel => goal_y_heuristic(y - self.y),
        }
    }

    fn in_goal(&self, x: i32, y: i32, z: i32) -> bool {
        match self.kind {
            GoalType::Block => x == self.x && y == self.y && z == self.z,
            GoalType::XZ => x == self.x && z == self.z,
            GoalType::YLevel => y == self.y,
        }
    }
}

pub struct SearchResult {
    /// Positions from start to best node (inclusive), None when no path at all
    pub positions: Option<Vec<[i32; 3]>>,
    /// Cumulative g cost of each returned position (same length)
    pub costs: Vec<f64>,
    pub nodes_expanded: u64,
}

/// Sanity clamp so a corrupt snapshot can't loop or explode memory.
const MAX_NODES: u64 = 8_000_000;

pub fn find_path(
    world: &World,
    start: [i32; 3],
    goal: &Goal,
    params: &MoveParams,
    timeout_ms: f64,
) -> SearchResult {
    let mut nodes: Vec<Node> = Vec::new();
    let mut by_pos: HashMap<i64, u32> = HashMap::new();
    let mut heap = BinaryHeap::new();

    let hash = |x: i32, y: i32, z: i32| -> i64 {
        ((x as i64 & 0x3FF_FFFF) << 38) | ((z as i64 & 0x3FF_FFFF) << 12) | (y as i64 & 0xFFF)
    };

    let h0 = goal.heuristic(start[0], start[1], start[2]);
    nodes.push(Node { x: start[0], y: start[1], z: start[2], g: 0.0, f: h0, prev: u32::MAX, heap_pos: -1 });
    by_pos.insert(hash(start[0], start[1], start[2]), 0);
    heap.insert(&mut nodes, 0);

    let start_time = std::time::Instant::now();
    let mut nodes_expanded: u64 = 0;
    // best node at least MIN_DIST from start, by lowest (h + g / coefficient),
    // mirroring Java's incremental cost backoff for partial paths
    let coefficients = [1.5f64, 2.0, 2.5, 3.0, 4.0, 5.0, 10.0];
    let mut best_by_coef: [Option<u32>; 7] = [None; 7];
    let mut best_metric: [f64; 7] = [f64::INFINITY; 7];
    let start2 = |n: &Node| -> f64 {
        let dx = (n.x - start[0]) as f64;
        let dy = (n.y - start[1]) as f64;
        let dz = (n.z - start[2]) as f64;
        dx * dx + dy * dy + dz * dz
    };

    let mut most_recent = 0u32;
    let mut reached_goal: Option<u32> = None;

    while heap.len() > 0 {
        if nodes_expanded & 63 == 0 {
            if start_time.elapsed().as_secs_f64() * 1000.0 >= timeout_ms {
                break; // timeout: return best partial
            }
        }
        if nodes_expanded >= MAX_NODES {
            break;
        }
        let current = heap.remove_lowest(&mut nodes);
        nodes_expanded += 1;
        most_recent = current;
        let _ = most_recent;

        let (cx, cy, cz) = (nodes[current].x, nodes[current].y, nodes[current].z);
        if goal.in_goal(cx, cy, cz) {
            reached_goal = Some(current);
            break;
        }

        // incremental cost backoff bookkeeping
        for (i, coef) in coefficients.iter().enumerate() {
            let metric = nodes[current].f - nodes[current].g + nodes[current].g / coef;
            if metric < best_metric[i] {
                best_metric[i] = metric;
                best_by_coef[i] = Some(current);
            }
        }

        // generate neighbors: the movement set mirrored from Moves
        let offsets: [(i32, i32, u8); 17] = [
            // (dx, dz, kind) kind: 0=traverse,1=ascend,2=descend,3=diagonal
            (1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0),
            (1, 1, 3), (1, -1, 3), (-1, 1, 3), (-1, -1, 3),
            (1, 0, 1), (-1, 0, 1), (0, 1, 1), (0, -1, 1),
            (1, 0, 2), (-1, 0, 2), (0, 1, 2), (0, -1, 2),
            (0, 0, 4), // pillar
        ];
        for &(dx, dz, kind) in &offsets {
            let cost = match kind {
                0 => traverse(world, cx, cy, cz, dx, dz, params),
                1 => ascend(world, cx, cy, cz, dx, dz, params),
                2 => descend(world, cx, cy, cz, dx, dz, params),
                3 => diagonal(world, cx, cy, cz, dx, dz, params),
                4 => pillar(world, cx, cy, cz, params),
                _ => COST_INF,
            };
            if cost >= COST_INF {
                continue;
            }
            let (nx, ny, nz) = match kind {
                0 | 3 => (cx + dx, cy, cz + dz),
                1 => (cx + dx, cy + 1, cz + dz),
                2 => (cx + dx, cy - fall_depth(world, cx, cy, cz, dx, dz, params), cz + dz),
                4 => (cx, cy + 1, cz),
                _ => unreachable!(),
            };
            if !world.contains(nx, ny, nz) {
                continue;
            }
            let h = hash(nx, ny, nz);
            let tentative = nodes[current].g + cost;
            let entry = by_pos.get(&h).copied();
            let nidx = match entry {
                Some(idx) => {
                    if nodes[idx].g - tentative > MIN_IMPROVEMENT {
                        nodes[idx].g = tentative;
                        nodes[idx].f = tentative + goal.heuristic(nx, ny, nz);
                        nodes[idx].prev = current;
                        if nodes[idx].heap_pos >= 0 {
                            // still in open set: restore heap order
                            let hp = nodes[idx].heap_pos as usize;
                            heap.sift_up(&mut nodes, hp);
                        } else {
                            heap.insert(&mut nodes, idx);
                        }
                    }
                    idx
                }
                None => {
                    let idx = nodes.len() as u32;
                    nodes.push(Node {
                        x: nx,
                        y: ny,
                        z: nz,
                        g: tentative,
                        f: tentative + goal.heuristic(nx, ny, nz),
                        prev: current,
                        heap_pos: -1,
                    });
                    by_pos.insert(h, idx);
                    heap.insert(&mut nodes, idx);
                    idx
                }
            };
        }
    }

    // pick the result node: goal hit, else best by backoff coefficients (needs MIN_DIST from start)
    let min_dist_sq = 25.0;
    let mut result_node: Option<u32> = reached_goal;
    if result_node.is_none() {
        for &cand in best_by_coef.iter() {
            if let Some(idx) = cand {
                if start2(&nodes[idx]) > min_dist_sq {
                    result_node = Some(idx);
                    break;
                }
            }
        }
    }

    match result_node {
        None => SearchResult { positions: None, costs: Vec::new(), nodes_expanded },
        Some(mut idx) => {
            // walk back the chain
            let mut chain: Vec<u32> = Vec::new();
            while idx != u32::MAX {
                chain.push(idx);
                idx = nodes[idx].prev;
            }
            chain.reverse();
            let positions = chain
                .iter()
                .map(|&i| [nodes[i].x, nodes[i].y, nodes[i].z])
                .collect();
            let costs = chain.iter().map(|&i| nodes[i].g).collect();
            let _ = most_recent;
            SearchResult { positions: Some(positions), costs, nodes_expanded }
        }
    }
}

/// Re-run the fall logic to find the landing y for a descend move (used when the
/// neighbor node's y must be materialized). Returns the number of blocks fallen.
fn fall_depth(world: &World, x: i32, y: i32, z: i32, dx: i32, dz: i32, p: &MoveParams) -> i32 {
    let nx = x + dx;
    let nz = z + dz;
    let mut k: i32 = 1;
    while k <= p.max_fall {
        let cell = world.get_or_wall(nx, y - k, nz);
        match cell & crate::world::CLASS_MASK {
            crate::world::AIR => {
                let below = world.get_or_wall(nx, y - k - 1, nz);
                if below & crate::world::CLASS_MASK == crate::world::SOLID
                    || below & crate::world::CLASS_MASK == crate::world::WATER
                {
                    return k;
                }
                k += 1;
            }
            crate::world::WATER => return k,
            _ => return i32::MAX, // invalid: caller will see INF cost anyway
        }
    }
    i32::MAX
}
