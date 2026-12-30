# Changelog

## v1.1.0

[Change] This fork now targets Minecraft 26.1.2 exclusively — the default and only CI build; the mod declares `minecraft >=26.1` so it also loads on 26.1.x releases
[Change] The experimental native Rust A* engine is now fully buildable and unit-tested in CI (`cargo test` runs on every push; `libbaritone_pathfinder.so` attached to releases)
[Fix] Rust engine hardening: heap/node indexing, out-of-bounds-safe world access (no FFI crashes on region edges), null-pointer and negative-capacity checks on the C ABI, diagonal movement mirrors Java edging semantics, pillar/descend safety guards
[Fix] Full 26.1.2 render-layer port: overlay renderer uses the vanilla render-type API (paths, selections, goals, beacon beams render again), world-render hook retargeted to `LevelRenderer.renderLevel`, `passEvents` input redirect retargeted to the `Minecraft.screen` field
[Fix] 26.1.2 API drift across the codebase: `EnderMan` spelling, `swing(InteractionHand)`, `LevelRenderer.setBlocksDirty`, `Util.getPlatform().openUri`, `Minecraft.setScreen`, explicit dyed-shulker-box/bed block lists, `BonemealableBlock` signatures, `EntityType.FIREWORK_ROCKET`, chunk packet `getX()/getZ()`
[Fix] CI: Rust test step no longer swallows failures through a pipe

## v1.0.0

[Add] Soft lava proximity penalty — paths keep a safe distance from lava shores instead of hugging them (`lavaProximityPenalty`, `lavaProximityRadius`)
[Add] Exposed-ore preference when mining — Baritone walks up to ores it can see instead of digging blind tunnels (`minePreferExposedOres`, `mineExposedOrePenalty`)
[Add] Human-like randomized break pacing between mined blocks (`humanBreakPacing`)
[Add] Support for building and running against Minecraft 26.1.2: `./gradlew build -Pminecraft_version=26.1.2`
[Add] Automated GitHub Releases with per-version artifacts when a `v*` tag is pushed
[Add] New build matrix in CI (26.3 stable + 26.1.2 experimental) with separate artifact uploads
[Change] A* tie-breaking: equal-cost nodes now expand deeper-first, dramatically reducing nodes considered on plateaus (flat plains, uniform caves)
[Change] Default Fabric Loader bumped to 0.20.1; mod now declares `minecraft >=26.1`
[Change] Documentation trimmed to Minecraft 1.20+ only; fork improvements documented in README
[Fix] 26.1.2 compatibility groundwork: chat logging, toasts, vanilla pack sources, world registry layer and registry lists are resolved across both versions
[Fix] Forge/NeoForge mod metadata: license link points to master, `minecraft` version range widened to `[26.1,)`
[Fix] Docs no longer reference legacy build steps (`setupDecompWorkspace`, old tweaker builds) or pre-1.20 releases
