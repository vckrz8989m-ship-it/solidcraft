//! Mild steel on a spindle that cannot turn slowly: narrow side passes and nothing else.
//!
//! At 12,000 rpm and more, steel is cut only by a small coated cutter with a short arc of its
//! edge in the material. So a steel part is not planned as a plate part is (a slot round the
//! outline, wide passes in the openings). Its stock is described, and what is to come off is
//! cleared by the adaptive clearing ([`crate::adaptive`]), which keeps the arc of the edge in
//! material at a load and under a limit, goes down only in open air and cuts in from there. Each
//! wall is then finished, a lap a level, entered on an arc from cleared space. Before a plan is
//! returned its paths are measured against the stock ([`crate::engagement`]), independently of
//! the planner: more of the edge in the steel than the limit, anywhere, stops the plan.
//!
//! The stock ([`Stock`]) is a blank cut to the part's shape with material left on every edge (a
//! plasma table's work), or a rectangular block. Either may have holes drilled beforehand at the
//! centres of round openings. It is taken [`MARGIN`] larger than said on every edge, for how it
//! was cut and where it was put down: the first passes cut air where it is not.
//!
//! The openings are cut first and are a program of their own ([`SteelPlan::holes`]). A blank has
//! nothing round it to clamp, and a block's surround is cut away, so the outside
//! ([`SteelPlan::outside`]) is cut once the hold has been changed: the part held through its
//! finished openings, or stuck down.
//!
//! A wall is cut as a cutter in steel can follow it: an inside corner sharper than one and a half
//! times the cutter's radius ([`TURN`]) is cut with that radius, so that the finishing lap turns
//! in it instead of stopping in it with a third of its edge buried. The plan says so. Where a
//! wall curves round the cutter, more of the edge is in the skin than along a straight wall, and
//! the lap is fed slower by as much, so the chip stays the one planned.
//!
//! A part thicker than the cutter's flutes is cut half from each side ([`Flip`]): as drawn, then
//! turned over left to right about the middle of its box and cut as its mirror image, each side
//! [`OVERLAP`] past the middle. Two pins in two of its round openings put it back in its place:
//! their holes are bored in the board under it beforehand ([`SteelPlan::pins`]).
//!
//! What cannot be cut this way is said, not tried: an opening with no hole to start in is left
//! alone, with what to drill; a wall too narrow or too sharp to follow, and material the passes
//! cannot clear within the limit, stop the plan.

use serde::{Deserialize, Serialize};
use solidcore_record::{Loop2, Region2, Seg2, Vec2, Vec3};
use solidcraft_geom::ArcMap;
use solidcraft_geom::prelude::*;

use crate::adaptive::{AdaptiveParams, AdaptivePath, HeightMap, MAX_CELLS, MoveRole, StockModel, adaptive_in};
use crate::engagement::{Material as Stuff, engagement};
use crate::helical::{BoreParams, Descent, Hole, bore};
use crate::offset::Shape;
use crate::router::auto::{even_stepdown, full_circle, middle, opening_name, outermost};
use crate::router::feeds::{CutKind, FeedRequest, Material, SIDE_DEPTH, SIDE_TOP_SPEED, SIDE_WIDTH, Tier, recipe};
use crate::router::{Issue, MachineProfile, Severity};
use crate::{
    CamError, ContourOptions, ContourParams, Cut, Entry, Feeds, Heights, Lead, Move, Operation, Result, Side, Tool, ToolKind, Toolpath, contour_with,
    invalid, offset_regions, verify,
};

/// The most of the cutter's edge in material the clearing is planned for (degrees), in the
/// order tried: the clearing's own check of its path refuses one now and then, by a few
/// thousandths of a millimetre, and plans the next.
const PLAN_LIMITS: [f64; 3] = [40.0, 38.0, 42.0];
/// The most of the cutter's edge the measurement of a clearing may find in material (degrees):
/// the limit it was planned for and what the first bite in a small hole adds. Measured on trial
/// parts: 36° to 41° round an outside, 38° to 42° in a hole with the [`START_ROOM`] there must be.
pub const CLEAR_STOP: f64 = 46.0;
/// The most of the cutter's edge the measurement of a finishing lap may find in material
/// (degrees). A lap's first touch has the skin on both sides of it (40° to 51° on trial parts),
/// and an inside corner of the tightest radius has up to 59°, where the lap is fed slower
/// ([`lap_feeds`]); more than this is steel the side passes left on the wall.
pub const LAP_STOP: f64 = 70.0;
/// Left on the walls by the clearing for the finishing lap (mm).
pub const SKIN: f64 = 0.1;
/// How much larger than said the stock is taken to be on every edge, and its holes smaller (mm).
pub const MARGIN: f64 = 1.0;
/// The room round the cutter in a hole it starts in, beyond the margin (mm). With less the
/// first bite is too deep (44° to 51° of the edge with half of this, on trial parts), and with
/// almost none the clearing finds nowhere to go down.
pub const START_ROOM: f64 = 1.0;
/// The smallest cutter steel is cut with (mm).
pub const SMALLEST_CUTTER: f64 = 2.0;
/// The least and the most a blank may have left on its edges (mm).
pub const ALLOWANCE: (f64, f64) = (0.5, 10.0);
/// How far past the middle of the steel each side of a part cut from both sides goes (mm): the
/// two sides' cuts overlap by twice this.
pub const OVERLAP: f64 = 0.5;
/// How deep the pins' holes are bored in the board (mm), where the cutter's flutes are that long.
pub const PIN_DEPTH: f64 = 8.0;
/// The thinnest pin whose hole the cutter bores in the board, in cutter diameters.
pub const THINNEST_PIN: f64 = 1.5;
/// How far short of the second side's cuts a pin must stop (mm).
const PIN_ROOM: f64 = 0.5;
/// The most regions and openings one part may have.
const MAX_LOOPS: usize = 2000;
/// Chord error allowed on curved boundaries (mm).
const TOLERANCE: f64 = 0.005;
/// Material within the cutter's reach a level of the clearing may leave (mm²): crumbs the
/// finishing lap takes. More is a place the side passes did not get into.
const CRUMBS: f64 = 0.5;
/// How far the cutter's centre may go beyond the stock, past the cutter's own diameter (mm).
const AIR: f64 = 1.0;
/// The radius the cutter's centre turns in at an inside corner, as a share of the cutter's
/// radius: walls meet in corners of the cutter's radius and this much more. Measured on the
/// finishing laps of trial parts, a corner of the cutter's own radius has 115° of the edge in the
/// steel, one a quarter larger 72° to 80°, one half larger 56° to 59°.
pub const TURN: f64 = 0.5;
/// How far a wall as it is cut may lie from the wall drawn, as a share of the corner radius: a
/// square corner's rounding (0.414) and a little. More is a slot, a notch or a corner the cutter
/// cannot follow.
const DEPART: f64 = 0.45;

/// What a steel part is cut from.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stock {
    /// The part's own shape with at most `allowance` mm left on every edge, inside and out.
    Blank { allowance: f64 },
    /// A rectangle `size` (X and Y, mm) centred on the part's bounding box.
    Block { size: [f64; 2] },
}

/// Cutting a part from both sides: half the thickness and [`OVERLAP`] from each, the part turned
/// over left to right about the middle of its bounding box between them, on two pins that stand
/// in the board and in two of its round openings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flip {
    /// The two round openings the pins stand in, by their centres as drawn. `None`: the two the
    /// plan cuts that are farthest apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pins: Option<[Vec2; 2]>,
    /// The pins' diameter (mm).
    pub pin_diameter: f64,
}

/// How a steel part is cut.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SteelCut {
    /// Thickness of the stock, which is the part's (mm).
    pub thickness: f64,
    #[serde(default)]
    pub tier: Tier,
    pub stock: Stock,
    /// The diameter of the holes drilled beforehand at the centre of every round opening the
    /// stock does not already have (mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drilled: Option<f64>,
    /// How far below the stock the cuts go (mm).
    pub break_through: f64,
    /// Height the tool travels at between cuts, above the stock's top (mm).
    pub clearance: f64,
    /// Height rapids stop at above the stock's top (mm).
    pub retract: f64,
    /// The stock's top in work coordinates (mm).
    pub top: f64,
    pub coolant: bool,
    /// Cut from both sides when the cutter's flutes do not reach through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<Flip>,
}

impl SteelCut {
    /// The usual cut: 0.2 mm through, travel 5 mm above the stock, whose top is work Z 0, and
    /// no coolant (an air blast is not the controller's to switch).
    pub fn new(thickness: f64, stock: Stock) -> SteelCut {
        SteelCut {
            thickness,
            tier: Tier::Standard,
            stock,
            drilled: None,
            break_through: 0.2,
            clearance: 5.0,
            retract: 0.5,
            top: 0.0,
            coolant: false,
            flip: None,
        }
    }

    fn validate(&self) -> Result<()> {
        if !(self.thickness > 0.0) || !(self.thickness <= 100.0) {
            return invalid("the steel's thickness must be above 0 and at most 100 mm");
        }
        if !(self.break_through >= 0.0) || !(self.break_through <= 5.0) {
            return invalid("the depth cut below the steel must be 0 to 5 mm");
        }
        if !(self.retract > 0.0) || !(self.clearance >= self.retract) || !(self.clearance <= 1000.0) {
            return invalid("the clearance height must be at least the retract height, which must be above 0");
        }
        if !self.top.is_finite() || self.top.abs() > 1.0e5 {
            return invalid("the steel's top must be finite");
        }
        match self.stock {
            Stock::Blank { allowance } => {
                if !(allowance >= ALLOWANCE.0) || !(allowance <= ALLOWANCE.1) {
                    return invalid(format!("what a blank has left on its edges must be {} to {} mm", ALLOWANCE.0, ALLOWANCE.1));
                }
            }
            Stock::Block { size: [x, y] } => {
                if !(x > 0.0) || !(y > 0.0) || !(x <= 1.0e4) || !(y <= 1.0e4) {
                    return invalid("a block's size must be above 0 and at most 10 m each way");
                }
            }
        }
        if let Some(d) = self.drilled
            && (!(d > 0.0) || !(d <= 1000.0))
        {
            return invalid("the diameter of the holes drilled first must be above 0");
        }
        if let Some(flip) = &self.flip {
            if !(flip.pin_diameter > 0.0) || !(flip.pin_diameter <= 100.0) {
                return invalid("the pins' diameter must be above 0 and at most 100 mm");
            }
            if flip.pins.is_some_and(|pins| pins.iter().any(|p| !p.is_finite() || p.x.abs() > 1.0e5 || p.y.abs() > 1.0e5)) {
                return invalid("the pins' places must lie within 100 m of the work zero");
            }
        }
        Ok(())
    }
}

/// The two programs of a steel part, and what could not be done as asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SteelPlan {
    /// The openings' cuts, in the order they are made: the first program, run with the stock
    /// held by its edges.
    pub holes: Vec<Operation>,
    /// The outside's: the second program, run with the part held through its openings or stuck
    /// down, the first hold taken off.
    pub outside: Vec<Operation>,
    pub issues: Vec<Issue>,
    /// Where the stock is to lie, as it was said (no margin): its low and high corners in work
    /// coordinates.
    pub stock_box: Option<[Vec2; 2]>,
    /// What the measurement found of each opening and of the outside: its name, and the most of
    /// the cutter's edge in the steel (degrees) in its side passes and on its finishing lap.
    pub measured: Vec<(String, f64, f64)>,
    /// Of a part cut from both sides, the second side's two programs: the part turned over.
    pub flipped: Option<Flipped>,
    /// Of a part cut from both sides, the program that bores the pins' holes in the board, run
    /// before the steel is put down, with Z zero on the board's top.
    pub pins: Vec<Operation>,
    /// Where the two pins stand, in work coordinates: their openings' centres, turned over.
    pub pin_places: Option<[Vec2; 2]>,
}

/// The second side's programs of a part cut from both sides, in the same work coordinates as the
/// first's: the part lies turned over left to right about the middle of its bounding box.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flipped {
    /// Its openings' cuts, run with the part on its pins and held by its edges.
    pub holes: Vec<Operation>,
    /// Its outside's, run with the part held through its openings or stuck down.
    pub outside: Vec<Operation>,
}

/// `regions` turned over left to right about the middle of `low` and `high` (X): each point's X
/// becomes `low + high - x`. Outlines and openings keep the sense they were given in.
pub fn mirrored(regions: &[Region2], low: f64, high: f64) -> Vec<Region2> {
    let over = |p: Vec2| Vec2::new(low + high - p.x, p.y);
    // A mirror turns a loop the other way round: it is given back reversed, as it was.
    let turned =
        |lp: &Loop2| Loop2 { segs: lp.segs.iter().map(|seg: &Seg2| seg.mapped(over, ArcMap::turn(std::f64::consts::PI, true))).collect() }.reversed();
    regions.iter().map(|r| Region2 { outer: turned(&r.outer), holes: r.holes.iter().map(turned).collect() }).collect()
}

/// A length in a message: at most three decimals.
fn mm(x: f64) -> String {
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.into() }
}

/// Loops as offsetting gives them (what is left on their left) as regions: each clockwise loop
/// a hole of the counter-clockwise loop round it.
fn regions_of(loops: Vec<Loop2>) -> Vec<Region2> {
    let (outers, holes): (Vec<Loop2>, Vec<Loop2>) = loops.into_iter().partition(|l| l.is_ccw());
    let mut out: Vec<Region2> = outers.into_iter().map(|outer| Region2 { outer, holes: Vec::new() }).collect();
    for hole in holes {
        let Some(p) = hole.segs.first().map(|s| s.start()) else { continue };
        if let Some(region) = out.iter_mut().find(|r| r.outer.contains(p)) {
            region.holes.push(hole);
        }
    }
    out
}

/// The low and high corners of the box round `loops`.
fn bounds<'a>(loops: impl Iterator<Item = &'a Loop2>) -> Option<[Vec2; 2]> {
    let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for seg in loops.flat_map(|l| &l.segs) {
        let b = seg.bounds();
        lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
        hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
    }
    (lo.is_finite() && hi.is_finite() && lo.x < hi.x && lo.y < hi.y).then_some([lo, hi])
}

fn rectangle(lo: Vec2, hi: Vec2) -> Loop2 {
    Loop2::polygon(&[lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)])
}

/// The stock as the clearing is told it: a height map over `lo` to `hi`, `top` inside the
/// stock's regions and `below` outside them.
fn stock_map(stock: &[Region2], lo: Vec2, hi: Vec2, cell: f64, top: f64, below: f64) -> HeightMap {
    let rings: Vec<_> = stock.iter().map(|s| (s.outer.polyline(1e-3), s.holes.iter().map(|h| h.polyline(1e-3)).collect::<Vec<_>>())).collect();
    let nx = ((hi.x - lo.x) / cell).ceil().max(1.0) as usize + 1;
    let ny = ((hi.y - lo.y) / cell).ceil().max(1.0) as usize + 1;
    let mut heights = Vec::with_capacity(nx.saturating_mul(ny));
    for j in 0..ny {
        for i in 0..nx {
            let p = Vec2::new(lo.x + (i as f64 + 0.5) * cell, lo.y + (j as f64 + 0.5) * cell);
            let inside = rings.iter().any(|(outer, holes)| outer.contains(p) && !holes.iter().any(|h| h.contains(p)));
            heights.push(if inside { top } else { below });
        }
    }
    HeightMap { x0: lo.x, y0: lo.y, dx: cell, dy: cell, nx, ny, heights }
}

/// `shape` (an outline with no openings) as a cutter can follow it that turns no tighter than
/// `radius` about the corners of its walls: from inside it (an opening), every part of it a disc
/// of that radius fits in; from outside it (a part), it with every gap such a disc does not fit
/// in filled. Inside corners come out round, at `radius`; nothing else moves.
fn followed(shape: &Region2, radius: f64, inside: bool) -> Result<Vec<Region2>> {
    let first = if inside { radius } else { -radius };
    let once = regions_of(offset_regions(std::slice::from_ref(shape), first, TOLERANCE)?);
    if once.is_empty() {
        return Ok(Vec::new());
    }
    Ok(regions_of(offset_regions(&once, -first, TOLERANCE)?))
}

/// The farthest the boundary of `drawn` lies from that of `cut`, and where.
fn departure(drawn: &Region2, cut: &[Region2]) -> Result<(f64, Vec2)> {
    let (own, other) = (Shape::from_regions(std::slice::from_ref(drawn), TOLERANCE)?, Shape::from_regions(cut, TOLERANCE)?);
    let mut worst = (0.0, Vec2::new(0.0, 0.0));
    for piece in own.loops().iter().flatten() {
        for t in [0.0, 0.25, 0.5, 0.75] {
            let p = piece.point_at(t);
            let away = other.dist(p);
            if away > worst.0 {
                worst = (away, p);
            }
        }
    }
    Ok(worst)
}

/// A wall as it is cut, or why it cannot be: `Ok(None)` where the cutter does not go in at all.
type Wall = std::result::Result<Option<Region2>, String>;

/// The wall `drawn` (an outline with no openings) as the cutter of `diameter` cuts it in steel
/// from `inside` or outside it, and whether its corners were rounded to do so.
fn wall(drawn: &Region2, diameter: f64, inside: bool) -> Result<(Wall, bool)> {
    let corner = 0.5 * diameter * (1.0 + TURN);
    let cut = match followed(drawn, corner, inside) {
        Ok(cut) => cut,
        Err(CamError::Stopped) => return Err(CamError::Stopped),
        Err(e) => return Ok((Err(format!("its shape cannot be followed: {e}")), false)),
    };
    let [one] = cut.as_slice() else {
        return Ok((if cut.is_empty() { Ok(None) } else { Err(narrow(diameter, None)) }, false));
    };
    if !one.holes.is_empty() {
        return Ok((Err(narrow(diameter, None)), false));
    }
    let (away, at) = departure(drawn, &cut)?;
    if away > DEPART * corner {
        return Ok((Err(narrow(diameter, Some((away, at)))), false));
    }
    Ok((Ok(Some(one.clone())), away > 0.01))
}

/// Why a wall cannot be followed.
fn narrow(diameter: f64, at: Option<(f64, Vec2)>) -> String {
    let corner = 0.5 * diameter * (1.0 + TURN);
    let place =
        at.map_or(String::new(), |(away, p)| format!(" at X {} Y {}, where the cut would stay {} mm off the line drawn", mm(p.x), mm(p.y), mm(away)));
    format!(
        "it is too narrow or too sharp for a {} mm cutter in steel{place}: steel is not slotted, so give inside corners a radius of {} mm or more and make every gap wider than {} mm",
        mm(diameter),
        mm(corner),
        mm(2.0 * corner)
    )
}

/// The arc of a cutter's edge (radians) in a skin `skin` thick on a wall: a straight one, or one
/// that curves round the cutter with the radius `wall` (an inside corner, a hole).
fn skin_arc(r: f64, skin: f64, wall: Option<f64>) -> f64 {
    let cos = match wall {
        Some(wall) if wall - r > 1e-6 => ((wall - skin).powi(2) - (wall - r).powi(2) - r * r) / (2.0 * r * (wall - r)),
        Some(_) => 0.0,
        None => 1.0 - skin / r,
    };
    cos.clamp(-1.0, 1.0).acos()
}

/// A finishing lap with each arc fed for the wall it is on. The lap climbs, so the wall is on the
/// right of the cutter's travel: an arc turning left has the wall curving round the cutter, more
/// of its edge in the skin, and is fed slower by as much as that thickens the chip (never under a
/// quarter of the lap's feed). Straight moves and arcs turning right keep the lap's feed.
fn lap_feeds(lap: Toolpath, r: f64) -> Toolpath {
    let along = skin_arc(r, SKIN, None).sin();
    let mut from: Option<Vec3> = None;
    let moves = lap
        .moves
        .into_iter()
        .map(|m| {
            let fed = match (m, from) {
                (Move::Arc { to, center, ccw: true, feed }, Some(at)) if (to.z - at.z).abs() <= 1e-9 => {
                    let turn = Vec2::new(to.x, to.y).dist(center);
                    let round = skin_arc(r, SKIN, Some(turn + r)).sin().max(along);
                    Move::Arc { to, center, ccw: true, feed: (feed * along / round).max(0.25 * feed) }
                }
                _ => m,
            };
            if let Some(to) = m.target() {
                from = Some(to);
            }
            fed
        })
        .collect();
    Toolpath { moves }
}

/// The moves of a path planned at the level `from`, at the level `to` instead. `None` for a
/// path with more than straight moves in it, which the clearing does not make here.
fn at_level(path: &Toolpath, from: f64, to: f64) -> Option<Vec<Move>> {
    let lower = |p: Vec3| if (p.z - from).abs() <= 1e-9 { Vec3::new(p.x, p.y, to) } else { p };
    path.moves
        .iter()
        .map(|m| match *m {
            Move::Rapid { to: p } => Some(Move::Rapid { to: lower(p) }),
            Move::Feed { to: p, feed } => Some(Move::Feed { to: lower(p), feed }),
            Move::Dwell { .. } => Some(*m),
            Move::Arc { .. } | Move::PlaneArc { .. } => None,
        })
        .collect()
}

/// How an opening is started.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    /// The stock has the opening already, smaller: a blank's.
    Cut,
    /// From a hole drilled at its centre: the centre, and the radius of air taken to be there.
    Drilled(Vec2, f64),
    /// It cannot be: there is no hole the cutter fits.
    Not,
}

/// An opening of the part.
struct Opening {
    name: String,
    /// Its boundary, counter-clockwise, as a region of its own.
    region: Region2,
    start: Start,
    /// The radius of the largest circle in it (mm).
    room: f64,
}

/// What is cleared and finished in one go: an opening, or the outside.
struct Feature<'a> {
    name: &'a str,
    /// What the clearing clears.
    clear: &'a [Region2],
    /// The walls the finishing lap follows, on `side` of them.
    walls: &'a [Region2],
    side: Side,
    /// The radius of the arc the lap is entered on (mm).
    lead: f64,
}

/// The heights, feeds and stock every cut of a plan shares.
struct Job<'a> {
    tool: &'a Tool,
    heights: Heights,
    /// The levels' heights, top down.
    levels: &'a [f64],
    clear: Feeds,
    lap: Feeds,
    rpm: f64,
    coolant: bool,
    model: &'a StockModel,
    stuff: &'a Stuff,
}

/// One feature's two operations, or why it cannot be cut.
type Cuts = std::result::Result<(Operation, Operation, Vec<String>, (f64, f64)), String>;

impl Job<'_> {
    /// Clears and finishes `f`. One level is planned and measured: the stock is the same all the
    /// way down, so the other levels are that level's moves at their own heights.
    fn cut(&self, f: &Feature) -> Result<Cuts> {
        let (r, top) = (self.tool.radius(), self.heights.top);
        let Some(&first) = self.levels.first() else { return invalid("a steel part needs a depth to cut") };
        let level = top - first;
        let one = Heights { bottom: first, ..self.heights };
        let load = SIDE_WIDTH * self.tool.diameter;
        let aimed = (1.0 - load / r).clamp(-1.0, 1.0).acos();
        let mut cleared: Option<AdaptivePath> = None;
        let mut refusal = String::new();
        for limit in PLAN_LIMITS {
            let params = AdaptiveParams {
                optimal_load: load,
                min_engagement: aimed / 3.0,
                max_engagement: limit.to_radians(),
                stock_to_leave: SKIN,
                tolerance: TOLERANCE,
                helix_diameter: r,
                ramp_angle: 3.0f64.to_radians(),
                climb: true,
            };
            match adaptive_in(f.clear, self.tool, &params, &Cut { heights: one, feeds: self.clear, stepdown: level }, self.model) {
                Ok(path) => {
                    cleared = Some(path);
                    break;
                }
                Err(CamError::Stopped) => return Err(CamError::Stopped),
                // The clearing's own check of its path: another limit plans another path.
                Err(CamError::Unsafe(why)) => refusal = why,
                Err(e) => return Ok(Err(format!("side passes cannot clear it: {e}"))),
            }
        }
        let Some(cleared) = cleared else { return Ok(Err(format!("side passes cannot clear it safely: {refusal}"))) };
        if cleared.helices > 0 {
            return Ok(Err("there is steel here the cutter can only reach by boring down into it, which steel does not take".into()));
        }
        if cleared.left_area > CRUMBS {
            return Ok(Err(format!(
                "about {:.1} mm² of steel is where side passes do not get: a slot, or a neck too narrow for the cutter to turn in",
                cleared.left_area
            )));
        }
        let wall = ContourParams { side: f.side, climb: true, stock_to_leave: 0.0, tolerance: TOLERANCE, ramp_angle: 0.0 };
        let opts = ContourOptions {
            lead: Some(Lead { radius: f.lead, sweep: std::f64::consts::FRAC_PI_2, line: 0.0 }),
            entry: Some(Entry::Plunge),
            ..ContourOptions::default()
        };
        let never = |_: Vec2, _: Vec2, _: f64| false;
        let lap = |heights: Heights| {
            contour_with(f.walls, self.tool, &wall, &opts, &Cut { heights, feeds: self.lap, stepdown: level }, &never).map(|path| lap_feeds(path, r))
        };
        let first_lap = match lap(one) {
            Ok(path) => path,
            Err(CamError::Stopped) => return Err(CamError::Stopped),
            Err(e) => return Ok(Err(format!("its wall cannot be finished: {e}"))),
        };
        // The level's clearing, then its lap, against the stock itself. The lap's moves are told
        // apart as entries are, so each is held to its own limit.
        let mut both = cleared.path.clone();
        both.moves.extend(first_lap.moves.iter().copied());
        let roles: Vec<MoveRole> =
            cleared.roles.iter().map(|_| MoveRole::Cut).chain(first_lap.moves.iter().map(|_| MoveRole::Entry)).take(both.moves.len()).collect();
        let found = match engagement(&both, Some(&roles), r, self.stuff, r) {
            Ok(found) => found,
            Err(CamError::Stopped) => return Err(CamError::Stopped),
            Err(e) => return Ok(Err(format!("its cuts could not be measured against the steel, so they are not trusted: {e}"))),
        };
        if found.max_deg > CLEAR_STOP {
            let at = found.worst_at.map_or(String::new(), |p| format!(" at X {} Y {}", mm(p.x), mm(p.y)));
            return Ok(Err(format!(
                "{:.0}° of the cutter's edge would be in the steel{at}, and {CLEAR_STOP:.0}° is the most a side pass may have: give the cutter more room there, leave less on the stock's edges, or use a smaller cutter",
                found.max_deg
            )));
        }
        if found.max_entry_deg > LAP_STOP {
            return Ok(Err(format!(
                "{:.0}° of the cutter's edge would be in the steel on the finishing lap, and {LAP_STOP:.0}° is the most it may have: the side passes left steel on the wall",
                found.max_entry_deg
            )));
        }
        // Every level: the first one's moves, lower.
        let mut moves = Vec::new();
        for &z in self.levels {
            let Some(lowered) = at_level(&cleared.path, first, z) else {
                return Ok(Err("the clearing made a move that cannot be repeated a level down".into()));
            };
            moves.extend(lowered);
        }
        let clearing = Toolpath { moves };
        verify(&clearing, &self.heights)?;
        let laps = match lap(self.heights) {
            Ok(path) => path,
            Err(CamError::Stopped) => return Err(CamError::Stopped),
            Err(e) => return Ok(Err(format!("its wall cannot be finished: {e}"))),
        };
        verify(&laps, &self.heights)?;
        let mut notes = cleared.warnings;
        if cleared.corner_area > 0.0 {
            notes.retain(|w| !w.contains("corners tighter"));
            notes.push(format!("corners sharper than the {} mm cutter are left round", mm(self.tool.diameter)));
        }
        let op = |name: String, path: Toolpath| Operation { name, tool: self.tool.clone(), spindle_rpm: self.rpm, coolant: self.coolant, path };
        Ok(Ok((op(format!("{} clear", f.name), clearing), op(format!("{} finish", f.name), laps), notes, (found.max_deg, found.max_entry_deg))))
    }
}

/// Which face of the steel a side's programs cut.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Face {
    /// The only one: the cuts go through.
    Whole,
    /// The first of two: the part as drawn, cut half deep.
    First,
    /// The second: the part turned over on its pins.
    Second,
}

/// What looks at a side's openings before anything is cut, and may stop the plan with why.
type Pick<'a> = &'a mut dyn FnMut(&[Opening]) -> std::result::Result<(), String>;

/// The programs that cut `regions` out of steel with `tool` on `machine`: the openings' and the
/// outside's, and of a part cut from both sides ([`SteelCut::flip`]) the second side's two and
/// the pins'.
pub fn plan_steel(regions: &[Region2], tool: &Tool, cut: &SteelCut, machine: &MachineProfile) -> Result<SteelPlan> {
    cut.validate()?;
    let through = cut.thickness + cut.break_through;
    let Some(flip) = cut.flip else { return plan_side(regions, tool, cut, machine, through, Face::Whole, None) };
    let failed = |plan: &SteelPlan| plan.issues.iter().any(|i| i.severity == Severity::Error);
    let stopped = |why: String| SteelPlan { issues: vec![Issue::error(None, why)], ..SteelPlan::default() };
    if through <= tool.flute_length {
        let mut plan = plan_side(regions, tool, cut, machine, through, Face::Whole, None)?;
        if !failed(&plan) {
            plan.issues.push(Issue::warning(
                None,
                format!(
                    "the cutter's {} mm of flute reaches through, so the part is cut from one side: it is not turned over, and no pins are needed",
                    mm(tool.flute_length)
                ),
            ));
        }
        return Ok(plan);
    }
    let (d, pin) = (tool.diameter, flip.pin_diameter);
    if pin < THINNEST_PIN * d {
        return Ok(stopped(format!(
            "the {} mm cutter bores a pin's hole in the board no smaller than Ø{} mm: use thicker pins",
            mm(d),
            mm(THINNEST_PIN * d)
        )));
    }

    // The first side, as drawn. Its openings say where the pins can stand.
    let depth = 0.5 * cut.thickness + OVERLAP;
    let place = |c: Vec2| format!("X {} Y {}", mm(c.x), mm(c.y));
    let mut chosen: Option<[(Vec2, f64); 2]> = None;
    let mut pick = |openings: &[Opening]| -> std::result::Result<(), String> {
        // The round openings, and whether the plan cuts each.
        let round: Vec<(Vec2, f64, bool)> =
            openings.iter().filter_map(|o| full_circle(&o.region.outer).map(|(c, radius)| (c, radius, o.start != Start::Not))).collect();
        let pair = match flip.pins {
            Some(asked) => {
                let mut found = Vec::with_capacity(2);
                for at in asked {
                    let Some(&(c, radius, opened)) = round.iter().find(|(c, ..)| c.dist(at) <= 0.01) else {
                        return Err(format!("there is no round opening at {} for a pin: pins stand in two of the part's round openings", place(at)));
                    };
                    if !opened {
                        return Err(format!("the opening at {} is not cut by this plan, so no pin can stand in it", place(c)));
                    }
                    found.push((c, radius));
                }
                match found.as_slice() {
                    [a, b] if a.0.dist(b.0) > 0.01 => [*a, *b],
                    _ => return Err("the pins need two different round openings".into()),
                }
            }
            None => {
                let opened: Vec<(Vec2, f64)> = round.iter().filter(|o| o.2).map(|&(c, radius, _)| (c, radius)).collect();
                let mut best: Option<(f64, [(Vec2, f64); 2])> = None;
                for (i, a) in opened.iter().enumerate() {
                    for b in opened.iter().skip(i + 1) {
                        let apart = a.0.dist(b.0);
                        if best.is_none_or(|(most, _)| apart > most) {
                            best = Some((apart, [*a, *b]));
                        }
                    }
                }
                match best {
                    Some((_, pair)) => pair,
                    None => {
                        return Err(format!(
                            "a part is turned over on pins in two round openings that this plan cuts, and it has {}: it cannot be cut from both sides",
                            opened.len()
                        ));
                    }
                }
            }
        };
        for (c, radius) in pair {
            if pin > 2.0 * radius + 1e-9 {
                return Err(format!("a Ø{} mm pin does not go in the Ø{} mm opening at {}: use thinner pins", mm(pin), mm(2.0 * radius), place(c)));
            }
        }
        chosen = Some(pair);
        Ok(())
    };
    let mut plan = plan_side(regions, tool, cut, machine, depth, Face::First, Some(&mut pick))?;
    if failed(&plan) {
        return Ok(plan);
    }
    let (Some(pins), Some([lo, hi])) = (chosen, plan.stock_box) else { return Ok(stopped("the pins' places could not be chosen".into())) };

    // The second side: the part turned over left to right, the stock with it.
    let over = |p: Vec2| Vec2::new(lo.x + hi.x - p.x, p.y);
    let second = plan_side(&mirrored(regions, lo.x, hi.x), tool, cut, machine, depth, Face::Second, None)?;
    if let Some(stop) = second.issues.iter().find(|i| i.severity == Severity::Error) {
        let at = stop.at.as_ref().map(|at| format!("{at}, turned over"));
        let mut halted = stopped(stop.message.clone());
        halted.issues.iter_mut().for_each(|i| i.at.clone_from(&at));
        return Ok(halted);
    }
    let turned = |ops: Vec<Operation>| ops.into_iter().map(|o| Operation { name: format!("{}, flipped", o.name), ..o }).collect::<Vec<_>>();
    plan.flipped = Some(Flipped { holes: turned(second.holes), outside: turned(second.outside) });
    plan.measured.extend(second.measured.into_iter().map(|(name, passes, lap)| (format!("{name}, flipped"), passes, lap)));
    for issue in second.issues {
        if !plan.issues.contains(&issue) {
            plan.issues.push(issue);
        }
    }

    // The pins' holes in the board, where the openings come to lie turned over.
    let places = [over(pins[0].0), over(pins[1].0)];
    let deep = PIN_DEPTH.min(tool.flute_length);
    let wood = recipe(&FeedRequest::new(Material::Hardwood, d, tool.flutes, CutKind::Bore), machine)?;
    let heights = Heights { clearance: cut.clearance, retract: cut.retract, top: 0.0, bottom: -deep };
    let params = BoreParams {
        heights,
        feeds: Feeds { cut: wood.feed, plunge: wood.ramp_feed },
        descent: Descent::Ramp { angle: 3.0f64.to_radians(), max_pitch: wood.depth.min(tool.flute_length) },
        climb: true,
        stepover: wood.width.min(d),
        stock_to_leave: 0.1,
        finish_passes: 1,
    };
    for (n, at) in places.iter().enumerate() {
        let name = format!("Pin hole {}", n + 1);
        let bored = match bore(&[Hole { center: *at, diameter: pin }], tool, &params) {
            Ok(bored) => bored,
            Err(CamError::Stopped) => return Err(CamError::Stopped),
            Err(e) => return Ok(stopped(format!("the pins' holes cannot be bored in the board: {e}"))),
        };
        verify(&bored.path, &heights)?;
        plan.issues.extend(bored.warnings.into_iter().map(|w| Issue::warning(Some(name.clone()), w)));
        plan.pins.push(Operation { name, tool: tool.clone(), spindle_rpm: wood.rpm, coolant: false, path: bored.path });
    }
    plan.pin_places = Some(places);

    // What no path can say of the two sides and the pins.
    plan.issues.push(Issue::warning(
        None,
        format!(
            "the steel is thicker than the cutter's {} mm of flute, so each side is cut {} mm deep: the part as drawn, then turned over left to right about X {} onto its pins and cut as its mirror image; a faint line is left round the walls where the two sides' cuts meet",
            mm(tool.flute_length),
            mm(depth),
            mm(0.5 * (lo.x + hi.x))
        ),
    ));
    plan.issues.push(Issue::warning(
        None,
        format!(
            "run the pins' program first, before the steel is put down, with Z zero on the board's top: it bores Ø{} mm holes {} mm deep at {} and {}, at feeds for hardwood; every other program's Z zero is the steel's top. The pins may stand at most {} mm above the board, or the second side's cuts reach them",
            mm(pin),
            mm(deep),
            place(places[0]),
            place(places[1]),
            mm((0.5 * cut.thickness - OVERLAP - PIN_ROOM).max(0.0))
        ),
    ));
    for (c, radius) in pins {
        let play = 2.0 * radius - pin;
        if play > 0.02 {
            plan.issues.push(Issue::warning(
                None,
                format!(
                    "a Ø{} mm pin in the Ø{} mm opening drawn at {} has {} mm of play: turned over, the part can lie that far out of place. Pins the size of their openings put it back where it was",
                    mm(pin),
                    mm(2.0 * radius),
                    place(c),
                    mm(play)
                ),
            ));
        }
    }
    Ok(plan)
}

/// One side's two programs: `regions` cut `depth` deep from the steel's top.
fn plan_side(
    regions: &[Region2],
    tool: &Tool,
    cut: &SteelCut,
    machine: &MachineProfile,
    depth: f64,
    face: Face,
    pick: Option<Pick>,
) -> Result<SteelPlan> {
    cut.validate()?;
    machine.validate()?;
    tool.validate()?;
    if regions.is_empty() {
        return invalid("a part needs at least one closed outline");
    }
    if regions.iter().map(|r| 1 + r.holes.len()).sum::<usize>() > MAX_LOOPS {
        return Err(CamError::TooLarge(format!("a part of more than {MAX_LOOPS} outlines and openings")));
    }
    let parts: Vec<Region2> = outermost(regions).into_iter().cloned().collect();
    let Some([part_lo, part_hi]) = bounds(parts.iter().map(|p| &p.outer)) else {
        return invalid("a part needs an outline that is not inside another's opening");
    };
    if ![part_lo.x, part_lo.y, part_hi.x, part_hi.y].iter().all(|v| v.abs() <= 1.0e5) {
        return invalid("the part must lie within 100 m of the work zero");
    }
    let mut plan = SteelPlan::default();
    let stop = |mut plan: SteelPlan, at: Option<String>, why: String| {
        plan.holes.clear();
        plan.outside.clear();
        plan.measured.clear();
        plan.issues.push(Issue::error(at, why));
        Ok(plan)
    };

    // The cutter: a small flat end mill, slow enough at its edge at the spindle's slowest speed.
    let (d, r) = (tool.diameter, tool.radius());
    if tool.kind != ToolKind::FlatEndmill {
        return stop(plan, None, format!("steel is cut with a flat end mill, not a {}", tool.kind.label()));
    }
    let speed = std::f64::consts::PI * d * machine.spindle.rpm_min / 1000.0;
    if speed > SIDE_TOP_SPEED {
        let largest = SIDE_TOP_SPEED * 1000.0 / (std::f64::consts::PI * machine.spindle.rpm_min);
        return stop(
            plan,
            None,
            format!(
                "the edge of a {} mm cutter runs at {speed:.0} m/min at the spindle's slowest speed, {:.0} rpm, and steel takes {SIDE_TOP_SPEED:.0} at most: use a coated cutter of {} to {:.1} mm",
                mm(d),
                machine.spindle.rpm_min,
                mm(SMALLEST_CUTTER),
                (largest * 10.0).floor() / 10.0
            ),
        );
    }
    if d < SMALLEST_CUTTER {
        return stop(plan, None, format!("a {} mm cutter is too slight for steel: use one of at least {} mm", mm(d), mm(SMALLEST_CUTTER)));
    }
    let total = depth;
    if total > tool.flute_length {
        let why = match face {
            Face::Whole if 0.5 * cut.thickness + OVERLAP <= tool.flute_length => format!(
                "the cut is {} mm deep and the cutter has {} mm of flute: use a cutter with longer flutes, or cut the part from both sides, turned over on pins in two of its round openings",
                mm(total),
                mm(tool.flute_length)
            ),
            Face::Whole => {
                format!("the cut is {} mm deep and the cutter has {} mm of flute: use a cutter with longer flutes", mm(total), mm(tool.flute_length))
            }
            Face::First | Face::Second => format!(
                "each side is cut {} mm deep (half the steel and {} mm) and the cutter has {} mm of flute: use a cutter with longer flutes",
                mm(total),
                mm(OVERLAP),
                mm(tool.flute_length)
            ),
        };
        return stop(plan, None, why);
    }

    // Feeds: side passes a level deep, and the lap that takes the skin off the walls.
    let tier = match cut.tier {
        Tier::Careful => 0,
        Tier::Standard => 1,
        Tier::Bold => 2,
    };
    let level = even_stepdown(total, SIDE_DEPTH.get(tier).copied().unwrap_or(1.0) * d);
    let ask = |kind: CutKind, width: Option<f64>| {
        let mut request = FeedRequest::new(Material::Steel, d, tool.flutes, kind);
        (request.tier, request.width, request.depth, request.flute_length) = (cut.tier, width, Some(level), Some(tool.flute_length));
        recipe(&request, machine)
    };
    let (side, fine) = (ask(CutKind::Adaptive, None)?, ask(CutKind::Finish, Some(SKIN))?);
    for w in side.warnings.iter().chain(&fine.warnings) {
        if !plan.issues.iter().any(|i| i.message == *w) {
            plan.issues.push(Issue::warning(None, w.clone()));
        }
    }
    let heights = Heights { clearance: cut.top + cut.clearance, retract: cut.top + cut.retract, top: cut.top, bottom: cut.top - total };
    let levels = Cut { heights, feeds: Feeds { cut: side.feed, plunge: side.ramp_feed }, stepdown: level }.levels()?;

    // The walls as the cutter follows them: the outlines, then the openings and how each is started.
    let mut rounded = false;
    let mut outlines: Vec<Region2> = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        let name = if parts.len() > 1 { format!("Part {} outside", i + 1) } else { "Outside".to_string() };
        match wall(&Region2 { outer: part.outer.clone(), holes: Vec::new() }, d, false)? {
            (Ok(Some(outline)), round) => {
                rounded |= round;
                outlines.push(outline);
            }
            (Ok(None), _) => return stop(plan, Some(name), "its outline has no shape the cutter can follow".into()),
            (Err(why), _) => return stop(plan, Some(name), why),
        }
    }
    let mut openings: Vec<Opening> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        for (j, hole) in part.holes.iter().enumerate() {
            let name = opening_name(parts.len(), i, j);
            let round = full_circle(hole).filter(|(c, radius)| c.is_finite() && radius.is_finite() && *radius > 0.0);
            // A circle is followed as it is; any other opening as the cutter turns in its corners.
            let drawn = Region2 { outer: hole.ccw(), holes: Vec::new() };
            let region = match round {
                Some(_) => drawn,
                None => match wall(&drawn, d, true)? {
                    (Ok(Some(region)), round) => {
                        rounded |= round;
                        region
                    }
                    (Ok(None), _) => {
                        plan.issues.push(Issue::warning(
                            Some(name),
                            format!(
                                "this opening is narrower than {} mm everywhere, which a {} mm cutter does not cut in steel: it is left alone",
                                mm(d * (1.0 + TURN)),
                                mm(d)
                            ),
                        ));
                        continue;
                    }
                    (Err(why), _) => return stop(plan, Some(name), why),
                },
            };
            // A circle's radius is exact; any other opening's largest circle is found to a hundredth.
            let (room, slack) = match round {
                Some((_, radius)) => (radius, 1e-6),
                None => (region.outer.inradius(0.01), 0.01),
            };
            let has = match cut.stock {
                Stock::Blank { allowance } => room - (allowance + MARGIN) >= r + START_ROOM - slack,
                Stock::Block { .. } => false,
            };
            let start = match (has, round, cut.drilled) {
                (true, ..) => Start::Cut,
                (false, Some((centre, radius)), Some(drill)) => {
                    let air = 0.5 * drill - MARGIN;
                    if 0.5 * drill + SKIN > radius {
                        plan.issues.push(Issue::warning(
                            Some(name.clone()),
                            format!("a Ø{} mm drill leaves nothing of this Ø{} mm hole to cut: it is left as drilled", mm(drill), mm(2.0 * radius)),
                        ));
                        Start::Not
                    } else if air < r + START_ROOM - 1e-6 {
                        plan.issues.push(Issue::warning(Some(name.clone()), no_start(d, Some((centre, radius)), Some(drill))));
                        Start::Not
                    } else {
                        Start::Drilled(centre, air)
                    }
                }
                (false, round, _) => {
                    plan.issues.push(Issue::warning(Some(name.clone()), no_start(d, round, None)));
                    Start::Not
                }
            };
            openings.push(Opening { name, region, start, room });
        }
    }
    if let Some(pick) = pick
        && let Err(why) = pick(&openings)
    {
        return stop(plan, None, why);
    }

    // The stock, a margin larger than said, and where it is to lie.
    let (mut stock, stock_box) = match cut.stock {
        Stock::Blank { allowance } => {
            let grown = match offset_regions(&parts, -(allowance + MARGIN), TOLERANCE) {
                Ok(loops) => regions_of(loops),
                Err(e) => return stop(plan, None, format!("the blank's shape cannot be worked out from the part's: {e}")),
            };
            (grown, [part_lo - Vec2::new(allowance, allowance), part_hi + Vec2::new(allowance, allowance)])
        }
        Stock::Block { size: [x, y] } => {
            let (middle, half) = ((part_lo + part_hi) * 0.5, Vec2::new(0.5 * x, 0.5 * y));
            let (lo, hi) = (middle - half, middle + half);
            if lo.x > part_lo.x - MARGIN || lo.y > part_lo.y - MARGIN || hi.x < part_hi.x + MARGIN || hi.y < part_hi.y + MARGIN {
                return stop(
                    plan,
                    None,
                    format!(
                        "a block {} × {} mm is not {} mm larger all round than the part, which is {} × {} mm: use a larger block",
                        mm(x),
                        mm(y),
                        mm(MARGIN),
                        mm(part_hi.x - part_lo.x),
                        mm(part_hi.y - part_lo.y)
                    ),
                );
            }
            let edge = Vec2::new(MARGIN, MARGIN);
            (vec![Region2 { outer: rectangle(lo - edge, hi + edge), holes: Vec::new() }], [lo, hi])
        }
    };
    plan.stock_box = Some(stock_box);
    for opening in &openings {
        if let Start::Drilled(centre, air) = opening.start
            && let Some(piece) = stock.iter_mut().find(|s| s.outer.contains(centre))
        {
            piece.holes.push(Loop2::circle(centre, air).reversed());
        }
    }
    let Some([stock_lo, stock_hi]) = bounds(stock.iter().map(|s| &s.outer)) else {
        return stop(plan, None, "the stock has no shape".into());
    };

    // The clearing's raster is the cutter's: a part too large for it is said before anything is planned.
    let reach = Vec2::new(d + AIR, d + AIR);
    let (frame_lo, frame_hi) = (stock_lo - reach, stock_hi + reach);
    let cell = r / 16.0;
    let cells = ((frame_hi.x - frame_lo.x) / cell + 2.0) * ((frame_hi.y - frame_lo.y) / cell + 2.0);
    if !(cells <= 0.9 * MAX_CELLS as f64) {
        let across = (0.9 * MAX_CELLS as f64).sqrt() * cell - 2.0 * (d + AIR);
        return stop(
            plan,
            None,
            format!(
                "the steel is {} × {} mm with its margins, more than a {} mm cutter's side passes are planned over (about {:.0} mm square): cut it in parts, or with a larger cutter",
                mm(stock_hi.x - stock_lo.x),
                mm(stock_hi.y - stock_lo.y),
                mm(d),
                across.max(0.0)
            ),
        );
    }
    let edge = Vec2::new(1.0, 1.0);
    let model = StockModel {
        heights: Some(stock_map(&stock, frame_lo - edge, frame_hi + edge, cell, cut.top, heights.bottom - 10.0)),
        rest_tolerance: 0.02,
        ..StockModel::default()
    };
    let stuff = Stuff { regions: stock, top: cut.top, within: None };
    let job = Job {
        tool,
        heights,
        levels: &levels,
        clear: Feeds { cut: side.feed, plunge: side.ramp_feed },
        lap: Feeds { cut: fine.feed, plunge: side.ramp_feed },
        rpm: side.rpm,
        coolant: cut.coolant,
        model: &model,
        stuff: &stuff,
    };

    // Openings first, each from the one before it.
    let mut left: Vec<&Opening> = openings.iter().filter(|o| o.start != Start::Not).collect();
    let mut at = Vec2::new(0.0, 0.0);
    while !left.is_empty() {
        let nearest = left
            .iter()
            .enumerate()
            .min_by(|a, b| middle(&a.1.region.outer).dist(at).total_cmp(&middle(&b.1.region.outer).dist(at)))
            .map_or(0, |(k, _)| k);
        let opening = left.swap_remove(nearest);
        at = middle(&opening.region.outer);
        let one = std::slice::from_ref(&opening.region);
        let lead = (0.5 * r).min(0.5 * (opening.room - r - SKIN)).max(crate::MIN_ARC_RADIUS);
        match job.cut(&Feature { name: &opening.name, clear: one, walls: one, side: Side::Inside, lead })? {
            Ok((clear, finish, notes, (passes, lap))) => {
                plan.issues.extend(notes.into_iter().map(|n| Issue::warning(Some(opening.name.clone()), n)));
                plan.holes.extend([clear, finish]);
                plan.measured.push((opening.name.clone(), passes, lap));
            }
            Err(why) => return stop(plan, Some(opening.name.clone()), why),
        }
    }

    // Then the outside: everything of the stock that is not a part, out to the open air round it.
    let surround = [Region2 { outer: rectangle(frame_lo, frame_hi), holes: outlines.iter().map(|p| p.outer.reversed()).collect() }];
    match job.cut(&Feature {
        name: "Outside",
        clear: &surround,
        walls: &outlines,
        side: Side::Outside,
        lead: (0.5 * r).max(crate::MIN_ARC_RADIUS),
    })? {
        Ok((clear, finish, notes, (passes, lap))) => {
            plan.issues.extend(notes.into_iter().map(|n| Issue::warning(Some("Outside".into()), n)));
            plan.outside.extend([clear, finish]);
            plan.measured.push(("Outside".into(), passes, lap));
        }
        Err(why) => return stop(plan, Some("Outside".into()), why),
    }

    // What no path can say.
    if rounded {
        plan.issues.push(Issue::warning(
            None,
            format!(
                "inside corners sharper than a {} mm radius are cut with that radius: the tightest a {} mm cutter turns in steel",
                mm(r * (1.0 + TURN)),
                mm(d)
            ),
        ));
    }
    if matches!(cut.stock, Stock::Blank { .. }) {
        plan.issues.push(Issue::warning(
            None,
            "a plasma-cut edge is harder than the steel under it and wears the cutter: grind the dross off the blank before it is cut",
        ));
    }
    let held = match face {
        Face::Whole if plan.holes.is_empty() => {
            "nothing holds the part while its outside is cut: stick it down, or hold it through holes drilled to size beforehand, with nothing where the cutter goes round it".to_string()
        }
        Face::Whole => {
            "the openings are cut with the steel held by its edges; before the outside is cut, hold the part through its openings (or stick it down) and take the first hold off, with nothing where the cutter goes round it".to_string()
        }
        // Half deep, nothing goes through the openings yet, and the steel's lower edge is left whole.
        Face::First => format!(
            "the first side is cut {} mm deep, and nothing can be bolted through its openings yet: hold the steel by the lowest {} mm of its edges (a vise, or low clamps) or stick it down, with nothing standing higher where the cutter goes round it",
            mm(depth),
            mm((cut.thickness - depth).max(0.0))
        ),
        Face::Second => {
            "turned over on its pins, the part's openings are cut with it held by its edges; before its outside is cut, hold it through openings the pins are not in (or stick it down) and take the first hold off, with nothing where the cutter goes round it".to_string()
        }
    };
    plan.issues.push(Issue::warning(None, held));
    Ok(plan)
}

/// Why an opening is left alone, and what would let it be cut: the smallest drill the cutter
/// starts in, where the opening is round and large enough for one.
fn no_start(cutter: f64, round: Option<(Vec2, f64)>, drilled: Option<f64>) -> String {
    // The cutter, the margin all round it and a little room, up to the next half millimetre.
    let drill = ((cutter + 2.0 * (MARGIN + START_ROOM)) * 2.0).ceil() / 2.0;
    match (round, drilled) {
        (Some((centre, radius)), _) if 0.5 * drill + SKIN <= radius => format!(
            "{} there is no hole the {} mm cutter can start in, so this Ø{} mm hole is left alone: drill Ø{} mm or more at X {} Y {} first and give that as the holes drilled, or drill it to size by hand",
            match drilled {
                Some(d) => format!("a Ø{} mm drilled hole is too small to start in;", mm(d)),
                None => String::new(),
            },
            mm(cutter),
            mm(2.0 * radius),
            mm(drill),
            mm(centre.x),
            mm(centre.y)
        )
        .trim_start()
        .to_string(),
        (Some((_, radius)), _) => {
            format!("this Ø{} mm hole is too small for the {} mm cutter to open in steel: it is left alone, to drill to size by hand", mm(2.0 * radius), mm(cutter))
        }
        (None, _) => format!(
            "the stock has no opening here the {} mm cutter can start in, and one that is not round cannot be started from a drilled hole: it is left alone",
            mm(cutter)
        ),
    }
}
