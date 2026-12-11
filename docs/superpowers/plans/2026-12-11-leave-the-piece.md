# Leave the piece implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Cut Out Part cuts a large opening round its edge and leaves the piece inside, instead of milling it away; each opening can be told either way.

**Architecture:** The plate planner (`crates/cam/src/router/auto.rs`) decides per opening from the piece a slot round its wall would leave, or from a choice passed in. The choice is saved on the part operation (`solidcraft-doc`), parsed by the commands (`solidcraft-engine`) and offered as ticks in the dialog (`solidcraft-ui-egui`).

**Spec:** `docs/superpowers/specs/2026-11-12-router-cam-design.md`, section "Pieces left in openings (2026-12-11)".

## Global Constraints

- No unwrap, expect, panic or unsafe outside tests; hostile values return `Result` or a plan with an error issue.
- `LEAVE_OVER` is 25.4 mm: the circle a piece must hold to be left unasked. A piece is what is left inside a slot `tool diameter + finish_stock` wide round the opening's wall.
- A piece has no tabs. Every piece left adds a warning issue at its opening.
- Steel's planner is not touched.
- UI strings for en, ar, he, ja, vi, zh, keys sorted; one new pending format file (`cam-part-openings.rs`).
- Docs-only pushes to `router-layer-050` start no build; a code push starts the Windows build and the tests.

## Review Focus

- A choice whose point lies in no opening: the plan stops with an error that names the point; nothing is dropped silently.
- Two choices for one opening: refused.
- `leave` on a threaded hole: refused with the reason (the hole is bored at the thread's size).
- `leave` where the cutter leaves no piece: milled away, with a warning.
- An opening that is not round (a slot, a rectangle): decided by the same test, named by a point inside it.

## Tasks

### Task 1: planner

**Files:** `crates/cam/src/router/auto.rs`, tests in `crates/cam/src/router_tests.rs`.

**Produces:**
- `pub const LEAVE_OVER: f64`
- `pub enum Inside { Leave, Mill }` (serde snake_case)
- `pub struct OpeningChoice { pub at: Vec2, pub inside: Inside }`
- `pub struct Piece { pub name: String, pub at: Vec2, pub diameter: Option<f64>, pub leave: bool }`
- `pub fn pieces(regions: &[Region2], tool_diameter: f64, finish_stock: f64) -> Result<Vec<Piece>>`
- `pub fn plan_part_choosing(regions, pockets, threading, choices: &[OpeningChoice], tool, cut, machine) -> Result<Planned>`; `plan_part_threaded` calls it with no choices.

- [x] Tests first (`router_tests.rs`): a 150 mm disc with a 114.3 mm bore and a 6 mm hole, 3.175 mm cutter, 1.6 mm aluminium:
  `a_large_opening_is_cut_round_its_edge_and_the_piece_is_left` (no cutting move of the bore's cuts nearer the centre than `57.15 - 3.175 - 0.2 - 0.01`; a warning at the opening; far less cut length than milled),
  `a_small_opening_is_still_milled_away`, `an_opening_told_to_mill_is_milled_away`, `a_piece_asked_for_where_none_is_left_is_milled_with_a_note`,
  `a_small_piece_asked_for_is_left_with_a_warning`, `a_choice_that_names_no_opening_stops_the_plan`, `two_choices_for_one_opening_are_refused`,
  `a_threaded_hole_cannot_be_left`, `pieces_lists_what_the_cutter_leaves`.
- [x] Run `cargo test -j 1 -p solidcraft-cam router`: the new tests fail.
- [x] Implement; run again: all pass.

### Task 2: the saved operation

**Files:** `crates/doc/src/cam.rs`, `crates/doc/src/format/pending/cam-part-openings.rs`.

**Produces:** `pub const MAX_PART_OPENINGS: usize = 2000`; `pub struct CamPartOpening { pub at: [f64; 2], pub inside: Inside }`; `CamOperation::Part { openings: Vec<CamPartOpening>, .. }` (default empty, not saved when empty); `validate` refuses more than the limit and a point that is not finite.

- [x] Test in `cam.rs`: a part with `openings` round-trips; one without reads as none; too many are refused.

### Task 3: commands

**Files:** `crates/engine/src/cmd/cam.rs` (and its tests).

- [x] `openings_param(cmd, p) -> Result<Vec<CamPartOpening>>`; `cam.op.part` and `cam.cut_out` keep it; `plan_op` passes the choices; steel refuses `openings`.
- [x] `cam.holes` takes `tool_diameter?` and `finish_stock?` and replies `pieces: [{name, at, diameter?, leave}]`.
- [x] Parameter texts of the three commands say so.
- [x] Tests: a ring cut out leaves its bore's piece (the cut is minutes, not tens of minutes, and the issue is told); `inside: mill` mills it; a stale choice is refused; `cam.holes` lists the piece.

### Task 4: dialog

**Files:** `crates/ui-egui/src/dialogs_cut_out.rs`, `assets/locales/pending/router-cam.json`.

- [x] `CutOut` keeps `pieces: Vec<Piece>` (read with the holes, for the cutter in the fields) and `inside: Vec<([i64; 2], bool)>` (the ticks changed by hand); `params` sends `openings` for those still listed; `start` reads them back from the kept operation.
- [x] Rows under "Pieces left in openings": a tick per piece, a note (`cam.cut_out.pieces_help`).
- [x] Test: the dialog lists a ring's bore as a piece that is left, sends nothing unasked, and sends `inside: mill` once its tick is taken off.

### Task 5: build, install, check

- [x] `cargo clippy -j 1 -p solidcraft-cam -p solidcraft-doc -p solidcraft-engine -p solidcraft-ui-egui -- -D warnings`, `cargo fmt`, `cargo xtask lists`.
- [x] Push to `router-layer-050`; read the tests' run and the Windows build's.
- [x] Install the build beside the others on the laptop (hash checked), repoint the shortcut and Claude's SolidCraft connection.
- [x] On the exhaust ring: Cut Out Part unasked leaves the bore's piece; the program passes read-back, `gcode_check.py` and the simulator; look at the real dialog.
- [x] Record in the spec what was built and how far it is tested.

Done on 2026-12-11 (build 21, then build 22 for the row's shorter words): see "Built and tested" under
"Pieces left in openings" in the spec.
