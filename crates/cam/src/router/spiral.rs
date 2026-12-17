//! A closed wall cut without tabs, sinking steadily round it.
//!
//! [`crate::contour`] goes down into each depth pass along a short ramp, on round to where it
//! started, and then round once more at that depth: two laps a pass. Here the cutter goes down
//! steadily as it goes round, a stepdown a lap, and makes one flat lap at the bottom. A wall cut
//! in one pass (a finishing pass, a thin sheet) goes down its ramp and makes one lap from where
//! it reached the bottom. The wall is the same one: the same offset, the same way round, the
//! same top, bottom and feeds.
//!
//! An edge too short for that keeps [`crate::contour`]'s passes: [`spiral`] gives `None`.

use solidcore_record::Region2;

use crate::offset::{Shape, reversed};
use crate::ops::{Builder, check_leave, check_ramp, mills};
use crate::piece::Piece;
use crate::{ContourParams, Cut, Result, Side, Tool, Toolpath};

/// A piece is not split nearer than this to one of its ends (mm): what would be left is too
/// short to be written as a move of its own.
const SLIVER: f64 = 1e-6;

/// Round the wall of the one region `regions` holds, on the side `params` says: down steadily
/// over a run, then one flat lap at the bottom from where the bottom was reached.
///
/// The run is a lap for each of `cut`'s depth passes, so that the cutter is never more than a
/// stepdown below the lap before; with one depth pass it is the depth at the ramp angle.
///
/// `None`, for [`crate::contour`] to cut the wall as it always has, when the spiral would be
/// steeper than the ramp angle, when the one pass's ramp is longer than the edge, when there is
/// no ramp angle, on the line itself ([`Side::On`]), or when the wall is not one loop.
pub(crate) fn spiral(regions: &[Region2], tool: &Tool, params: &ContourParams, cut: &Cut) -> Result<Option<Toolpath>> {
    tool.validate()?;
    cut.validate()?;
    check_leave(params.stock_to_leave)?;
    check_ramp(params.ramp_angle)?;
    let [region] = regions else { return Ok(None) };
    if params.side == Side::On || !(params.ramp_angle > 0.0) || !region.holes.is_empty() {
        return Ok(None);
    }
    mills(tool, params.ramp_angle)?;
    let shape = Shape::from_regions(regions, params.tolerance)?;
    let away = tool.radius() + params.stock_to_leave;
    let loops = if params.side == Side::Outside { shape.offset(-away)? } else { shape.offset(away)? };
    let [raw] = loops.as_slice() else { return Ok(None) };
    // Loops come with the region on their left: round a part that is conventional, inside an
    // opening climb. The other way round is the loop reversed, as a contour runs it.
    let natural_is_climb = params.side != Side::Outside;
    let lp: Vec<Piece> = if params.climb == natural_is_climb { raw.clone() } else { reversed(raw) };
    let Some(first) = lp.first() else { return Ok(None) };
    let length: f64 = lp.iter().map(Piece::length).sum();
    let (top, bottom) = (cut.heights.top, cut.heights.bottom);
    let depth = top - bottom;
    let passes = cut.levels()?.len();
    let steepest = params.ramp_angle.tan();
    if !(length > 1e-3) || !(depth > 1e-9) || !(steepest > 0.0) {
        return Ok(None);
    }
    let run = if passes > 1 { passes as f64 * length } else { depth / steepest };
    if !run.is_finite() || depth / run > steepest * (1.0 + 1e-9) || (passes == 1 && run > length) {
        return Ok(None);
    }
    let end = run + length;
    let z_at = |d: f64| if d >= run { bottom } else { top - depth * (d / run) };

    let mut b = Builder::new(cut);
    b.travel_to(first.start())?;
    b.descend_to(top, top)?;
    let mut done = 0.0;
    'round: for _ in 0..passes + 2 {
        for piece in &lp {
            let l = piece.length();
            if !(l > 1e-12) {
                continue;
            }
            let (d0, d1) = (done, done + l);
            // Where this piece's cut ends: at its own end, or part way along the last piece.
            let stop = if end < d1 - SLIVER { end } else { d1 };
            // Where it reaches the bottom, if that is inside it and not at an end.
            let floor = if (run - stop).abs() <= SLIVER { stop } else { run };
            let mut from = d0;
            for to in [floor, stop] {
                if to > from + SLIVER && to <= stop {
                    let whole = from == d0 && to == d1;
                    let sub = if whole { *piece } else { piece.sub((from - d0) / l, (to - d0) / l) };
                    b.cut_piece(&sub, z_at(from), z_at(to))?;
                    from = to;
                }
            }
            done = d1;
            if stop < d1 || d1 >= end - SLIVER {
                break 'round;
            }
        }
    }
    b.finish().map(Some)
}
