/*
 * This file is part of Baritone.
 *
 * Baritone is free software: you can redistribute it and/or modify
 * it under the terms of the GNU Lesser General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * Baritone is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public License
 * along with Baritone.  If not, see <https://www.gnu.org/licenses/>.
 */

package baritone.pathing.calc;

import baritone.Baritone;
import baritone.api.pathing.calc.IPath;
import baritone.api.pathing.goals.Goal;
import baritone.api.pathing.goals.GoalBlock;
import baritone.api.pathing.goals.GoalXZ;
import baritone.api.utils.BetterBlockPos;
import baritone.pathing.movement.CalculationContext;
import baritone.pathing.movement.RustBridge;

import java.util.Optional;

/**
 * Experimental pathfinder that runs the A* search inside the native Rust engine
 * (see {@code native/} in the repo root) over a packed world snapshot.
 *
 * <p>The snapshot covers a cuboid region around the start; if the goal is outside
 * the region the engine returns a partial path, which Baritone's regular segment
 * splicing continues from. Every movement is re-validated by the Java executor at
 * execution time, and any assembly failure falls back to the regular Java engine.
 *
 * <p>Only enabled when {@code useRustPathfinder} is on, the native library is
 * loaded via {@code rustPathfinderLibPath}, and the goal is a supported type
 * ({@link GoalBlock} / {@link GoalXZ}) farther than
 * {@code rustPathfinderMinDistance} blocks away.
 */
public final class RustPathFinder extends AbstractNodeCostSearch {

    private final CalculationContext context;

    private RustPathFinder(BetterBlockPos realStart, int startX, int startY, int startZ, Goal goal, CalculationContext context) {
        super(realStart, startX, startY, startZ, goal, context);
        this.context = context;
    }

    /**
     * Returns whether the Rust engine should handle this search, or null to use the Java engine.
     */
    public static RustPathFinder tryCreate(BetterBlockPos realStart, int startX, int startY, int startZ, Goal goal,
                                           CalculationContext context, IPath previous) {
        if (!Baritone.settings().useRustPathfinder.value) {
            return null;
        }
        if (previous != null) {
            // segment splicing keeps the Java engine so backtrack favoring stays consistent
            return null;
        }
        boolean supportedGoal = goal instanceof GoalBlock || goal instanceof GoalXZ;
        if (!supportedGoal) {
            return null;
        }
        if (!RustBridge.isAvailable()) {
            return null;
        }
        int goalType = goal instanceof GoalXZ ? 1 : 0;
        int goalX = goalX(goal, goalType);
        int goalY = goalY(goal, goalType);
        int goalZ = goalZ(goal, goalType);
        double distSq = distSq(startX, startY, startZ, goalX, goalY, goalZ, goalType);
        if (distSq < Baritone.settings().rustPathfinderMinDistance.value * (double) Baritone.settings().rustPathfinderMinDistance.value) {
            return null;
        }
        return new RustPathFinder(realStart, startX, startY, startZ, goal, context);
    }

    private static int goalX(Goal goal, int goalType) {
        if (goal instanceof GoalXZ) {
            return ((GoalXZ) goal).getX();
        }
        return ((GoalBlock) goal).x;
    }

    private static int goalY(Goal goal, int goalType) {
        if (goal instanceof GoalBlock) {
            return ((GoalBlock) goal).y;
        }
        return 0; // XZ: y irrelevant to the engine's heuristic
    }

    private static int goalZ(Goal goal, int goalType) {
        if (goal instanceof GoalXZ) {
            return ((GoalXZ) goal).getZ();
        }
        return ((GoalBlock) goal).z;
    }

    private static double distSq(int x, int y, int z, int gx, int gy, int gz, int goalType) {
        int dx = x - gx;
        int dz = z - gz;
        if (goalType == 1) {
            return (double) dx * dx + (double) dz * dz;
        }
        int dy = y - gy;
        return (double) dx * dx + (double) dy * dy + (double) dz * dz;
    }

    @Override
    protected Optional<IPath> calculate0(long primaryTimeout, long failureTimeout) {
        int goalType = goal instanceof GoalXZ ? 1 : 0;
        int gx = goalX(goal, goalType);
        int gy = goalY(goal, goalType);
        int gz = goalZ(goal, goalType);

        int radius = Baritone.settings().rustSnapshotRadius.value;
        int yWindow = 80;
        int dimensionMinY = context.world.dimensionType().minY();
        int dimensionMaxY = context.world.dimensionType().minY() + context.world.dimensionType().height();
        int minY = Math.max(dimensionMinY, startY - yWindow);
        int maxY = Math.min(dimensionMaxY, startY + yWindow);
        int minX = startX - radius;
        int minZ = startZ - radius;
        int sizeX = radius * 2 + 1;
        int sizeZ = radius * 2 + 1;
        int sizeY = maxY - minY;

        if (sizeX <= 0 || sizeY <= 0 || sizeZ <= 0 || (long) sizeX * sizeY * sizeZ > (1L << 28)) {
            return Optional.empty(); // region too large: fall back
        }

        long startMs = System.currentTimeMillis();
        RustBridge.Snapshot snapshot;
        try {
            snapshot = RustBridge.buildSnapshot(context, minX, minY, minZ, sizeX, sizeY, sizeZ);
        } catch (Throwable t) {
            logDebug("Rust snapshot build failed: " + t);
            return Optional.empty();
        }
        long snapshotMs = System.currentTimeMillis() - startMs;

        long budget = Math.max(1, Math.min(primaryTimeout, failureTimeout) - snapshotMs);
        RustBridge.Result result = RustBridge.findPath(snapshot, context, startX, startY, startZ, gx, gy, gz, goalType, budget);
        if (result == null || result.positions.length < 2) {
            logDebug("Rust pathfinder returned no usable path (" + (System.currentTimeMillis() - startMs) + "ms)");
            return Optional.empty();
        }

        // Build the node chain; reuse getNodeAtPosition so the map also serves rendering.
        PathNode prevNode = null;
        PathNode lastNode = null;
        for (int i = 0; i < result.positions.length; i++) {
            int[] pos = result.positions[i];
            PathNode node = getNodeAtPosition(pos[0], pos[1], pos[2], BetterBlockPos.longHash(pos[0], pos[1], pos[2]));
            node.cost = i == 0 ? 0 : result.costs[i];
            node.combinedCost = node.cost + node.estimatedCostToGoal;
            node.previous = prevNode;
            prevNode = node;
            lastNode = node;
        }
        startNode = getNodeAtPosition(startX, startY, startZ, BetterBlockPos.longHash(startX, startY, startZ));
        mostRecentConsidered = lastNode;
        for (int i = 0; i < bestSoFar.length; i++) {
            bestSoFar[i] = lastNode;
        }

        logDebug("Rust pathfinder: " + result.positions.length + " positions, cost " + result.cost
                + ", snapshot " + snapshotMs + "ms, total " + (System.currentTimeMillis() - startMs) + "ms");

        return Optional.of(new Path(realStart, startNode, lastNode, result.positions.length, goal, context));
    }
}
