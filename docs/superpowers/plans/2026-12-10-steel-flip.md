# Steel flip implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A steel part thicker than the cutter's flutes is cut half from each side, turned over on two pins, as five checked programs.

**Architecture:** The steel planner (`crates/cam/src/router/steel.rs`) plans one side to a given depth; with a flip it plans the part as drawn and the part mirrored left to right, each half the thickness and 0.5 mm deep, and a small program that bores two pin holes in the board. The commands and the dialog carry the programs as a list of stages, where they now carry two.

**Tech Stack:** Rust; the fork's CAM crate (`adaptive_in`, `engagement`, `pocket`, `contour`), `solidcraft-doc`, `solidcraft-engine`, `solidcraft-ui-egui`.

**Spec:** `docs/superpowers/specs/2026-11-12-router-cam-design.md`, section "Steel side cuts (2026-12-10)", the paragraph "Flip". The one-sided build is `docs/superpowers/plans/2026-12-10-steel-side-cuts.md`.

## Global Constraints

- No unwrap, expect, panic or unsafe outside tests; hostile values return `Result` or a plan with an error issue.
- Every cut in steel stays a side pass entered from open air or a hole already there; nothing of the one-sided planner's limits changes (40° planned, 46° and 70° measured, 1 mm margin, 1 mm starting room).
- Each side is cut `thickness / 2 + 0.5 mm` deep (`OVERLAP` 0.5).
- The part turns over left to right about the middle of its bounding box: `x' = x_low + x_high - x`, `y' = y`.
- Pin holes are bored 8 mm deep (`PIN_DEPTH`) in the board at the mirrored centres, with Z zero on the board.
- File tags, in the order run: `-0-pins`, `-1-holes`, `-2-outside`, `-3-holes-flipped`, `-4-outside-flipped`.
- Push to `router-steel-wip` freely; to `router-layer-050` only for a build, and never while a build Mark waits on is running.
- UI strings for en, ar, he, ja, vi, zh, keys sorted; one new pending format file.

## Review Focus

- A flip asked for a part the cutter reaches through: cut from one side, with a note; never five programs for nothing.
- Pins named at a place with no round opening, or at one the plan leaves alone: the plan stops and says which.
- A pin thicker than its hole stops the plan; a thinner one is warned of with the play.
- A pin as wide as the cutter or narrower: the board hole cannot be bored; the plan stops and says the smallest pin.
- Pins that would stand in the second side's cut: the plan says how far a pin may stand above the board.

---

### Task 1: The planner

**Files:**
- Modify: `crates/cam/src/router/steel.rs`
- Test: `crates/cam/src/router_tests.rs`

**Interfaces:**
- Produces:
  - `pub struct Flip { pub pins: Option<[Vec2; 2]>, pub pin_diameter: f64 }` (serde; `pins` by the openings' centres as drawn).
  - `SteelCut.flip: Option<Flip>` (`SteelCut::new` leaves it `None`).
  - `SteelPlan.pins: Vec<Operation>` (the board program: `Pin hole 1`, `Pin hole 2`).
  - `SteelPlan.flipped: Option<Flipped>`, `pub struct Flipped { pub holes: Vec<Operation>, pub outside: Vec<Operation> }` (names end `, flipped`).
  - `SteelPlan.pin_places: Option<[Vec2; 2]>` (where the pins stand in work coordinates: the mirrored centres).
  - `pub const OVERLAP: f64 = 0.5; pub const PIN_DEPTH: f64 = 8.0;`
  - `pub fn mirrored(regions: &[Region2], low: f64, high: f64) -> Vec<Region2>` (outlines counter-clockwise, openings clockwise, as given).

- [ ] **Step 1: Failing tests** in `router_tests.rs`:
  - `a_thick_steel_part_is_cut_half_from_each_side_on_two_pins`: 40 × 30 plate, two Ø10 holes at (10, 15) and (30, 15) and a Ø8 at (20, 8), 12 mm thick, 3 mm cutter (9 mm flutes), block 46 × 36 drilled 7, `flip` with 8 mm pins. Expects: no error; `holes`, `outside`, `flipped.holes`, `flipped.outside` each non-empty and every one's lowest Z `-6.5`; the flipped openings' passes lie round the mirrored centres (30, 15), (10, 15), (20, 8); `pins` is two operations bored at the mirrored centres of the two holes farthest apart, lowest Z `-8`, no deeper; `pin_places` those centres; a warning says the pins may stand at most 5 mm above the board, and one the 2 mm of play of an 8 mm pin in a Ø10 hole.
  - `a_steel_flip_is_offered_refused_or_not_needed_as_the_part_is`: without `flip` the 12 mm part stops with a message naming a flip; with `flip` a 3 mm part is cut from one side with a note and no pins; a part with one round opening stops ("two round openings"); pins named where no opening is stop; an 11 mm pin in a Ø10 hole stops; a 3 mm pin with the 3 mm cutter stops; a 30 mm part stops (deeper than the flutes from both sides).
  - `mirrored_outlines_keep_their_sense_and_their_arcs`: a region with an arc and a hole mirrored twice is the region; mirrored once its outline is counter-clockwise, its hole clockwise, and a point of it maps to `low + high - x`.
- [ ] **Step 2: Run** `/home/claude/work/t.sh router_tests::a_thick_steel` (fails to compile: no `Flip`).
- [ ] **Step 3: Implement**: the body of `plan_steel` becomes `plan_side(regions, tool, cut, machine, depth)`; `plan_steel` chooses the depth, plans the second side from `mirrored` regions, picks and checks the pins, and bores the board with `pocket` then `contour` at a hardwood recipe. Issues of the second side that repeat the first's are told once.
- [ ] **Step 4: Run** `/home/claude/work/t.sh router` and the linter on the CAM crate. All pass.
- [ ] **Step 5: Commit.**

### Task 2: Saved part and commands

**Files:**
- Modify: `crates/doc/src/cam.rs`, `crates/engine/src/cmd/cam.rs`
- Create: `crates/doc/src/format/pending/cam-part-steel-flip.rs`

**Interfaces:**
- Consumes: Task 1's `Flip`, `SteelPlan`.
- Produces:
  - `CamPartStock.flip: Option<CamPartFlip>`, `pub struct CamPartFlip { pub pin_diameter: Expr, pub pins: Option<[[f64; 2]; 2]> }`.
  - `cam.cut_out` / `cam.op.part`: `stock.flip: {pin_diameter, pins?: [[x, y], [x, y]]}`.
  - Reply: the first program as the reply's own; `programs: [{stage, name, tool, cuts, issues, extents, gcode, readback, path?}]` for every program in the order run (stages `pins`, `holes`, `outside`, `holes_flipped`, `outside_flipped`); `outside` stays as it is for the one-sided part; `pins: [[x, y], [x, y]]` where the pins stand.
  - `cam.post` `stage`: any of the five.
- [ ] Tests first (doc: the flip is kept and read back, and refused on a part that is not steel; engine: five files with their tags, each its reply's program; `cam.post` a stage at a time; the refusals of Task 1 reach the caller as errors), then the code. Doc tests run here (`/home/claude/work/t-doc.sh cam::`); engine tests on GitHub.

### Task 3: Dialog and strings

**Files:**
- Modify: `crates/ui-egui/src/dialogs_cut_out.rs`, `assets/locales/pending/router-cam.json`

- [ ] Steel shows "Cut from both sides" and, when on, "Pin diameter"; Check lists every program with its time and where the pins stand; Save G-code tells every file. Test: `a_thick_steel_part_saves_five_files`. Strings in six languages.

### Task 4: Build, install, check

- [x] Push to `router-layer-050`; read the tests run and the Windows build; install beside the other builds; run the five files of a thick demo part through `gcode_check.py` and grblHAL's check mode; update the spec's record of what is built and tested; tell Mark what is tested and what is not. (Done 2026-12-10: build 20; build 19 failed one dialog test, fixed in `2424e2f4`. The spec has the record.)
