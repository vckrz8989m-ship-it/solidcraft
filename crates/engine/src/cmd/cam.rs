//! CAM commands: tools, setups, 2D contour/pocket operations, and G-code posting through
//! `solidcraft-cam`. Toolpaths are computed at post time and never stored on the design.
//! Geometry is a sketch profile or planar face (or explicit polylines); depths and feeds are
//! expressions evaluated when posting.

use serde_json::{Value, json};
use solidcore_record::{Loop2, Plane, Region2, Seg2, Vec2, Vec3};
use solidcraft_cam::router::auto::{Inside, OpeningChoice, PartCut, Pocket, ThreadedHole, Threading, pieces, plan_part_choosing, round_holes};
use solidcraft_cam::router::feeds::{CutKind, FeedRequest, Material, Tier, recipe};
use solidcraft_cam::router::solid::{SolidCut, block, plan_solid};
use solidcraft_cam::router::steel::{Flip, MARGIN as STOCK_MARGIN, SteelCut, Stock, plan_steel};
use solidcraft_cam::router::threads::{THREADS, find as find_thread};
use solidcraft_cam::router::{Issue, MachineProfile, Severity, check_program, check_text, check_travel};
use solidcraft_cam::{
    ContourParams, Cut, Feeds, Frame, Heights, Move, Operation, PocketParams, Post, Program, Side, Surface, Tool, ToolKind, contour, emit, pocket,
    readback,
};
use solidcraft_doc::cam::{
    CamContourParams, CamCut, CamFaceRef, CamGeometry, CamOperation, CamPartFlip, CamPartOpening, CamPartPocket, CamPartStock, CamPartThread,
    CamPocketParams, CamSettings, CamSetup, CamSide, CamStockShape, MAX_OPS, MAX_PART_OPENINGS, MAX_PART_THREADS, MAX_SETUPS, MAX_TOOLS,
    PolygonRegion, StockBox, WcsOriginMode, default_contour_params, default_cut, default_pocket_params,
};
use solidcraft_doc::expr::Kind;
use solidcraft_doc::project::resolve_face_indices;
use solidcraft_doc::{Expr, FeatureKind, select_profiles};
use solidcraft_geom::prelude::*;
use solidcraft_sketch::{LinkGeom, LinkKind};

use super::CommandSpec;
use crate::params::{bad, bool_, expr, num, req_expr, str_, string_list, vec2, vec2_list, vec3};
use crate::{Result, Session};

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.tool.define", "Define Tool", tool_cmd).icon("hole").params(
        "number (1…9999); kind?: flat_endmill|ball_endmill|drill|thread_mill (default flat_endmill; a thread mill is single-form, \
         its flute_length its reach); diameter (mm); flute_length (mm); description?; flutes?; spindle_rpm?; feed?; plunge_feed?; \
         stepdown?; stepover?",
    ),
    CommandSpec::new("cam.tool.remove", "Remove Tool", tool_remove).icon("delete").params("number"),
    CommandSpec::new("cam.setup", "CAM Setup", setup_cmd).icon("settings").params(
        "name?: Setup 1, Setup 2, … when omitted; work_offset?: 1…6 (G54…G59, default 1); \
         tool_axis?: [x,y,z] (programmed +Z, default [0,0,1]); \
         x_axis?: [x,y,z] (programmed +X, square to the tool axis; omitted, derived); \
         work_origin?: [x,y,z] mm part zero in the model (default [0,0,0]); \
         stock?: {min:[x,y,z], max:[x,y,z]}; delete?: bool",
    ),
    CommandSpec::new("cam.op.contour", "2D Contour", contour_cmd).icon("cut").params(
        "setup; name; tool (number); sketch?: id or name, with profiles?: as solid.extrude; faces?: [{body, name, at?}]; \
         or outer: [[x,y],…] (or regions: [{outer, holes?}]); holes?: [[[x,y],…]]; \
         side?: outside|inside|on (default outside); climb?: bool (default true); stock_to_leave?; tolerance?; \
         ramp_angle?: deg (default 0); clearance?; retract?; top?; bottom (required unless cut given); stepdown?; \
         feed?; plunge_feed?; spindle_rpm?; coolant?",
    ),
    CommandSpec::new("cam.op.pocket", "2D Pocket", pocket_cmd).icon("hole").params(
        "setup; name; tool (number); sketch?: id or name, with profiles?; faces?; or outer/regions; holes?; \
         stepover? (default half the tool diameter); climb?; stock_to_leave?; tolerance?; ramp_angle?: deg; \
         clearance?; retract?; top?; bottom; stepdown?; feed?; plunge_feed?; spindle_rpm?; coolant?",
    ),
    CommandSpec::new("cam.op.part", "Cut Out Part", part_cmd).icon("cut").params(
        "setup; name; tool (number); sketch?: id or name, with profiles?; faces?; or outer/regions; holes?; \
         material: aluminum|aluminum_soft|brass|acrylic|soft_plastic|hardwood|softwood|acetal|polycarbonate|nylon|peek|fiberglass|carbon_fibre|copper|steel; thickness (of the plate); \
         tier?: careful|standard|bold (default standard); top? (the plate's top, default 0); finish_stock? (default 0.2 mm); \
         break_through? (below the plate, default 0.2 mm); coolant?: bool (default true); \
         hold?: tabs|none (default tabs: three to eight holding tabs are left round the outside); \
         pockets?: [{sketch | faces | outer | regions, depth}] (recesses cut depth deep from the top, before the openings; \
         what is drawn inside one is left standing); \
         threads?: [{at: [x, y], thread}] with thread_mill (a defined thread mill's number, or thread_mill_diameter as cam.cut_out) \
         and thread_fit? as cam.cut_out; openings?: [{at: [x, y], inside: leave|mill}] as cam.cut_out; \
         stock?: as cam.cut_out (steel only); \
         machine?: (default flexihal-router; what the plan is tried on, cam.post names the one it is written for) → \
         {setup, operation, cuts: [names in cutting order], issues, stock?}. Every opening the tool fits is cut, nearest \
         first: milled away, or cut round its edge with the piece inside left when that piece would hold a 25.4 mm circle; \
         then the outside is, at the machine's feeds; the cuts are planned again when posting.",
    ),
    CommandSpec::new("cam.cut_out", "Cut Out Part to G-code", cut_out_cmd).icon("cut").params(
        "sketch?: id or name (default the newest sketch), with profiles?; faces?; or outer/regions; holes?; \
         material: aluminum|aluminum_soft|brass|acrylic|soft_plastic|hardwood|softwood|acetal|polycarbonate|nylon|peek|fiberglass|carbon_fibre|copper|steel; thickness (of the plate); \
         tool?: number of a defined tool, or tool_diameter with flutes? (default 1) and flute_length? (default 3 diameters): \
         a tool of that size is used, or defined under the next free number; tier?: careful|standard|bold; hold?: tabs|none; pockets?: [{sketch, depth}] as cam.op.part; \
         threads?: [{at: [x, y], thread}] (a round opening by its centre in the setup's XY, as cam.holes lists them, and a thread: \
         10-24|10-32|1/4-20|1/4-28|5/16-18|5/16-24|3/8-16|3/8-24|M5|M6|M8|M10; the opening is bored at the thread's size, not as drawn), \
         with thread_mill?: number of a defined thread mill, or thread_mill_diameter with thread_mill_flutes? (default 3) and \
         thread_mill_reach? (default 3 diameters): a single-form 60° thread mill, used or defined as the cutter is; \
         thread_fit? (added to the threads' major diameter, -0.2 to 0.5 mm, default 0: above 0 loosens them); \
         openings?: [{at: [x, y], inside: leave|mill}] (an opening by a point inside it in the setup's XY, as cam.holes lists \
         `pieces`: leave cuts it round its edge and leaves the piece inside where it lies, with no tabs, so the plate must be \
         stuck down under it; mill mills it away whole; an opening not named is left when its piece would hold a 25.4 mm \
         circle and milled away when not; not for steel); \
         stock?: {kind: blank, allowance? (left on every edge of the part's own shape, default 2 mm)} | {kind: block, size: [x, y] \
         (a rectangle centred on the part)}, either with drilled? (the diameter of the holes drilled first at the centres of round \
         openings) and flip?: {pin_diameter, pins?: [[x, y], [x, y]]} (cut from both sides when the cutter's flutes do not reach \
         through: the part is turned over left to right on two pins of that diameter in two of its round openings, named by their \
         centres as drawn, else the two farthest apart): what a steel part is cut from (steel only, and steel's default is a blank; \
         steel has no hold, pockets or threads); \
         name?: the operation's (default the sketch's name); setup?: (default Router, made when missing: work zero at the \
         sketch origin, Z 0 on the plate's top); machine?: (default flexihal-router); path?: file the G-code is written to; \
         dry_run?: bool (plan and check only: nothing is kept in the design or written); \
         paths?: bool (also reply paths: [{name, points: [[x, y, z, cutting 1|0]]}] in model coordinates, to draw) → \
         {setup, operation, tool, cuts: [{name, rpm, feed}] in cutting order, issues, extents, gcode, readback, path?, \
         thread?: {name, tool, cuts, issues, extents, gcode, readback, path?}, \
         outside?: {name, tool, cuts, issues, extents, gcode, readback, path?}, stock?: {kind, min: [x, y], max: [x, y], margin}, \
         stage?, programs?: [{stage, name, tool, cuts, issues, extents, gcode, readback, path?}], pins?: [[x, y], [x, y]]}. \
         One step from a drawn outline to a \
         checked program of that part alone: the part is kept in the setup as cam.op.part would keep it. With threads there are \
         two programs, one a cutter (the thread mill is zeroed anew): the reply's own and `thread`, written with `-1-cut` and \
         `-2-thread` put before the path's extension, both checked before either is written. Steel is cut in narrow side \
         passes only, from the stock told: its openings that have a hole to start in, then its outside, as two programs with \
         the same cutter and zero and a change of hold between them: the reply's own (the openings) and `outside`, written with \
         `-1-holes` and `-2-outside` before the extension; `stock` is where the stock is to lie in the setup's XY, within `margin`. \
         Cut from both sides it is five: `-0-pins` (the pins' holes bored in the board at `pins`, with Z zero on the board), \
         `-1-holes`, `-2-outside`, then turned over `-3-holes-flipped` and `-4-outside-flipped`. The reply's own program is the \
         first run and says its `stage`; `programs` are those after it, in the order run.",
    ),
    CommandSpec::new("cam.holes", "List Part Holes", holes_cmd).icon("hole").noundo().params(
        "sketch?: id or name (default the newest sketch), with profiles?; faces?; or outer/regions; holes?; setup?: (default Router); \
         tool_diameter?: a cutter's, with finish_stock? (default 0.2 mm) → \
         {holes: [{name, at: [x, y], diameter}], threads: [names], pieces?: [{name, at: [x, y], diameter?, leave}]}: the part's \
         round openings as cam.cut_out names them, their centres in the setup's XY (mm): the holes a thread can be milled in, \
         and the threads cam.cut_out mills. With a cutter told, `pieces` are the openings it leaves a piece in when it cuts \
         round their edge, each by a point inside it (its centre when round, with its diameter), and whether cam.cut_out \
         leaves that piece unasked (`leave`) or mills the opening away.",
    ),
    CommandSpec::new("cam.carve", "Carve Solid to G-code", carve_cmd).icon("cut").noundo().params(
        "body?: name (default the design's only body); \
         material: aluminum|aluminum_soft|brass|acrylic|soft_plastic|hardwood|softwood|acetal|polycarbonate|nylon|peek|fiberglass|carbon_fibre|copper; \
         tool_diameter, with flutes? (default 1) and flute_length? (default 3 diameters): the flat end mill that roughs and cuts the walls; \
         finish_diameter?, with finish_kind?: ball|flat (default ball), finish_flutes? (default 2) and finish_flute_length? \
         (default 3 diameters): the cutter of the finishing passes (left out, the roughing cutter makes them); \
         tier?: careful|standard|bold; margin? (the roughing cutter's centre goes this far beyond the part, default 6 mm); \
         stock_top? (stock above the part's highest point, default 0.5 mm); finish_stock? (default 0.3 mm); \
         skin? (left under the part so it stays on the block, default 0.5 mm; 0 cuts it free); \
         finish_stepover? (default a tenth of a ball end mill's diameter, a third of a flat one's); coolant?: bool (default true); \
         machine?: (default flexihal-router); path?: file the G-code is written to (with two cutters one file each, \
         `-1-rough` and `-2-finish` put before the extension); dry_run?: bool (plan and check only: nothing is written); \
         paths?: bool (also reply paths: [{name, points: [[x, y, z, cutting 1|0]]}] in model coordinates, to draw) → \
         {body, block: {min, max} (model coordinates; the stock must be at least this large), zero: [x, y, z] (the work zero in \
         the model: the block's low X, low Y corner on its top), programs: [{name, tool, cuts: [{name, rpm, feed}], gcode, \
         readback, extents, issues, path?}] one a cutter, in cutting order, issues}. The body is carved from above \
         (the model's +Z) as it lies: roughing level by level, the walls, then finishing passes side by side. What the \
         tool cannot see from above is not cut. Nothing is kept in the design.",
    ),
    CommandSpec::new("cam.op.remove", "Remove CAM Operation", delete_op).icon("delete").params("setup; name"),
    CommandSpec::new("cam.post", "Post Process", post_cmd).icon("export").noundo().params(
        "setup; post?: grblhal | rs274 | name of a saved post (default rs274, or the machine's own); \
         machine?: flexihal-router (the default when the setup cuts out a part; its post, and its checks: spindle range, feeds and arcs it can follow, codes and \
         machine-coordinate moves its controller refuses); machine_origin?: [x,y,z] the work zero in machine coordinates \
         (checks travel when the machine's is known); program?: name (default the setup's); \
         tool?: number (only the operations that tool cuts; a setup whose part has threads is posted one cutter at a time, \
         since the thread mill is zeroed anew); stage?: pins|holes|outside|holes_flipped|outside_flipped (a steel part's \
         programs, posted one at a time: the hold is changed between them); \
         path?: file the G-code is written to, once it has passed every check → \
         {gcode, extension, post, operations, readback, extents: {min, max} of all motion in work coordinates, \
         machine?, issues?, path?}. G-code is always read back and checked \
         against the toolpaths; with a machine, an issue that would stop the program is an error.",
    ),
    CommandSpec::new("cam.feeds", "Feeds and Speeds", feeds_cmd).icon("settings").params(
        "material: aluminum|aluminum_soft|brass|acrylic|soft_plastic|hardwood|softwood|acetal|polycarbonate|nylon|peek|fiberglass|carbon_fibre|copper|steel \
         (steel: adaptive and finish only); kind: slot|pocket|adaptive|finish|bore; tool?: number of a defined tool, or diameter (mm) with flutes? (default 1); \
         tier?: careful|standard|bold (default standard); rpm?; width?; depth? (mm; for a bore the helix pitch); \
         machine?: (default flexihal-router); apply?: bool (write the speed, feeds, depth and width into the tool) → \
         {recipe: {rpm, feed, ramp_feed, width, depth, chip_thickness, cut_power, spindle_power, warnings, …}}. \
         A starting point for a test cut, not a proven recipe.",
    ),
    CommandSpec::new("cam.list", "List CAM", list_cmd).icon("list").noundo().params("→ tools, setups (with operations) and saved posts"),
];

fn tool_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.tool.define";
    let number = num(p, "number")
        .filter(|n| *n >= 1.0 && *n <= 9999.0 && n.fract() == 0.0)
        .map(|n| n as u32)
        .ok_or_else(|| bad(cmd, "`number` must be an integer 1…9999"))?;
    let kind = match str_(p, "kind").unwrap_or("flat_endmill") {
        "flat_endmill" => ToolKind::FlatEndmill,
        "ball_endmill" => ToolKind::BallEndmill,
        "drill" => ToolKind::Drill,
        "thread_mill" => ToolKind::ThreadMill,
        other => return Err(bad(cmd, format!("unknown tool kind `{other}` (flat_endmill, ball_endmill, drill, thread_mill)"))),
    };
    let diameter = num(p, "diameter").ok_or_else(|| bad(cmd, "`diameter` is required (mm)"))?;
    let flute_length = num(p, "flute_length").ok_or_else(|| bad(cmd, "`flute_length` is required (mm)"))?;
    let mut tool = Tool::new(number, kind, diameter, flute_length);
    if let Some(d) = str_(p, "description") {
        tool.description = d.chars().take(256).collect();
    }
    if let Some(f) = num(p, "flutes").filter(|n| *n >= 1.0 && *n <= 100.0 && n.fract() == 0.0) {
        tool.flutes = f as u32;
    }
    tool.spindle_rpm = num(p, "spindle_rpm").or(tool.spindle_rpm);
    tool.feed = num(p, "feed").or(tool.feed);
    tool.plunge_feed = num(p, "plunge_feed").or(tool.plunge_feed);
    tool.stepdown = num(p, "stepdown").or(tool.stepdown);
    tool.stepover = num(p, "stepover").or(tool.stepover);
    tool.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let doc = s.doc_mut();
    if doc.cam.tools.len() >= MAX_TOOLS && !doc.cam.tools.iter().any(|t| t.number == number) {
        return Err(bad(cmd, format!("a design has at most {MAX_TOOLS} tools")));
    }
    match doc.cam.tools.iter_mut().find(|t| t.number == number) {
        Some(slot) => *slot = tool.clone(),
        None => doc.cam.tools.push(tool.clone()),
    }
    doc.cam.tools.sort_by_key(|t| t.number);
    Ok(json!({"tool": tool}))
}

fn tool_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.tool.remove";
    let number = num(p, "number")
        .filter(|n| *n >= 1.0 && *n <= 9999.0 && n.fract() == 0.0)
        .map(|n| n as u32)
        .ok_or_else(|| bad(cmd, "`number` must be an integer 1…9999"))?;
    let doc = s.doc_mut();
    if doc.cam.setups.iter().any(|setup| setup.operations.iter().any(|op| op.tool() == number)) {
        return Err(bad(cmd, format!("tool {number} is used by an operation")));
    }
    let before = doc.cam.tools.len();
    doc.cam.tools.retain(|t| t.number != number);
    if doc.cam.tools.len() == before {
        return Err(bad(cmd, format!("no tool {number}")));
    }
    Ok(json!({"deleted": number}))
}

fn setup_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.setup";
    let named = str_(p, "name").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128).map(str::to_string);
    if bool_(p, "delete").unwrap_or(false) {
        let name = named.ok_or_else(|| bad(cmd, "`name` is required to delete a setup"))?;
        let doc = s.doc_mut();
        let before = doc.cam.setups.len();
        doc.cam.setups.retain(|x| x.name != name);
        if doc.cam.setups.len() == before {
            return Err(bad(cmd, format!("no setup `{name}`")));
        }
        return Ok(json!({"deleted": name}));
    }
    let name = named.unwrap_or_else(|| s.doc.cam.unused_setup_name());
    let existing = s.doc.cam.setup(&name).cloned();
    let work_offset = num(p, "work_offset").map_or(existing.as_ref().map(|e| e.work_offset).unwrap_or(1), |n| n as u8);
    let tool_axis = match p.get("tool_axis") {
        Some(v) => {
            let a = vec3(v).ok_or_else(|| bad(cmd, "`tool_axis` must be [x, y, z]"))?;
            [a.x, a.y, a.z]
        }
        None => existing.as_ref().map(|e| e.tool_axis).unwrap_or([0.0, 0.0, 1.0]),
    };
    let work_origin = match p.get("work_origin") {
        Some(v) => {
            let a = vec3(v).ok_or_else(|| bad(cmd, "`work_origin` must be [x, y, z]"))?;
            [a.x, a.y, a.z]
        }
        None => existing.as_ref().map(|e| e.work_origin).unwrap_or([0.0, 0.0, 0.0]),
    };
    let x_axis = match p.get("x_axis") {
        Some(v) => {
            let a = vec3(v).ok_or_else(|| bad(cmd, "`x_axis` must be [x, y, z]"))?;
            Some([a.x, a.y, a.z])
        }
        None => existing.as_ref().and_then(|e| e.x_axis),
    };
    let stock = match p.get("stock") {
        None => existing.as_ref().and_then(|e| e.stock),
        Some(v) if v.get("min").is_some() => Some(stock_box(cmd, v)?),
        Some(_) => existing.as_ref().and_then(|e| e.stock),
    };
    let mut setup = CamSetup::new(&name);
    setup.work_offset = work_offset;
    setup.tool_axis = tool_axis;
    setup.x_axis = x_axis;
    setup.work_origin = work_origin;
    setup.stock = stock;
    setup.stock_spec = parse_value(cmd, p, "stock_spec", existing.as_ref().map(|e| e.stock_spec.clone()).unwrap_or_default())?;
    setup.wcs = parse_value(cmd, p, "wcs", existing.as_ref().map(|e| e.wcs.clone()).unwrap_or_default())?;
    setup.wcs_orientation = parse_value(cmd, p, "wcs_orientation", existing.as_ref().map(|e| e.wcs_orientation).unwrap_or_default())?;
    setup.wcs_origin_mode =
        parse_value(cmd, p, "wcs_origin_mode", existing.as_ref().map(|e| e.wcs_origin_mode).unwrap_or(WcsOriginMode::SelectedPoint))?;
    setup.box_point = parse_value(cmd, p, "box_point", existing.as_ref().map(|e| e.box_point).unwrap_or_default())?;
    setup.flip_z = bool_(p, "flip_z").unwrap_or(existing.as_ref().map(|e| e.flip_z).unwrap_or(false));
    setup.flip_x = bool_(p, "flip_x").unwrap_or(existing.as_ref().map(|e| e.flip_x).unwrap_or(false));
    setup.model_bodies = if p.get("model_bodies").is_some() {
        string_list(cmd, p, "model_bodies")?
    } else {
        existing.as_ref().map(|e| e.model_bodies.clone()).unwrap_or_default()
    };
    setup.operation_type = parse_value(cmd, p, "operation_type", existing.as_ref().map(|e| e.operation_type).unwrap_or_default())?;
    setup.post_opts = parse_value(cmd, p, "post_opts", existing.as_ref().map(|e| e.post_opts.clone()).unwrap_or_default())?;
    setup.machine = match p.get("machine") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Null) => None,
        Some(_) => return Err(bad(cmd, "`machine` must be a name or null")),
        None => existing.as_ref().and_then(|e| e.machine.clone()),
    };
    setup.post = match p.get("post") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Null) => None,
        Some(_) => return Err(bad(cmd, "`post` must be a name or null")),
        None => existing.as_ref().and_then(|e| e.post.clone()),
    };
    if p.get("wcs").is_some() {
        setup.work_origin = setup.wcs.origin;
        setup.tool_axis = setup.wcs.z_axis();
        setup.x_axis = Some(setup.wcs.x_axis);
    } else if existing.is_none() {
        setup.wcs.origin = setup.work_origin;
    }
    if (1..=6).contains(&setup.post_opts.wcs_offset) && p.get("post_opts").is_some() && p.get("work_offset").is_none() {
        setup.work_offset = setup.post_opts.wcs_offset as u8;
    }
    if let Some(existing) = &existing {
        setup.operations = existing.operations.clone();
    }
    setup.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let doc = s.doc_mut();
    if doc.cam.setups.len() >= MAX_SETUPS && !doc.cam.setups.iter().any(|x| x.name == name) {
        return Err(bad(cmd, format!("a design has at most {MAX_SETUPS} setups")));
    }
    match doc.cam.setups.iter_mut().find(|x| x.name == name) {
        Some(slot) => {
            let operations = std::mem::take(&mut slot.operations);
            *slot = setup.clone();
            slot.operations = operations;
        }
        None => doc.cam.setups.push(setup.clone()),
    }
    Ok(json!({"setup": setup_json(s.doc.cam.setup(&name).unwrap_or(&setup))}))
}

fn parse_value<T: serde::de::DeserializeOwned>(cmd: &str, p: &Value, k: &str, fallback: T) -> Result<T> {
    match p.get(k) {
        None => Ok(fallback),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| bad(cmd, format!("`{k}`: {e}"))),
    }
}

fn stock_box(cmd: &str, v: &Value) -> Result<StockBox> {
    let min = v.get("min").and_then(Value::as_array).filter(|a| a.len() == 3);
    let max = v.get("max").and_then(Value::as_array).filter(|a| a.len() == 3);
    let (Some(min), Some(max)) = (min, max) else {
        return Err(bad(cmd, "`stock` must be {min:[x,y,z], max:[x,y,z]}"));
    };
    let parse = |a: &[Value]| -> Result<[f64; 3]> {
        Ok([
            a[0].as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd, "stock coordinates must be finite"))?,
            a[1].as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd, "stock coordinates must be finite"))?,
            a[2].as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd, "stock coordinates must be finite"))?,
        ])
    };
    let box_ = StockBox { min: parse(min)?, max: parse(max)? };
    box_.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok(box_)
}

fn contour_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    op_cmd(s, p, "cam.op.contour", true)
}

fn pocket_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    op_cmd(s, p, "cam.op.pocket", false)
}

fn op_cmd(s: &mut Session, p: &Value, cmd: &str, is_contour: bool) -> Result<Value> {
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "`setup` is required"))?.to_string();
    let name = str_(p, "name").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128).ok_or_else(|| bad(cmd, "`name` is required"))?.to_string();
    let tool_n =
        num(p, "tool").filter(|n| *n >= 1.0 && n.fract() == 0.0).map(|n| n as u32).ok_or_else(|| bad(cmd, "`tool` must be a tool number"))?;
    let tool = s.doc.cam.tool(tool_n).cloned().ok_or_else(|| bad(cmd, format!("no tool {tool_n} (cam.tool.define first)")))?;
    let geometry = geometry_param(s, cmd, p)?;
    let cut = cut_param(cmd, p, &tool)?;
    let spindle_rpm = num(p, "spindle_rpm").or(tool.spindle_rpm);
    let coolant = bool_(p, "coolant").unwrap_or(false);
    let op = if is_contour {
        let mut params = default_contour_params();
        if let Some(side) = str_(p, "side") {
            params.side = parse_side(cmd, side)?;
        }
        if let Some(c) = bool_(p, "climb") {
            params.climb = c;
        }
        if let Some(v) = expr(p, "stock_to_leave") {
            params.stock_to_leave = v;
        }
        if let Some(v) = expr(p, "tolerance") {
            params.tolerance = v;
        }
        if let Some(v) = expr(p, "ramp_angle") {
            params.ramp_angle = v;
        }
        CamOperation::Contour { name: name.clone(), tool: tool_n, geometry, params, cut, spindle_rpm, coolant }
    } else {
        let stepover = match expr(p, "stepover") {
            Some(e) => e,
            None => match tool.stepover {
                Some(v) => Expr::new(format!("{v} mm")),
                None => Expr::new(format!("{} mm", tool.diameter * 0.5)),
            },
        };
        let mut params = default_pocket_params(stepover);
        if let Some(c) = bool_(p, "climb") {
            params.climb = c;
        }
        if let Some(v) = expr(p, "stock_to_leave") {
            params.stock_to_leave = v;
        }
        if let Some(v) = expr(p, "tolerance") {
            params.tolerance = v;
        }
        if let Some(v) = expr(p, "ramp_angle") {
            params.ramp_angle = v;
        }
        CamOperation::Pocket { name: name.clone(), tool: tool_n, geometry, params, cut, spindle_rpm, coolant }
    };
    op.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let setup = s.doc.cam.setup(&setup_name).cloned().ok_or_else(|| bad(cmd, format!("no setup `{setup_name}` (cam.setup first)")))?;
    build_path(s, &setup, &op).map_err(|e| bad(cmd, e))?;
    store_op(s, cmd, &setup_name, op)?;
    Ok(json!({"setup": setup_name, "operation": name}))
}

/// Puts `op` in the setup, in place of the operation of its name if there is one.
fn store_op(s: &mut Session, cmd: &str, setup_name: &str, op: CamOperation) -> Result<()> {
    let doc = s.doc_mut();
    let setup = doc.cam.setup_mut(setup_name).ok_or_else(|| bad(cmd, format!("no setup `{setup_name}` (cam.setup first)")))?;
    if let Some(slot) = setup.operations.iter_mut().find(|o| o.name() == op.name()) {
        *slot = op;
    } else {
        if setup.operations.len() >= MAX_OPS {
            return Err(bad(cmd, format!("a setup has at most {MAX_OPS} operations")));
        }
        setup.operations.push(op);
    }
    Ok(())
}

fn part_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.op.part";
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "`setup` is required"))?.to_string();
    let name = str_(p, "name").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128).ok_or_else(|| bad(cmd, "`name` is required"))?.to_string();
    let tool = num(p, "tool").filter(|n| *n >= 1.0 && n.fract() == 0.0).map(|n| n as u32).ok_or_else(|| bad(cmd, "`tool` must be a tool number"))?;
    let cutter = s.doc.cam.tool(tool).cloned().ok_or_else(|| bad(cmd, format!("no tool {tool} (cam.tool.define first)")))?;
    let material: Material = word(cmd, p, "material", "aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre, copper or steel")?
        .ok_or_else(|| bad(cmd, "`material` is required: aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre, copper or steel"))?;
    let stock = stock_param(cmd, p, material)?;
    let tier: Tier = word(cmd, p, "tier", "careful, standard or bold")?.unwrap_or_default();
    let machine = machine_named(cmd, str_(p, "machine").unwrap_or(DEFAULT_MACHINE))?;
    let threads = threads_param(cmd, p)?;
    let (mill, new_mill) = match threads.is_empty() {
        true => (None, false),
        false => thread_mill_param(s, cmd, p, &[tool]).map(|(mill, new)| (Some(mill), new))?,
    };
    let op = CamOperation::Part {
        name: name.clone(),
        tool,
        geometry: geometry_param(s, cmd, p)?,
        material,
        thickness: req_expr(cmd, p, "thickness")?,
        tier,
        top: expr(p, "top").unwrap_or_else(|| Expr::new("0 mm")),
        finish_stock: expr(p, "finish_stock").unwrap_or_else(|| Expr::new("0.2 mm")),
        break_through: expr(p, "break_through").unwrap_or_else(|| Expr::new("0.2 mm")),
        // Steel is cut with an air blast, which is not the controller's to switch.
        coolant: bool_(p, "coolant").unwrap_or(stock.is_none()),
        hold: word(cmd, p, "hold", "tabs or none")?.unwrap_or_default(),
        pockets: pockets_param(s, cmd, p)?,
        threads,
        thread_tool: mill.as_ref().map(|m| m.number),
        thread_fit: expr(p, "thread_fit").unwrap_or_else(|| Expr::new("0 mm")),
        openings: openings_param(cmd, p)?,
        stock,
    };
    op.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let setup = s.doc.cam.setup(&setup_name).cloned().ok_or_else(|| bad(cmd, format!("no setup `{setup_name}` (cam.setup first)")))?;
    let plan = plan_op(s, &setup, &op, &cutter, mill.as_ref(), &machine).map_err(|e| bad(cmd, e))?;
    if let Some(stop) = plan.issues.iter().find(|i| i.severity == Severity::Error) {
        return Err(bad(cmd, stop.message.clone()));
    }
    let stock_reply = stock_told(&op, plan.steel.as_ref());
    store_op(s, cmd, &setup_name, op)?;
    // Once the part is kept nothing can refuse: its new thread mill is kept with it.
    if let (Some(mill), true) = (mill, new_mill) {
        let doc = s.doc_mut();
        doc.cam.tools.push(mill);
        doc.cam.tools.sort_by_key(|t| t.number);
    }
    let mut out = json!({
        "setup": setup_name,
        "operation": name,
        "cuts": plan.operations.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(),
        "issues": plan.issues,
    });
    if let Some(told) = stock_reply {
        out["stock"] = told;
    }
    Ok(out)
}

/// A steel part's stock: `stock: {kind: blank, allowance?} | {kind: block, size: [x, y]}`, either
/// with `drilled?`. Steel without one is a blank with 2 mm left on its edges; no other material
/// has one. Steel has no holding tabs, pockets or threads: one asked for is refused here.
fn stock_param(cmd: &str, p: &Value, material: Material) -> Result<Option<CamPartStock>> {
    let given = p.get("stock").filter(|v| !v.is_null());
    if !material.side_cuts_only() {
        return match given {
            Some(_) => Err(bad(cmd, "`stock` is for steel only: every other material is cut from plate")),
            None => Ok(None),
        };
    }
    if p.get("hold").and_then(Value::as_str) == Some("tabs") {
        return Err(bad(
            cmd,
            "steel has no holding tabs: its outside is cut in a second program, with the part held through its openings or stuck down",
        ));
    }
    for key in ["pockets", "threads"] {
        if p.get(key).and_then(Value::as_array).is_some_and(|list| !list.is_empty()) {
            return Err(bad(cmd, format!("steel has no {key}: it is cut in side passes only")));
        }
    }
    let Some(stock) = given else {
        return Ok(Some(CamPartStock { shape: CamStockShape::Blank { allowance: Expr::new("2 mm") }, drilled: None, flip: None }));
    };
    if !stock.is_object() {
        return Err(bad(cmd, "`stock` must be {kind: blank, allowance?} or {kind: block, size: [x, y]}, either with drilled?"));
    }
    let length = |v: Option<&Value>| v.and_then(|v| expr(&json!({"v": v}), "v"));
    let shape = match stock.get("kind").and_then(Value::as_str) {
        Some("blank") => match stock.get("allowance").filter(|v| !v.is_null()) {
            None => CamStockShape::Blank { allowance: Expr::new("2 mm") },
            Some(v) => CamStockShape::Blank { allowance: length(Some(v)).ok_or_else(|| bad(cmd, "`stock.allowance` must be a length"))? },
        },
        Some("block") => {
            let size = stock.get("size").and_then(Value::as_array).filter(|a| a.len() == 2);
            match size.map(|a| (length(a.first()), length(a.get(1)))) {
                Some((Some(x), Some(y))) => CamStockShape::Block { size: [x, y] },
                _ => return Err(bad(cmd, "`stock.size` must be [x, y], the block's size")),
            }
        }
        _ => return Err(bad(cmd, "`stock.kind` must be blank or block")),
    };
    let drilled = match stock.get("drilled").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(length(Some(v)).ok_or_else(|| bad(cmd, "`stock.drilled` must be a diameter"))?),
    };
    let flip = match stock.get("flip").filter(|v| !v.is_null()) {
        None => None,
        Some(flip) if flip.is_object() => {
            let pin_diameter = length(flip.get("pin_diameter"))
                .ok_or_else(|| bad(cmd, "`stock.flip.pin_diameter` must be a diameter: that of the two pins the part is turned over on"))?;
            let pins = match flip.get("pins").filter(|v| !v.is_null()) {
                None => None,
                Some(list) => {
                    let at = |v: Option<&Value>| -> Option<[f64; 2]> {
                        let at = v?.as_array().filter(|a| a.len() == 2)?;
                        Some([at.first()?.as_f64()?, at.get(1)?.as_f64()?])
                    };
                    match list.as_array().filter(|a| a.len() == 2).map(|a| (at(a.first()), at(a.get(1)))) {
                        Some((Some(a), Some(b))) => Some([a, b]),
                        _ => return Err(bad(cmd, "`stock.flip.pins` must be [[x, y], [x, y]]: the centres of two round openings")),
                    }
                }
            };
            Some(CamPartFlip { pin_diameter, pins })
        }
        Some(_) => return Err(bad(cmd, "`stock.flip` must be {pin_diameter, pins?}")),
    };
    Ok(Some(CamPartStock { shape, drilled, flip }))
}

/// Where a steel part's stock is to lie in the setup's XY, as a reply tells it: its kind, its
/// low and high corners as it was said, and how closely it must be placed.
fn stock_told(op: &CamOperation, steel: Option<&SteelStages>) -> Option<Value> {
    let (CamOperation::Part { stock: Some(stock), .. }, Some([lo, hi])) = (op, steel.and_then(|stages| stages.stock)) else { return None };
    let kind = match stock.shape {
        CamStockShape::Blank { .. } => "blank",
        CamStockShape::Block { .. } => "block",
    };
    Some(json!({"kind": kind, "min": [lo.x, lo.y], "max": [hi.x, hi.y], "margin": STOCK_MARGIN}))
}

/// A part's pockets: `pockets: [{sketch | faces | outer | regions, depth}]`.
fn pockets_param(s: &Session, cmd: &str, p: &Value) -> Result<Vec<CamPartPocket>> {
    let list = match p.get("pockets") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(bad(cmd, "`pockets` must be a list of {sketch, depth}")),
    };
    if list.len() > solidcraft_doc::cam::MAX_PART_POCKETS {
        return Err(bad(cmd, format!("a part has at most {} pocket depths", solidcraft_doc::cam::MAX_PART_POCKETS)));
    }
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        if !entry.is_object() {
            return Err(bad(cmd, "each of `pockets` must be {sketch, depth}"));
        }
        let depth =
            expr(entry, "depth").ok_or_else(|| bad(cmd, format!("a pocket's `depth` {}", crate::params::expr_problem(entry.get("depth")))))?;
        out.push(CamPartPocket { geometry: geometry_param(s, cmd, entry)?, depth });
    }
    Ok(out)
}

/// A part's threads: `threads: [{at: [x, y], thread}]`, each a round opening by its centre in
/// the setup's XY and a thread's name.
fn threads_param(cmd: &str, p: &Value) -> Result<Vec<CamPartThread>> {
    let list = match p.get("threads") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(bad(cmd, "`threads` must be a list of {at: [x, y], thread}")),
    };
    if list.len() > MAX_PART_THREADS {
        return Err(bad(cmd, format!("a part has at most {MAX_PART_THREADS} threads")));
    }
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        if !entry.is_object() {
            return Err(bad(cmd, "each of `threads` must be {at: [x, y], thread}"));
        }
        let at = entry.get("at").and_then(vec2).ok_or_else(|| bad(cmd, "a thread's `at` must be [x, y], its hole's centre (mm)"))?;
        let known = || THREADS.iter().map(|t| t.name).collect::<Vec<_>>().join(", ");
        let name = str_(entry, "thread").ok_or_else(|| bad(cmd, format!("a thread's `thread` must be its name ({})", known())))?;
        let thread =
            find_thread(name).ok_or_else(|| bad(cmd, format!("unknown thread `{}` ({})", name.chars().take(32).collect::<String>(), known())))?;
        out.push(CamPartThread { at: [at.x, at.y], thread: thread.name.to_string() });
    }
    Ok(out)
}

/// The openings a part is told what to do with: `openings: [{at: [x, y], inside: leave | mill}]`,
/// `at` a point inside the opening in the setup's XY.
fn openings_param(cmd: &str, p: &Value) -> Result<Vec<CamPartOpening>> {
    let list = match p.get("openings") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(bad(cmd, "`openings` must be a list of {at: [x, y], inside: leave|mill}")),
    };
    if list.len() > MAX_PART_OPENINGS {
        return Err(bad(cmd, format!("a part has at most {MAX_PART_OPENINGS} openings told what to do")));
    }
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        if !entry.is_object() {
            return Err(bad(cmd, "each of `openings` must be {at: [x, y], inside: leave|mill}"));
        }
        let at = entry.get("at").and_then(vec2).ok_or_else(|| bad(cmd, "an opening's `at` must be [x, y], a point inside it (mm)"))?;
        let inside: Inside = word(cmd, entry, "inside", "leave or mill")?.ok_or_else(|| bad(cmd, "an opening's `inside` must be leave or mill"))?;
        out.push(CamPartOpening { at: [at.x, at.y], inside });
    }
    Ok(out)
}

/// The thread mill a part's threads are milled with, and whether it is new to the design: a
/// defined one by number (`thread_mill`), or a single-form one of the size given
/// (`thread_mill_diameter`, `thread_mill_flutes`, `thread_mill_reach`), which is the design's
/// own when it has one of that size and else gets the next free number not among `taken`.
fn thread_mill_param(s: &Session, cmd: &str, p: &Value, taken: &[u32]) -> Result<(Tool, bool)> {
    if p.get("thread_mill").is_some_and(|v| !v.is_null()) {
        let n = num(p, "thread_mill")
            .filter(|n| *n >= 1.0 && n.fract() == 0.0)
            .map(|n| n as u32)
            .ok_or_else(|| bad(cmd, "`thread_mill` must be a tool number"))?;
        let tool = s.doc.cam.tool(n).cloned().ok_or_else(|| bad(cmd, format!("no tool {n} (give `thread_mill_diameter` to define one)")))?;
        if tool.kind != ToolKind::ThreadMill || taken.contains(&n) {
            return Err(bad(cmd, format!("tool {n} is not a thread mill")));
        }
        return Ok((tool, false));
    }
    let Some(d) = length_param(s, cmd, p, "thread_mill_diameter")? else {
        return Err(bad(cmd, "threads need a thread mill: give `thread_mill` (a defined thread mill's number) or `thread_mill_diameter`"));
    };
    let flutes = match p.get("thread_mill_flutes") {
        None | Some(Value::Null) => 3,
        Some(_) => num(p, "thread_mill_flutes")
            .filter(|n| *n >= 1.0 && *n <= 100.0 && n.fract() == 0.0)
            .map(|n| n as u32)
            .ok_or_else(|| bad(cmd, "`thread_mill_flutes` must be a whole number 1…100"))?,
    };
    let reach = length_param(s, cmd, p, "thread_mill_reach")?.unwrap_or(3.0 * d);
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-9;
    let known = s.doc.cam.tools.iter().find(|t| {
        t.kind == ToolKind::ThreadMill
            && same(t.diameter, d)
            && same(t.flute_length, reach)
            && t.flutes == flutes
            && t.thread_pitch.is_none()
            && !taken.contains(&t.number)
    });
    if let Some(tool) = known {
        return Ok((tool.clone(), false));
    }
    let number = (1..=9999u32).find(|n| s.doc.cam.tool(*n).is_none() && !taken.contains(n)).ok_or_else(|| bad(cmd, "no tool number is free"))?;
    if s.doc.cam.tools.len() + taken.iter().filter(|n| s.doc.cam.tool(**n).is_none()).count() >= MAX_TOOLS {
        return Err(bad(cmd, format!("a design has at most {MAX_TOOLS} tools")));
    }
    let mut tool = Tool::new(number, ToolKind::ThreadMill, d, reach);
    tool.flutes = flutes;
    tool.description = format!("{d} mm thread mill, {flutes} flute{}", if flutes == 1 { "" } else { "s" });
    tool.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok((tool, true))
}

/// The machine a part is planned for when none is named.
const DEFAULT_MACHINE: &str = "flexihal-router";

/// The cuts of a part operation on `machine`, named after it (`Plate: Outside rough`): the
/// cutter's, then those of `thread_mill` when the part has threads.
fn plan_op(
    s: &Session,
    setup: &CamSetup,
    op: &CamOperation,
    tool: &Tool,
    thread_mill: Option<&Tool>,
    machine: &MachineProfile,
) -> std::result::Result<PartPlan, String> {
    let CamOperation::Part {
        name,
        geometry,
        material,
        thickness,
        tier,
        top,
        finish_stock,
        break_through,
        coolant,
        hold,
        pockets,
        threads,
        thread_fit,
        openings,
        stock,
        ..
    } = op
    else {
        return Err(format!("`{}` is not a part operation", op.name()));
    };
    let regions = resolve_geometry(s, setup, geometry)?;
    // The cuts and what is said of them are named after the part.
    let named = |operations: Vec<Operation>, issues: Vec<Issue>, steel| {
        let mut plan = PartPlan { operations, issues, steel };
        for o in &mut plan.operations {
            o.name = format!("{name}: {}", o.name);
        }
        for i in &mut plan.issues {
            i.at = Some(match i.at.take() {
                Some(at) => format!("{name}: {at}"),
                None => name.clone(),
            });
        }
        plan
    };
    // Steel is planned from its stock, in side passes: its openings' cuts, then its outside's.
    if let Some(stock) = stock {
        let shape = match &stock.shape {
            CamStockShape::Blank { allowance } => Stock::Blank { allowance: eval_len(s, allowance, "stock.allowance")? },
            CamStockShape::Block { size: [x, y] } => Stock::Block { size: [eval_len(s, x, "stock.size")?, eval_len(s, y, "stock.size")?] },
        };
        let mut cut = SteelCut::new(eval_len(s, thickness, "thickness")?, shape);
        cut.tier = *tier;
        cut.top = eval_len(s, top, "top")?;
        cut.break_through = eval_len(s, break_through, "break_through")?;
        cut.coolant = *coolant;
        cut.drilled = match &stock.drilled {
            Some(drilled) => Some(eval_len(s, drilled, "stock.drilled")?),
            None => None,
        };
        cut.flip = match &stock.flip {
            Some(flip) => Some(Flip {
                pins: flip.pins.map(|pins| pins.map(|[x, y]| Vec2::new(x, y))),
                pin_diameter: eval_len(s, &flip.pin_diameter, "stock.flip.pin_diameter")?,
            }),
            None => None,
        };
        let plan = plan_steel(&regions, tool, &cut, machine).map_err(|e| e.to_string())?;
        let flipped = plan.flipped.unwrap_or_default();
        let (mut operations, mut stages) = (Vec::new(), Vec::new());
        for (stage, cuts) in [
            (Stage::Pins, plan.pins),
            (Stage::Holes, plan.holes),
            (Stage::Outside, plan.outside),
            (Stage::HolesFlipped, flipped.holes),
            (Stage::OutsideFlipped, flipped.outside),
        ] {
            if !cuts.is_empty() {
                stages.push((stage, cuts.len()));
                operations.extend(cuts);
            }
        }
        return Ok(named(operations, plan.issues, Some(SteelStages { stages, stock: plan.stock_box, pins: plan.pin_places })));
    }
    let mut cut = PartCut::new(*material, eval_len(s, thickness, "thickness")?);
    cut.tier = *tier;
    cut.top = eval_len(s, top, "top")?;
    cut.finish_stock = eval_len(s, finish_stock, "finish_stock")?;
    cut.break_through = eval_len(s, break_through, "break_through")?;
    cut.coolant = *coolant;
    cut.hold = *hold;
    let mut recesses = Vec::with_capacity(pockets.len());
    for pocket in pockets {
        recesses.push(Pocket { regions: resolve_geometry(s, setup, &pocket.geometry)?, depth: eval_len(s, &pocket.depth, "pocket depth")? });
    }
    let threading = match threads.is_empty() {
        true => None,
        false => {
            let mill = thread_mill.ok_or("its threads need a thread mill")?;
            if mill.number == tool.number {
                return Err(format!("tool {} cannot be both the cutter and the thread mill", tool.number));
            }
            let mut holes = Vec::with_capacity(threads.len());
            for t in threads {
                let thread = find_thread(&t.thread).ok_or_else(|| format!("unknown thread `{}`", t.thread.chars().take(32).collect::<String>()))?;
                holes.push(ThreadedHole { center: Vec2::new(t.at[0], t.at[1]), thread });
            }
            Some(Threading { holes, tool: mill.clone(), fit: eval_len(s, thread_fit, "thread_fit")? })
        }
    };
    let choices: Vec<OpeningChoice> = openings.iter().map(|o| OpeningChoice { at: Vec2::new(o.at[0], o.at[1]), inside: o.inside }).collect();
    let plan = plan_part_choosing(&regions, &recesses, threading.as_ref(), &choices, tool, &cut, machine).map_err(|e| e.to_string())?;
    Ok(named(plan.operations, plan.issues, None))
}

/// A part's cuts in the order they are made and what is said of them; of a steel part, also
/// its programs.
struct PartPlan {
    operations: Vec<Operation>,
    issues: Vec<Issue>,
    steel: Option<SteelStages>,
}

fn parse_side(cmd: &str, side: &str) -> Result<CamSide> {
    match side {
        "outside" => Ok(CamSide::Outside),
        "inside" => Ok(CamSide::Inside),
        "on" => Ok(CamSide::On),
        other => Err(bad(cmd, format!("`side` must be outside, inside or on (not `{other}`)"))),
    }
}

fn geometry_param(s: &Session, cmd: &str, p: &Value) -> Result<CamGeometry> {
    if p.get("sketch").is_some() {
        let key = super::sketch_key(p.get("sketch")).ok_or_else(|| bad(cmd, "`sketch` must be a sketch id or name"))?;
        let sketch = match s.doc.find_feature(&key) {
            Some(f) if matches!(f.kind, FeatureKind::Sketch { .. }) => f.id,
            _ => return Err(bad(cmd, format!("no sketch `{key}`"))),
        };
        let profiles = super::feature_profiles(p, cmd)?;
        return Ok(CamGeometry::Sketch { sketch, profiles });
    }
    if let Some(arr) = p.get("faces").and_then(Value::as_array) {
        if arr.is_empty() {
            return Err(bad(cmd, "`faces` is empty"));
        }
        let mut faces = Vec::new();
        for v in arr {
            let body = v.get("body").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "each face needs `body`"))?;
            let name = v.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "each face needs `name`"))?;
            let at = match v.get("at") {
                None => [0.0, 0.0, 0.0],
                Some(a) => {
                    let p = vec3(a).ok_or_else(|| bad(cmd, "`at` must be [x, y, z]"))?;
                    [p.x, p.y, p.z]
                }
            };
            faces.push(CamFaceRef { body: body.to_string(), name: name.to_string(), at });
        }
        return Ok(CamGeometry::Faces { faces });
    }
    Ok(CamGeometry::Polygons { regions: regions_param(cmd, p)? })
}

fn regions_param(cmd: &str, p: &Value) -> Result<Vec<PolygonRegion>> {
    if let Some(arr) = p.get("regions").and_then(Value::as_array) {
        return arr.iter().map(|v| polygon_region(cmd, v)).collect();
    }
    let outer = vec2_list(cmd, p, "outer", solidcraft_doc::cam::MAX_LOOP_POINTS)?;
    if outer.len() < 3 {
        return Err(bad(cmd, "`outer` needs at least 3 points (or pass `sketch`, `faces`, or `regions`)"));
    }
    let holes = match p.get("holes") {
        None => Vec::new(),
        Some(Value::Array(hs)) => hs
            .iter()
            .map(|h| {
                let pts = h.as_array().ok_or_else(|| bad(cmd, "`holes` must be a list of point lists"))?;
                if pts.len() < 3 || pts.len() > solidcraft_doc::cam::MAX_LOOP_POINTS {
                    return Err(bad(cmd, "each hole needs 3 to 10000 points"));
                }
                pts.iter().map(|v| vec2(v).map(|p| [p.x, p.y]).ok_or_else(|| bad(cmd, "hole points must be [x, y]"))).collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(bad(cmd, "`holes` must be a list of point lists")),
    };
    let region = PolygonRegion { outer: outer.into_iter().map(|p| [p.x, p.y]).collect(), holes };
    region.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok(vec![region])
}

fn polygon_region(cmd: &str, v: &Value) -> Result<PolygonRegion> {
    let outer = v
        .get("outer")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(cmd, "each region needs `outer`: [[x,y],…]"))?
        .iter()
        .map(|p| vec2(p).map(|p| [p.x, p.y]).ok_or_else(|| bad(cmd, "region points must be [x, y]")))
        .collect::<Result<Vec<_>>>()?;
    let holes = match v.get("holes") {
        None => Vec::new(),
        Some(Value::Array(hs)) => hs
            .iter()
            .map(|h| {
                h.as_array()
                    .ok_or_else(|| bad(cmd, "holes must be point lists"))?
                    .iter()
                    .map(|p| vec2(p).map(|p| [p.x, p.y]).ok_or_else(|| bad(cmd, "hole points must be [x, y]")))
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(bad(cmd, "`holes` must be a list of point lists")),
    };
    let region = PolygonRegion { outer, holes };
    region.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok(region)
}

fn cut_param(cmd: &str, p: &Value, tool: &Tool) -> Result<CamCut> {
    let src = p.get("cut").unwrap_or(p);
    let bottom = req_expr(cmd, src, "bottom")?;
    let top = expr(src, "top").unwrap_or_else(|| Expr::new("0 mm"));
    let retract = expr(src, "retract").unwrap_or_else(|| Expr::new("2 mm"));
    let clearance = expr(src, "clearance").unwrap_or_else(|| Expr::new("10 mm"));
    let stepdown = match expr(src, "stepdown") {
        Some(e) => e,
        None => match tool.stepdown {
            Some(v) => Expr::new(format!("{v} mm")),
            None => Expr::new(format!("{} mm", tool.diameter * 0.5)),
        },
    };
    let feed = match expr(src, "feed") {
        Some(e) => e,
        None => match tool.feed {
            Some(v) => Expr::new(format!("{v} mm")),
            None => Expr::new("600 mm"),
        },
    };
    let plunge_feed = match expr(src, "plunge_feed") {
        Some(e) => e,
        None => match tool.plunge_feed {
            Some(v) => Expr::new(format!("{v} mm")),
            None => Expr::new("200 mm"),
        },
    };
    let mut cut = default_cut(bottom, stepdown);
    cut.top = top;
    cut.retract = retract;
    cut.clearance = clearance;
    cut.feed = feed;
    cut.plunge_feed = plunge_feed;
    Ok(cut)
}

fn delete_op(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.op.remove";
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "`setup` is required"))?.to_string();
    let name = str_(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "`name` is required"))?.to_string();
    let doc = s.doc_mut();
    let setup = doc.cam.setup_mut(&setup_name).ok_or_else(|| bad(cmd, format!("no setup `{setup_name}`")))?;
    let before = setup.operations.len();
    setup.operations.retain(|o| o.name() != name);
    if setup.operations.len() == before {
        return Err(bad(cmd, format!("no operation `{name}` in setup `{setup_name}`")));
    }
    Ok(json!({"deleted": name, "setup": setup_name}))
}

fn post_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.post";
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(cmd, "`setup` is required"))?.to_string();
    let setup = s.doc.cam.setup(&setup_name).cloned().ok_or_else(|| bad(cmd, format!("no setup `{setup_name}`")))?;
    if setup.operations.is_empty() {
        return Err(bad(cmd, format!("setup `{setup_name}` has no operations")));
    }
    let has_part = setup.operations.iter().any(|op| matches!(op, CamOperation::Part { .. }));
    let only = match p.get("tool") {
        None | Some(Value::Null) => None,
        Some(_) => {
            Some(num(p, "tool").filter(|n| *n >= 1.0 && n.fract() == 0.0).map(|n| n as u32).ok_or_else(|| bad(cmd, "`tool` must be a tool number"))?)
        }
    };
    // A thread mill is zeroed anew, which a stop in the middle of a program gives no way to do.
    if only.is_none()
        && let Some(CamOperation::Part { name, tool, thread_tool: Some(mill), .. }) =
            setup.operations.iter().find(|op| matches!(op, CamOperation::Part { threads, .. } if !threads.is_empty()))
    {
        return Err(bad(
            cmd,
            format!(
                "operation `{name}` has threads, milled with another cutter that is zeroed anew: post one cutter at a time with `tool` ({tool} cuts it out, {mill} mills its threads)"
            ),
        ));
    }
    // A steel part's programs have a change of hold between them, or the part is turned over.
    let stage = match p.get("stage") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().and_then(Stage::named) {
            Some(stage) => Some(stage),
            None => return Err(bad(cmd, "`stage` must be pins, holes, outside, holes_flipped or outside_flipped")),
        },
    };
    let machine = match str_(p, "machine") {
        Some(name) => Some(machine_named(cmd, name)?),
        // A part's feeds are a machine's, so its program is written for one.
        None if has_part => Some(machine_named(cmd, DEFAULT_MACHINE)?),
        None => None,
    };
    let post = match (&machine, str_(p, "post")) {
        (Some(m), None) => m.post().map_err(|e| bad(cmd, e.to_string()))?,
        (_, name) => resolve_post(&s.doc.cam, name.unwrap_or("rs274")).map_err(|e| bad(cmd, e))?,
    };
    let program_name = str_(p, "program").unwrap_or(setup.name.as_str()).to_string();
    let mut program = Program { name: program_name, operations: Vec::new(), work_offset: Some(setup.work_offset) };
    let mut planning: Vec<Issue> = Vec::new();
    for op in &setup.operations {
        let tool = s.doc.cam.tool(op.tool()).cloned().ok_or_else(|| bad(cmd, format!("operation `{}` needs tool {}", op.name(), op.tool())))?;
        let (spindle_rpm, coolant) = match (op, &machine) {
            (CamOperation::Contour { spindle_rpm, coolant, .. } | CamOperation::Pocket { spindle_rpm, coolant, .. }, _) => {
                (spindle_rpm.or(tool.spindle_rpm).unwrap_or(6000.0), *coolant)
            }
            (CamOperation::Part { thread_tool, .. }, Some(m)) => {
                let mill = match thread_tool {
                    Some(n) => Some(s.doc.cam.tool(*n).cloned().ok_or_else(|| bad(cmd, format!("operation `{}` needs tool {n}", op.name())))?),
                    None => None,
                };
                let mut plan = plan_op(s, &setup, op, &tool, mill.as_ref(), m).map_err(|e| bad(cmd, format!("operation `{}`: {e}", op.name())))?;
                if let Some(steel) = &plan.steel
                    && steel.stages.len() > 1
                {
                    let keys = steel.stages.iter().map(|(stage, _)| stage.key()).collect::<Vec<_>>().join(", then ");
                    let Some(wanted) = stage else {
                        return Err(bad(
                            cmd,
                            format!(
                                "operation `{}` is of steel, cut as {} programs with the hold changed between them: post one at a time with `stage` ({keys})",
                                op.name(),
                                steel.stages.len()
                            ),
                        ));
                    };
                    let mut from = 0;
                    let mut own = None;
                    for &(stage, cuts) in &steel.stages {
                        if stage == wanted {
                            own = Some((from, cuts));
                        }
                        from += cuts;
                    }
                    let Some((from, cuts)) = own else {
                        return Err(bad(cmd, format!("operation `{}` has no `{}` program: it has {keys}", op.name(), wanted.key())));
                    };
                    plan.operations = plan.operations.into_iter().skip(from).take(cuts).collect();
                }
                program.operations.extend(plan.operations);
                planning.extend(plan.issues);
                continue;
            }
            (CamOperation::Part { .. }, None) => return Err(bad(cmd, format!("operation `{}` needs a machine", op.name()))),
        };
        let path = build_path(s, &setup, op).map_err(|e| bad(cmd, e))?;
        program.operations.push(Operation { name: op.name().into(), tool, spindle_rpm, coolant, path });
    }
    if let Some(n) = only {
        // What another cutter does goes, with what was said of it.
        let (kept, left): (Vec<Operation>, Vec<Operation>) = program.operations.into_iter().partition(|o| o.tool.number == n);
        if kept.is_empty() {
            return Err(bad(cmd, format!("no operation of setup `{setup_name}` is cut with tool {n}")));
        }
        planning.retain(|i| !i.at.as_deref().is_some_and(|at| left.iter().any(|o| o.name == at)));
        program.operations = kept;
    }
    let path = path_param(cmd, p)?;
    write_program(cmd, &program, &post, machine.as_ref(), planning, p.get("machine_origin"), path)
}

/// The file a command is to write, when it names one.
fn path_param<'a>(cmd: &str, p: &'a Value) -> Result<Option<&'a str>> {
    let path = match p.get("path") {
        None | Some(Value::Null) => return Ok(None),
        Some(_) => str_(p, "path").filter(|v| !v.trim().is_empty() && v.len() < 4096).ok_or_else(|| bad(cmd, "`path` must be a file name"))?,
    };
    solidcraft_io::vfs::check(path).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    Ok(Some(path))
}

/// `program` as G-code of `post`, read back and checked (for `machine` too, with what
/// `planning` it came with), and written to `path` once nothing stops it: the reply of `cam.post`.
fn write_program(
    cmd: &str,
    program: &Program,
    post: &Post,
    machine: Option<&MachineProfile>,
    planning: Vec<Issue>,
    machine_origin: Option<&Value>,
    path: Option<&str>,
) -> Result<Value> {
    post.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let stopped = |i: &Issue| {
        let at = i.at.as_deref().map(|a| format!("{a}: ")).unwrap_or_default();
        format!("{at}{}", i.message)
    };
    if let Some(stop) = planning.iter().find(|i| i.severity == Severity::Error) {
        return Err(bad(cmd, stopped(stop)));
    }
    if program.operations.is_empty() {
        let why = planning.first().map(|i| format!(": {}", stopped(i))).unwrap_or_default();
        return Err(bad(cmd, format!("there is nothing to cut{why}")));
    }
    let gcode = emit(program, post).map_err(|e| bad(cmd, e.to_string()))?;
    let mut out = json!({
        "gcode": gcode,
        "extension": post.extension,
        "post": post.name,
        "operations": program.operations.len(),
        "work_offset": program.work_offset.unwrap_or(1),
    });
    let rb = readback(&gcode, program, post).map_err(|e| bad(cmd, e.to_string()))?;
    if !rb.within() {
        return Err(bad(cmd, format!("G-code read-back deviation {:.4} mm exceeds allowed {:.4} mm", rb.max_deviation, rb.allowed)));
    }
    out["readback"] = json!({
        "max_deviation": rb.max_deviation,
        "allowed": rb.allowed,
        "cut_length": rb.cut_length,
        "cut_minutes": rb.cut_minutes,
        "within": rb.within(),
    });
    if let Some(m) = machine {
        let mut issues = planning;
        issues.extend(check_program(program, m).map_err(|e| bad(cmd, e.to_string()))?);
        issues.extend(check_text(&gcode, m).map_err(|e| bad(cmd, e.to_string()))?);
        if let Some(origin) = machine_origin {
            let o = vec3(origin).ok_or_else(|| bad(cmd, "`machine_origin` must be [x, y, z] in machine coordinates (mm)"))?;
            issues.extend(check_travel(program, m, [o.x, o.y, o.z]).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(stop) = issues.iter().find(|i| i.severity == Severity::Error) {
            return Err(bad(cmd, format!("not written for {}: {}", m.name, stopped(stop))));
        }
        out["machine"] = json!(m.name);
        out["issues"] = json!(issues);
    }
    out["extents"] = extents(program);
    if let Some(path) = path {
        solidcraft_io::write_atomic(std::path::Path::new(path), gcode.as_bytes(), false).map_err(|e| crate::EngineError::Other(e.to_string()))?;
        out["path"] = json!(path);
    }
    Ok(out)
}

/// The box all of a program's motion stays in, in work coordinates (mm): where the work zero
/// has to be for the cut to fit the plate and the table.
fn extents(program: &Program) -> Value {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for op in &program.operations {
        for (pt, _) in op.path.points(0.05) {
            for (k, v) in [pt.x, pt.y, pt.z].into_iter().enumerate() {
                if let (Some(a), Some(b)) = (lo.get_mut(k), hi.get_mut(k)) {
                    *a = a.min(v);
                    *b = b.max(v);
                }
            }
        }
    }
    if lo.iter().chain(&hi).all(|v| v.is_finite()) { json!({"min": lo, "max": hi}) } else { Value::Null }
}

/// The newest sketch of the design, for a command that was not told which.
fn newest_sketch(s: &Session) -> Option<u64> {
    s.doc.features.iter().rev().find(|f| matches!(f.kind, FeatureKind::Sketch { .. }) && !f.suppressed).map(|f| f.id)
}

fn cut_out_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.cut_out";
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128).unwrap_or("Router").to_string();
    let machine = machine_named(cmd, str_(p, "machine").unwrap_or(DEFAULT_MACHINE))?;
    let dry_run = bool_(p, "dry_run").unwrap_or(false);
    let with_paths = bool_(p, "paths").unwrap_or(false);
    let geometry = part_geometry(s, cmd, p)?;
    let name = match str_(p, "name").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128) {
        Some(n) => n.to_string(),
        None => match &geometry {
            CamGeometry::Sketch { sketch, .. } => s.doc.feature(*sketch).map(|f| f.name.clone()).filter(|n| !n.is_empty() && n.len() <= 128),
            _ => None,
        }
        .unwrap_or_else(|| "Part".to_string()),
    };
    // The tool: a defined one by number, or one of the size given, defined when the design has none.
    let (tool, new_tool) = match (p.get("tool").filter(|v| !v.is_null()), length_param(s, cmd, p, "tool_diameter")?) {
        (Some(_), _) => {
            let n =
                num(p, "tool").filter(|n| *n >= 1.0 && n.fract() == 0.0).map(|n| n as u32).ok_or_else(|| bad(cmd, "`tool` must be a tool number"))?;
            (s.doc.cam.tool(n).cloned().ok_or_else(|| bad(cmd, format!("no tool {n} (give `tool_diameter` to define one)")))?, false)
        }
        (None, Some(d)) => {
            let flutes = match p.get("flutes") {
                None | Some(Value::Null) => 1,
                Some(_) => num(p, "flutes")
                    .filter(|n| *n >= 1.0 && *n <= 100.0 && n.fract() == 0.0)
                    .map(|n| n as u32)
                    .ok_or_else(|| bad(cmd, "`flutes` must be a whole number 1…100"))?,
            };
            let flute_length = length_param(s, cmd, p, "flute_length")?.unwrap_or(3.0 * d);
            let same = |a: f64, b: f64| (a - b).abs() <= 1e-9;
            let known = s
                .doc
                .cam
                .tools
                .iter()
                .find(|t| t.kind == ToolKind::FlatEndmill && same(t.diameter, d) && same(t.flute_length, flute_length) && t.flutes == flutes);
            match known {
                Some(t) => (t.clone(), false),
                None => {
                    let number = (1..=9999u32).find(|n| s.doc.cam.tool(*n).is_none()).ok_or_else(|| bad(cmd, "no tool number is free"))?;
                    if s.doc.cam.tools.len() >= MAX_TOOLS {
                        return Err(bad(cmd, format!("a design has at most {MAX_TOOLS} tools")));
                    }
                    let mut tool = Tool::new(number, ToolKind::FlatEndmill, d, flute_length);
                    tool.flutes = flutes;
                    tool.description = format!("{d} mm flat end mill, {flutes} flute{}", if flutes == 1 { "" } else { "s" });
                    tool.validate().map_err(|e| bad(cmd, e.to_string()))?;
                    (tool, true)
                }
            }
        }
        (None, None) => return Err(bad(cmd, "give `tool` (a defined tool's number) or `tool_diameter`")),
    };
    let material: Material = word(cmd, p, "material", "aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre, copper or steel")?
        .ok_or_else(|| bad(cmd, "`material` is required: aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre, copper or steel"))?;
    let stock = stock_param(cmd, p, material)?;
    let threads = threads_param(cmd, p)?;
    let (mill, new_mill) = match threads.is_empty() {
        true => (None, false),
        false => thread_mill_param(s, cmd, p, &[tool.number]).map(|(mill, new)| (Some(mill), new))?,
    };
    let (setup, new_setup) = match s.doc.cam.setup(&setup_name) {
        Some(setup) => (setup.clone(), false),
        None => {
            if s.doc.cam.setups.len() >= MAX_SETUPS {
                return Err(bad(cmd, format!("a design has at most {MAX_SETUPS} setups")));
            }
            let setup = CamSetup::new(setup_name.clone());
            setup.validate().map_err(|e| bad(cmd, e.to_string()))?;
            (setup, true)
        }
    };
    if setup.operations.len() >= MAX_OPS && !setup.operations.iter().any(|o| o.name() == name) {
        return Err(bad(cmd, format!("a setup has at most {MAX_OPS} operations")));
    }
    let op = CamOperation::Part {
        name: name.clone(),
        tool: tool.number,
        geometry,
        material,
        thickness: req_expr(cmd, p, "thickness")?,
        tier: word(cmd, p, "tier", "careful, standard or bold")?.unwrap_or_default(),
        top: expr(p, "top").unwrap_or_else(|| Expr::new("0 mm")),
        finish_stock: expr(p, "finish_stock").unwrap_or_else(|| Expr::new("0.2 mm")),
        break_through: expr(p, "break_through").unwrap_or_else(|| Expr::new("0.2 mm")),
        // Steel is cut with an air blast, which is not the controller's to switch.
        coolant: bool_(p, "coolant").unwrap_or(stock.is_none()),
        hold: word(cmd, p, "hold", "tabs or none")?.unwrap_or_default(),
        pockets: pockets_param(s, cmd, p)?,
        threads,
        thread_tool: mill.as_ref().map(|m| m.number),
        thread_fit: expr(p, "thread_fit").unwrap_or_else(|| Expr::new("0 mm")),
        openings: openings_param(cmd, p)?,
        stock,
    };
    op.validate().map_err(|e| bad(cmd, e.to_string()))?;
    // Everything is planned, written and checked before the design is touched.
    let plan = plan_op(s, &setup, &op, &tool, mill.as_ref(), &machine).map_err(|e| bad(cmd, e))?;
    let told =
        |ops: &[Operation]| -> Vec<Value> { ops.iter().map(|o| json!({"name": o.name, "rpm": o.spindle_rpm, "feed": top_feed(&o.path)})).collect() };
    let stock_reply = stock_told(&op, plan.steel.as_ref());
    // The programs, in the order run: a new one wherever the work is stopped between two lots of
    // cuts. One a cutter: this machine changes tools by hand, and each cutter is zeroed anew. Of
    // steel one a hold, the same cutter's: the hold is changed between them, and a part cut from
    // both sides is turned over.
    struct Run {
        /// What the program is called in the reply: `cut`, `thread`, or a steel part's stage.
        key: &'static str,
        /// What is put before the extension of its file when there are several.
        tag: &'static str,
        program: Program,
        issues: Vec<Issue>,
        tool: Value,
    }
    let work_offset = Some(setup.work_offset);
    let steel = plan.steel.is_some();
    let mut runs: Vec<Run> = match &plan.steel {
        Some(stages) => {
            // A program's name is its file's first line (a comment of at most 80 characters): it
            // says when the program is run.
            let alone = stages.stages.len() == 1;
            let mut ops = plan.operations.into_iter();
            stages
                .stages
                .iter()
                .map(|&(stage, cuts)| Run {
                    key: stage.key(),
                    tag: stage.tag(),
                    program: Program {
                        name: if alone { name.clone() } else { stage.title(&name) },
                        operations: ops.by_ref().take(cuts).collect(),
                        work_offset,
                    },
                    issues: Vec::new(),
                    tool: json!(tool),
                })
                .collect()
        }
        None => {
            let (cut_ops, thread_ops): (Vec<Operation>, Vec<Operation>) = plan.operations.into_iter().partition(|o| o.tool.number == tool.number);
            let mut runs = vec![Run {
                key: "cut",
                tag: THREAD_TAGS[0],
                program: Program { name: name.clone(), operations: cut_ops, work_offset },
                issues: Vec::new(),
                tool: json!(tool),
            }];
            if !thread_ops.is_empty() {
                runs.push(Run {
                    key: "thread",
                    tag: THREAD_TAGS[1],
                    program: Program { name: format!("{name} threads: run after the cut file"), operations: thread_ops, work_offset },
                    issues: Vec::new(),
                    tool: json!(mill),
                });
            }
            runs
        }
    };
    // A plan that stopped has no cuts: its one program is empty, and is refused below with why.
    if runs.is_empty() {
        runs.push(Run {
            key: "cut",
            tag: "",
            program: Program { name: name.clone(), operations: Vec::new(), work_offset },
            issues: Vec::new(),
            tool: json!(tool),
        });
    }
    // What is said of a later program's own cut is told with that program; all else with the first.
    for issue in plan.issues {
        let own = runs
            .iter()
            .skip(1)
            .position(|run| issue.at.as_deref().is_some_and(|at| run.program.operations.iter().any(|o| o.name == at)))
            .map_or(0, |later| later + 1);
        if let Some(run) = runs.get_mut(own) {
            run.issues.push(issue);
        }
    }
    // The paths in the model, for a front end to draw over the part: those cut with the part as it
    // is drawn. A part turned over is cut as its mirror image, and the pins' holes are in the board.
    let paths = if with_paths {
        let frame = work_frame(&setup).map_err(|e| bad(cmd, e))?;
        let ops: Vec<Value> = runs
            .iter()
            .filter(|run| !["pins", "holes_flipped", "outside_flipped"].contains(&run.key))
            .flat_map(|run| &run.program.operations)
            .map(|o| {
                let points: Vec<[f64; 4]> = o
                    .path
                    .points(0.05)
                    .into_iter()
                    .map(|(at, cutting)| {
                        let w = frame.world(at);
                        [w.x, w.y, w.z, f64::from(u8::from(cutting))]
                    })
                    .collect();
                json!({"name": o.name, "points": points})
            })
            .collect();
        Some(ops)
    } else {
        None
    };
    let post = machine.post().map_err(|e| bad(cmd, e.to_string()))?;
    let base = if dry_run { None } else { path_param(cmd, p)? };
    // Every program is written out and checked before any file is.
    let mut replies: Vec<Value> = Vec::with_capacity(runs.len());
    for (nth, run) in runs.iter_mut().enumerate() {
        let mut reply = write_program(cmd, &run.program, &post, Some(&machine), std::mem::take(&mut run.issues), None, None)?;
        reply["cuts"] = json!(told(&run.program.operations));
        if nth > 0 {
            reply["name"] = json!(run.program.name);
            reply["tool"] = run.tool.clone();
        }
        if steel {
            reply["stage"] = json!(run.key);
        }
        replies.push(reply);
    }
    let mut replies = replies.into_iter();
    let Some(mut out) = replies.next() else { return Err(bad(cmd, "there is nothing to cut")) };
    let mut later: Vec<Value> = replies.collect();
    out["setup"] = json!(setup_name);
    out["operation"] = json!(name);
    out["tool"] = json!(tool);
    if let Some(told) = stock_reply {
        out["stock"] = told;
    }
    if let Some(places) = plan.steel.as_ref().and_then(|stages| stages.pins) {
        out["pins"] = json!(places.map(|at| [at.x, at.y]));
    }
    let mut written: Vec<(String, String)> = Vec::new();
    if let Some(chosen) = base {
        let several = !later.is_empty();
        let tags: Vec<&str> = THREAD_TAGS.iter().copied().chain(Stage::ALL.iter().map(|stage| stage.tag())).collect();
        // A file of the set chosen again is that set, not a set named after it.
        let base = if several { untagged_path(chosen, &tags) } else { chosen.to_string() };
        let mut file = |reply: &mut Value, tag: &str| -> Result<()> {
            let file = if tag.is_empty() { base.clone() } else { tagged_path(&base, tag) };
            solidcraft_io::vfs::check(&file).map_err(|e| crate::EngineError::Other(e.to_string()))?;
            written.push((file.clone(), reply["gcode"].as_str().unwrap_or_default().to_string()));
            reply["path"] = json!(file);
            Ok(())
        };
        if several {
            for (reply, run) in std::iter::once(&mut out).chain(later.iter_mut()).zip(&runs) {
                file(reply, run.tag)?;
            }
        } else {
            file(&mut out, "")?;
        }
        // A program of the part cut another way left beside these would be run with the wrong
        // companion: a thread file in holes this program does not bore, an outside whose
        // openings were never cut, or the reverse. It is said; nothing is deleted.
        let stale: Vec<String> = std::iter::once(base.clone()).chain(tags.iter().map(|tag| tagged_path(&base, tag))).collect();
        for old in stale.iter().filter(|f| solidcraft_io::vfs::exists(f) && !written.iter().any(|(w, _)| w == *f)) {
            let file = std::path::Path::new(old).file_name().map_or_else(|| old.clone(), |n| n.to_string_lossy().into_owned());
            let issue = Issue {
                severity: Severity::Warning,
                at: Some(name.clone()),
                message: format!(
                    "{file} is beside {}: an older program of this part, cut another way, which does not go with what is written now. Delete it",
                    if several { "these files" } else { "this file" }
                ),
            };
            if let Some(list) = out["issues"].as_array_mut() {
                list.push(json!(issue));
            }
        }
    }
    for (file, gcode) in &written {
        solidcraft_io::write_atomic(std::path::Path::new(file), gcode.as_bytes(), false).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    }
    // The later programs: a thread file as `thread`; a steel part's as `programs`, in the order
    // run, and the outside of one cut from one side as `outside` too.
    if steel {
        if let ([only], [_, second]) = (later.as_slice(), runs.as_slice())
            && second.key == Stage::Outside.key()
        {
            out["outside"] = only.clone();
        }
        if !later.is_empty() {
            out["programs"] = json!(later);
        }
    } else if let Some(reply) = later.pop() {
        out["thread"] = reply;
    }
    if let Some(paths) = paths {
        out["paths"] = json!(paths);
    }
    if dry_run {
        out["dry_run"] = json!(true);
        return Ok(out);
    }
    let doc = s.doc_mut();
    if new_tool {
        doc.cam.tools.push(tool);
    }
    if let (Some(mill), true) = (mill, new_mill) {
        doc.cam.tools.push(mill);
    }
    if new_tool || new_mill {
        doc.cam.tools.sort_by_key(|t| t.number);
    }
    if new_setup {
        doc.cam.setups.push(setup);
    }
    store_op(s, cmd, &setup_name, op)?;
    Ok(out)
}

/// What a part is cut from: what the caller named, else the newest sketch.
fn part_geometry(s: &Session, cmd: &str, p: &Value) -> Result<CamGeometry> {
    let mut source = if p.is_object() { p.clone() } else { json!({}) };
    if !["sketch", "faces", "outer", "regions"].iter().any(|k| p.get(*k).is_some()) {
        let id = newest_sketch(s).ok_or_else(|| bad(cmd, "draw the part's outline in a sketch first (or name `sketch`, `faces` or `outer`)"))?;
        source["sketch"] = json!(id);
    }
    geometry_param(s, cmd, &source)
}

/// `cam.holes`: the round openings of a part, where a thread can be milled, and with a cutter
/// told the openings it leaves a piece in.
fn holes_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.holes";
    let setup_name = str_(p, "setup").map(str::trim).filter(|n| !n.is_empty() && n.len() <= 128).unwrap_or("Router");
    let geometry = part_geometry(s, cmd, p)?;
    // A setup that is not there yet is the one cam.cut_out would make: work zero at the sketch origin.
    let setup = match s.doc.cam.setup(setup_name) {
        Some(setup) => setup.clone(),
        None => CamSetup::new(setup_name),
    };
    setup.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let regions = resolve_geometry(s, &setup, &geometry).map_err(|e| bad(cmd, e))?;
    let holes = round_holes(&regions).map_err(|e| bad(cmd, e.to_string()))?;
    let told: Vec<Value> = holes.iter().map(|h| json!({"name": h.name, "at": [h.center.x, h.center.y], "diameter": h.diameter})).collect();
    let mut out = json!({"holes": told, "threads": THREADS.iter().map(|t| t.name).collect::<Vec<_>>()});
    // With a cutter told, also the openings it leaves a piece in, and what is done with each unasked.
    if let Some(diameter) = length_param(s, cmd, p, "tool_diameter")? {
        let stock = length_param(s, cmd, p, "finish_stock")?.unwrap_or(0.2);
        let left = pieces(&regions, diameter, stock).map_err(|e| bad(cmd, e.to_string()))?;
        let told: Vec<Value> = left
            .iter()
            .map(|piece| {
                let mut one = json!({"name": piece.name, "at": [piece.at.x, piece.at.y], "leave": piece.leave});
                if let Some(across) = piece.diameter {
                    one["diameter"] = json!(across);
                }
                one
            })
            .collect();
        out["pieces"] = json!(told);
    }
    Ok(out)
}

/// A cutter of `kind` from `{prefix}diameter`, `{prefix}flutes` and `{prefix}flute_length`
/// (`flutes` and `flute_length` alone for the prefix `tool_`); `None` when no diameter is given.
fn cutter_param(s: &Session, cmd: &str, p: &Value, prefix: &str, number: u32, kind: ToolKind, flutes: u32) -> Result<Option<Tool>> {
    let key = |k: &str| if prefix == "tool_" && k != "diameter" { k.to_string() } else { format!("{prefix}{k}") };
    let Some(d) = length_param(s, cmd, p, &key("diameter"))? else { return Ok(None) };
    let fk = key("flutes");
    let flutes = match p.get(&fk) {
        None | Some(Value::Null) => flutes,
        Some(_) => num(p, &fk)
            .filter(|n| *n >= 1.0 && *n <= 100.0 && n.fract() == 0.0)
            .map(|n| n as u32)
            .ok_or_else(|| bad(cmd, format!("`{fk}` must be a whole number 1…100")))?,
    };
    let mut tool = Tool::new(number, kind, d, length_param(s, cmd, p, &key("flute_length"))?.unwrap_or(3.0 * d));
    tool.flutes = flutes;
    let shape = if kind == ToolKind::BallEndmill { "ball" } else { "flat" };
    tool.description = format!("{d} mm {shape} end mill, {flutes} flute{}", if flutes == 1 { "" } else { "s" });
    tool.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok(Some(tool))
}

/// What is put before the extension of the two files of a part with threads.
const THREAD_TAGS: [&str; 2] = ["-1-cut", "-2-thread"];

/// A steel part's programs, in the order they are run: the hold is changed between them, and
/// a part cut from both sides is turned over on its pins after its first outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The pins' holes in the board, before the steel is put down.
    Pins,
    Holes,
    Outside,
    HolesFlipped,
    OutsideFlipped,
}

impl Stage {
    const ALL: [Stage; 5] = [Stage::Pins, Stage::Holes, Stage::Outside, Stage::HolesFlipped, Stage::OutsideFlipped];

    /// As a reply and `cam.post` name it.
    fn key(self) -> &'static str {
        match self {
            Stage::Pins => "pins",
            Stage::Holes => "holes",
            Stage::Outside => "outside",
            Stage::HolesFlipped => "holes_flipped",
            Stage::OutsideFlipped => "outside_flipped",
        }
    }

    fn named(key: &str) -> Option<Stage> {
        Stage::ALL.into_iter().find(|stage| stage.key() == key)
    }

    /// What is put before the extension of its file.
    fn tag(self) -> &'static str {
        match self {
            Stage::Pins => "-0-pins",
            Stage::Holes => "-1-holes",
            Stage::Outside => "-2-outside",
            Stage::HolesFlipped => "-3-holes-flipped",
            Stage::OutsideFlipped => "-4-outside-flipped",
        }
    }

    /// Its program's name, which is its file's first line: when it is run.
    fn title(self, part: &str) -> String {
        match self {
            Stage::Pins => format!("{part} pins: Z zero on the board, before the steel"),
            Stage::Holes => format!("{part} holes: run before the outside file"),
            Stage::Outside => format!("{part} outside: run after the holes file"),
            Stage::HolesFlipped => format!("{part} holes, turned over on the pins"),
            Stage::OutsideFlipped => format!("{part} outside, turned over: run last"),
        }
    }
}

/// Of a steel part's plan: its programs' stages, each with how many of the plan's cuts are its
/// own (the cuts are in that order), where its stock is to lie, and where its pins stand.
#[derive(Clone, Debug)]
struct SteelStages {
    stages: Vec<(Stage, usize)>,
    stock: Option<[Vec2; 2]>,
    pins: Option<[Vec2; 2]>,
}

/// `path` without one of `tags` at the end of its name: `part-1-cut.nc` gives `part.nc`.
fn untagged_path(path: &str, tags: &[&str]) -> String {
    let p = std::path::Path::new(path);
    let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { return path.to_string() };
    let Some(bare) = tags.iter().find_map(|tag| stem.strip_suffix(tag)).filter(|bare| !bare.is_empty()) else { return path.to_string() };
    let name = match p.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("{bare}.{ext}"),
        None => bare.to_string(),
    };
    p.with_file_name(name).to_string_lossy().into_owned()
}

/// `path` with `tag` put before its extension: `part.nc` and `-1-rough` give `part-1-rough.nc`.
fn tagged_path(path: &str, tag: &str) -> String {
    let p = std::path::Path::new(path);
    match (p.file_stem().and_then(|s| s.to_str()), p.extension().and_then(|e| e.to_str())) {
        (Some(stem), Some(ext)) => p.with_file_name(format!("{stem}{tag}.{ext}")).to_string_lossy().into_owned(),
        _ => format!("{path}{tag}"),
    }
}

fn carve_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.carve";
    let machine = machine_named(cmd, str_(p, "machine").unwrap_or(DEFAULT_MACHINE))?;
    let dry_run = bool_(p, "dry_run").unwrap_or(false);
    let with_paths = bool_(p, "paths").unwrap_or(false);
    let material: Material = word(cmd, p, "material", "aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre or copper")?
        .ok_or_else(|| bad(cmd, "`material` is required: aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre or copper"))?;
    let rough = cutter_param(s, cmd, p, "tool_", 1, ToolKind::FlatEndmill, 1)?
        .ok_or_else(|| bad(cmd, "`tool_diameter` is required: the roughing cutter's"))?;
    let finish_kind = match str_(p, "finish_kind") {
        None | Some("ball") => ToolKind::BallEndmill,
        Some("flat") => ToolKind::FlatEndmill,
        Some(_) => return Err(bad(cmd, "`finish_kind` must be ball or flat")),
    };
    let finish = cutter_param(s, cmd, p, "finish_", 2, finish_kind, 2)?;
    let mut cut = SolidCut::new(material);
    cut.tier = word(cmd, p, "tier", "careful, standard or bold")?.unwrap_or_default();
    cut.coolant = bool_(p, "coolant").unwrap_or(true);
    for (k, v) in [("margin", &mut cut.margin), ("stock_top", &mut cut.stock_top), ("finish_stock", &mut cut.finish_stock), ("skin", &mut cut.skin)] {
        if let Some(given) = length_param(s, cmd, p, k)? {
            *v = given;
        }
    }
    cut.finish_stepover = length_param(s, cmd, p, "finish_stepover")?;

    // The body, as the world shows it.
    let state = s.world_state()?;
    let body = match str_(p, "body").map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => state.body(name).ok_or_else(|| bad(cmd, format!("no body `{name}`")))?,
        None => match state.bodies.as_slice() {
            [one] => one,
            [] => return Err(bad(cmd, "the design has no body to carve: model the part first")),
            many => {
                let names: Vec<&str> = many.iter().take(12).map(|b| b.name.as_str()).collect();
                return Err(bad(cmd, format!("name the `body` to carve: {}", names.join(", "))));
            }
        },
    };
    if body.body.is_surface() {
        return Err(bad(cmd, format!("`{}` is a surface, not a solid: only a solid can be carved", body.name)));
    }
    let name = body.name.clone();
    // Toolpaths follow the body's triangles, as fine as an export's.
    let mesh = solidcraft_io::export_mesh_at(&body.body, solidcraft_io::MeshQuality::Fine)?;
    let modelled = Surface::from_mesh(&mesh).map_err(|e| bad(cmd, e.to_string()))?;
    let bounds = modelled.bounds();
    if modelled.is_empty() || bounds.is_empty() {
        return Err(bad(cmd, format!("`{name}` has no surface to cut")));
    }
    // The work zero: the block's low X, low Y corner, on its top.
    let [low, high] = block(bounds.min, bounds.max, &rough, &cut);
    let zero = Vec3::new(low.x, low.y, high.z);
    if ![low, high].iter().all(|v| v.is_finite()) {
        return Err(bad(cmd, "the cut's sizes must be finite lengths"));
    }
    let surface = modelled.in_frame(&Frame { origin: zero, ..Frame::default() }).map_err(|e| bad(cmd, e.to_string()))?;
    let plan = plan_solid(&surface, &rough, finish.as_ref(), &cut, &machine).map_err(|e| bad(cmd, e.to_string()))?;
    let stopped = |i: &Issue| i.at.as_deref().map(|a| format!("{a}: {}", i.message)).unwrap_or_else(|| i.message.clone());
    if let Some(stop) = plan.issues.iter().find(|i| i.severity == Severity::Error) {
        return Err(bad(cmd, stopped(stop)));
    }
    if plan.operations.is_empty() {
        return Err(bad(cmd, "there is nothing to cut"));
    }
    // One program a cutter: this machine changes tools by hand, and each cutter is zeroed anew.
    let two = plan.operations.iter().any(|o| o.tool.number != rough.number);
    let mut programs: Vec<(Program, &str)> = Vec::new();
    for op in &plan.operations {
        let (label, tag) = if !two {
            (name.clone(), "")
        } else if op.tool.number == rough.number {
            (format!("{name} rough"), "-1-rough")
        } else {
            (format!("{name} finish"), "-2-finish")
        };
        match programs.last_mut() {
            Some((program, _)) if program.name == label => program.operations.push(op.clone()),
            _ => programs.push((Program { name: label, operations: vec![op.clone()], work_offset: Some(1) }, tag)),
        }
    }
    let post = machine.post().map_err(|e| bad(cmd, e.to_string()))?;
    let base = if dry_run { None } else { path_param(cmd, p)? };
    // Every program is written out and checked before any file is.
    let mut written: Vec<(String, String)> = Vec::new();
    let mut replies: Vec<Value> = Vec::new();
    let mut paths: Vec<Value> = Vec::new();
    for (program, tag) in &programs {
        let mut out = write_program(cmd, program, &post, Some(&machine), Vec::new(), None, None)?;
        let cuts: Vec<Value> = program.operations.iter().map(|o| json!({"name": o.name, "rpm": o.spindle_rpm, "feed": top_feed(&o.path)})).collect();
        out["name"] = json!(program.name);
        out["tool"] = json!(program.operations.first().map(|o| &o.tool));
        out["cuts"] = json!(cuts);
        if let Some(base) = base {
            let file = tagged_path(base, tag);
            solidcraft_io::vfs::check(&file).map_err(|e| crate::EngineError::Other(e.to_string()))?;
            written.push((file.clone(), out["gcode"].as_str().unwrap_or_default().to_string()));
            out["path"] = json!(file);
        }
        if with_paths {
            for o in &program.operations {
                let points: Vec<[f64; 4]> = o
                    .path
                    .points(0.05)
                    .into_iter()
                    .map(|(at, cutting)| [at.x + zero.x, at.y + zero.y, at.z + zero.z, f64::from(u8::from(cutting))])
                    .collect();
                paths.push(json!({"name": o.name, "points": points}));
            }
        }
        replies.push(out);
    }
    for (file, gcode) in &written {
        solidcraft_io::write_atomic(std::path::Path::new(file), gcode.as_bytes(), false).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    }
    let mut out = json!({
        "body": name,
        "block": {"min": [low.x, low.y, low.z], "max": [high.x, high.y, high.z]},
        "zero": [zero.x, zero.y, zero.z],
        "programs": replies,
        "issues": plan.issues,
    });
    if with_paths {
        out["paths"] = json!(paths);
    }
    if dry_run {
        out["dry_run"] = json!(true);
    }
    Ok(out)
}

/// The fastest a path cuts (mm/min). A straight move down or up at one place is the way to a
/// cut, not a cut (a thread mill goes down its bored hole faster than it mills): such moves
/// count only in a path that has no others.
fn top_feed(path: &solidcraft_cam::Toolpath) -> f64 {
    let mut at: Option<Vec3> = None;
    let (mut across, mut any) = (0.0f64, 0.0f64);
    for m in &path.moves {
        let feed = match m {
            Move::Feed { feed, .. } | Move::Arc { feed, .. } | Move::PlaneArc { feed, .. } => Some(*feed),
            Move::Rapid { .. } | Move::Dwell { .. } => None,
        };
        if let Some(feed) = feed {
            any = any.max(feed);
            let vertical = matches!(m, Move::Feed { to, .. } if at.is_some_and(|a| (a.x - to.x).abs() < 1e-9 && (a.y - to.y).abs() < 1e-9));
            if !vertical {
                across = across.max(feed);
            }
        }
        if let Some(to) = m.target() {
            at = Some(to);
        }
    }
    if across > 0.0 { across } else { any }
}

/// A length parameter: a number in mm, or an expression over the design's parameters and units.
fn length_param(s: &Session, cmd: &str, p: &Value, k: &str) -> Result<Option<f64>> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(_)) => num(p, k).map(Some).ok_or_else(|| bad(cmd, format!("`{k}` must be a length"))),
        Some(_) => {
            let e = req_expr(cmd, p, k)?;
            eval_len(s, &e, k).map(Some).map_err(|e| bad(cmd, e))
        }
    }
}

fn machine_named(cmd: &str, name: &str) -> Result<MachineProfile> {
    MachineProfile::builtin(name).ok_or_else(|| bad(cmd, format!("unknown machine `{name}` (built-in: {})", MachineProfile::BUILTIN.join(", "))))
}

/// A word of a closed list, read the way the design file writes it (`snake_case`).
fn word<T: serde::de::DeserializeOwned>(cmd: &str, p: &Value, k: &str, choices: &str) -> Result<Option<T>> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|_| bad(cmd, format!("`{k}` must be one of {choices}"))),
    }
}

fn feeds_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "cam.feeds";
    let machine = machine_named(cmd, str_(p, "machine").unwrap_or("flexihal-router"))?;
    let materials = "aluminum, aluminum_soft, brass, acrylic, soft_plastic, hardwood, softwood, acetal, polycarbonate, nylon, peek, fiberglass, carbon_fibre, copper, steel";
    let material: Material = word(cmd, p, "material", materials)?.ok_or_else(|| bad(cmd, format!("`material` is required ({materials})")))?;
    let kinds = "slot, pocket, adaptive, finish, bore";
    let kind: CutKind = word(cmd, p, "kind", kinds)?.ok_or_else(|| bad(cmd, format!("`kind` is required ({kinds})")))?;
    let tier: Tier = word(cmd, p, "tier", "careful, standard, bold")?.unwrap_or_default();
    let apply = bool_(p, "apply").unwrap_or(false);
    let number = match p.get("tool") {
        None | Some(Value::Null) => None,
        Some(_) => Some(
            num(p, "tool")
                .filter(|n| *n >= 1.0 && *n <= 9999.0 && n.fract() == 0.0)
                .map(|n| n as u32)
                .ok_or_else(|| bad(cmd, "`tool` must be a tool number 1…9999"))?,
        ),
    };
    let mut request = match number {
        Some(n) => {
            let tool = s.doc.cam.tool(n).ok_or_else(|| bad(cmd, format!("no tool {n}")))?;
            let mut r = FeedRequest::new(material, tool.diameter, tool.flutes, kind);
            r.flute_length = Some(tool.flute_length);
            r
        }
        None => {
            let diameter = num(p, "diameter").ok_or_else(|| bad(cmd, "give `tool` (a defined tool's number) or `diameter` (mm)"))?;
            let flutes = match p.get("flutes") {
                None | Some(Value::Null) => 1,
                Some(_) => num(p, "flutes")
                    .filter(|n| *n >= 1.0 && *n <= 12.0 && n.fract() == 0.0)
                    .map(|n| n as u32)
                    .ok_or_else(|| bad(cmd, "`flutes` must be 1…12"))?,
            };
            FeedRequest::new(material, diameter, flutes, kind)
        }
    };
    request.tier = tier;
    request.rpm = num(p, "rpm");
    request.width = num(p, "width");
    request.depth = num(p, "depth");
    let found = recipe(&request, &machine).map_err(|e| bad(cmd, e.to_string()))?;
    let mut out = json!({"recipe": found, "machine": machine.name});
    if apply {
        let n = number.ok_or_else(|| bad(cmd, "`apply` needs `tool`: the recipe is written into a defined tool"))?;
        let doc = s.doc_mut();
        let tool = doc.cam.tools.iter_mut().find(|t| t.number == n).ok_or_else(|| bad(cmd, format!("no tool {n}")))?;
        found.apply(tool);
        tool.validate().map_err(|e| bad(cmd, e.to_string()))?;
        out["tool"] = json!(tool);
    }
    Ok(out)
}

fn resolve_post(cam: &CamSettings, name: &str) -> std::result::Result<Post, String> {
    if let Some(p) = cam.post(name) {
        return Ok(p.clone());
    }
    Post::builtin(name).ok_or_else(|| format!("unknown post `{name}` (built-in: {}; or save one on the design)", Post::BUILTIN.join(", ")))
}

struct WorkFrame {
    o: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
}

impl WorkFrame {
    fn local(&self, p: Vec3) -> Vec3 {
        let d = p - self.o;
        Vec3::new(d.dot(self.x), d.dot(self.y), d.dot(self.z))
    }

    /// The model point of work coordinates `p`.
    fn world(&self, p: Vec3) -> Vec3 {
        self.o + self.x * p.x + self.y * p.y + self.z * p.z
    }
}

/// Work X and Y for a tool axis. Along a world axis they are world axes too.
fn axes(axis: Vec3) -> Option<(Vec3, Vec3, Vec3)> {
    let z = axis.normalized().filter(|z| z.is_finite())?;
    let x = if z.z.abs() > 1.0 - 1e-9 || z.y.abs() > 1.0 - 1e-9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else if z.x.abs() > 1.0 - 1e-9 {
        Vec3::new(0.0, z.x.signum(), 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0).cross(z).normalized()?
    };
    Some((x, z.cross(x), z))
}

fn work_frame(setup: &CamSetup) -> std::result::Result<WorkFrame, String> {
    let z = setup.tool_axis_vec().normalized().filter(|z| z.is_finite()).ok_or("the setup's tool axis is not a direction")?;
    let x = match setup.x_axis {
        Some(a) => {
            let x = Vec3::new(a[0], a[1], a[2]).normalized().filter(|x| x.is_finite()).ok_or("the setup's X axis is not a direction")?;
            if x.dot(z).abs() > 1e-6 {
                return Err("the setup's X axis must be square to the tool axis".into());
            }
            x
        }
        None => axes(z).ok_or("the setup's tool axis is not a direction")?.0,
    };
    let y = z.cross(x);
    let y = y.normalized().filter(|y| y.is_finite()).ok_or("the setup's axes do not form a frame")?;
    Ok(WorkFrame { o: setup.work_origin_vec(), x, y, z })
}

/// Sketch-plane regions in a setup's XY. The sketch plane must face along the tool axis.
fn to_setup(plane: &Plane, frame: &WorkFrame, regions: &[Region2]) -> std::result::Result<Vec<Region2>, String> {
    let facing = plane.normal().dot(frame.z);
    if !(facing.abs() > 1.0 - 1e-9) {
        return Err("not supported yet: operations on a sketch or face that is not square to the setup's tool axis".into());
    }
    let mirrored = facing < 0.0;
    let x_axis = plane.dir_to_world(Vec2::new(1.0, 0.0));
    let turn = x_axis.dot(frame.y).atan2(x_axis.dot(frame.x));
    let point = |p: Vec2| {
        let w = frame.local(plane.to_world(p));
        Vec2::new(w.x, w.y)
    };
    let seg = |s: &Seg2| match *s {
        Seg2::Line { a, b } => Seg2::Line { a: point(a), b: point(b) },
        Seg2::Arc { center, radius, start, sweep } => Seg2::Arc {
            center: point(center),
            radius,
            start: if mirrored { turn - start } else { turn + start },
            sweep: if mirrored { -sweep } else { sweep },
        },
        Seg2::Cubic { p0, p1, p2, p3 } => Seg2::Cubic { p0: point(p0), p1: point(p1), p2: point(p2), p3: point(p3) },
        Seg2::Conic { a, apex, b, w } => Seg2::Conic { a: point(a), apex: point(apex), b: point(b), w },
        Seg2::Bezier { n, p } => Seg2::Bezier { n, p: p.map(point) },
    };
    let lp = |l: &Loop2| Loop2 { segs: l.segs.iter().map(seg).collect() };
    Ok(regions.iter().map(|r| Region2 { outer: lp(&r.outer), holes: r.holes.iter().map(lp).collect() }).collect())
}

fn outline(geom: &[LinkGeom]) -> std::result::Result<Region2, String> {
    let mut loops: Vec<Loop2> = Vec::new();
    let mut open: Vec<Seg2> = Vec::new();
    for g in geom {
        match *g {
            LinkGeom::Point(_) => {}
            LinkGeom::Line(a, b) => open.push(Seg2::Line { a, b }),
            LinkGeom::Circle(c, r) => loops.push(Loop2::circle(c, r)),
            LinkGeom::Arc { c, a, b } => {
                let (start, end) = ((a - c).angle(), (b - c).angle());
                let sweep = (end - start).rem_euclid(std::f64::consts::TAU);
                open.push(Seg2::Arc { center: c, radius: a.dist(c), start, sweep: if sweep > 1e-12 { sweep } else { std::f64::consts::TAU } });
            }
            LinkGeom::Conic { a, apex, b, rho } if rho > 1e-6 && rho < 1.0 - 1e-6 => open.push(Seg2::Conic { a, apex, b, w: rho / (1.0 - rho) }),
            _ => return Err("not supported yet: faces with elliptical or spline edges".into()),
        }
    }
    if open.len() > 20_000 {
        return Err("the face has too many edges".into());
    }
    const JOIN: f64 = 1e-3;
    let mut used = vec![false; open.len()];
    for first in 0..open.len() {
        if used.get(first).copied().unwrap_or(true) {
            continue;
        }
        let Some(seed) = open.get(first).copied() else { continue };
        if let Some(flag) = used.get_mut(first) {
            *flag = true;
        }
        let mut chain = vec![seed];
        let origin = seed.start();
        let mut end = seed.end();
        while end.dist(origin) > JOIN {
            let next = open.iter().zip(&used).enumerate().filter(|(_, (_, taken))| !**taken).find_map(|(i, (seg, _))| {
                if seg.start().dist(end) <= JOIN {
                    Some((i, *seg))
                } else if seg.end().dist(end) <= JOIN {
                    Some((i, seg.reversed()))
                } else {
                    None
                }
            });
            let Some((i, seg)) = next else { return Err("the face's edges do not form closed loops".into()) };
            if let Some(flag) = used.get_mut(i) {
                *flag = true;
            }
            end = seg.end();
            chain.push(seg);
        }
        loops.push(Loop2 { segs: chain });
    }
    let outer = loops
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.signed_area().abs().total_cmp(&b.1.signed_area().abs()))
        .map(|(i, _)| i)
        .ok_or("the face has no outline")?;
    let outer = loops.remove(outer);
    Ok(Region2 { outer, holes: loops })
}

fn resolve_geometry(s: &Session, setup: &CamSetup, source: &CamGeometry) -> std::result::Result<Vec<Region2>, String> {
    let frame = work_frame(setup)?;
    let state = s.model.state();
    match source {
        CamGeometry::Polygons { regions } => regions.iter().map(|r| r.to_region().map_err(|e| e.to_string())).collect(),
        CamGeometry::Sketch { sketch, profiles } => {
            let sketch = state.sketch(*sketch).ok_or("its sketch is not built (deleted, rolled back, suppressed or failed)")?;
            let regions = select_profiles(sketch, profiles).map_err(|e| e.to_string())?;
            to_setup(&sketch.plane, &frame, &regions)
        }
        CamGeometry::Faces { faces } => {
            let mut regions = Vec::new();
            for face in faces {
                let body = state.body(&face.body).ok_or_else(|| format!("body `{}` is gone", face.body))?;
                let (index, ..) = solidcraft_doc::naming::face_on_body(body, &face.name, face.at_vec())
                    .ok_or_else(|| format!("its face on `{}` is gone", face.body))?;
                let plane = body.body.planar_face(index).ok_or("a picked face is not planar")?;
                let resolved = resolve_face_indices(&state, &plane, LinkKind::Project, &face.body, &[index], &Default::default(), None)
                    .map_err(|e| e.to_string())?;
                let region = outline(&resolved.geom)?;
                regions.extend(to_setup(&plane, &frame, &[region])?);
            }
            Ok(regions)
        }
    }
}

fn eval_len(s: &Session, e: &Expr, key: &str) -> std::result::Result<f64, String> {
    s.doc.eval(e.as_str(), Kind::Length).map_err(|err| format!("{key}: {err}"))
}

fn eval_ang(s: &Session, e: &Expr, key: &str) -> std::result::Result<f64, String> {
    s.doc.eval(e.as_str(), Kind::Angle).map_err(|err| format!("{key}: {err}"))
}

fn engine_cut(s: &Session, cut: &CamCut) -> std::result::Result<Cut, String> {
    let heights = Heights {
        clearance: eval_len(s, &cut.clearance, "clearance")?,
        retract: eval_len(s, &cut.retract, "retract")?,
        top: eval_len(s, &cut.top, "top")?,
        bottom: eval_len(s, &cut.bottom, "bottom")?,
    };
    let feeds = Feeds { cut: eval_len(s, &cut.feed, "feed")?, plunge: eval_len(s, &cut.plunge_feed, "plunge_feed")? };
    let stepdown = eval_len(s, &cut.stepdown, "stepdown")?;
    heights.validate().map_err(|e| e.to_string())?;
    feeds.validate().map_err(|e| e.to_string())?;
    if !(stepdown > 0.0) || !stepdown.is_finite() {
        return Err("stepdown must be above 0".into());
    }
    Ok(Cut { heights, feeds, stepdown })
}

fn engine_contour(s: &Session, p: &CamContourParams) -> std::result::Result<ContourParams, String> {
    Ok(ContourParams {
        side: match p.side {
            CamSide::Outside => Side::Outside,
            CamSide::Inside => Side::Inside,
            CamSide::On => Side::On,
        },
        climb: p.climb,
        stock_to_leave: eval_len(s, &p.stock_to_leave, "stock_to_leave")?,
        tolerance: eval_len(s, &p.tolerance, "tolerance")?,
        ramp_angle: eval_ang(s, &p.ramp_angle, "ramp_angle")?,
    })
}

fn engine_pocket(s: &Session, p: &CamPocketParams) -> std::result::Result<PocketParams, String> {
    Ok(PocketParams {
        stepover: eval_len(s, &p.stepover, "stepover")?,
        climb: p.climb,
        stock_to_leave: eval_len(s, &p.stock_to_leave, "stock_to_leave")?,
        tolerance: eval_len(s, &p.tolerance, "tolerance")?,
        ramp_angle: eval_ang(s, &p.ramp_angle, "ramp_angle")?,
    })
}

fn build_path(s: &Session, setup: &CamSetup, op: &CamOperation) -> std::result::Result<solidcraft_cam::Toolpath, String> {
    let regions = resolve_geometry(s, setup, op.geometry())?;
    let cut = engine_cut(s, op.cut().ok_or("a part operation is planned for a machine, not cut as one path")?)?;
    let tool = s.doc.cam.tool(op.tool()).ok_or_else(|| format!("there is no tool {}", op.tool()))?;
    match op {
        CamOperation::Part { .. } => Err("a part operation is planned for a machine, not cut as one path".into()),
        CamOperation::Contour { params, .. } => {
            let params = engine_contour(s, params)?;
            contour(&regions, tool, &params, &cut).map_err(|e| e.to_string())
        }
        CamOperation::Pocket { params, .. } => {
            let params = engine_pocket(s, params)?;
            pocket(&regions, tool, &params, &cut).map_err(|e| e.to_string())
        }
    }
}

fn list_cmd(s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(json!({
        "tools": s.doc.cam.tools,
        "setups": s.doc.cam.setups.iter().map(setup_json).collect::<Vec<_>>(),
        "posts": s.doc.cam.posts.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        "builtin_posts": Post::BUILTIN,
        "builtin_machines": MachineProfile::BUILTIN,
    }))
}

fn setup_json(setup: &CamSetup) -> Value {
    json!({
        "name": setup.name,
        "work_offset": setup.work_offset,
        "tool_axis": setup.tool_axis,
        "x_axis": setup.x_axis,
        "work_origin": setup.work_origin,
        "stock": setup.stock,
        "stock_spec": setup.stock_spec,
        "wcs": setup.wcs,
        "model_bodies": setup.model_bodies,
        "operations": setup.operations.iter().map(|op| match op {
            CamOperation::Contour { name, tool, geometry, params, cut, spindle_rpm, coolant } => json!({
                "type": "contour", "name": name, "tool": tool, "geometry": geometry,
                "params": params, "cut": cut, "spindle_rpm": spindle_rpm, "coolant": coolant,
            }),
            CamOperation::Pocket { name, tool, geometry, params, cut, spindle_rpm, coolant } => json!({
                "type": "pocket", "name": name, "tool": tool, "geometry": geometry,
                "params": params, "cut": cut, "spindle_rpm": spindle_rpm, "coolant": coolant,
            }),
            CamOperation::Part {
                name, tool, geometry, material, thickness, tier, top, finish_stock, break_through, coolant, hold, pockets, threads, thread_tool, thread_fit,
                openings, stock,
            } => json!({
                "type": "part", "name": name, "tool": tool, "geometry": geometry, "material": material, "thickness": thickness,
                "tier": tier, "top": top, "finish_stock": finish_stock, "break_through": break_through, "coolant": coolant, "hold": hold,
                "pockets": pockets, "threads": threads, "thread_tool": thread_tool, "thread_fit": thread_fit, "openings": openings, "stock": stock,
            }),
        }).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        match s.execute(id, &p) {
            Ok(v) => v,
            Err(e) => panic!("{id} {p}: {e}"),
        }
    }

    #[test]
    fn contour_and_pocket_post_to_verified_gcode() {
        let mut s = Session::default();
        run(
            &mut s,
            "cam.tool.define",
            json!({"number": 1, "diameter": 6, "flute_length": 20, "spindle_rpm": 8000, "feed": 600, "plunge_feed": 200, "stepdown": 3}),
        );
        run(&mut s, "cam.setup", json!({"name": "Top", "work_offset": 1, "stock": {"min": [0, 0, -10], "max": [40, 30, 0]}}));
        run(
            &mut s,
            "cam.op.contour",
            json!({
                "setup": "Top", "name": "Outside", "tool": 1,
                "outer": [[0,0],[40,0],[40,30],[0,30]],
                "side": "outside", "bottom": -6, "stepdown": 3,
            }),
        );
        run(
            &mut s,
            "cam.op.pocket",
            json!({
                "setup": "Top", "name": "Pocket", "tool": 1,
                "outer": [[5,5],[35,5],[35,25],[5,25]],
                "stepover": 2.5, "bottom": -3, "stepdown": 3,
            }),
        );
        let posted = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let gcode = posted["gcode"].as_str().unwrap();
        assert!(gcode.contains("G21"));
        assert!(gcode.contains("G54"));
        assert!(gcode.contains("M30"));
        assert!(posted["readback"]["within"].as_bool().unwrap());
        assert_eq!(posted["operations"], 2);

        let cold = Session::new(solidcraft_doc::Document::from_json(&s.doc.to_json()).unwrap());
        assert_eq!(cold.doc.cam.tools.len(), 1);
        assert_eq!(cold.doc.cam.setups[0].operations.len(), 2);
        assert!(cold.doc.format_pending.iter().any(|n| n == "cam-milling"));
        let again = run(&mut Session::new(cold.doc.as_ref().clone()), "cam.post", json!({"setup": "Top"}));
        assert!(again["readback"]["within"].as_bool().unwrap());

        let forced = run(&mut Session::new(s.doc.as_ref().clone()), "cam.post", json!({"setup": "Top", "verify": false}));
        assert!(forced["readback"]["within"].as_bool().unwrap());
    }

    #[test]
    fn a_machine_supplies_feeds_its_post_and_its_checks() {
        let mut s = Session::default();
        run(&mut s, "cam.tool.define", json!({"number": 1, "diameter": 6, "flute_length": 17, "flutes": 1}));
        // A recipe without touching the design, then one written into the tool.
        let asked = run(&mut s, "cam.feeds", json!({"material": "aluminum", "kind": "adaptive", "diameter": 6}));
        assert_eq!((asked["recipe"]["rpm"].as_f64(), asked["recipe"]["feed"].as_f64()), (Some(18500.0), Some(1730.0)));
        assert_eq!(asked["machine"], "flexihal-router");
        assert_eq!(s.doc.cam.tools[0].feed, None);
        let slot = run(&mut s, "cam.feeds", json!({"material": "aluminum", "kind": "slot", "tool": 1, "apply": true}));
        assert_eq!(slot["tool"]["feed"].as_f64(), Some(1110.0));
        let tool = &s.doc.cam.tools[0];
        assert_eq!((tool.spindle_rpm, tool.feed, tool.plunge_feed, tool.stepdown), (Some(18500.0), Some(1110.0), Some(560.0), Some(1.5)));

        run(&mut s, "cam.setup", json!({"name": "Top"}));
        run(
            &mut s,
            "cam.op.contour",
            json!({
                "setup": "Top", "name": "Outside", "tool": 1, "outer": [[0,0],[60,0],[60,40],[0,40]],
                "side": "outside", "bottom": -6.2, "ramp_angle": 3,
            }),
        );
        let posted = run(&mut s, "cam.post", json!({"setup": "Top", "machine": "flexihal-router", "machine_origin": [-700, -450, -60]}));
        let gcode = posted["gcode"].as_str().unwrap();
        let lines: Vec<&str> = gcode.lines().collect();
        assert_eq!(&lines[1..4], ["G90 G94 G17 G21", "G54", "G53 G0 Z-5"], "{gcode}");
        let on = lines.iter().position(|l| *l == "S18500 M3").unwrap();
        assert_eq!(lines[on + 1], "G4 P8");
        assert_eq!(&lines[lines.len() - 2..], ["G53 G0 Z-5", "M30"]);
        assert!(!gcode.contains("G43") && !gcode.contains("G49"));
        assert_eq!(
            (posted["post"].as_str(), posted["extension"].as_str(), posted["machine"].as_str()),
            (Some("grblhal"), Some("nc"), Some("flexihal-router"))
        );
        assert!(posted["readback"]["within"].as_bool().unwrap());
        assert_eq!(posted["issues"], json!([]));
        // The machine with another post still gets the machine's checks.
        let other = run(&mut s, "cam.post", json!({"setup": "Top", "machine": "flexihal-router", "post": "grblhal"}));
        assert!(!other["gcode"].as_str().unwrap().contains("G53"));

        // What would stop the program is an error, with the operation it is in.
        run(&mut s, "cam.tool.define", json!({"number": 2, "diameter": 6, "flute_length": 17, "spindle_rpm": 8000, "feed": 600}));
        run(&mut s, "cam.op.contour", json!({"setup": "Top", "name": "Slow", "tool": 2, "outer": [[0,0],[60,0],[60,40],[0,40]], "bottom": -1}));
        let refused = s.execute("cam.post", &json!({"setup": "Top", "machine": "flexihal-router"})).unwrap_err().to_string();
        assert!(refused.contains("Slow") && refused.contains("8000 rpm is outside the spindle"), "{refused}");
        // Without a machine the same program is written as before.
        assert!(run(&mut s, "cam.post", json!({"setup": "Top"}))["issues"].is_null());

        for (params, why) in [
            (json!({"material": "aluminum", "kind": "slot", "diameter": 6, "apply": true}), "`apply` needs `tool`"),
            (json!({"material": "unobtainium", "kind": "slot", "diameter": 6}), "`material` must be one of"),
            (json!({"material": "aluminum", "kind": "slot"}), "give `tool`"),
            (json!({"material": "aluminum", "kind": "slot", "tool": 9}), "no tool 9"),
            (json!({"material": "aluminum", "kind": "slot", "diameter": 6, "machine": "lathe"}), "unknown machine `lathe`"),
            (json!({"material": "aluminum", "kind": "slot", "diameter": -6}), "diameter"),
        ] {
            let e = s.execute("cam.feeds", &params).unwrap_err().to_string();
            assert!(e.contains(why), "{params}: {e}");
        }
        assert!(s.execute("cam.post", &json!({"setup": "Top", "machine": "lathe"})).is_err());
        assert!(run(&mut s, "cam.list", json!({}))["builtin_machines"].as_array().is_some_and(|m| m.contains(&json!("flexihal-router"))));
    }

    #[test]
    fn a_drawn_plate_is_cut_out_in_one_operation_that_follows_the_design() {
        let mut s = Session::default();
        run(&mut s, "parameters.add", json!({"name": "plate", "expression": "6 mm"}));
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [60, 40]}));
        run(&mut s, "sketch.circle.center", json!({"center": [30, 20], "radius": 10}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "cam.tool.define", json!({"number": 1, "diameter": 6, "flute_length": 17, "flutes": 1}));
        run(&mut s, "cam.setup", json!({"name": "Top"}));
        let planned = run(
            &mut s,
            "cam.op.part",
            json!({"setup": "Top", "name": "Plate", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": "plate"}),
        );
        // The drawn circle is the plate's opening, not a second part.
        assert_eq!(planned["cuts"], json!(["Plate: Opening 1 rough", "Plate: Opening 1 finish", "Plate: Outside rough", "Plate: Outside finish"]));
        // Tabs hold it, so the plan has nothing to warn of.
        assert_eq!(planned["issues"], json!([]));
        let listed = run(&mut s, "cam.list", json!({}));
        assert_eq!((&listed["setups"][0]["operations"][0]["type"], &listed["setups"][0]["operations"][0]["hold"]), (&json!("part"), &json!("tabs")));

        // Posting needs no machine named: a part is written for the router, with its checks.
        let posted = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let gcode = posted["gcode"].as_str().unwrap();
        assert_eq!(
            (posted["machine"].as_str(), posted["post"].as_str(), posted["operations"].as_u64()),
            (Some("flexihal-router"), Some("grblhal"), Some(4))
        );
        assert!(posted["readback"]["within"].as_bool().unwrap());
        assert!(gcode.contains("Z-6.2") && gcode.contains("G53 G0 Z-5") && (gcode.contains("G2 ") || gcode.contains("G3 ")), "{gcode}");
        assert!(posted["issues"].as_array().unwrap().iter().all(|i| i["severity"] == "warning"), "{}", posted["issues"]);
        // The tabs are 1 mm of the plate left at the bottom of the outside.
        assert!(gcode.contains("Z-5.2"), "{gcode}");

        // Without tabs the same operation says the part comes loose.
        let loose = run(
            &mut s,
            "cam.op.part",
            json!({"setup": "Top", "name": "Plate", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": "plate", "hold": "none"}),
        );
        let issues = loose["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!((issues[0]["severity"].as_str(), issues[0]["at"].as_str()), (Some("warning"), Some("Plate: Outside")));
        assert_eq!(s.doc.cam.setups[0].operations.len(), 1);

        // A thicker plate is the same operation, cut deeper.
        run(&mut s, "parameters.change", json!({"name": "plate", "expression": "10 mm"}));
        let deeper = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let text = deeper["gcode"].as_str().unwrap();
        assert!(text.contains("Z-10.2") && !text.contains("Z-6.2"), "{text}");

        // A plate the flutes cannot get through is refused, with why and where.
        run(&mut s, "parameters.change", json!({"name": "plate", "expression": "25 mm"}));
        let refused = s.execute("cam.post", &json!({"setup": "Top"})).unwrap_err().to_string();
        assert!(refused.contains("Plate") && refused.contains("longer cutter"), "{refused}");

        for (params, why) in [
            (json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "thickness": 6}), "`material` is required"),
            (json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "material": "cheese", "thickness": 6}), "`material` must be one of"),
            (json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "material": "aluminum"}), "`thickness`"),
            (json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": -6}), "thickness"),
            (json!({"setup": "Top", "name": "P", "tool": 7, "sketch": sketch, "material": "aluminum", "thickness": 6}), "no tool 7"),
            (json!({"setup": "Nope", "name": "P", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": 6}), "no setup `Nope`"),
            (
                json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": 6, "machine": "lathe"}),
                "unknown machine",
            ),
            (
                json!({"setup": "Top", "name": "P", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": 6, "hold": "glue"}),
                "`hold` must be one of tabs or none",
            ),
        ] {
            let e = s.execute("cam.op.part", &params).unwrap_err().to_string();
            assert!(e.contains(why), "{params}: {e}");
        }
        assert_eq!(s.doc.cam.setups[0].operations.len(), 1);
    }

    #[test]
    fn a_solid_is_carved_to_one_checked_gcode_file_a_cutter() {
        let mut s = Session::default();
        let ask = json!({"material": "aluminum", "tool_diameter": 6, "finish_diameter": 6});
        let nothing = s.execute("cam.carve", &ask).unwrap_err().to_string();
        assert!(nothing.contains("no body to carve"), "{nothing}");
        // A 60 × 40 × 9 mm base with a dome of 8 mm radius on it: 17 mm high in all.
        run(&mut s, "solid.box", json!({"corner": [0, 0, 0], "length": 60, "width": 40, "height": 9}));
        run(&mut s, "solid.sphere", json!({"center": [30, 20, 9], "radius": 8, "operation": "join"}));
        let state = s.model.state();
        assert_eq!(state.bodies.len(), 1);
        let body = state.bodies[0].name.clone();
        let kept = s.doc.clone();

        let dir = std::env::temp_dir().join(format!("solidcraft-cam-carve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut with_path = ask.clone();
        with_path["path"] = json!(dir.join("dome.nc").to_string_lossy());
        with_path["paths"] = json!(true);
        let out = run(&mut s, "cam.carve", with_path);
        assert_eq!(out["body"].as_str(), Some(body.as_str()));
        // The block: 6 mm of margin and the cutter's 3 mm radius round the part, 0.5 mm above it.
        // The work zero is its low corner, on its top.
        let near = |got: &Value, want: &[f64]| {
            let got: Vec<f64> = got.as_array().unwrap().iter().filter_map(Value::as_f64).collect();
            assert!(got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02), "{got:?} is not {want:?}");
        };
        near(&out["block"]["min"], &[-9.0, -9.0, 0.0]);
        near(&out["block"]["max"], &[69.0, 49.0, 17.5]);
        near(&out["zero"], &[-9.0, -9.0, 17.5]);
        // Two cutters, two programs: roughing and the walls with the flat one, finishing with the ball.
        let programs = out["programs"].as_array().unwrap();
        assert_eq!(programs.len(), 2);
        let cuts = |p: &Value| p["cuts"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str().map(str::to_string)).collect::<Vec<_>>();
        assert_eq!(
            (programs[0]["name"].as_str(), cuts(&programs[0])),
            (Some(format!("{body} rough").as_str()), vec!["Rough".to_string(), "Walls".to_string()])
        );
        assert_eq!((programs[1]["name"].as_str(), cuts(&programs[1])), (Some(format!("{body} finish").as_str()), vec!["Finish".to_string()]));
        assert_eq!((programs[0]["tool"]["kind"].as_str(), programs[1]["tool"]["kind"].as_str()), (Some("flat_endmill"), Some("ball_endmill")));
        assert_eq!((programs[0]["cuts"][0]["rpm"].as_f64(), programs[0]["cuts"][0]["feed"].as_f64()), (Some(18500.0), Some(1110.0)));
        for (program, file) in programs.iter().zip(["dome-1-rough.nc", "dome-2-finish.nc"]) {
            assert!(program["readback"]["within"].as_bool().unwrap());
            assert_eq!(program["machine"].as_str(), Some("flexihal-router"));
            assert_eq!(program["path"].as_str(), Some(dir.join(file).to_string_lossy().as_ref()));
            let written = std::fs::read_to_string(dir.join(file)).unwrap();
            assert_eq!(Some(written.as_str()), program["gcode"].as_str());
            assert!(written.contains("G53 G0 Z-5") && written.trim_end().ends_with("M30"));
        }
        assert!(!dir.join("dome.nc").exists());
        // Roughing: the cutter's centre stays 3 mm inside the block, comes down to the skin 0.5 mm
        // above the part's foot (17 mm below the block's top), and travels 5 mm above the block.
        let (lo, hi) = (&programs[0]["extents"]["min"], &programs[0]["extents"]["max"]);
        near(lo, &[3.0, 3.0, -17.0]);
        near(hi, &[75.0, 55.0, 5.0]);
        assert!(
            out["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| m.contains("0.50 mm skin"))),
            "{}",
            out["issues"]
        );
        // The paths come back in the model, one list a cut: nothing cuts below the skin, and the
        // finishing passes touch the dome's top.
        let paths = out["paths"].as_array().unwrap();
        assert_eq!(paths.iter().filter_map(|p| p["name"].as_str()).collect::<Vec<_>>(), ["Rough", "Walls", "Finish"]);
        let cutting = |p: &Value| p["points"].as_array().unwrap().iter().filter(|q| q[3] == 1.0).filter_map(|q| q[2].as_f64()).collect::<Vec<f64>>();
        let low = paths.iter().flat_map(cutting).fold(f64::INFINITY, f64::min);
        assert!((low - 0.5).abs() < 1e-6, "{low}");
        let top = paths[2]["points"].as_array().unwrap().iter().filter(|q| {
            let at = |k: usize| q[k].as_f64().unwrap_or(f64::NAN);
            q[3] == 1.0 && (at(0) - 30.0).hypot(at(1) - 20.0) < 0.7 && (at(2) - 17.0).abs() < 0.05
        });
        assert!(top.count() > 0);
        assert!(std::sync::Arc::ptr_eq(&s.doc, &kept), "carving keeps nothing in the design");

        // One cutter makes one program, written to the file named; a dry run writes nothing.
        let mut one = json!({"material": "aluminum", "tool_diameter": "6 mm", "path": dir.join("one.nc").to_string_lossy()});
        let single = run(&mut s, "cam.carve", one.clone());
        assert_eq!(single["programs"].as_array().map(Vec::len), Some(1));
        assert_eq!((single["programs"][0]["name"].as_str(), cuts(&single["programs"][0]).len()), (Some(body.as_str()), 3));
        assert!(dir.join("one.nc").exists());
        assert!(single["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| m.contains("ball end mill"))));
        one["path"] = json!(dir.join("never.nc").to_string_lossy());
        one["dry_run"] = json!(true);
        let tried = run(&mut s, "cam.carve", one);
        assert!(tried["dry_run"] == true && tried["programs"][0]["path"].is_null() && !dir.join("never.nc").exists());

        // What cannot be cut is refused with the reason, and hostile values are errors.
        for (change, why) in [
            (json!({"flute_length": 10}), "mm of flute"),
            (json!({"skin": 17}), "leaves nothing"),
            (json!({"body": "Nowhere"}), "no body `Nowhere`"),
            (json!({"finish_kind": "drill"}), "`finish_kind` must be ball or flat"),
            (json!({"material": "cheese"}), "`material` must be one of"),
            (json!({"tool_diameter": null}), "`tool_diameter` is required"),
            (json!({"tool_diameter": -6}), "diameter"),
            (json!({"margin": 1.0e9}), "margin"),
            (json!({"finish_stepover": 0}), "stepover"),
            (json!({"flutes": 2.5}), "`flutes` must be a whole number"),
            (json!({"path": ""}), "`path` must be a file name"),
        ] {
            let mut bad_ask = ask.clone();
            for (k, v) in change.as_object().unwrap() {
                bad_ask[k] = v.clone();
            }
            let e = s.execute("cam.carve", &bad_ask).unwrap_err().to_string();
            assert!(e.contains(why), "{bad_ask}: {e}");
        }
        // With a second body, the one to carve has to be named.
        run(&mut s, "solid.box", json!({"corner": [100, 0, 0], "length": 10, "width": 10, "height": 5}));
        let which = s.execute("cam.carve", &ask).unwrap_err().to_string();
        assert!(which.contains("name the `body` to carve"), "{which}");
        let mut named = ask.clone();
        named["body"] = json!(body);
        named["dry_run"] = json!(true);
        assert_eq!(run(&mut s, "cam.carve", named)["programs"].as_array().map(Vec::len), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sketch_goes_to_a_checked_gcode_file_in_one_step() {
        let mut s = Session::default();
        let ask = json!({"material": "aluminum", "thickness": 6, "tool_diameter": 6});
        let nothing = s.execute("cam.cut_out", &ask).unwrap_err().to_string();
        assert!(nothing.contains("draw the part's outline in a sketch first"), "{nothing}");
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [60, 40]}));
        run(&mut s, "sketch.circle.center", json!({"center": [30, 20], "radius": 10}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        let sketch_name = s.doc.feature(sketch).unwrap().name.clone();

        let dir = std::env::temp_dir().join(format!("solidcraft-cam-cut-out-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plate.nc");
        let mut with_path = ask.clone();
        with_path["path"] = json!(path.to_string_lossy());
        let out = run(&mut s, "cam.cut_out", with_path);
        assert_eq!(
            (out["setup"].as_str(), out["operation"].as_str(), out["machine"].as_str()),
            (Some("Router"), Some(sketch_name.as_str()), Some("flexihal-router"))
        );
        assert_eq!(out["cuts"].as_array().map(Vec::len), Some(4), "{}", out["cuts"]);
        assert_eq!(
            (out["cuts"][2]["name"].as_str(), out["cuts"][2]["rpm"].as_f64(), out["cuts"][2]["feed"].as_f64()),
            (Some(format!("{sketch_name}: Outside rough").as_str()), Some(18500.0), Some(1110.0))
        );
        assert_eq!(
            (out["tool"]["number"].as_u64(), out["tool"]["flutes"].as_u64(), out["tool"]["flute_length"].as_f64()),
            (Some(1), Some(1), Some(18.0))
        );
        assert!(out["readback"]["within"].as_bool().unwrap());
        // The roughing pass round the outside is the widest motion: 3.2 mm off the plate, 0.2 mm through it.
        let (lo, hi) = (&out["extents"]["min"], &out["extents"]["max"]);
        for (got, want) in [(&lo[0], -3.2), (&lo[1], -3.2), (&lo[2], -6.2), (&hi[0], 63.2), (&hi[1], 43.2), (&hi[2], 5.0)] {
            assert!((got.as_f64().unwrap() - want).abs() < 0.01, "{got} is not {want}: {}", out["extents"]);
        }
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Some(written.as_str()), out["gcode"].as_str());
        assert!(written.contains("G53 G0 Z-5") && written.trim_end().ends_with("M30"), "{written}");

        // A dry run plans and checks the same program and keeps nothing.
        let kept = s.doc.clone();
        let mut dry = ask.clone();
        dry["dry_run"] = json!(true);
        dry["thickness"] = json!(10);
        dry["tool_diameter"] = json!("8 mm");
        dry["path"] = json!(dir.join("never.nc").to_string_lossy());
        let tried = run(&mut s, "cam.cut_out", dry);
        assert_eq!(
            (tried["dry_run"].as_bool(), tried["tool"]["number"].as_u64(), tried["tool"]["diameter"].as_f64()),
            (Some(true), Some(2), Some(8.0))
        );
        assert!(tried["path"].is_null() && !dir.join("never.nc").exists());
        assert!(std::sync::Arc::ptr_eq(&s.doc, &kept), "a dry run leaves the design alone, with no undo step");

        // A second sketch gives the pockets: cut first, 2 mm deep, and kept with the part.
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.circle.center", json!({"center": [10, 30], "radius": 5}));
        let recess = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        let mut pocketed = ask.clone();
        pocketed["sketch"] = json!(sketch);
        pocketed["pockets"] = json!([{"sketch": recess, "depth": "2 mm"}]);
        pocketed["paths"] = json!(true);
        let cut = run(&mut s, "cam.cut_out", pocketed.clone());
        let names: Vec<&str> = cut["cuts"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(names.len(), 6, "{names:?}");
        assert!(names[0].ends_with("Pocket rough") && names[1].ends_with("Pocket finish") && names[5].ends_with("Outside finish"), "{names:?}");
        assert!(cut["gcode"].as_str().unwrap().contains("Z-2\n") || cut["gcode"].as_str().unwrap().contains("Z-2 "), "{}", cut["gcode"]);
        // Its paths come back in the model, one list a cut: the pocket's lowest point is 2 mm down.
        let paths = cut["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 6);
        let low = paths[0]["points"].as_array().unwrap().iter().filter_map(|p| p[2].as_f64()).fold(f64::INFINITY, f64::min);
        assert!((low + 2.0).abs() < 1e-6, "{low}");
        assert!(
            paths[0]["points"].as_array().unwrap().iter().any(|p| p[3] == 1.0) && paths[0]["points"].as_array().unwrap().iter().any(|p| p[3] == 0.0)
        );
        assert_eq!(run(&mut s, "cam.list", json!({}))["setups"][0]["operations"][0]["pockets"][0]["depth"], "2 mm");
        for (pockets, why) in [
            (json!([{"sketch": recess, "depth": "6 mm"}]), "goes through"),
            (json!([{"sketch": recess}]), "a pocket's `depth`"),
            (json!([{"sketch": 99999, "depth": 2}]), "no sketch"),
            (json!([7]), "each of `pockets`"),
            (json!("all"), "`pockets` must be a list"),
        ] {
            let mut bad_ask = pocketed.clone();
            bad_ask["pockets"] = pockets;
            let e = s.execute("cam.cut_out", &bad_ask).unwrap_err().to_string();
            assert!(e.contains(why), "{bad_ask}: {e}");
        }
        // Without pockets asked again, the part is kept without them. (The plate's sketch is named
        // from here on: the newest sketch is now the pocket's.)
        let mut ask = ask.clone();
        ask["sketch"] = json!(sketch);
        run(&mut s, "cam.cut_out", ask.clone());
        assert_eq!(run(&mut s, "cam.list", json!({}))["setups"][0]["operations"][0]["pockets"], json!([]));

        // Asked again, the same tool, setup and operation are used, not added to.
        let mut thinner = ask.clone();
        thinner["thickness"] = json!(3);
        let again = run(&mut s, "cam.cut_out", thinner);
        assert!(again["path"].is_null());
        assert!((again["extents"]["min"][2].as_f64().unwrap() + 3.2).abs() < 0.01);
        assert_eq!((s.doc.cam.tools.len(), s.doc.cam.setups.len(), s.doc.cam.setups[0].operations.len()), (1, 1, 1));
        // Another cutter is another tool; a defined one is used by its number.
        let small =
            run(&mut s, "cam.cut_out", json!({"material": "acrylic", "thickness": 3, "tool_diameter": 3.175, "flute_length": 12, "name": "Small"}));
        assert_eq!((small["tool"]["number"].as_u64(), small["operation"].as_str()), (Some(2), Some("Small")));
        let by_number = run(&mut s, "cam.cut_out", json!({"material": "aluminum", "thickness": 6, "tool": 1, "sketch": sketch}));
        assert_eq!(by_number["tool"]["number"].as_u64(), Some(1));
        assert_eq!((s.doc.cam.tools.len(), s.doc.cam.setups[0].operations.len()), (2, 2));

        // A round hole the cutter does not fit is marked at its centre for a drill, and said.
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [100, 0], "p1": [140, 30]}));
        run(&mut s, "sketch.circle.center", json!({"center": [120, 15], "radius": 2}));
        let bracket = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        let marked = run(
            &mut s,
            "cam.cut_out",
            json!({"sketch": bracket, "material": "aluminum", "thickness": 6, "tool": 1, "name": "Bracket", "dry_run": true}),
        );
        let names: Vec<&str> = marked["cuts"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(names, ["Bracket: Opening 1 mark", "Bracket: Outside rough", "Bracket: Outside finish"]);
        assert!(marked["gcode"].as_str().unwrap().contains("X120 Y15") && marked["gcode"].as_str().unwrap().contains("Z-0.5"), "{}", marked["gcode"]);
        assert!(
            marked["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| m.contains("4.000 mm hole"))),
            "{}",
            marked["issues"]
        );

        // One step to undo, and a refusal leaves the design as it was.
        let before = s.doc.cam.clone();
        for (params, why) in [
            (json!({"material": "aluminum", "thickness": 6}), "give `tool`"),
            (json!({"material": "aluminum", "thickness": 6, "tool": 9}), "no tool 9"),
            (json!({"material": "aluminum", "thickness": 6, "tool_diameter": 6, "flutes": 0}), "`flutes`"),
            (json!({"material": "aluminum", "thickness": 6, "tool_diameter": -6}), "diameter"),
            (json!({"material": "aluminum", "thickness": 60, "tool_diameter": 8, "setup": "Other"}), "longer cutter"),
            (json!({"material": "aluminum", "thickness": 6, "tool_diameter": 6, "machine": "lathe"}), "unknown machine"),
            (json!({"material": "aluminum", "thickness": 6, "tool_diameter": 6, "path": ""}), "`path`"),
            (json!({"thickness": 6, "tool_diameter": 6}), "`material` is required"),
        ] {
            let e = s.execute("cam.cut_out", &params).unwrap_err();
            assert!(matches!(&e, crate::EngineError::BadParams { cmd, msg } if cmd == "cam.cut_out" && msg.contains(why)), "{params}: {e}");
            assert_eq!(s.doc.cam, before, "{params}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plate_with_a_thread_goes_to_two_checked_gcode_files() {
        let mut s = Session::default();
        let nothing = s.execute("cam.holes", &json!({})).unwrap_err().to_string();
        assert!(nothing.contains("draw the part's outline in a sketch first"), "{nothing}");
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [60, 40]}));
        run(&mut s, "sketch.circle.center", json!({"center": [15, 20], "radius": 3.175}));
        run(&mut s, "sketch.circle.center", json!({"center": [45, 20], "radius": 3.175}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        let name = s.doc.feature(sketch).unwrap().name.clone();

        // The part's round holes, as the plan names them, in the setup's XY.
        let before = s.doc.clone();
        let listed = run(&mut s, "cam.holes", json!({"sketch": sketch}));
        let holes = listed["holes"].as_array().unwrap();
        assert_eq!(holes.len(), 2, "{listed}");
        let mut seen: Vec<(String, f64, f64, f64)> = holes
            .iter()
            .map(|h| {
                (h["name"].as_str().unwrap().to_owned(), h["at"][0].as_f64().unwrap(), h["at"][1].as_f64().unwrap(), h["diameter"].as_f64().unwrap())
            })
            .collect();
        seen.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert!(seen[0].0.starts_with("Opening ") && seen[1].0.starts_with("Opening ") && seen[0].0 != seen[1].0, "{seen:?}");
        for (got, want) in seen.iter().zip([(15.0, 20.0), (45.0, 20.0)]) {
            assert!((got.1 - want.0).abs() < 1e-9 && (got.2 - want.1).abs() < 1e-9 && (got.3 - 6.35).abs() < 1e-9, "{seen:?}");
        }
        let offered: Vec<&str> = listed["threads"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(offered.len() == 12 && offered.contains(&"1/4-20") && offered.contains(&"M6"), "{offered:?}");
        assert!(std::sync::Arc::ptr_eq(&s.doc, &before), "listing holes leaves the design alone");
        // Without a sketch named it is the newest sketch's.
        assert_eq!(run(&mut s, "cam.holes", json!({}))["holes"].as_array().map(Vec::len), Some(2));

        let dir = std::env::temp_dir().join(format!("solidcraft-cam-thread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = |dir: &std::path::Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let ask = json!({
            "sketch": sketch, "material": "aluminum", "thickness": 6, "tool_diameter": 3.175, "flute_length": 17,
            "threads": [{"at": [45, 20], "thread": "1/4-20"}],
            "thread_mill_diameter": "4.572 mm", "thread_mill_flutes": 3, "thread_mill_reach": 12, "thread_fit": "0.1 mm",
            "paths": true,
        });
        // A dry run plans and checks both programs and keeps and writes nothing.
        let mut dry = ask.clone();
        dry["dry_run"] = json!(true);
        dry["path"] = json!(dir.join("never.nc").to_string_lossy());
        let tried = run(&mut s, "cam.cut_out", dry);
        assert_eq!((tried["dry_run"].as_bool(), tried["thread"]["cuts"].as_array().map(Vec::len)), (Some(true), Some(1)), "{}", tried["thread"]);
        assert!(tried["path"].is_null() && tried["thread"]["path"].is_null() && files(&dir).is_empty());
        assert!(std::sync::Arc::ptr_eq(&s.doc, &before), "a dry run leaves the design alone");

        let mut with_path = ask.clone();
        with_path["path"] = json!(dir.join("plate.nc").to_string_lossy());
        let out = run(&mut s, "cam.cut_out", with_path.clone());
        // One file a cutter, in the order they are run; none under the bare name.
        assert_eq!(files(&dir), ["plate-1-cut.nc", "plate-2-thread.nc"]);
        assert!(out["path"].as_str().unwrap().ends_with("plate-1-cut.nc") && out["thread"]["path"].as_str().unwrap().ends_with("plate-2-thread.nc"));
        let cut_text = std::fs::read_to_string(dir.join("plate-1-cut.nc")).unwrap();
        let thread_text = std::fs::read_to_string(dir.join("plate-2-thread.nc")).unwrap();
        assert_eq!((Some(cut_text.as_str()), Some(thread_text.as_str())), (out["gcode"].as_str(), out["thread"]["gcode"].as_str()));
        // The first is the end mill's: the hole to thread is bored a pitch and 1 mm under the plate.
        let cuts: Vec<&str> = out["cuts"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(cuts.len(), 6, "{cuts:?}");
        assert!(cuts.iter().all(|c| !c.contains("Thread")) && cuts[5].ends_with("Outside finish"), "{cuts:?}");
        assert!(cut_text.contains("Z-8.27") && !cut_text.contains("Thread") && cut_text.trim_end().ends_with("M30"), "{cut_text}");
        assert_eq!((out["tool"]["number"].as_u64(), out["tool"]["kind"].as_str()), (Some(1), Some("flat_endmill")));
        // The second is the thread mill's alone: counter-clockwise helical arcs up from below the plate.
        let thread = &out["thread"];
        assert_eq!(
            (
                thread["tool"]["number"].as_u64(),
                thread["tool"]["kind"].as_str(),
                thread["tool"]["diameter"].as_f64(),
                thread["tool"]["flute_length"].as_f64(),
                thread["tool"]["flutes"].as_u64()
            ),
            (Some(2), Some("thread_mill"), Some(4.572), Some(12.0), Some(3))
        );
        let milled = thread["cuts"].as_array().unwrap();
        assert_eq!(milled.len(), 1);
        assert_eq!((milled[0]["name"].as_str(), milled[0]["rpm"].as_f64()), (Some(format!("{name}: Thread 1/4-20, 1 hole").as_str()), Some(12000.0)));
        assert!(milled[0]["feed"].as_f64().unwrap() > 100.0 && milled[0]["feed"].as_f64().unwrap() < 300.0, "{}", milled[0]);
        assert!(thread_text.contains("S12000 M3") && thread_text.contains("G53 G0 Z-5") && thread_text.trim_end().ends_with("M30"), "{thread_text}");
        assert!(thread_text.contains("Z-7.77") && thread_text.lines().any(|l| l.starts_with("G3 ") && l.contains(" Z")), "{thread_text}");
        assert!(!thread_text.lines().any(|l| l.starts_with("G2 ") || l == "M0" || l.contains("M6")), "{thread_text}");
        assert!(out["readback"]["within"].as_bool().unwrap() && thread["readback"]["within"].as_bool().unwrap());
        assert!(thread["readback"]["cut_minutes"].as_f64().unwrap() > 0.05);
        // It stays in the hole: the major radius less the tool's, and half the 0.1 mm fit.
        let (lo, hi) = (&thread["extents"]["min"], &thread["extents"]["max"]);
        for (got, want) in
            [(&lo[0], 45.0 - 0.939), (&hi[0], 45.0 + 0.939), (&lo[1], 20.0 - 0.939), (&hi[1], 20.0 + 0.939), (&lo[2], -7.77), (&hi[2], 5.0)]
        {
            // The extents are of the path's chords, 0.05 mm off its arcs at most.
            assert!((got.as_f64().unwrap() - want).abs() < 0.051, "{got} is not {want}: {}", thread["extents"]);
        }
        // Each program is told what it does below the plate: the cutter's that it bores the hole at
        // the thread's size and into the spoilboard, the thread mill's how far it goes.
        let said = |reply: &Value, words: &[&str]| {
            reply["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| words.iter().all(|w| m.contains(w))))
        };
        assert!(said(&out, &["Ø5.08 mm", "2.27 mm below the plate", "spoilboard"]), "{}", out["issues"]);
        assert!(said(thread, &["thread mill goes 1.77 mm below the plate"]) && !said(thread, &["spoilboard"]), "{}", thread["issues"]);
        // The thread file says in its first line what must have run before it.
        assert!(thread_text.lines().next().is_some_and(|l| l.contains("threads") && l.contains("run after the cut file")), "{thread_text}");
        // The crossing from hole to hole and every other rapid sideways is at the 5 mm clearance.
        let mut z = f64::NAN;
        for line in thread_text.lines().filter(|l| l.starts_with("G0 ")) {
            if let Some(word) = line.split(' ').find(|w| w.starts_with('Z')) {
                z = word[1..].parse().unwrap();
            }
            assert!(!(line.contains(" X") || line.contains(" Y")) || z.is_nan() || z >= 5.0 - 1e-9, "a rapid sideways at Z{z}: {line}");
        }
        // The paths to draw are both programs', the thread's last.
        let paths = out["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 7);
        assert!(paths[6]["name"].as_str().unwrap().contains("Thread"));
        // Both cutters, and the choice, are kept with the part.
        let cam = &s.doc.cam;
        assert_eq!((cam.tools.len(), cam.setups.len(), cam.setups[0].operations.len()), (2, 1, 1));
        let kept = run(&mut s, "cam.list", json!({}));
        let op = &kept["setups"][0]["operations"][0];
        assert_eq!(
            (&op["threads"], &op["thread_tool"], &op["thread_fit"]),
            (&json!([{"at": [45.0, 20.0], "thread": "1/4-20"}]), &json!(2), &json!("0.1 mm"))
        );
        // Asked again, nothing is added; the thread mill is found by its number too.
        let mut again = ask.clone();
        again["dry_run"] = json!(true);
        again.as_object_mut().unwrap().retain(|k, _| !k.starts_with("thread_mill"));
        again["thread_mill"] = json!(2);
        assert_eq!(run(&mut s, "cam.cut_out", again)["thread"]["tool"]["number"].as_u64(), Some(2));
        run(&mut s, "cam.cut_out", ask.clone());
        assert_eq!((s.doc.cam.tools.len(), s.doc.cam.setups[0].operations.len()), (2, 1));
        // The design reads back with the threads in it.
        let saved = s.doc.to_json();
        assert!(saved.contains("\"threads\"") && saved.contains("\"thread_tool\""), "{saved}");

        // The setup posted whole would change cutters at a stop, with no way to zero the thread mill
        // there: it is posted one cutter at a time.
        let mixed = s.execute("cam.post", &json!({"setup": "Router"})).unwrap_err().to_string();
        assert!(mixed.contains("one cutter at a time") && mixed.contains("`tool`"), "{mixed}");
        let posted = run(&mut s, "cam.post", json!({"setup": "Router", "tool": 1}));
        let text = posted["gcode"].as_str().unwrap();
        assert!(text.contains("Outside finish") && text.contains("Z-8.27") && !text.contains("Thread") && !text.lines().any(|l| l == "M0"), "{text}");
        assert!(posted["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| m.contains("spoilboard"))));
        let posted = run(&mut s, "cam.post", json!({"setup": "Router", "tool": 2}));
        let text = posted["gcode"].as_str().unwrap();
        assert!(text.contains("Thread 1/4-20") && !text.contains("Outside") && !text.lines().any(|l| l == "M0"), "{text}");
        assert!(posted["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().is_some_and(|m| m.contains("thread mill goes"))));
        assert_eq!(posted["operations"].as_u64(), Some(1));
        for (tool, why) in [(json!(9), "is cut with tool 9"), (json!("x"), "`tool` must be"), (json!(1.5), "`tool` must be")] {
            let e = s.execute("cam.post", &json!({"setup": "Router", "tool": tool})).unwrap_err().to_string();
            assert!(e.contains(why), "{tool}: {e}");
        }
        // A part saved by cam.op.part plans its threads the same way.
        let part = run(
            &mut s,
            "cam.op.part",
            json!({"setup": "Router", "name": "Again", "tool": 1, "sketch": sketch, "material": "aluminum", "thickness": 6,
                   "threads": [{"at": [15, 20], "thread": "M6"}], "thread_mill": 2}),
        );
        assert_eq!(part["cuts"].as_array().unwrap().last().and_then(Value::as_str), Some("Again: Thread M6, 1 hole"), "{part}");
        run(&mut s, "cam.op.remove", json!({"setup": "Router", "name": "Again"}));

        // A file chosen by one of the two names is the same pair, not a third and a fourth file.
        for chosen in ["plate-1-cut.nc", "plate-2-thread.nc"] {
            let mut same = with_path.clone();
            same["path"] = json!(dir.join(chosen).to_string_lossy());
            let again = run(&mut s, "cam.cut_out", same);
            assert!(
                again["path"].as_str().unwrap().ends_with("plate-1-cut.nc")
                    && again["thread"]["path"].as_str().unwrap().ends_with("plate-2-thread.nc")
            );
            assert_eq!(files(&dir), ["plate-1-cut.nc", "plate-2-thread.nc"], "{chosen}");
        }
        // An older one-file program of the part beside them is said: it bores no hole for a thread.
        std::fs::write(dir.join("plate.nc"), "(old)").unwrap();
        let beside = run(&mut s, "cam.cut_out", with_path.clone());
        assert!(said(&beside, &["plate.nc", "older program"]), "{}", beside["issues"]);
        assert_eq!(std::fs::read_to_string(dir.join("plate.nc")).unwrap(), "(old)", "it is said, not deleted");
        std::fs::remove_file(dir.join("plate.nc")).unwrap();
        assert!(!said(&run(&mut s, "cam.cut_out", with_path.clone()), &["older program"]));

        // What cannot be threaded as asked is refused before anything is written or kept.
        let before = s.doc.cam.clone();
        let written = files(&dir);
        for (change, why) in [
            (json!({"threads": [{"at": [40, 20], "thread": "1/4-20"}]}), "no round hole"),
            (json!({"threads": [{"at": [45, 20], "thread": "M7"}]}), "unknown thread `M7`"),
            (json!({"threads": [{"at": [45, 20]}]}), "`thread`"),
            (json!({"threads": [{"at": [45], "thread": "M6"}]}), "`at`"),
            (json!({"threads": [{"at": [45, "x"], "thread": "M6"}]}), "`at`"),
            (json!({"threads": "all"}), "`threads` must be a list"),
            (json!({"threads": [7]}), "each of `threads`"),
            (json!({"thread_fit": "2 mm"}), "fit"),
            (json!({"thread_mill_diameter": "5 mm"}), "does not fit"),
            (json!({"thread_mill_reach": "7 mm"}), "reach"),
            (json!({"thread_mill_flutes": 0}), "`thread_mill_flutes`"),
            (json!({"thread_mill_diameter": null}), "give `thread_mill`"),
            (json!({"thread_mill_diameter": null, "thread_mill": 1}), "not a thread mill"),
            (json!({"thread_mill_diameter": null, "thread_mill": 9}), "no tool 9"),
            (json!({"tool_diameter": 6}), "does not fit"),
        ] {
            let mut bad_ask = with_path.clone();
            bad_ask["path"] = json!(dir.join("refused.nc").to_string_lossy());
            for (k, v) in change.as_object().unwrap() {
                bad_ask[k] = v.clone();
            }
            let e = s.execute("cam.cut_out", &bad_ask).unwrap_err().to_string();
            assert!(e.contains(why), "{change}: {e}");
            assert_eq!(s.doc.cam, before, "{change}");
            assert_eq!(files(&dir), written, "{change}");
        }
        // 2000 threads are too many to keep.
        let many: Vec<Value> = (0..501).map(|i| json!({"at": [f64::from(i), 0.0], "thread": "M6"})).collect();
        let mut crowd = ask.clone();
        crowd["threads"] = json!(many);
        assert!(s.execute("cam.cut_out", &crowd).unwrap_err().to_string().contains("at most 500 threads"));

        // Without threads asked again the part is kept without them, in one file under its own name.
        let mut plain = json!({"sketch": sketch, "material": "aluminum", "thickness": 6, "tool": 1});
        plain["path"] = json!(dir.join("plain.nc").to_string_lossy());
        let out = run(&mut s, "cam.cut_out", plain.clone());
        assert!(out["thread"].is_null() && out["path"].as_str().unwrap().ends_with("plain.nc") && dir.join("plain.nc").exists());
        assert!(!std::fs::read_to_string(dir.join("plain.nc")).unwrap().contains("Z-8.27"));
        assert!(!said(&out, &["older program"]), "{}", out["issues"]);
        // Written under the name the threaded pair has, the pair left beside it is said: its thread
        // file would mill in holes this program does not bore.
        plain["path"] = json!(dir.join("plate.nc").to_string_lossy());
        let out = run(&mut s, "cam.cut_out", plain);
        assert!(said(&out, &["plate-2-thread.nc", "older program"]), "{}", out["issues"]);
        assert!(dir.join("plate-2-thread.nc").exists());
        let kept = run(&mut s, "cam.list", json!({}));
        assert_eq!((&kept["setups"][0]["operations"][0]["threads"], &kept["setups"][0]["operations"][0]["thread_tool"]), (&json!([]), &Value::Null));
        // A thread mill can be defined as a tool of its own.
        let defined = run(&mut s, "cam.tool.define", json!({"number": 7, "kind": "thread_mill", "diameter": 3.429, "flute_length": 12, "flutes": 3}));
        assert_eq!(defined["tool"]["kind"].as_str(), Some("thread_mill"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wide_opening_is_cut_out_with_its_piece_left_unless_it_is_told_to_be_milled() {
        let mut s = Session::default();
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.circle.center", json!({"center": [0, 0], "radius": 75}));
        run(&mut s, "sketch.circle.center", json!({"center": [0, 0], "radius": 57.15}));
        run(&mut s, "sketch.circle.center", json!({"center": [66, 0], "radius": 3}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        let name = s.doc.feature(sketch).unwrap().name.clone();

        // With the cutter told, cam.holes also lists the opening that cutter leaves a piece in.
        let listed = run(&mut s, "cam.holes", json!({"sketch": sketch, "tool_diameter": 3.175}));
        let left = listed["pieces"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{listed}");
        assert_eq!(left[0]["leave"].as_bool(), Some(true), "{listed}");
        assert!((left[0]["diameter"].as_f64().unwrap() - 114.3).abs() < 1e-9, "{listed}");
        assert!(left[0]["at"][0].as_f64().unwrap().abs() < 1e-9 && left[0]["at"][1].as_f64().unwrap().abs() < 1e-9, "{listed}");
        assert!(run(&mut s, "cam.holes", json!({"sketch": sketch})).get("pieces").is_none());
        assert!(s.execute("cam.holes", &json!({"sketch": sketch, "tool_diameter": 0})).is_err());

        // Unasked, the bore is cut round its edge and the plan says its piece is loose.
        let bore = format!("{name}: {}", left[0]["name"].as_str().unwrap());
        let ask = json!({"sketch": sketch, "material": "aluminum", "thickness": 1.6, "tool_diameter": 3.175, "dry_run": true});
        let loose = |out: &Value| {
            out["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["at"].as_str() == Some(bore.as_str()) && i["message"].as_str().is_some_and(|m| m.contains("no tabs hold it")))
        };
        let minutes = |out: &Value| out["readback"]["cut_minutes"].as_f64().unwrap();
        let cut = run(&mut s, "cam.cut_out", ask.clone());
        assert!(loose(&cut), "{}", cut["issues"]);
        assert!(cut["readback"]["within"].as_bool().unwrap());
        // Told to be milled, it is cleared whole, in several times the cutting.
        let mut milled = ask.clone();
        milled["openings"] = json!([{"at": [0, 0], "inside": "mill"}]);
        let cleared = run(&mut s, "cam.cut_out", milled.clone());
        assert!(!loose(&cleared), "{}", cleared["issues"]);
        assert!(minutes(&cleared) > 2.0 * minutes(&cut), "{} min milled, {} min cut out", minutes(&cleared), minutes(&cut));
        // The choice is kept with the part.
        milled["dry_run"] = json!(false);
        run(&mut s, "cam.cut_out", milled);
        let kept = run(&mut s, "cam.list", json!({}));
        assert_eq!(kept["setups"][0]["operations"][0]["openings"], json!([{"at": [0.0, 0.0], "inside": "mill"}]), "{kept}");

        // A choice that names no opening, an unknown word or a list that is no list is refused.
        let mut stale = ask.clone();
        stale["openings"] = json!([{"at": [70, 70], "inside": "leave"}]);
        let refused = s.execute("cam.cut_out", &stale).unwrap_err().to_string();
        assert!(refused.contains("no opening at X 70 Y 70"), "{refused}");
        for bad in [json!([{"at": [0, 0], "inside": "melt"}]), json!([{"inside": "mill"}]), json!("mill"), json!([7])] {
            let mut asked = ask.clone();
            asked["openings"] = bad.clone();
            assert!(s.execute("cam.cut_out", &asked).is_err(), "{bad}");
        }
    }

    #[test]
    fn setup_stores_model_bodies_and_wcs() {
        let mut s = Session::default();
        run(
            &mut s,
            "cam.setup",
            json!({
                "name": "Bodies",
                "model_bodies": ["Part"],
                "wcs": {"origin": [1.0, 2.0, 3.0], "x_axis": [1.0, 0.0, 0.0], "y_axis": [0.0, 1.0, 0.0]}
            }),
        );
        assert_eq!(s.doc.cam.setups[0].model_bodies, ["Part"]);
        assert_eq!(s.doc.cam.setups[0].work_origin, [1.0, 2.0, 3.0]);
        assert_eq!(s.doc.cam.setups[0].wcs.origin, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn setup_keeps_room_for_tool_axis_and_work_origin() {
        let mut s = Session::default();
        run(&mut s, "cam.setup", json!({"name": "Side", "tool_axis": [1, 0, 0], "x_axis": [0, 1, 0], "work_origin": [10, 20, 30]}));
        assert_eq!(s.doc.cam.setups[0].tool_axis, [1.0, 0.0, 0.0]);
        assert_eq!(s.doc.cam.setups[0].x_axis, Some([0.0, 1.0, 0.0]));
        assert_eq!(s.doc.cam.setups[0].work_origin, [10.0, 20.0, 30.0]);
        let cold = Session::new(solidcraft_doc::Document::from_json(&s.doc.to_json()).unwrap());
        assert_eq!(cold.doc.cam.setups[0].tool_axis, [1.0, 0.0, 0.0]);
        assert_eq!(cold.doc.cam.setups[0].x_axis, Some([0.0, 1.0, 0.0]));
        assert_eq!(cold.doc.cam.setups[0].work_origin, [10.0, 20.0, 30.0]);
        assert!(s.execute("cam.setup", &json!({"name": "Bad", "tool_axis": [0, 0, 0]})).is_err());
        assert!(s.execute("cam.setup", &json!({"name": "Skew", "x_axis": [0, 0, 1]})).is_err());
    }

    fn gcode_x_words(gcode: &str) -> Vec<i64> {
        gcode
            .split_whitespace()
            .filter_map(|w| w.strip_prefix('X'))
            .filter_map(|n| n.parse::<f64>().ok())
            .map(|x| (x * 100.0).round() as i64)
            .collect()
    }

    fn sketch_outside_gcode(s: &mut Session, setup: Value) -> String {
        run(s, "sketch.create", json!({"plane": "XY"}));
        run(s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [40, 30]}));
        let sketch = s.active_sketch.expect("sketch");
        run(s, "sketch.finish", json!({}));
        run(s, "cam.tool.define", json!({"number": 1, "diameter": 6, "flute_length": 20, "feed": 600, "plunge_feed": 200, "stepdown": 3}));
        run(s, "cam.setup", setup);
        run(
            s,
            "cam.op.contour",
            json!({
                "setup": "Top", "name": "Outside", "tool": 1,
                "sketch": sketch, "side": "outside", "bottom": -3, "stepdown": 3,
            }),
        );
        run(s, "cam.post", json!({"setup": "Top"}))["gcode"].as_str().unwrap().to_string()
    }

    #[test]
    fn work_origin_shifts_sketch_xy_and_offset_writes_g55() {
        let g0 = sketch_outside_gcode(&mut Session::default(), json!({"name": "Top"}));
        let g10 = sketch_outside_gcode(&mut Session::default(), json!({"name": "Top", "work_origin": [10, 0, 0]}));
        let g55 = sketch_outside_gcode(&mut Session::default(), json!({"name": "Top", "work_offset": 2}));
        assert!(g0.contains("G54"), "{g0}");
        assert!(g55.contains("G55"), "{g55}");
        assert!(!g55.contains("G54"), "{g55}");
        let x0 = gcode_x_words(&g0);
        let x10 = gcode_x_words(&g10);
        assert!(!x0.is_empty(), "{g0}");
        assert_ne!(x0, x10, "origin must move posted X\n{g0}\n{g10}");
        let shifted: Vec<i64> = x0.iter().map(|x| x - 1000).collect();
        assert_eq!(shifted, x10, "X(origin 10) should be X(origin 0) minus 10 mm\n{g0}\n{g10}");
    }

    #[test]
    fn x_axis_rotates_work_xy() {
        let g = sketch_outside_gcode(&mut Session::default(), json!({"name": "Top"}));
        let r = sketch_outside_gcode(&mut Session::default(), json!({"name": "Top", "x_axis": [0, 1, 0]}));
        assert_ne!(gcode_x_words(&g), gcode_x_words(&r), "a work X along model Y must change posted X\n{g}\n{r}");
        assert!(r.contains("G54"), "{r}");
    }

    #[test]
    fn refuses_unknown_tool_and_empty_post() {
        let mut s = Session::default();
        assert!(s.execute("cam.op.contour", &json!({"setup": "A", "name": "C", "tool": 1, "outer": [[0,0],[10,0],[10,10]], "bottom": -1})).is_err());
        run(&mut s, "cam.tool.define", json!({"number": 1, "diameter": 6, "flute_length": 20}));
        run(&mut s, "cam.setup", json!({"name": "A"}));
        assert!(s.execute("cam.post", &json!({"setup": "A"})).is_err());
        assert!(s.execute("cam.op.remove", &json!({"setup": "A", "name": "missing"})).is_err());
    }

    #[test]
    fn setup_without_name_uses_setup_n() {
        let mut s = Session::default();
        assert_eq!(run(&mut s, "cam.setup", json!({}))["setup"]["name"], "Setup 1");
        assert_eq!(run(&mut s, "cam.setup", json!({}))["setup"]["name"], "Setup 2");
        assert_eq!(s.doc.cam.setups.len(), 2);
        assert!(s.execute("cam.setup", &json!({"delete": true})).is_err());
    }

    #[test]
    fn list_and_delete() {
        let mut s = Session::default();
        run(&mut s, "cam.tool.define", json!({"number": 2, "diameter": 3, "flute_length": 12, "kind": "ball_endmill"}));
        run(&mut s, "cam.setup", json!({"name": "S"}));
        run(&mut s, "cam.op.contour", json!({"setup": "S", "name": "C", "tool": 2, "outer": [[0,0],[20,0],[20,10],[0,10]], "bottom": -2}));
        let list = run(&mut s, "cam.list", json!({}));
        assert_eq!(list["tools"].as_array().unwrap().len(), 1);
        assert_eq!(list["setups"][0]["operations"].as_array().unwrap().len(), 1);
        run(&mut s, "cam.op.remove", json!({"setup": "S", "name": "C"}));
        run(&mut s, "cam.setup", json!({"name": "S", "delete": true}));
        run(&mut s, "cam.tool.remove", json!({"number": 2}));
        assert!(s.doc.cam.is_empty());
    }

    #[test]
    fn sketch_profile_follows_the_design_and_exprs_eval() {
        let mut s = Session::default();
        run(&mut s, "parameters.add", json!({"name": "depth", "expression": "6 mm"}));
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [40, 30]}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "cam.tool.define", json!({"number": 1, "diameter": 6, "flute_length": 20, "feed": 600, "plunge_feed": 200, "stepdown": 3}));
        run(&mut s, "cam.setup", json!({"name": "Top"}));
        run(
            &mut s,
            "cam.op.contour",
            json!({
                "setup": "Top", "name": "Outside", "tool": 1,
                "sketch": sketch, "side": "outside", "bottom": "-depth", "stepdown": 3,
            }),
        );
        match &s.doc.cam.setups[0].operations[0] {
            CamOperation::Contour { geometry: CamGeometry::Sketch { .. }, cut, .. } => {
                assert_eq!(cut.bottom.as_str(), "-depth");
            }
            other => panic!("{other:?}"),
        }
        let posted = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let gcode = posted["gcode"].as_str().unwrap();
        assert!(gcode.contains("Z-6"), "{gcode}");
        assert!(posted["readback"]["within"].as_bool().unwrap());

        run(&mut s, "parameters.change", json!({"name": "depth", "expression": "8 mm"}));
        let again = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let g2 = again["gcode"].as_str().unwrap();
        assert!(g2.contains("Z-8"), "{g2}");
        assert!(!g2.contains("Z-6"), "{g2}");
    }

    #[test]
    fn circle_sketch_posts_g2_or_g3() {
        let mut s = Session::default();
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.circle.center", json!({"center": [0, 0], "radius": 10}));
        let sketch = s.active_sketch.expect("sketch");
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "cam.tool.define", json!({"number": 1, "diameter": 4, "flute_length": 16, "feed": 400, "plunge_feed": 100, "stepdown": 2}));
        run(&mut s, "cam.setup", json!({"name": "Top"}));
        run(
            &mut s,
            "cam.op.contour",
            json!({
                "setup": "Top", "name": "Boss", "tool": 1,
                "sketch": sketch, "side": "outside", "bottom": -2, "stepdown": 2,
            }),
        );
        let posted = run(&mut s, "cam.post", json!({"setup": "Top"}));
        let gcode = posted["gcode"].as_str().unwrap();
        assert!(gcode.contains("G2 ") || gcode.contains("G3 "), "{gcode}");
        assert!(posted["readback"]["within"].as_bool().unwrap());
    }
    /// A 30 x 20 mm plate with a 10 mm hole, drawn; the sketch's id.
    fn steel_tab(s: &mut Session) -> u64 {
        run(s, "sketch.create", json!({"plane": "XY"}));
        run(s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [30, 20]}));
        run(s, "sketch.circle.center", json!({"center": [15, 10], "radius": 5}));
        let sketch = s.active_sketch.expect("sketch");
        run(s, "sketch.finish", json!({}));
        sketch
    }

    #[test]
    fn a_steel_part_is_two_programs_the_openings_then_the_outside() {
        let mut s = Session::default();
        steel_tab(&mut s);
        let ask = json!({
            "material": "steel", "thickness": 3, "tool_diameter": 3, "flutes": 4, "flute_length": 9,
            "stock": {"kind": "block", "size": [36, 26], "drilled": 7},
        });
        let dir = std::env::temp_dir().join(format!("solidcraft-cam-steel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A file of the other kinds of program is beside where this one is written.
        std::fs::write(dir.join("tab-1-cut.nc"), "old").unwrap();
        let mut with_path = ask.clone();
        with_path["path"] = json!(dir.join("tab.nc").to_string_lossy());
        with_path["paths"] = json!(true);
        let out = run(&mut s, "cam.cut_out", with_path);
        // The reply's own program is the openings'; `outside` is the second. Each is told its cuts.
        let names = |reply: &Value| reply["cuts"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let op = out["operation"].as_str().unwrap().to_string();
        assert_eq!(names(&out), [format!("{op}: Opening 1 clear"), format!("{op}: Opening 1 finish")]);
        assert_eq!(names(&out["outside"]), [format!("{op}: Outside clear"), format!("{op}: Outside finish")]);
        // The side passes at their recipe's feed, the outside's lap at its own.
        let near = |told: &Value, feed: f64| told.as_f64().is_some_and(|f| (f - feed).abs() < 1e-6);
        assert_eq!(out["cuts"][0]["rpm"].as_f64(), Some(12000.0));
        assert!(
            near(&out["cuts"][0]["feed"], 1130.0) && near(&out["outside"]["cuts"][1]["feed"], 1340.0),
            "{} / {}",
            out["cuts"],
            out["outside"]["cuts"]
        );
        // Where the block is to lie, as it was said, and how closely.
        assert_eq!(out["stock"], json!({"kind": "block", "min": [-3.0, -3.0], "max": [33.0, 23.0], "margin": 1.0}));
        // Two files, tagged in the order they are run; each is its reply's program, checked.
        let (first, second) = (dir.join("tab-1-holes.nc"), dir.join("tab-2-outside.nc"));
        assert_eq!((out["path"].as_str(), out["outside"]["path"].as_str()), (first.to_str(), second.to_str()));
        assert_eq!(Some(std::fs::read_to_string(&first).unwrap().as_str()), out["gcode"].as_str());
        let outside = std::fs::read_to_string(&second).unwrap();
        assert_eq!(Some(outside.as_str()), out["outside"]["gcode"].as_str());
        assert!(!dir.join("tab.nc").exists());
        assert!(
            outside.lines().next().unwrap().contains("outside") && outside.contains("S12000") && outside.trim_end().ends_with("M30"),
            "{}",
            outside.lines().take(3).collect::<Vec<_>>().join(" / ")
        );
        // No coolant code unless it is asked for: steel is cut with an air blast.
        assert!(!outside.contains("M8"));
        assert!(out["readback"]["within"].as_bool().unwrap() && out["outside"]["readback"]["within"].as_bool().unwrap());
        // The plan's warnings are told with the first program, the stale file among them; nothing stops it.
        let warned = |what: &str| out["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().unwrap().contains(what));
        assert!(warned("hold the part through its openings") && warned("tab-1-cut.nc is beside these files"), "{}", out["issues"]);
        // The paths of both programs are told to draw.
        assert_eq!(out["paths"].as_array().map(Vec::len), Some(4));
        // The part is kept with its stock, and no coolant.
        let listed = run(&mut s, "cam.list", json!({}));
        let kept = &listed["setups"][0]["operations"][0];
        assert_eq!(
            (&kept["material"], &kept["stock"], &kept["coolant"]),
            (&json!("steel"), &json!({"kind": "block", "size": ["36", "26"], "drilled": "7"}), &json!(false))
        );

        // Posting the setup: a program at a time.
        let unstaged = s.execute("cam.post", &json!({"setup": "Router"})).unwrap_err().to_string();
        assert!(unstaged.contains("`stage`") && unstaged.contains("holes") && unstaged.contains("outside"), "{unstaged}");
        let posted = run(&mut s, "cam.post", json!({"setup": "Router", "stage": "outside"}));
        let text = posted["gcode"].as_str().unwrap();
        assert!(text.contains("Outside finish") && !text.contains("Opening 1"), "{}", text.lines().take(12).collect::<Vec<_>>().join(" / "));
        assert_eq!(posted["operations"].as_u64(), Some(2));
        let posted = run(&mut s, "cam.post", json!({"setup": "Router", "stage": "holes"}));
        let text = posted["gcode"].as_str().unwrap();
        assert!(text.contains("Opening 1 finish") && !text.contains("Outside"), "{}", text.lines().take(12).collect::<Vec<_>>().join(" / "));
        let wrong = s.execute("cam.post", &json!({"setup": "Router", "stage": "both"})).unwrap_err().to_string();
        assert!(wrong.contains("`stage` must be pins, holes, outside"), "{wrong}");
        // The reply says which program is its own, and lists the one after it.
        assert_eq!((out["stage"].as_str(), out["programs"].as_array().map(Vec::len)), (Some("holes"), Some(1)));
        assert_eq!(out["programs"][0]["stage"], "outside");
        assert!(out["pins"].is_null());

        // Steel without a stock told is a blank with 2 mm on every edge; a part with no opening the
        // cutter starts in is one program, with no tag in its file's name.
        let mut plain = json!({"material": "steel", "thickness": 3, "tool_diameter": 3, "flutes": 4, "flute_length": 9, "dry_run": true});
        let dry = run(&mut s, "cam.cut_out", plain.clone());
        assert_eq!(dry["stock"], json!({"kind": "blank", "min": [-2.0, -2.0], "max": [32.0, 22.0], "margin": 1.0}));
        assert!(dry["outside"].is_null() && names(&dry) == [format!("{op}: Outside clear"), format!("{op}: Outside finish")], "{}", dry["cuts"]);
        assert!(
            dry["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().unwrap().contains("drill Ø7 mm or more at X 15 Y 10")),
            "{}",
            dry["issues"]
        );
        let _ = std::fs::remove_dir_all(&dir);

        // What steel does not take is refused before anything is planned.
        plain["dry_run"] = json!(true);
        for (key, value, why) in [
            ("hold", json!("tabs"), "holding tabs"),
            ("threads", json!([{"at": [15, 10], "thread": "M6"}]), "threads"),
            ("pockets", json!([{"sketch": 1, "depth": 1}]), "pockets"),
            ("stock", json!({"kind": "billet"}), "`stock.kind` must be blank or block"),
            ("stock", json!({"kind": "block"}), "`stock.size`"),
            ("stock", json!({"kind": "block", "size": [36]}), "`stock.size`"),
            ("stock", json!({"kind": "blank", "allowance": ""}), "`stock.allowance`"),
            ("stock", json!({"kind": "blank", "drilled": [7]}), "`stock.drilled`"),
            ("stock", json!("blank"), "`stock` must be"),
        ] {
            let mut bad = plain.clone();
            bad[key] = value;
            let refused = s.execute("cam.cut_out", &bad).unwrap_err().to_string();
            assert!(refused.contains(why), "{key}: {refused}");
        }
        // A stock is steel's alone, and a plan that stops is an error that says why.
        let mut alu = plain.clone();
        (alu["material"], alu["stock"]) = (json!("aluminum"), json!({"kind": "blank"}));
        assert!(s.execute("cam.cut_out", &alu).unwrap_err().to_string().contains("`stock` is for steel"));
        let mut fat = plain.clone();
        fat["tool_diameter"] = json!(6);
        let fast = s.execute("cam.cut_out", &fat).unwrap_err().to_string();
        assert!(fast.contains("226 m/min"), "{fast}");
        // The feeds command gives steel its side pass, and no slot.
        let side = run(&mut s, "cam.feeds", json!({"material": "steel", "kind": "adaptive", "diameter": 3, "flutes": 4}));
        assert_eq!((side["recipe"]["rpm"].as_f64(), side["recipe"]["feed"].as_f64()), (Some(12000.0), Some(1130.0)));
        assert!(
            s.execute("cam.feeds", &json!({"material": "steel", "kind": "slot", "diameter": 3})).unwrap_err().to_string().contains("side passes")
        );
    }
    /// A steel part too thick for the cutter's flutes, cut from both sides: the pins' holes in the
    /// board, the first side's two programs, and the second side's two with the part turned over.
    #[test]
    fn a_thick_steel_part_is_five_programs_turned_over_on_two_pins() {
        let mut s = Session::default();
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [40, 30]}));
        for (center, radius) in [([10, 15], 5), ([30, 15], 5), ([20, 8], 4)] {
            run(&mut s, "sketch.circle.center", json!({"center": center, "radius": radius}));
        }
        run(&mut s, "sketch.finish", json!({}));
        let dir = std::env::temp_dir().join(format!("solidcraft-cam-steel-flip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ask = json!({
            "material": "steel", "thickness": 12, "tool_diameter": 3, "flutes": 4, "flute_length": 9,
            "stock": {"kind": "block", "size": [46, 36], "drilled": 7, "flip": {"pin_diameter": 8}},
        });
        // Without the flip the plan stops and offers it.
        let mut one_side = ask.clone();
        one_side["stock"] = json!({"kind": "block", "size": [46, 36], "drilled": 7});
        one_side["dry_run"] = json!(true);
        let deep = s.execute("cam.cut_out", &one_side).unwrap_err().to_string();
        assert!(deep.contains("9 mm of flute") && deep.contains("from both sides"), "{deep}");
        let mut with_path = ask.clone();
        with_path["path"] = json!(dir.join("thick.nc").to_string_lossy());
        with_path["paths"] = json!(true);
        let out = run(&mut s, "cam.cut_out", with_path);
        let op = out["operation"].as_str().unwrap().to_string();
        let names = |reply: &Value| reply["cuts"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // The reply's own program is the first run, the pins'; the four after it are listed in order.
        assert_eq!(out["stage"], "pins");
        assert_eq!(names(&out), [format!("{op}: Pin hole 1"), format!("{op}: Pin hole 2")]);
        let later = out["programs"].as_array().unwrap();
        assert_eq!(later.iter().map(|l| l["stage"].as_str().unwrap()).collect::<Vec<_>>(), ["holes", "outside", "holes_flipped", "outside_flipped"]);
        assert!(out["outside"].is_null() && out["thread"].is_null());
        assert_eq!(names(&later[1]), [format!("{op}: Outside clear"), format!("{op}: Outside finish")]);
        assert_eq!(names(&later[3]), [format!("{op}: Outside clear, flipped"), format!("{op}: Outside finish, flipped")]);
        assert!(names(&later[0]).len() == 6 && names(&later[2]).iter().all(|n| n.ends_with(", flipped")), "{:?}", names(&later[2]));
        // Where the pins stand: the two 10 mm openings, turned over; and where the block lies.
        let pins = out["pins"].as_array().unwrap();
        assert!(pins.len() == 2 && pins.contains(&json!([30.0, 15.0])) && pins.contains(&json!([10.0, 15.0])), "{}", out["pins"]);
        assert_eq!(out["stock"]["min"], json!([-3.0, -3.0]));
        // Five files, numbered in the order run; each is its reply's program, read back within limits.
        let files = ["thick-0-pins.nc", "thick-1-holes.nc", "thick-2-outside.nc", "thick-3-holes-flipped.nc", "thick-4-outside-flipped.nc"];
        for (file, reply) in files.iter().zip(std::iter::once(&out).chain(later)) {
            let text = std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(Some(text.as_str()), reply["gcode"].as_str(), "{file}");
            assert_eq!(reply["path"].as_str(), dir.join(file).to_str(), "{file}");
            assert!(reply["readback"]["within"].as_bool().unwrap() && text.trim_end().ends_with("M30") && !text.contains("M8"), "{file}");
        }
        assert!(!dir.join("thick.nc").exists());
        // Each side is cut half the steel and 0.5 mm deep; the pins' holes 8 mm into the board.
        assert!(out["extents"]["min"][2].as_f64().is_some_and(|z| (z + 8.0).abs() < 1e-9), "{}", out["extents"]);
        for side in [&later[1], &later[3]] {
            assert!(side["extents"]["min"][2].as_f64().is_some_and(|z| (z + 6.5).abs() < 1e-9), "{}", side["extents"]);
        }
        // What is said of the pins and the turning over is told with the first program.
        let warned = |what: &str| out["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().unwrap().contains(what));
        assert!(warned("at most 5 mm above the board") && warned("2 mm of play") && warned("turned over"), "{}", out["issues"]);
        // Only the first side's cuts are told to draw: the second side is cut as the mirror image.
        assert_eq!(out["paths"].as_array().map(Vec::len), Some(8));
        // The part is kept with its flip, and posted a program at a time.
        let listed = run(&mut s, "cam.list", json!({}));
        assert_eq!(listed["setups"][0]["operations"][0]["stock"]["flip"], json!({"pin_diameter": "8"}));
        let unstaged = s.execute("cam.post", &json!({"setup": "Router"})).unwrap_err().to_string();
        assert!(unstaged.contains("5 programs") && unstaged.contains("pins, then holes") && unstaged.contains("outside_flipped"), "{unstaged}");
        for (stage, has, lacks) in
            [("pins", "Pin hole 2", "Outside"), ("holes_flipped", "flipped", "Outside"), ("outside", "Outside finish", "flipped")]
        {
            let posted = run(&mut s, "cam.post", json!({"setup": "Router", "stage": stage}));
            let text = posted["gcode"].as_str().unwrap();
            assert!(text.contains(has) && !text.contains(lacks), "{stage}: {}", text.lines().take(8).collect::<Vec<_>>().join(" / "));
        }
        let _ = std::fs::remove_dir_all(&dir);

        // The pins named: by the centres of two round openings as drawn.
        let mut named = ask.clone();
        named["dry_run"] = json!(true);
        named["stock"]["flip"]["pins"] = json!([[20, 8], [10, 15]]);
        assert_eq!(run(&mut s, "cam.cut_out", named.clone())["pins"], json!([[20.0, 8.0], [30.0, 15.0]]));
        // What cannot be turned over as asked is an error that says why, and a flip said badly is refused.
        for (flip, why) in [
            (json!({"pin_diameter": 8, "pins": [[20, 8], [25, 25]]}), "no round opening"),
            (json!({"pin_diameter": 11}), "does not go in"),
            (json!({"pin_diameter": 3}), "4.5 mm"),
            (json!({}), "`stock.flip.pin_diameter`"),
            (json!({"pin_diameter": 8, "pins": [[20, 8]]}), "`stock.flip.pins`"),
            (json!({"pin_diameter": 8, "pins": [[20, 8], [10, "x"]]}), "`stock.flip.pins`"),
            (json!(true), "`stock.flip` must be"),
        ] {
            let mut bad = named.clone();
            bad["stock"]["flip"] = flip.clone();
            let refused = s.execute("cam.cut_out", &bad).unwrap_err().to_string();
            assert!(refused.contains(why), "{flip}: {refused}");
        }
        // A flip asked of a part the cutter reaches through is not made: two programs, and a note.
        let mut thin = named.clone();
        (thin["thickness"], thin["stock"]["flip"]) = (json!(3), json!({"pin_diameter": 8}));
        let out = run(&mut s, "cam.cut_out", thin);
        assert_eq!((out["stage"].as_str(), out["programs"].as_array().map(Vec::len)), (Some("holes"), Some(1)));
        assert!(out["pins"].is_null() && out["outside"].is_object());
        assert!(out["issues"].as_array().unwrap().iter().any(|i| i["message"].as_str().unwrap().contains("from one side")), "{}", out["issues"]);
    }
}
