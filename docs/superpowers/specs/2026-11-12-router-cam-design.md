# Router CAM for Mark's Flexi-HAL router: design

Date: 2026-11-12. Branch: `router-cam` in `vckrz8989m-ship-it/solidcraft`.
Status: draft for review; see "Built so far" for what exists on the branch.

## Goal

Draw a plate part in SolidCraft, pick material, thickness and tool, and get a G-code file that
runs in ioSender on the Flexi-HAL with no hand-entered feeds. First version is 2.5D only.
ioSender does the sending, homing and probing.

Success for version 1: the 60 x 40 demo plate with a 20 mm bore, and one real part of Mark's,
go from sketch to a posted file inside the app, pass the G-code checks and grblHAL check mode
(`$C`), and cut correctly in aluminum after an air cut.

## The machine this is built for

- 3-axis moving gantry, about 20 x 30 in cut bed, 5 mm lead ball screws on all axes.
- StepperOnline 3-CLYS90-V20: 9.0 N*m closed-loop NEMA34 motors, CL86Y-V20 drivers, 60 V.
- G-Penny 2.2 kW water-cooled ER20 spindle, 4-pole, 800 Hz, 12,000 to 24,000 rpm.
- Fuling BD612 VFD. Flexi-HAL Rev A7 running grblHAL. ioSender on a Windows laptop.
- Not yet known: driver pulses per rev, tested max rate and acceleration, travel, firmware
  build, tool-length method. These are profile values, not code; defaults are conservative.

## Proven on 2026-11-12

- Upstream's newest CAM branch (pull request 15278, 18 commits on current main) compiles and
  its 308 tests pass. It is a library only: nothing in the app calls it.
- The demo plate, driven through that library with a grblHAL post written as a data file,
  produced a program with helix entry at 3 degrees, climb direction, rolled corners and
  finish passes. The external checker reported 0 errors.
- Compiling the CAM crate with the geometry kernel took 14 minutes on a 2-core machine.

## Built so far

- Windows pipeline: pushing the `router-cam` branch builds an installer and a portable zip as
  one workflow artifact (builds 1 to 7 succeeded).
- Router layer in `crates/cam/src/router/`: the `grblhal` post, the `flexihal-router` machine
  profile, the feeds calculator, the program and text checks, and two planners:
  - `auto` plans a plate part: pockets to a depth, then every opening the cutter fits roughed
    and finished, nearest first, then the outside with holding tabs. A round opening too small
    for the cutter gets a centre mark to drill afterwards.
  - `solid` plans a solid part carved from a block: roughing level by level with a flat end
    mill, the walls level by level with the same cutter, then finishing passes side by side
    with a ball end mill (or the roughing cutter). The part stays on a skin of the block.
- Commands: upstream's `cam.*` commands ported onto the current library, plus `cam.feeds`,
  `cam.op.part` (a whole plate part as one saved operation, planned again at every post),
  `cam.cut_out` (sketch to checked G-code file in one step, with a dry run and the paths to
  draw) and `cam.carve` (solid body to one checked G-code file a cutter; nothing is kept in
  the design). `cam.post` takes a machine and writes a file.
- App: File > "Cut Out Part to G-code…" (outline sketch, pocket sketch and depth, material,
  thickness, cutter chosen from those used before, how hard to cut, hold-down) and File >
  "Carve Solid to G-code…" (body, material, roughing and finishing cutters, stock above and
  skin under the part). Both have a Check button that lists the plan and draws its paths over
  the part, and Save G-code.

Limits of the 3D carving as built: the body is cut from above as it lies in the model (no
choice of side, no second side); what the tool cannot see from above is not cut; roughing
plunges straight down at a slow feed, so the roughing cutter must cut at its centre; the plan
is made on the window thread, so the app waits while a large part is planned; the toolpaths
follow a fine mesh of the body, not its exact surfaces.

How far the 3D carving is tested: the planner, the command and the dialog pass their tests on
a domed part (the dialog on the headless harness). Build 8 was run on the laptop's screen:
the dialog opens, Check lists the plan and draws the paths, and the command writes both
files. Both files of the domed part went through grblHAL's own code (the grblHAL simulator
for Windows, build 20261112, default settings): in check mode it refused no line of the
roughing file (53 408 lines) or the finishing file (16 246 lines). ioSender 2.0.47 loaded
both with the planned program limits and ran the finishing file against the simulator to
its end (Idle, spindle and coolant off, Z at the safe retract). The Bolted Flange sample
(the hub: a 118 x 118 x 26.5 mm block, cutters with 30 mm of flute) was carved the same way
with build 9: grblHAL's check mode refused no line of its roughing file (257 769 lines) or
its finishing file (46 444 lines). The simulator has default
settings, not this machine's, so travel limits, speeds and the spindle are untested, and
nothing has been cut.

Thread milling in plate parts is built on `router-layer` (see its section below).

Not built yet: drilling and helical bores as operations of their own, a finishing pass on
pocket floors, a tool library with proven recipes, schemas for the CAM commands, carving a
second side.

## Thread milling in plate parts (2026-11-19)

Why: Mark wants screw threads in plate parts without hand tapping. Asked for in chat and
approved there as: a thread choice for each hole, the end mill bores the hole to size in the
normal job, threading is a file of its own run after changing to the thread mill and zeroing
its height, Check shows the thread passes and time, and a saved fit per thread mill.

Goals: a round hole of a plate part can be given a thread from a list; the part's G-code then
bores that hole to the thread's bore size, and a second file mills the thread with a
single-form 60° thread mill. Not goals: blind threads, threads in pockets or in carved solids,
external threads, multi-form thread mills, pipe threads, a thread drawn in the model. It
would be a failure if a thread were cut in the wrong hole, if the thread mill were sent into
material no cutter has cleared, or if a job with threads wrote one file that changes tools
without a new height zero.

Approaches considered:
1. Thread per hole, chosen in Cut Out Part, bored by the end mill, a second file (chosen):
   one dialog, no drilling by hand, and each cutter gets its own zero as in Carve.
2. A thread operation of its own (`cam.op.thread`) on holes drilled beforehand: more steps,
   and the hole size is left to the user, who then has to know tap drill sizes.
3. One file with a tool-change stop: a stop in the program gives no way to zero the new
   tool on this machine, so the thread mill would run at the end mill's height.

How it works:
- `router/threads.rs` holds the thread table: 10-24, 10-32, 1/4-20, 1/4-28, 5/16-18, 5/16-24,
  3/8-16, 3/8-24, M5, M6, M8 and M10 (coarse pitches). The bore is the major diameter less one
  pitch (the tap drill rule), so the mill cuts half a pitch deep on the radius.
- A threaded hole is named by its centre in the setup's XY (`threads: [{at: [x, y], thread}]`).
  It must be a round opening of the part: one that is not there stops the plan, since the
  sketch has changed under the choice. The drawn diameter does not matter: the opening is cut
  at the bore size. A cutter that does not fit the bore stops the plan (no centre mark).
- Through threads only. The thread mill's tip goes a pitch and 0.5 mm below the plate so the
  thread runs out of the bottom, and starts half a pitch above the top. The end mill
  therefore bores a threaded hole a pitch and 1 mm below the plate (into the spoilboard), so
  the thread mill's end never meets uncut material; the plan says so of the part (the
  cutter's program is told it), with the bore size. From hole to hole the thread mill travels
  at the part's clearance height.
- The end mill must be at least 0.5 mm smaller than the bore, for its chips; under 1.2 cutter
  diameters of bore the plan warns of little room. A bore wider than the hole drawn must stay
  inside the part and out of its other openings, or the plan stops.
- The thread is cut by `helical::thread_mill` (upstream): internal, right-hand, climb, from
  the bottom up, one pitch a turn, in two radial passes in metals when the pitch is 1 mm or
  less and three above it (one and two in plastics and wood, one more on the careful tier),
  then a spring pass. One operation a thread size, nearest hole first.
- Feed: chip per tooth 0.004 of the thread mill's diameter (0.6 of that careful, 1.3 bold),
  at the spindle's lowest speed that gives 120 m/min or more; the feed written is the tool
  centre's, the edge feed times (major - cutter) / major. A starting point, not a proven recipe.
- Fit: millimetres added to the thread's major diameter (-0.2 to 0.5, default 0): above 0 cuts
  deeper and loosens the thread. Kept with each remembered thread mill in the dialog.
- The thread mill is a `ThreadMill` tool: diameter, flutes and reach (kept as its flute
  length). Its reach must cover the plate and what it goes below it; it must fit the bore.
- `cam.cut_out` with threads writes two files, `-1-cut` and `-2-thread` before the extension,
  both checked before either is written; its reply gains `thread` (the second program as
  the first is told) and the saved part keeps `threads`, `thread_tool` and `thread_fit`.
  A file of the pair chosen again is that pair. The thread file's first line says it runs
  after the cut file. A program of the part's other kind left beside the files written (the
  one file of a part without threads, or the pair) is warned of, never deleted.
  `cam.holes` lists a part's round openings (name, centre, diameter) for a front end.
  `cam.post` of a setup whose part has threads refuses to write both cutters' work as one
  program (a stop in a program gives no way to zero the thread mill): it is asked a cutter
  at a time, with `tool`.
- Cut Out Part lists the round holes with a thread choice each; once one is chosen it asks for
  the thread mill (remembered ones by name) and the fit. Check lists the thread file's time
  and cuts after the first file's. A thread chosen where no round hole is now (the hole was
  moved or deleted) stays in the dialog, shown as such, and the plan is refused until it is
  taken off: the dialog never drops a thread without a word.

Left to the builder: wording of messages, the row layout in the dialog.

Limits to state: the part is on its holding tabs while it is threaded; the tooth is taken to
be at the thread mill's tip; threads smaller than 10-24 are not offered; feeds and the bore
size are untested on the machine, so the first thread is a test hole in scrap. A thread is
kept by its hole's centre: a row of equal holes moved by exactly one spacing, or a moved work
origin, puts the saved threads on other holes without a stop. The 0.5 mm between the thread
mill's tip and the bore's floor assumes a flat end mill bored it. The feed is set for the
last radial pass; on the first passes the edge moves up to about two thirds faster.

Built on 2026-11-19 (branch `router-layer`), and how far it is tested: the planner's tests
(`router_tests.rs`: the table, the feeds, a threaded hole bored and milled, refusals and
hostile values) pass with the rest of the CAM crate's. The command and the dialog pass their
tests run from a scratch integration test in the cloud workspace (the engine's, the design
crate's and the app's own unit-test binaries do not build there, so the copies in those
crates' test modules have not been run). A demo plate (80 x 50 x 6.35 mm, two 1/4-20, one M5
and one 10-32 with a 3.429 mm thread mill) was written as its two files: the router skill's
`gcode_check.py` reports 0 errors on both (thread file: 295 lines, about 4 minutes). Not done
yet: grblHAL's check mode on the laptop's simulator, a Windows build with this in it, and any
cut. An independent review on 2026-11-19 found the dialog dropping a thread whose hole had
moved, the thread mill crossing the plate 1 mm above it, stale files beside new ones, the
spoilboard warning told only to the thread program, a panic on a very slow machine profile
and no chip room asked of the end mill: all fixed the same day, each with a test seen failing
first. Both demo files then went through grblHAL's own check mode in the laptop's simulator:
no line refused. The fork's "Router CAM tests" workflow runs the crates' own tests on GitHub.

## Scope

In version 1:
- Outside and inside profiles, pockets with islands, helical bores, drilling.
- Ramp and helix entries, lead-ins, finish passes, holding tabs.
- Automatic feeds and speeds from a tool library and the machine profile.
- A grblHAL/Flexi-HAL post, one file per tool by default.
- Checks before a file is written, and a Manufacture panel in the app.

Not in version 1: built-in sender, 4th axis, engraving text, adaptive clearing
as the default (the upstream code exists and can be switched on later), nesting, and VFD or
controller configuration.

## Design

Four layers, each testable without the ones above it.

1. **Toolpath library (upstream, `crates/cam`).** Used as it is. Changes go upstream-style:
   small, tested, no router-specific assumptions.

2. **Router layer (new, `crates/cam/src/router/` or its own crate if it grows).**
   - `MachineProfile`: travel, max feed, acceleration, spindle range and power curve,
     safe-retract height, coolant codes, tool-change mode. Stored as JSON; a built-in
     profile named `flexihal-router` carries the values above.
   - `ToolLibrary`: cutters with measured diameter, flute length, stick-out, and per-material
     recipes marked proven or unproven.
   - `feeds`: the calculator from the router skill, in Rust: target chip thickness by tool
     size, chip thinning, depth derating, rpm clamp to 12,000 to 24,000, spindle power check,
     and the arc-radius limit from acceleration. Unproven recipes use the conservative tier.
   - `auto`: turns closed regions into operations: holes to bores or drilling by size, inner
     loops to inside profiles or pockets, the outer loop to an outside profile cut last with
     tabs. Inside before outside; nearest neighbour within a group.
   - `grblhal-flexihal` post as a built-in data file beside `rs274`: header
     `G90 G94 G17 G21` then the work offset, no `G40`, `G43` or `G49`, retract
     `G53 G0 Z-5`, I/J arcs to 3 decimals, `S` then `M3` then a dwell, `M8`/`M9`, `M30`.
   - `checks`: the external checker's rules as library tests and as a pre-write check:
     arc radius agreement, feed set before cutting, rpm in range, no rapid below the stock
     top outside a cut pocket, no `G53 Z0`, soft limits when travel and offset are known.

3. **Commands and design file (port of upstream pull request 2881).** `cam.tool.define`,
   `cam.setup`, `cam.op.contour`, `cam.op.pocket`, `cam.op.bore`, `cam.op.drill`,
   `cam.op.remove`, `cam.post`, `cam.list`, plus `cam.op.part` and `cam.cut_out` (the auto
   rules on a sketch or face; first called `cam.auto` here) and `cam.machine` (choose or edit
   the profile). CAM settings are saved
   in the design through one pending format file, as the project requires. Every command
   has input and output schemas and never opens a dialog when called by a program.

4. **Manufacture panel (new, `crates/ui-egui`).** Material, thickness and tool pickers; the
   operation list from `cam.auto` with a per-operation override; hold-down choice; toolpath
   preview in the viewport; warnings; a Post button that writes the file. Follows the
   project's UI rules (one outer container, theme tokens, strings in the locale catalog).

Data flow: sketch or face -> regions in the setup's work coordinates -> `auto` -> operations
with feeds -> toolpaths -> checks -> post -> `.nc` file.

Errors: every failure is a `Result` with a message that says what to change (for example
"tool 6 mm is wider than the 5 mm slot"). No panics; hostile parameters are refused.

## Build and install

- Work lives on the `router-cam` branch of the fork.
- `.github/workflows/router-windows.yml` builds the unsigned Windows x64 installer and a
  portable zip on every push to that branch, as a workflow artifact.
- The portable zip is unpacked on the laptop and a Desktop shortcut made. No admin rights.
- This is a personal build of a fork. It is not published as a release, because the brand
  licence does not allow handing a modified build to others under the SolidCraft name.

## Testing

- Rust tests for every layer; the demo plate is a fixed test with its expected checks.
- Every posted test program goes through the read-back check upstream already has and the
  new `checks` module.
- On the machine: grblHAL check mode, air cut, foam or MDF, aluminum scrap, then a part.
- Feeds start unproven. The test-cut ladder from the router skill turns them into proven
  recipes saved in the tool library.

## Order of work

1. Windows build pipeline: get the fork's current app building and installed on the laptop.
2. Router layer: post, machine profile, feeds, checks, with tests. No UI.
3. Commands and design-file settings, ported from pull request 2881 onto the newer library.
4. `cam.auto` and bore, drill and tab operations through commands.
5. Manufacture panel and toolpath preview.
6. Recipe proving workflow.

## Risks

- The upstream CAM branches are unmerged and will change; rebasing may be needed.
- Pull request 2881's wiring targets an older version of the library; the port is real work.
- A full Windows build has not been run from this fork yet; step 1 exists to find out.
- All feeds are estimates until cut on this machine.

## More materials (2026-12-10)

Seven materials join the first seven in `router/feeds.rs`, the dialogs and the `cam.*` commands:
`acetal`, `polycarbonate`, `nylon` (also ABS, PVC, polypropylene), `peek` (also PET-P), `fiberglass`
(G10, FR4), `carbon_fibre` and `copper`. Their numbers are the ones in Mark's materials table
(`materials.json` of the router-materials-library skill, printed in his vault's CNC Offline Library),
which records the maker's document behind each.

- For the two laminates the chip is the feed per turn of a burr-style cutter, so the share per flute
  is 1, 1/2, 1/3: the feed does not rise with the flute count. Enter such a cutter as one flute.
- `Material::caution` says what no feed can (acetal's fumes, oil on polycarbonate, laminate dust,
  copper grabbing). The recipe carries it as a warning, so Check shows it once.
- Mild steel is left out on purpose. The planners cut slots, pockets and full-depth walls; steel on
  a spindle that cannot go below 12,000 rpm takes only narrow side cuts with a 3-4 mm cutter, which
  no planner here makes. Adding the name would produce programs that break cutters.
- A design saved with one of the new materials in a CAM setup will not open in a build older than
  this one.

## Steel side cuts (2026-12-10)

Status: design approved by Mark in chat on 2026-12-10 (the short version: thin side passes only,
the two stocks, two programs a side for the change of hold-down, the flip on pins in two round
holes, the upstream clearing as the engine, built in the order below). One-sided steel is build 18
and the flip is build 20; see "Built and tested" at the end of this section.

Why: Mark wants mild steel parts from the router: plasma-cut blanks cleaned up to size, and parts
from bought blocks where the plate is thicker than his plasma cuts. The spindle cannot turn below
12,000 rpm, so steel takes only a 3 to 4 mm coated cutter in narrow side cuts (see "More
materials"). He is new to CNC: the program must make those cuts and no others, with no numbers
entered by hand. Agreed in chat: both kinds of stock, holes opened from holes already there, slots
and pockets refused with the reason, and a flip for parts deeper than the cutter reaches.

Goals:
- `steel` (mild steel: 1018, A36) is a material of Cut Out Part and `cam.cut_out`. A steel part is
  planned by a planner of its own (`router/steel.rs`), never by the plate planner.
- Every cut in steel is a side pass: about 7% of the cutter wide, at most one cutter diameter deep,
  entered from open air beside the stock or inside a hole that is already there.
- Two kinds of stock: a blank cut to the part's shape with material left on every edge, and a
  rectangular block larger than the part.
- A part thicker than the cutter's flutes is cut half from each side, flipped on two pins.

Not goals: stainless, tool steel or any other steel; pockets, slots, threads, chamfers and 3D
carving in steel; drilling; facing a block down to thickness (the block is as thick as the part);
writing the blank's outline for the plasma table; choosing where zero is (it stays the sketch's
origin); stock drawn as a sketch.

It would be a failure if any steel program plunged into material, cut a slot, or let more of the
cutter's edge into the steel than planned; or if a plan that cannot keep to that were written anyway.

Approaches considered:
1. Rings: the part's outline repeated a pass width apart, from outside the stock inward. Simple and
   smooth, but each ring bites several times deeper in every inside corner and wherever the stock is
   uneven; holding that down would mean writing an engagement planner here.
2. The upstream adaptive clearing (`adaptive_in`), told what the stock is (chosen): it walks with a
   set share of the cutter's edge in material and never more than a limit, goes down in open air and
   cuts in from there. The upstream `engagement` measure then checks the finished paths against the
   stock itself, independently of the planner, before anything is written.
3. The generic `cam.op.contour` with feeds typed in, as the router skill says today: every number is
   the user's, and nothing stops a slot. Not for a beginner.

How it works:
- Material: `Material::Steel` in `router/feeds.rs`: 110 m/min, chip 0.010 / 0.012 / 0.015 mm up to
  3.5 mm (the table's bands above that), every flute a full share, no chip under 0.010 mm, cutting
  force 1800 N/mm² (an estimate). `recipe` gives steel an adaptive or a finishing recipe only; a slot,
  pocket or bore recipe is refused with the reason. The plate planner, `cam.op.part` without the
  steel stock, Carve Solid and threads refuse steel the same way.
- Cutter: a flat end mill of 2 to 4.8 mm (at 12,000 rpm 4.8 mm is 180 m/min, the top of the makers'
  range for coated cutters in narrow cuts); larger is refused with its surface speed. The coating
  cannot be checked: the plan says an AlTiN or TiAlN coated carbide cutter is assumed.
- Passes: width 7% of the diameter at every tier (about the narrowest at which the chip is thinned
  no more than twice); depth a level 0.5, 1 and 1 diameter (careful, standard, bold); the chip by
  tier. The clearing is planned for at most 40° of the cutter's edge in the steel. Walls are left
  0.1 mm by the clearing and finished level by level in one lap entered on an arc from cleared
  space, at a feed that keeps a 0.010 mm chip in so light a cut (steel's feeds follow the whole
  chip thinning, not twice at most as the other materials'), slower where the wall curves round
  the cutter by as much as that puts more of the edge in the skin. No spring pass (a pass that
  cuts nothing rubs). The numbers are as the trial settled them (see "What the trial settled").
- Walls are cut as a cutter in steel can follow them: an inside corner sharper than one and a half
  times the cutter's radius (2.25 mm for a 3 mm cutter) is cut with that radius, and the plan says
  so. A notch or gap of the outline the cutter cannot follow that way stops the plan with the
  place; an opening narrower than that everywhere (a slot) is left alone and said.
- Stock, one of:
  - `blank`: the part's own shape with at most `allowance` left on every edge, inside and out
    (default 2 mm, 0.5 to 10): what the plasma table cuts. An opening counts as cut by the plasma when
    the cutter fits it, as the blank has it, with 2 mm to spare all round (the margin and 1 mm of
    room to start in): with a 3 mm cutter and 2 mm left, a hole of 11 mm or more.
  - `block`: a rectangle `block` X by Y (mm) centred on the part's bounding box, at least 1 mm larger
    than the part all round.
  - `drilled` (either kind, optional): the diameter of the holes drilled beforehand at the centre of
    every round opening the stock does not already have. The cutter needs 2 mm to spare in it all
    round: 7 mm for a 3 mm cutter, 8 mm for a 4 mm one.
  The stock is taken 1 mm larger than said on every edge (and its holes 1 mm smaller), for how it was
  cut and where it was put down. The first laps cut air where it is not.
- Openings first, nearest first, then the outside. An opening the cutter cannot start in (no hole
  there, or too small a one) is left alone and said, with what to drill and where; a round one may
  simply be drilled to size by hand. Any other material the side passes cannot clear within the
  limit stops the plan, naming the opening or the outside.
- One level of each clearing is planned, and the others are its moves at their own heights: the
  stock is the same all the way down.
- Hold-down: a blank has nothing round it to clamp, and a block's surround is cut away. So the job
  is two programs with the same cutter and zero: `-1-holes` (held by its edges) and `-2-outside`
  (held through its finished holes, or stuck down; the plan warns that nothing else holds it). A part
  without openings gets the one program and the warning.
- Flip: when the cut is deeper than the flutes and `flip` is on, each side is cut to half the
  thickness and 0.5 mm; without `flip` the plan stops and offers it. The part turns over left to
  right about the middle of its bounding box; the second side's programs (`-3-holes-flipped`,
  `-4-outside-flipped`) are the mirrored part in the same XY zero. Two round openings (`pins`, named
  by their centres as threads are; the two farthest apart by default) locate it: a fifth program,
  `-0-pins`, bores two pin holes (`pin_diameter`, 8 mm deep) in the wooden board under the part at
  their mirrored places, with its own Z zero on the board, run before the stock is put down. A pin
  smaller than its hole is warned of with the play it leaves. Fewer than two round openings: no flip.
- Check before writing: one level of every clearing and of its lap is measured against the stock
  with `engagement::engagement`. More than 46° of the edge in the steel anywhere in the side passes
  stops the plan with the place, and more than 70° on a lap (steel the passes left on the wall).
- Check tells: where the stock's left and front edges are in work coordinates and how closely it must
  be placed (1 mm); each opening's fate; the two (or five) programs with their times; the cautions:
  air blast or a steady mist, never drips; chips hot, sharp and magnetic, cover the screws and rails;
  grind dross off a plasma edge, which is harder than the steel under it (reported widely, not
  measured here).
- Saved part: `cam.op.part` keeps `stock` (kind, allowance or block size, drilled): one pending
  format file (`flip`, `pins` and `pin_diameter` come with the flip). A design holding it does not
  open in older builds. `cam.cut_out` replies the openings' program as its own and the outside's as
  `outside`, with `stock` (where the stock is to lie); `cam.post` takes `stage: holes | outside`.
- Dialog: choosing Steel shows the stock rows in place of hold-down, pockets and threads; Check and
  Save G-code as now. Strings in `assets/locales/pending/router-cam.json`.

Limits to state: one cutter size range and one steel; about 230 mm square with a 3 mm cutter (the
clearing's raster); slow (roughly 0.7 cm³ a minute: a 2 mm skin round a 300 mm outline in 6 mm
plate is some ten minutes of cutting and as much again in air and finishing); the clearing writes
many short moves, and whether the controller holds the feed through them is to be seen in an air
cut; a witness line at mid-thickness on a flipped part; pins in a wooden board locate to a tenth of
a millimetre at best; every number is a starting point for a test cut in scrap.

Left to the builder: message wording; the dialog's layout.

What the trial settled (2026-12-10; the 60 x 40 demo plate with a round hole, 6 mm thick, a 3 mm
four-flute cutter, as a 2 mm blank and as an 80 x 60 block, and smaller plates with corners,
notches and holes of several sizes; the trial is the ignored test
`steel_trial_prints_what_the_clearing_does`):
- The upstream clearing plans all of them with no helix and no lift and leaves nothing within
  reach. Told to keep to 40°, its side passes measure 36° to 41° round an outside and 38° to 42° in
  a hole with 1 mm of room round the cutter to start in; with 0.5 mm of room the first bite
  measures 44° to 51°, and with 0.1 mm it finds nowhere to go down. So a starting hole needs 1 mm
  of room beyond the margin, and a plan measuring more than 46° stops.
- Told to keep to 36°, the clearing's own check of its path refused one outside by 2.4 µm, and
  planned it at 40°. The planner tries 40°, then 38°, then 42°.
- A finishing lap's first touch measures 40° to 51° (the skin is on both sides of the cutter
  there); round an inside corner of the cutter's own radius 115°, of a radius a quarter larger 72°
  to 80°, of one half larger 56° to 59°. So corners are cut at one and a half times the cutter's
  radius, the lap is fed slower round them, and a lap measuring more than 70° stops the plan.
- Times: the demo blank's outside is about 16 minutes of side passes and half a minute of laps,
  its hole about a minute; the block's outside about 39 minutes. Planning and measuring one level
  takes 10 to 40 seconds for these parts, on the window thread.
- The CAM crate's tests do run in the cloud workspace once the kernel crate alone is built
  unoptimised (`--config 'profile.dev.package.solidcore.opt-level=0'`): about a minute a change.

Order of work: (1) the trial above; (2) one-sided steel, both stocks, as a build; (3) the flip as
the build after it.

Built and tested (2026-12-10):
- One-sided steel, both stocks, is build 18 (commit `ee6882e1` on `router-layer-050`), installed on
  the laptop beside the older builds; the Desktop shortcut opens it. Two things differ from the text
  above: steel with no stock told is a blank with 2 mm left (it is not refused), and Carve Solid's
  dialog does not list steel.
- Tests (GitHub run 48656532297): 25 planner, 11 saved-design, 16 command and 6 dialog tests pass,
  among them one of each for steel.
- On the laptop, with the installed programs (scripts and results in
  `Documents\Router CAM jobs\steel-check`):
  - `solidcraft-cli.exe` writes the two files of a 30 x 20 x 3 mm tab with a Ø10 hole from a
    36 x 26 block drilled Ø7 (4,200 and 20,964 lines; 0.8 and 5.4 minutes of cutting) and of the
    60 x 40 x 6 mm demo plate with its Ø12 hole from a 2 mm blank (7,095 and 39,885 lines; 1.5 and
    10.3 minutes). Planning takes 3 to 5 seconds a part in the release build.
  - `gcode_check.py` finds no error in the four files. It warns once in each of the finishing
    lap's rapid down to 1 mm above the level before: that is inside the space the side passes
    cleared.
  - grblHAL's check mode in the simulator refuses no line of the four files (72,144 lines).
  - A 6 mm cutter, holding tabs and a block no larger than the part are refused with their
    reasons; a block with no drilled hole is planned without its opening, with what to drill.
  - The aluminium demo plate's program is line for line build 17's.
  - The window (`solidcraft.exe`, with settings of its own) shows the steel rows in Cut Out Part
    and Check's report with both programs' times.
- The flip is build 20 (commit `2424e2f4` on `router-layer-050`), installed beside build 18; the
  Desktop shortcut opens it. Tests (GitHub run 48682534519): 28 planner, 11 saved-design, 17
  command and 7 dialog tests pass. On the laptop, with the installed programs:
  - `solidcraft-cli.exe` writes the five files of a 40 x 30 x 12 mm plate with two Ø10 holes and a
    Ø8 one from a 46 x 36 block drilled Ø7, on Ø8 pins: `-0-pins` (374 lines, 0.7 minutes in the
    board), `-1-holes` and `-3-holes-flipped` (16,993 lines and 2.8 minutes each), `-2-outside` and
    `-4-outside-flipped` (39,621 lines and 9.9 minutes each); 26 minutes of cutting in all, each
    side 6.5 mm deep. Planning takes 16 seconds.
  - `gcode_check.py` finds no error in the five; grblHAL's check mode in the simulator refuses
    no line of them (113,602 lines; run on build 19's files, which build 20's equal line for line).
  - A part the flutes reach through is cut from one side though the flip is asked, and says so.
  - Build 20's aluminium and one-sided steel files equal build 18's line for line.
  - The window shows the flip's rows, Check's report with the five programs' times and where the
    pins stand, and the paths in the view.
  - Build 19 was the flip without the dialog change below; it was never installed.
- The dialog, as built: steel's notes stand below Check and its report (above it they pushed Check
  out of view: 92 px lower than now in build 18, and out of the dialog test's window with the
  flip's note). On a 1366 x 768 screen Check is still a row or two below the fold for steel.
- Not tested: anything on the machine. No steel has been cut and no air cut run. Nothing has been
  turned over on pins: how well a part comes back to its place is unknown. The side passes
  are short straight moves (0.3 mm on average): whether grblHAL holds 1130 mm/min through them at
  the machine's acceleration decides whether the chip is the one planned, and is the first thing
  to watch in an air cut. The 0.010 mm chip, the 7% width and the 46° and 70° limits are makers'
  numbers and this trial's measurements, not cuts.

## Pieces left in openings (2026-12-11)

Status: design approved by Mark in chat on 2026-12-11. Plan:
`docs/superpowers/plans/2026-12-11-leave-the-piece.md`.

Why: the first real part through the photo routine was a 1/16 in aluminium exhaust ring with a
4.5 in bore. Cut Out Part milled the whole bore into chips: 39 of the program's 47 minutes at
careful feeds. Mark: "I don't want it to mill the center hole, I'd rather it cut it out and leave
the center piece, as I will tape or glue the sheet to the spoil board". Cut by hand that day as a
contour beside the part operation, the bore took 6.5 minutes and the program 14.

What changes:

- An opening is now either **milled away** (as before) or **cut out**: a slot round its edge in
  depth passes down the ramp, a little off the wall, then the finishing pass, and the piece inside
  is left where it lies. No tabs hold the piece.
- Unasked, an opening is cut out when the piece left would hold a 25.4 mm circle
  (`LEAVE_OVER`), and milled away when it would not: a small loose piece can jam against the
  cutter, and a small opening is quick to clear.
- Each opening can be told either way: `openings: [{at: [x, y], inside: leave | mill}]` on
  `cam.cut_out` and `cam.op.part`, `at` a point inside the opening. A choice that names no
  opening stops the plan, as a thread on a hole that has moved does. A hole with a thread is
  always bored whole.
- Asked to leave a piece where the cutter leaves none, the opening is milled away and the plan
  says so. Asked to leave a small piece, it is left and the plan warns of it.
- Every piece left is said in the plan: nothing holds it but what the sheet is stuck down with.
- `cam.holes` with `tool_diameter` also lists `pieces`: the openings that cutter leaves a piece
  in, each with a point in it, its diameter when round, and whether it is left unasked.
- The dialog lists those under "Pieces left in openings", a tick each, with a note that the
  sheet must be stuck down under them.
- Steel is unchanged: its openings are cleared from holes already there.

This changes what an older design's part operation does when it is planned again: a large opening
is now cut out. That is what Mark asked for; `inside: mill` brings the old cut back.

Not in this change: tabs on the piece, a screw-down position in the piece, and cutting the pieces'
slots in a chosen order.

Built and tested (2026-12-11):
- Build 21 (commit `39bab7db` on `router-layer-050`) is installed on the laptop beside build 20;
  the Desktop shortcut opens it, and Claude's own SolidCraft connection is set to it (in effect
  from the Claude app's next start). Which build that connection uses is now one line in
  `Tools\claude-restart\current-build.txt`.
- As built, the dialog differs from the text above in three ways:
  - A piece's row is a choice of two, not a tick: what is done unasked shows until it is changed.
  - The dialog asks the plan only for rows changed by hand, and only of openings it lists. A choice
    whose opening has moved or gone is not asked for, and the row shows what is done unasked again
    (the plan's warning of a loose piece says so too). The commands still stop on a choice that
    names no opening.
  - The note that the sheet must be stuck down stands below Check and its report, as steel's do.
- Tests (GitHub run 48881575362, on `39bab7db`): 31 planner, 11 saved-design and 18 command tests
  pass, three of the planner's and one of the commands' new. Of the 8 dialog tests 7 pass; the new
  one failed at its last step, which was the test's mistake: it typed a wider cutter into a dialog
  opened on the saved part, where the saved cutter is chosen by name and fills the fields again.
  It picks New cutter first from `b8b1417b` on.
- In the cloud workspace only type checks and clippy run now (`cargo check`, `cargo clippy`, one
  job at a time): compiling `solidcore` for a test is killed for memory. A test module is type
  checked by compiling it into the library for one run (`#[cfg(test)]` and `#[test]` taken off in
  a copy, then put back).
- On the laptop, with the installed programs:
  - Build 21's aluminium demo plate, one-sided steel and flip files (10 files, `steel-check`)
    equal build 20's line for line: none of them has an opening wide enough to leave a piece.
  - The exhaust ring (`from-photo\exhaust-ring`, a copy of the design with one sketch of the
    outline, the 4.5 in bore and the eight 5/32 in holes): `cam.holes` with the 3.175 mm cutter
    lists the bore as the one piece, left unasked. Cut Out Part unasked: 14.5 minutes, the bore a
    slot (cutter centre 55.362 mm rough, 55.562 mm finish: a 4.5000 in bore and a 4.234 in piece),
    the warning of the loose piece, five tabs outside, 1,184 lines. Told `mill`: 47.2 minutes,
    as build 20 cut it. The program by hand that day was 14.35 minutes; the two differ in the
    order of the holes and the height of a rapid, not in what is cut.
  - That program: SolidCraft's read-back within tolerance (0.0015 mm); `gcode_check.py` no error,
    one warning (a rapid back into a hole just bored); grblHAL's check mode in the simulator
    refuses no line of 1,184. It starts and ends with `G53 G0 Z-5` and waits 8 s for the spindle
    by itself.
  - The window (with settings of its own): the row `Ø114.3 · X0 Y0` under "Pieces left in
    openings", Check's 14.5 minutes with the slot drawn round the bore; the row set to Mill away
    through its list, Check's 47.2 minutes with the bore filled with paths.
- The ring with `hold: none` (Mark sticks the sheet down and wants no tabs; `Exhaust ring-cut-no-tabs.nc`):
  16.5 minutes, 1,150 lines, read-back within tolerance, `gcode_check.py` no error, the simulator
  refuses no line; its 18 opening cuts equal the tabbed program's line for line. It is two minutes
  longer than with tabs: without tabs each depth pass of a closed edge is a ramp-in lap and then a
  whole lap, so the outside and the bore's slot go round twice a pass (the outside 3,811 mm rough
  and 951 mm finish, against 3,031 and 562 mm with tabs). A spiral down with one flat lap at the
  end would about halve those cuts; not built.
- Build 21's closed choice reads "Leave the pi…": its box is a thread row's width. `94ebc28b`
  shortens the words to "Leave piece" (build 22).
- Not tested: anything on the machine. No piece has been cut loose: whether tape and glue hold a
  4 in disc of 1/16 in sheet through the finishing pass round it is the first thing to watch.

## Closed edges spiral down (2026-12-16)

Mark, 2026-12-11, after the ring without tabs came out two minutes longer than with them: "I'd
like to do that" (make closed edges spiral down), to be built on 2026-12-16.

What was wrong: a closed wall pass without tabs went round twice per depth pass (down a 3 degree
ramp and on round to its start, then a whole lap at that depth), and a finishing pass did the
same at full depth. On the ring that is 8 roughing laps and 2 finishing laps of the bore's slot,
and the same of the outside.

Approaches:
1. A new entry kind in the general contour operation (`Entry` in `leads.rs`). It is upstream's
   code and its saved form: a format change and a merge burden for a router-only wish.
2. The general ramp with a very shallow angle and one depth pass. `ramp_loop` already goes round
   as often as a ramp takes, but it splits the piece its ramp ends in, and a ramp that ends on a
   piece's end would leave an arc too short to write.
3. A routine of the router's own (`router/spiral.rs`) that walks the offset loop itself.
Chosen: 3. It touches no upstream file and no saved design.

Design:
- `spiral(regions, tool, params, cut)` cuts each offset loop of a closed wall from its start:
  down steadily over a run, then one flat lap at the bottom from where the bottom was reached.
- With more than one depth pass the run is one lap per pass, so the cutter is never more than a
  stepdown deeper than the lap before: the same depth of cut as before. It ends where it began.
- With one depth pass (a finishing pass, or a thin sheet) the run is the depth at the ramp
  angle, and the flat lap ends where the ramp ended: one lap and the ramp's length.
- It is not used, and the old passes are (`contour`), when: the spiral would be steeper than the
  ramp angle (a short edge), the ramp is longer than the loop, the ramp angle is 0, the side is
  on the line, or the regions give more loops than one for a region.
- Same wall: the same offset (cutter radius and the stock to leave), the same way round (climb),
  the same top and bottom, the same feeds (a move that goes down is slowed only where it would go
  down faster than the plunge feed, which a spiral never does).
- Used for: an opening cut round its edge with its piece left (rough and finish), an outside
  with `hold: none` or with no room for tabs (rough and finish), and the wall finish of a
  milled-away opening. Not for tabbed outsides, pocket clearing, threads, steel or Carve Solid.
- Small holes keep their old passes by the rule above (the demo plate's Ø12 hole with a 6 mm
  cutter, the ring's 5/32 in holes).

Not in this change: an overlap past the join of the flat lap, and spiral passes over tabs.

### Built and tested (2026-12-16)

Commit `7d729ff65`, installed on the laptop as build `0.50.0-router.23` (it also carries
`94ebc28b5`, the "Leave piece" label). Nothing has been cut on the machine.

- GitHub, on `7d729ff65`: "Router planner quick" (planner tests and clippy for all targets),
  "Router CAM tests" (planner, saved design, command and dialog tests) and "Router CAM Windows
  build" all succeeded. GitHub had switched Actions off on the fork again; Mark had it switched
  back on from the Actions tab.
- Locally before the push: the 34 router planner tests, clippy with `-D warnings`, rustfmt.
- Download: the artifact's SHA-256 matched GitHub's digest; the portable zip's SHA-256 was checked
  again on the laptop before it was unpacked.
- Unchanged work: `steel_check.py` (aluminium with tabs, steel plate, steel with tabs refused,
  thick steel flipped) gives ten programs that are line for line build 21's.
- The exhaust ring with `hold: none`, on a fresh copy of the design, written beside the old
  program as `Exhaust ring-cut-no-tabs-spiral.nc` (the build 21 program is kept untouched):
  1,072 lines against 1,150, 10.6 minutes against 16.5, cut length 5,666 mm against 8,894 mm.
  Four operations changed (Opening 1 rough and finish, Outside rough and finish); the sixteen
  hole operations are the same length and line count. Opening 1 rough is now four laps going down
  0.447 mm a lap and one flat lap at -1.787 mm. Read-back within 0.0015 mm of the plan, extents
  the same (cutter centre 74.812 mm from zero), bore 4.5000 in, `gcode_check.py` 0 errors and
  1 warning (the rapid into a slot already cut, as before), grblHAL simulator check mode 0 of
  1,072 lines refused.
- The real window of build 23: the "Pieces left in openings" row reads "Leave piece" in full.
- `gcode_check.py` reports an X and Y work range of 152.8 mm for both ring programs, old and
  new: it bounds arcs loosely. The true range is 74.8 mm.

Not tested: a cut on the machine; the spiral on a part with more than one opening left; chip
clearing in a slot that is now cut one lap a level (the old program took two).
