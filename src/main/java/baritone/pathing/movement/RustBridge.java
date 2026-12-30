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

package baritone.pathing.movement;

import baritone.Baritone;
import baritone.utils.BlockStateInterface;
import baritone.utils.ToolSet;
import baritone.utils.pathing.BetterWorldBorder;
import net.minecraft.world.level.block.BaseFireBlock;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;

import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemoryLayout;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.SymbolLookup;
import java.lang.foreign.ValueLayout;
import java.lang.invoke.MethodHandle;
import java.nio.file.Files;
import java.nio.file.Path;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Bridge to the experimental Rust pathfinding engine ({@code native/} in the repo root).
 *
 * The engine follows the same batching model as the existing nether-pathfinder
 * integration: Java builds a packed world snapshot once, calls into the native
 * library once, and receives a full path. There is no per-node or per-movement
 * traffic across the boundary.
 *
 * The snapshot is one byte per block:
 *  - low 2 bits: {@link #CLASS_AIR} / {@link #CLASS_SOLID} / {@link #CLASS_WATER} / {@link #CLASS_DANGER}
 *  - bit 2: climbable flag (ladder / vine columns)
 *  - high 5 bits: block break duration in ticks (0 = unbreakable), only meaningful for SOLID
 *
 * Everything about the engine is conservative: unsupported goals, missing native
 * library, oversized regions and assembly failures all fall back to the Java A* engine.
 */
public final class RustBridge {

    public static final int CLASS_AIR = 0;
    public static final int CLASS_SOLID = 1;
    public static final int CLASS_WATER = 2;
    public static final int CLASS_DANGER = 3;
    private static final int CLIMB_FLAG = 0b100;

    private static final Linker LINKER = Linker.nativeLinker();

    /**
     * Must match BtParams in native/src/lib.rs: six f64, then nineteen i32.
     */
    private static final MemoryLayout PARAM_LAYOUT = MemoryLayout.structLayout(
            ValueLayout.JAVA_DOUBLE.withName("timeout_ms"),
            ValueLayout.JAVA_DOUBLE.withName("place_cost"),
            ValueLayout.JAVA_DOUBLE.withName("break_additional"),
            ValueLayout.JAVA_DOUBLE.withName("jump_penalty"),
            ValueLayout.JAVA_DOUBLE.withName("lava_penalty"),
            ValueLayout.JAVA_DOUBLE.withName("cost_heuristic"),
            ValueLayout.JAVA_INT.withName("start_x"),
            ValueLayout.JAVA_INT.withName("start_y"),
            ValueLayout.JAVA_INT.withName("start_z"),
            ValueLayout.JAVA_INT.withName("goal_x"),
            ValueLayout.JAVA_INT.withName("goal_y"),
            ValueLayout.JAVA_INT.withName("goal_z"),
            ValueLayout.JAVA_INT.withName("goal_type"),
            ValueLayout.JAVA_INT.withName("size_x"),
            ValueLayout.JAVA_INT.withName("size_y"),
            ValueLayout.JAVA_INT.withName("size_z"),
            ValueLayout.JAVA_INT.withName("min_x"),
            ValueLayout.JAVA_INT.withName("min_y"),
            ValueLayout.JAVA_INT.withName("min_z"),
            ValueLayout.JAVA_INT.withName("allow_place"),
            ValueLayout.JAVA_INT.withName("allow_break"),
            ValueLayout.JAVA_INT.withName("can_sprint"),
            ValueLayout.JAVA_INT.withName("assume_walk_on_lava"),
            ValueLayout.JAVA_INT.withName("max_fall"),
            ValueLayout.JAVA_INT.withName("lava_radius"),
            ValueLayout.JAVA_INT.withName("allow_diagonal_ascend"),
            ValueLayout.JAVA_INT.withName("allow_diagonal_descend"),
            ValueLayout.JAVA_INT.withName("allow_parkour"),
            ValueLayout.JAVA_INT.withName("allow_parkour_ascend"),
            ValueLayout.JAVA_INT.withName("goal_radius")
    );

    private static final Logger LOGGER = LoggerFactory.getLogger("Baritone");

    private static volatile boolean loadAttempted;
    private static volatile MethodHandle findPathHandle;

    private RustBridge() {}

    public static synchronized boolean isAvailable() {
        if (!loadAttempted) {
            loadAttempted = true;
            String configured = Baritone.settings().rustPathfinderLibPath.value;
            if (configured != null && !configured.isEmpty()) {
                tryLoadFromDisk(configured);
            }
            if (findPathHandle == null) {
                tryLoadEmbedded();
            }
        }
        return findPathHandle != null;
    }

    private static void bindLoadedLibrary() {
        findPathHandle = LINKER.downcallHandle(
                SymbolLookup.loaderLookup().find("baritone_find_path").orElseThrow(),
                FunctionDescriptor.of(
                        ValueLayout.JAVA_INT,
                        ValueLayout.ADDRESS, // world
                        ValueLayout.ADDRESS, // params
                        ValueLayout.ADDRESS, // out positions
                        ValueLayout.JAVA_INT, // capacity
                        ValueLayout.ADDRESS, // out cost
                        ValueLayout.ADDRESS  // out costs
                )
        );
    }

    private static void tryLoadFromDisk(String libPath) {
        try {
            Path path = Path.of(libPath);
            if (!Files.exists(path)) {
                LOGGER.warn("Rust pathfinder library not found at {}", libPath);
                return;
            }
            System.load(path.toAbsolutePath().toString());
            bindLoadedLibrary();
            LOGGER.info("Rust pathfinder engine loaded from {}", libPath);
        } catch (Throwable t) {
            LOGGER.warn("Failed to load the Rust pathfinder engine from {}", libPath, t);
            findPathHandle = null;
        }
    }

    /**
     * Loads the native library bundled inside the mod jar (built by CI and copied into
     * {@code assets/baritone/natives/<os>-<arch>/} by the fabric build). Currently only a
     * Linux amd64 build is produced by CI; on other platforms the engine stays disabled
     * unless a library path is configured manually.
     */
    private static void tryLoadEmbedded() {
        try {
            String resourceName = "/assets/baritone/natives/linux-amd64/libbaritone_pathfinder.so";
            try (java.io.InputStream in = RustBridge.class.getResourceAsStream(resourceName)) {
                if (in == null) {
                    LOGGER.debug("No embedded Rust pathfinder library found for this platform");
                    return;
                }
                Path temp = Files.createTempFile("baritone-pathfinder", ".so");
                temp.toFile().deleteOnExit();
                Files.copy(in, temp, java.nio.file.StandardCopyOption.REPLACE_EXISTING);
                System.load(temp.toAbsolutePath().toString());
                bindLoadedLibrary();
                LOGGER.info("Rust pathfinder engine loaded from bundled natives");
            }
        } catch (Throwable t) {
            LOGGER.warn("Failed to load the bundled Rust pathfinder engine", t);
            findPathHandle = null;
        }
    }

    public static final class Snapshot {
        public final byte[] data;
        public final int minX;
        public final int minY;
        public final int minZ;
        public final int sizeX;
        public final int sizeY;
        public final int sizeZ;

        Snapshot(byte[] data, int minX, int minY, int minZ, int sizeX, int sizeY, int sizeZ) {
            this.data = data;
            this.minX = minX;
            this.minY = minY;
            this.minZ = minZ;
            this.sizeX = sizeX;
            this.sizeY = sizeY;
            this.sizeZ = sizeZ;
        }
    }

    public static final class Result {
        public final int[][] positions; // [i] = {x, y, z}
        public final double[] costs; // cumulative cost from start, same length as positions
        public final double cost;

        Result(int[][] positions, double[] costs, double cost) {
            this.positions = positions;
            this.costs = costs;
            this.cost = cost;
        }
    }

    /**
     * Builds the packed snapshot for a cuboid region. Must be called from the path
     * calculation thread (BlockStateInterface is constructed for threaded use).
     */
    public static Snapshot buildSnapshot(CalculationContext ctx, int minX, int minY, int minZ, int sizeX, int sizeY, int sizeZ) {
        byte[] data = new byte[sizeX * sizeY * sizeZ];
        BlockStateInterface bsi = ctx.bsi;
        ToolSet toolSet = ctx.toolSet;
        int i = 0;
        for (int x = 0; x < sizeX; x++) {
            int wx = minX + x;
            for (int y = 0; y < sizeY; y++) {
                int wy = minY + y;
                for (int z = 0; z < sizeZ; z++) {
                    data[i++] = classify(ctx, bsi, toolSet, wx, wy, minZ + z);
                }
            }
        }
        return new Snapshot(data, minX, minY, minZ, sizeX, sizeY, sizeZ);
    }

    private static byte classify(CalculationContext ctx, BlockStateInterface bsi, ToolSet toolSet, int x, int y, int z) {
        BlockState state = bsi.get0(x, y, z);
        Block block = state.getBlock();
        if (block == Blocks.LAVA || block instanceof BaseFireBlock || block == Blocks.CACTUS
                || block == Blocks.SWEET_BERRY_BUSH || block == Blocks.COBWEB || block == Blocks.POWDER_SNOW) {
            return CLASS_DANGER;
        }
        if (block == Blocks.WATER) {
            return CLASS_WATER;
        }
        if (state.isAir()) {
            return CLASS_AIR;
        }
        if (MovementHelper.isClimbable(block)) {
            return (byte) (CLASS_AIR | CLIMB_FLAG); // ladders / vines: walk-through + climbable
        }
        if (MovementHelper.canWalkThrough(bsi, x, y, z, state)) {
            return CLASS_AIR; // plants, snow layers, fluids, etc: walk-through
        }
        if (MovementHelper.canWalkOn(bsi, x, y, z, state)) {
            double str = toolSet.getStrVsBlock(state);
            int ticks = str > 0 ? (int) Math.min(31, Math.ceil(1.0 / str)) : 0;
            return (byte) (CLASS_SOLID | (ticks << 3));
        }
        return CLASS_DANGER; // can't walk through, can't walk on: treat as hazardous wall
    }

    /**
     * Runs the native A* once over the snapshot. Returns null on failure (no path, timeout,
     * bad return code) — callers must fall back to the Java engine.
     */
    public static Result findPath(Snapshot snapshot, CalculationContext ctx, int startX, int startY, int startZ,
                                  int goalX, int goalY, int goalZ, int goalType, int goalRadius, long timeoutMS) {
        MethodHandle handle = findPathHandle;
        if (handle == null) {
            return null;
        }
        BetterWorldBorder border = ctx.worldBorder;
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment worldSeg = arena.allocate(ValueLayout.JAVA_BYTE, snapshot.data.length);
            MemorySegment.copy(snapshot.data, 0, worldSeg, ValueLayout.JAVA_BYTE, 0, snapshot.data.length);
            // one struct (plus slack for native-side padding): allocate(bytes, alignment)
            MemorySegment paramSeg = arena.allocate(128, PARAM_LAYOUT.byteAlignment());
            setDouble(paramSeg, "timeout_ms", timeoutMS);
            setDouble(paramSeg, "place_cost", Baritone.settings().blockPlacementPenalty.value);
            setDouble(paramSeg, "break_additional", Baritone.settings().blockBreakAdditionalPenalty.value);
            setDouble(paramSeg, "jump_penalty", Baritone.settings().jumpPenalty.value);
            setDouble(paramSeg, "lava_penalty", Baritone.settings().lavaProximityPenalty.value);
            setDouble(paramSeg, "cost_heuristic", Baritone.settings().costHeuristic.value);
            setInt(paramSeg, "start_x", startX);
            setInt(paramSeg, "start_y", startY);
            setInt(paramSeg, "start_z", startZ);
            setInt(paramSeg, "goal_x", goalX);
            setInt(paramSeg, "goal_y", goalY);
            setInt(paramSeg, "goal_z", goalZ);
            setInt(paramSeg, "goal_type", goalType);
            setInt(paramSeg, "size_x", snapshot.sizeX);
            setInt(paramSeg, "size_y", snapshot.sizeY);
            setInt(paramSeg, "size_z", snapshot.sizeZ);
            setInt(paramSeg, "min_x", snapshot.minX);
            setInt(paramSeg, "min_y", snapshot.minY);
            setInt(paramSeg, "min_z", snapshot.minZ);
            setInt(paramSeg, "allow_place", ctx.hasThrowaway ? 1 : 0);
            setInt(paramSeg, "allow_break", ctx.allowBreak ? 1 : 0);
            setInt(paramSeg, "can_sprint", ctx.canSprint ? 1 : 0);
            setInt(paramSeg, "assume_walk_on_lava", Baritone.settings().assumeWalkOnLava.value ? 1 : 0);
            setInt(paramSeg, "max_fall", Baritone.settings().maxFallHeightNoWater.value);
            setInt(paramSeg, "lava_radius", Baritone.settings().lavaProximityRadius.value);
            setInt(paramSeg, "allow_diagonal_ascend", Baritone.settings().allowDiagonalAscend.value ? 1 : 0);
            setInt(paramSeg, "allow_diagonal_descend", Baritone.settings().allowDiagonalDescend.value ? 1 : 0);
            setInt(paramSeg, "allow_parkour", Baritone.settings().allowParkour.value ? 1 : 0);
            setInt(paramSeg, "allow_parkour_ascend", Baritone.settings().allowParkourAscend.value ? 1 : 0);
            setInt(paramSeg, "goal_radius", goalRadius);

            // generous reusable output: 1M positions (12 MB off-heap, confined to this call)
            int capacity = 1_000_000;
            MemorySegment outSeg = arena.allocate(ValueLayout.JAVA_INT, (long) capacity * 3);
            MemorySegment costSeg = arena.allocate(ValueLayout.JAVA_DOUBLE);
            MemorySegment costsSeg = arena.allocate(ValueLayout.JAVA_DOUBLE, capacity);

            int ret = (int) handle.invoke(worldSeg, paramSeg, outSeg, capacity, costSeg, costsSeg);
            if (ret <= 0) {
                return null;
            }
            int[][] positions = new int[ret][];
            for (int i = 0; i < ret; i++) {
                positions[i] = new int[]{
                        outSeg.getAtIndex(ValueLayout.JAVA_INT, i * 3L),
                        outSeg.getAtIndex(ValueLayout.JAVA_INT, i * 3L + 1),
                        outSeg.getAtIndex(ValueLayout.JAVA_INT, i * 3L + 2)
                };
            }
            double[] costs = new double[ret];
            for (int i = 0; i < ret; i++) {
                costs[i] = costsSeg.getAtIndex(ValueLayout.JAVA_DOUBLE, i);
            }
            double cost = costSeg.get(ValueLayout.JAVA_DOUBLE, 0);
            // sanity: path must stay inside the world border
            for (int[] pos : positions) {
                if (!border.canPlaceAt(pos[0], pos[2])) {
                    return null;
                }
            }
            return new Result(positions, costs, cost);
        } catch (Throwable t) {
            LOGGER.warn("Rust pathfinder call failed, falling back to the Java engine", t);
            return null;
        }
    }

    private static void setDouble(MemorySegment seg, String field, double value) {
        seg.set(ValueLayout.JAVA_DOUBLE, PARAM_LAYOUT.byteOffset(MemoryLayout.PathElement.groupElement(field)), value);
    }

    private static void setInt(MemorySegment seg, String field, int value) {
        seg.set(ValueLayout.JAVA_INT, PARAM_LAYOUT.byteOffset(MemoryLayout.PathElement.groupElement(field)), value);
    }

}
