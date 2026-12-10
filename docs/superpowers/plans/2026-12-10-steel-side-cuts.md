# Steel Side Cuts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Mild steel is a material of Cut Out Part: a steel part is cut in narrow side passes only, from a plasma blank or a block, as a holes program and an outside program.

**Architecture:** A planner of its own, `router/steel.rs`, describes the stock (as regions and as a height map), clears it with upstream's `adaptive::adaptive_in`, finishes the walls with `leads::contour_with`, and measures every path with `engagement::engagement` before it returns. The saved part, `cam.cut_out` and the dialog carry the stock; the engine writes one file a program.

**Tech Stack:** Rust (crates `solidcraft-cam`, `solidcraft-doc`, `solidcraft-engine`, `solidcraft-ui-egui`), egui, GitHub Actions for running tests.

**Spec:** `docs/superpowers/specs/2026-11-12-router-cam-design.md`, section "Steel side cuts (2026-12-10)". This plan covers its order of work 1 and 2 (the trial and one-sided steel). The flip is a plan of its own once this is installed.

## Global Constraints

- Repo `AGENTS.md`: no unwrap/expect/panic/unsafe outside tests, hostile input is a `Result`, everything is a command, `mod` lines and locale keys sorted, clippy `-D warnings`, a design-format change is one new file in `crates/doc/src/format/pending/`, UI strings in `assets/locales/pending/router-cam.json` for en, ar, he, ja, vi, zh.
- The CAM crate's tests run in the cloud workspace with the kernel crate alone unoptimised (`cargo test -p solidcraft-cam --lib -j 1 --config 'profile.dev.package.solidcore.opt-level=0' router`, found during Task 1); the design, engine and app crates are type-checked there when memory allows, and their tests run on GitHub: branch `router-steel-wip` and the workflow "Router planner quick" for the CAM crate; `router-layer-050` for the four crates' tests and the Windows build. Never push to `router-layer-050` while a build Mark waits on is running.
- Steel cutter: flat end mill, 2 mm ≤ diameter, edge speed at the spindle's slowest ≤ 185 m/min (4.9 mm at 12,000 rpm). Pass width 7% of the diameter. Level depth 0.5 / 1 / 1 diameter (careful / standard / bold). Chip 0.010 / 0.012 / 0.015 mm up to 3.5 mm. Clearing planned for 40° (then 38°, 42°), stopped above 46° measured; lap stopped above 70°. Finishing skin 0.1 mm. Stock margin 1 mm, starting room 1 mm more. Inside corners at 1.5 cutter radii. As Task 1's trial settled them (the spec's "What the trial settled").
- Files: `-1-holes` and `-2-outside` before the extension; a part without openings writes the one file with no tag.
- Modified builds are Mark's own: nothing is published as a release, nothing is pushed upstream.

## Review Focus

- Stock that is not where the plan thinks: a blank up to 1 mm larger or misplaced must only make air cuts shorter, never a plunge into steel or a wider first bite than the limit.
- An opening whose hole is missing or too small: left alone and said, never entered with a helix.
- A neck or notch narrower than the cutter can turn in: the plan stops and names the place; nothing partly cut is written.
- Hostile numbers (NaN, negative allowance, a block smaller than the part, a 0 mm drill, 2000 openings): errors, no panic, no hours of planning.
- Steel reaching a planner that slots (the plate planner, Carve Solid, a slot recipe, threads): refused with the reason.

---

### Task 1: Quick workflow and the trial

**Files:** Create `.github/workflows/router-planner-quick.yml` (push to `router-steel-wip` and `workflow_dispatch`; steps: checkout, toolchain 1.99.1, `cargo test -p solidcraft-cam --lib router -- --nocapture`, `cargo clippy -p solidcraft-cam -- -D warnings`); test `crates/cam/src/router_tests.rs`.

- [ ] Write `steel_trial_prints_what_the_clearing_does` (kept, `#[ignore]`d once read): the 60 x 40 plate with a 10 mm hole at (30, 20), 6 mm thick, a 3 mm 4-flute cutter with 9 mm of flute; as a 2 mm blank and as an 80 x 60 block with a 6 mm drilled hole. For each: build the stock as in Task 3, run `adaptive_in` at 0.21 mm load, 40° limit, 0.1 mm to leave, 3 mm levels, then the finishing laps; print cut length, moves, levels, helices, lifts, `left_area`, `corner_area`, warnings, planning seconds, and `engagement` of clearing and of finishing (max, mean, worst place).
- [ ] Push, read the run. Settle the seven numbers and whether the finishing lap needs its own limit. Write the result into the spec's "Left to the builder" paragraph as what was measured. Commit.

### Task 2: Steel as a material

**Files:** Modify `crates/cam/src/router/feeds.rs`, `crates/cam/src/router/auto.rs`, `crates/cam/src/router/solid.rs`; test `crates/cam/src/router_tests.rs`.

**Interfaces (produces):** `Material::Steel` (serde `steel`); `Material::side_cuts_only(self) -> bool` (true for steel); `feeds::SIDE_WIDTH`, `SIDE_DEPTH`, `SIDE_TOP_SPEED`; `recipe` returns `Err(invalid(..))` for steel with `CutKind::Slot`, `Pocket` or `Bore`, and for steel follows the whole chip thinning (so a finishing recipe 0.1 mm wide keeps the thinnest chip: 1340 mm/min for a 3 mm four-flute cutter).

- [ ] Tests first: steel data (110 m/min, 1800 N/mm², bands (3.5: 0.010/0.012/0.015), (5: 0.010/0.015/0.018), (7: 0.012/0.018/0.022), (∞: 0.015/0.022/0.028), every flute 1.0, thinnest 0.010, ramp 0.3); a 3 mm 4-flute adaptive recipe at width 0.21 and depth 3 gives 12,000 rpm and 1130 mm/min; slot, pocket and bore recipes are errors that say "side"; the caution names air blast and drips; `real_chip_feed(Steel, 3.0, 4, 0.1, 12000.0, ..)` is 1340; `plan_part` and `plan_solid` with steel return one error issue and no operations; serde reads `"steel"`.
- [ ] Implement; type-check; push to `router-steel-wip`; read the run; commit.

### Task 3: The steel planner

**Files:** Create `crates/cam/src/router/steel.rs`; modify `crates/cam/src/router.rs` (`pub mod steel;`, sorted); test `crates/cam/src/router_tests.rs`.

**Interfaces (produces):**
- `steel::Stock` (serde `tag = "kind"`, snake_case): `Blank { allowance: f64 }`, `Block { size: [f64; 2] }`.
- `steel::SteelCut { thickness, tier, stock, drilled: Option<f64>, break_through, clearance, retract, top, coolant }` with `SteelCut::new(thickness: f64, stock: Stock)` (0.2 through, 5 clearance, 0.5 retract, top 0, coolant off, standard).
- `steel::SteelPlan { holes: Vec<Operation>, outside: Vec<Operation>, issues: Vec<Issue>, stock_box: Option<[Vec2; 2]> }`.
- `steel::plan_steel(regions: &[Region2], tool: &Tool, cut: &SteelCut, machine: &MachineProfile) -> Result<SteelPlan>`.
- Operation names: `Opening N clear`, `Opening N finish`, `Outside clear`, `Outside finish` (with `Part K` in front for several parts, as `auto` names them).

**How (what the signature does not say):** the stock is a set of regions: the part grown by allowance + 1 mm (`offset_regions` with a negative distance; its openings shrink with it), or the block grown by 1 mm with a disc of the drilled diameter less 2 mm cut at each round opening's centre. An opening is startable when the cutter's disc, 1 mm clear, fits the air in it. The clearing's region is drawn round the stock (its box grown by two cutter diameters and 5 mm) with the part as its island, and for an opening is the opening itself; the stock goes in as `StockModel::heights` on a raster of the cutter's radius / 16, top inside the stock regions, below the cut outside. Refuse when `left_area` is above the crumb threshold or a helix was used. The finishing lap is `contour_with` at stock 0, one lap a level, `Lead` of a quarter turn (radius the smaller of half the cutter's radius and half the room), `Entry::Plunge`. Then `engagement` of each operation against `engagement::Material { regions: stock, top, within: None }`: above the limit, an error issue with the place.

- [ ] Tests first: the demo plate as a blank and as a block: four operations in the two lists, no helix, every cutting move at or below one diameter a level, measured engagement at most the limit, rpm 12,000 and the Task 2 feeds, the stock box told; a 6.6 mm opening in a blank is left alone with what to drill; the same with `drilled: Some(5.5)` is opened; a block without `drilled` leaves every opening and still cuts the outside; a 3.2 mm wide notch in the outline is an error naming a place; a 6 mm cutter is an error with its surface speed; a 6 mm plate and 5 mm of flute is an error; a block smaller than the part is an error; NaN and negative values in every field are errors; 2001 openings is `TooLarge`.
- [ ] Implement; type-check; push; read; commit.

### Task 4: Saved part and commands

**Files:** Modify `crates/doc/src/cam.rs`; create `crates/doc/src/format/pending/cam-part-steel.rs`; modify `crates/engine/src/cmd/cam.rs`.

**Interfaces (produces):** `CamOperation::Part` gains `stock: Option<CamPartStock>` (skipped when `None`); `CamPartStock { kind: CamStockKind (blank | block), allowance: Expr (default "2 mm"), size: Option<[Expr; 2]>, drilled: Option<Expr> }`. `cam.cut_out` and `cam.op.part` take `stock: {kind, allowance | size: [x, y], drilled}`; steel without `stock` is a blank of 2 mm; `stock` with another material, and steel with `pockets`, `threads` or `hold: tabs` given, are refused. The reply's own program is the openings' (or the only one); the outside's is `outside` (as `thread` is the thread mill's), and `stock` tells where the stock is to lie (`{kind, min, max, margin}`). `cam.post` of a steel part takes `stage: holes | outside`.

- [ ] Tests first (in the crates' own test modules): a part with a stock round-trips and an older part reads without one; `cam.cut_out` dry run of the demo plate in steel replies two programs tagged `-1-holes` and `-2-outside`; saving writes both files and neither when one fails its checks; a plate without openings writes one untagged file; the refusals above; `cam.post` without `stage` on a steel part says to give one.
- [ ] Implement; `scripts/test-format-pending.sh` on GitHub; push to `router-layer-050` only when Task 5 is in as well.

### Task 5: Dialog and strings

**Files:** Modify `crates/ui-egui/src/dialogs_cut_out.rs`, `assets/locales/pending/router-cam.json`.

- [ ] Tests first (dialog test module): choosing Mild steel shows Stock (Plasma blank / Block), "Left on every edge" or "Block size X, Y", "Holes drilled first", and hides hold-down, pockets and threads; Check lists both programs with their times and each opening's fate; Save writes the two files; the choices are remembered and sent as `stock`.
- [ ] Implement; strings for six languages, keys sorted; push to `router-layer-050`; read both runs.

### Task 6: Build, install, check

- [x] Download the Windows artifact, verify its digest, install beside the other builds, repoint the shortcut last. (Build 18, 2026-12-10.)
- [x] The demo plate in steel as a blank and a tab from a block write two files each (through `solidcraft-cli.exe`, and the tab in the window); all four through `gcode_check.py` and grblHAL's check mode in the simulator.
- [x] Spec: "Built and tested".
- [ ] Update the `router-materials-library` and `solidcraft-router-cam-fork` skills (offered to Mark). Tell Mark what is tested and what is not.
