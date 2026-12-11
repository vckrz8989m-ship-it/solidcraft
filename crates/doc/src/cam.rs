//! CAM setups persisted on the design: tools, setups and 2D milling operations.
//! Toolpaths are never stored; they are computed when posting (`cam.post`).
//!
//! Operation geometry is a sketch profile or a planar face (resolved when posting), not a
//! copied polygon, so toolpaths follow the design. Depths, feeds and stepdowns are [`Expr`]
//! values, mapped onto `solidcraft-cam` only at post time.

use serde::{Deserialize, Serialize};
use solidcore_record::{Loop2, Region2, Vec2, Vec3};
use solidcraft_cam::router::auto::{Hold, Inside};
use solidcraft_cam::router::feeds::{Material, Tier};
use solidcraft_cam::{Post, Tool};
use solidcraft_geom::prelude::*;

use crate::{DocError, Expr, ProfileSel, Result};

/// Most tools in one design.
pub const MAX_TOOLS: usize = 256;
/// Most setups in one design.
pub const MAX_SETUPS: usize = 64;
/// Most operations in one setup.
pub const MAX_OPS: usize = 256;
/// Most vertices on one polygon loop.
pub const MAX_LOOP_POINTS: usize = 10_000;
/// Most holes in one region.
pub const MAX_HOLES: usize = 1_000;
/// Most regions in one operation.
pub const MAX_REGIONS: usize = 256;
/// Most pocket depths in one part operation.
pub const MAX_PART_POCKETS: usize = 32;
/// Most threads one part operation may keep.
pub const MAX_PART_THREADS: usize = 500;
/// Most openings one part operation may tell what to do with their inside.
pub const MAX_PART_OPENINGS: usize = 2_000;

/// The design's CAM data: tools, setups and optional named posts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CamSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setups: Vec<CamSetup>,
    /// Named posts saved with the design. Absent means the built-in RS-274 post at post time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<Post>,
}

impl CamSettings {
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty() && self.setups.is_empty() && self.posts.is_empty()
    }

    pub fn tool(&self, number: u32) -> Option<&Tool> {
        self.tools.iter().find(|t| t.number == number)
    }

    pub fn setup(&self, name: &str) -> Option<&CamSetup> {
        self.setups.iter().find(|s| s.name == name)
    }

    pub fn setup_mut(&mut self, name: &str) -> Option<&mut CamSetup> {
        self.setups.iter_mut().find(|s| s.name == name)
    }

    pub fn post(&self, name: &str) -> Option<&Post> {
        self.posts.iter().find(|p| p.name == name)
    }

    /// Next unused `Setup 1`, `Setup 2`, … so a ribbon click can create a setup without typing.
    pub fn unused_setup_name(&self) -> String {
        for i in 1..=MAX_SETUPS {
            let name = format!("Setup {i}");
            if self.setup(&name).is_none() {
                return name;
            }
        }
        "Setup".into()
    }
}

/// One machining setup: ISO 841 work frame, RS-274 work offset, optional stock, and operations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamSetup {
    pub name: String,
    /// Work offset 1…6 (`G54`…`G59`).
    #[serde(default = "one")]
    pub work_offset: u8,
    /// Programmed +Z (spindle) in model coordinates. Default `[0, 0, 1]`.
    #[serde(default = "tool_axis_z", skip_serializing_if = "is_tool_axis_z")]
    pub tool_axis: [f64; 3],
    /// Optional programmed +X in model coordinates. Omitted, derived from [`Self::tool_axis`].
    /// Must be square to the tool axis. Y is tool_axis × x_axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_axis: Option<[f64; 3]>,
    /// Part zero in model coordinates (mm). Default origin.
    #[serde(default, skip_serializing_if = "is_origin")]
    pub work_origin: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock: Option<StockBox>,
    /// Stock definition from the Setup dialog (relative box, cylinder, …).
    #[serde(default, skip_serializing_if = "is_default_stock")]
    pub stock_spec: CamStock,
    /// Right-handed work frame. `work_origin` / `tool_axis` / `x_axis` stay the post-time ISO 841 copy.
    #[serde(default, skip_serializing_if = "is_default_wcs")]
    pub wcs: WorkCoordinateSystem,
    #[serde(default)]
    pub wcs_orientation: WcsOrientationMode,
    #[serde(default)]
    pub wcs_origin_mode: WcsOriginMode,
    #[serde(default)]
    pub box_point: BoxPoint,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip_z: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip_x: bool,
    /// Bodies that define this setup's work area. Empty is not a valid "machine everything".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_bodies: Vec<String>,
    #[serde(default)]
    pub operation_type: SetupOperationType,
    #[serde(default, skip_serializing_if = "is_default_post_opts")]
    pub post_opts: SetupPostOpts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<CamOperation>,
}

fn one() -> u8 {
    1
}

fn tool_axis_z() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

fn is_tool_axis_z(v: &[f64; 3]) -> bool {
    *v == [0.0, 0.0, 1.0]
}

fn is_origin(v: &[f64; 3]) -> bool {
    *v == [0.0, 0.0, 0.0]
}

fn profile_all() -> ProfileSel {
    ProfileSel::All
}

impl CamSetup {
    pub fn new(name: impl Into<String>) -> CamSetup {
        CamSetup {
            name: name.into(),
            work_offset: 1,
            tool_axis: [0.0, 0.0, 1.0],
            x_axis: None,
            work_origin: [0.0, 0.0, 0.0],
            stock: None,
            stock_spec: CamStock::default(),
            wcs: WorkCoordinateSystem::default(),
            wcs_orientation: WcsOrientationMode::default(),
            wcs_origin_mode: WcsOriginMode::SelectedPoint,
            box_point: BoxPoint::default(),
            flip_z: false,
            flip_x: false,
            model_bodies: Vec::new(),
            operation_type: SetupOperationType::Milling,
            post_opts: SetupPostOpts::default(),
            machine: None,
            post: None,
            operations: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() || self.name.len() > 128 {
            return Err(DocError::Invalid("a CAM setup name must be 1 to 128 characters".into()));
        }
        if !(1..=6).contains(&self.work_offset) {
            return Err(DocError::Invalid("the work offset must be 1 to 6 (G54 to G59)".into()));
        }
        if self.tool_axis.iter().any(|x| !x.is_finite()) || self.tool_axis == [0.0, 0.0, 0.0] {
            return Err(DocError::Invalid("the tool axis must be a finite non-zero vector".into()));
        }
        if self.work_origin.iter().any(|x| !x.is_finite() || x.abs() > 1.0e6) {
            return Err(DocError::Invalid("the work origin must be finite and within 1e6 mm".into()));
        }
        if let Some(x) = self.x_axis {
            if x.iter().any(|v| !v.is_finite()) || x == [0.0, 0.0, 0.0] {
                return Err(DocError::Invalid("the X axis must be a finite non-zero vector".into()));
            }
            let z = self.tool_axis_vec();
            let xv = Vec3::new(x[0], x[1], x[2]);
            let zlen = (z.x * z.x + z.y * z.y + z.z * z.z).sqrt();
            let xlen = (xv.x * xv.x + xv.y * xv.y + xv.z * xv.z).sqrt();
            if zlen > 0.0 && xlen > 0.0 && (z.dot(xv) / (zlen * xlen)).abs() > 1e-6 {
                return Err(DocError::Invalid("the X axis must be square to the tool axis".into()));
            }
        }
        if self.operations.len() > MAX_OPS {
            return Err(DocError::Invalid(format!("a CAM setup has at most {MAX_OPS} operations")));
        }
        if self.model_bodies.len() > 256 {
            return Err(DocError::Invalid("a CAM setup has at most 256 model bodies".into()));
        }
        if let Some(stock) = &self.stock {
            stock.validate()?;
        }
        self.stock_spec.validate()?;
        self.wcs.validate()?;
        for op in &self.operations {
            op.validate()?;
        }
        Ok(())
    }

    pub fn tool_axis_vec(&self) -> Vec3 {
        Vec3::new(self.tool_axis[0], self.tool_axis[1], self.tool_axis[2])
    }

    pub fn work_origin_vec(&self) -> Vec3 {
        Vec3::new(self.work_origin[0], self.work_origin[1], self.work_origin[2])
    }
}

/// Axis-aligned stock box in work coordinates (mm).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StockBox {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// How relative-box stock offsets are applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockOffsetMode {
    #[default]
    NoAdditional,
    SidesAndTopBottom,
    AllSides,
}

impl StockOffsetMode {
    pub fn label(self) -> &'static str {
        match self {
            StockOffsetMode::NoAdditional => "No additional stock",
            StockOffsetMode::SidesAndTopBottom => "Add stock to sides and top-bottom",
            StockOffsetMode::AllSides => "Add stock to all sides",
        }
    }
}

/// The raw material for a setup (Setup → Stock).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CamStock {
    Box {
        width: f64,
        depth: f64,
        height: f64,
    },
    RelativeBox {
        mode: StockOffsetMode,
        side_offset: f64,
        top_offset: f64,
        bottom_offset: f64,
        round_up: f64,
        #[serde(default)]
        ground_at_model_origin: bool,
    },
    Cylinder {
        diameter: f64,
        height: f64,
    },
    RelativeCylinder {
        radial_offset: f64,
        front_offset: f64,
        back_offset: f64,
        round_up: f64,
    },
    Tube {
        outer_diameter: f64,
        inner_diameter: f64,
        height: f64,
    },
    FromPreceding {
        continue_rest: bool,
    },
    FromSolid {
        body: String,
    },
}

impl Default for CamStock {
    fn default() -> Self {
        Self::RelativeBox {
            mode: StockOffsetMode::NoAdditional,
            side_offset: 0.0,
            top_offset: 0.0,
            bottom_offset: 0.0,
            round_up: 0.0,
            ground_at_model_origin: false,
        }
    }
}

impl CamStock {
    pub fn mode_label(&self) -> &'static str {
        match self {
            CamStock::Box { .. } => "Fixed size box",
            CamStock::RelativeBox { .. } => "Relative size box",
            CamStock::Cylinder { .. } => "Fixed size cylinder",
            CamStock::RelativeCylinder { .. } => "Relative size cylinder",
            CamStock::Tube { .. } => "Fixed size tube",
            CamStock::FromPreceding { .. } => "From preceding setup",
            CamStock::FromSolid { .. } => "From solid",
        }
    }

    pub fn validate(&self) -> Result<()> {
        let ok = |n: f64| (0.0..=1.0e6).contains(&n);
        match self {
            CamStock::Box { width, depth, height } if ok(*width) && *width > 0.0 && ok(*depth) && *depth > 0.0 && ok(*height) && *height > 0.0 => {
                Ok(())
            }
            CamStock::RelativeBox { side_offset, top_offset, bottom_offset, round_up, .. }
                if ok(*side_offset) && ok(*top_offset) && ok(*bottom_offset) && ok(*round_up) =>
            {
                Ok(())
            }
            CamStock::Cylinder { diameter, height } if ok(*diameter) && *diameter > 0.0 && ok(*height) && *height > 0.0 => Ok(()),
            CamStock::RelativeCylinder { radial_offset, front_offset, back_offset, round_up }
                if ok(*radial_offset) && ok(*front_offset) && ok(*back_offset) && ok(*round_up) =>
            {
                Ok(())
            }
            CamStock::Tube { outer_diameter, inner_diameter, height }
                if ok(*outer_diameter)
                    && *outer_diameter > 0.0
                    && ok(*inner_diameter)
                    && *inner_diameter < *outer_diameter
                    && ok(*height)
                    && *height > 0.0 =>
            {
                Ok(())
            }
            CamStock::FromPreceding { .. } => Ok(()),
            CamStock::FromSolid { body } if body.len() <= 128 => Ok(()),
            _ => Err(DocError::Invalid("stock sizes must be finite and non-negative".into())),
        }
    }
}

fn is_default_stock(stock: &CamStock) -> bool {
    *stock == CamStock::default()
}

/// How the WCS axes are chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WcsOrientationMode {
    #[default]
    ModelOrientation,
    ZAndX,
    ZAndY,
    XAndY,
    CoordinateSystem,
}

impl WcsOrientationMode {
    pub fn label(self) -> &'static str {
        match self {
            WcsOrientationMode::ModelOrientation => "Model orientation",
            WcsOrientationMode::ZAndX => "Select Z axis/plane & X axis",
            WcsOrientationMode::ZAndY => "Select Z axis/plane & Y axis",
            WcsOrientationMode::XAndY => "Select X & Y axes",
            WcsOrientationMode::CoordinateSystem => "Select coordinate system",
        }
    }
}

/// How part zero is located.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WcsOriginMode {
    #[default]
    ModelOrigin,
    SelectedPoint,
    StockBoxPoint,
    ModelBoxPoint,
}

impl WcsOriginMode {
    pub fn label(self) -> &'static str {
        match self {
            WcsOriginMode::ModelOrigin => "Model origin",
            WcsOriginMode::SelectedPoint => "Selected point",
            WcsOriginMode::StockBoxPoint => "Stock box point",
            WcsOriginMode::ModelBoxPoint => "Model box point",
        }
    }
}

/// Axis reference on a stock/model box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxAxisRef {
    #[default]
    Negative,
    Center,
    Positive,
}

impl BoxAxisRef {
    pub fn label(self) -> &'static str {
        match self {
            BoxAxisRef::Negative => "−",
            BoxAxisRef::Center => "Center",
            BoxAxisRef::Positive => "+",
        }
    }
}

/// Corner / face-centre pick on a bounding box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxPoint {
    pub x: BoxAxisRef,
    pub y: BoxAxisRef,
    pub z: BoxAxisRef,
}

impl Default for BoxPoint {
    fn default() -> Self {
        Self { x: BoxAxisRef::Negative, y: BoxAxisRef::Positive, z: BoxAxisRef::Positive }
    }
}

/// Operation type selected with the machine (Setup).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupOperationType {
    #[default]
    Milling,
    Turning,
    Cutting,
    Additive,
}

impl SetupOperationType {
    pub fn label(self) -> &'static str {
        match self {
            SetupOperationType::Milling => "Milling",
            SetupOperationType::Turning => "Turning / Mill-Turn",
            SetupOperationType::Cutting => "Cutting (waterjet / laser / plasma)",
            SetupOperationType::Additive => "Additive",
        }
    }
}

/// Post Process tab on the Setup dialog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetupPostOpts {
    pub program_name: String,
    pub program_comment: String,
    pub wcs_offset: u32,
    pub multiple_wcs_offsets: bool,
}

impl Default for SetupPostOpts {
    fn default() -> Self {
        Self { program_name: "1001".into(), program_comment: String::new(), wcs_offset: 1, multiple_wcs_offsets: false }
    }
}

fn is_default_post_opts(opts: &SetupPostOpts) -> bool {
    *opts == SetupPostOpts::default()
}

/// A right-handed orthonormal frame in model space (mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkCoordinateSystem {
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub y_axis: [f64; 3],
}

impl Default for WorkCoordinateSystem {
    fn default() -> Self {
        Self { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], y_axis: [0.0, 1.0, 0.0] }
    }
}

impl WorkCoordinateSystem {
    pub fn validate(&self) -> Result<()> {
        let norm2 = |v: [f64; 3]| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        for (label, v) in [("x_axis", self.x_axis), ("y_axis", self.y_axis)] {
            if !v.iter().all(|x| x.is_finite()) || (norm2(v) - 1.0).abs() > 1e-6 {
                return Err(DocError::Invalid(format!("the WCS {label} must be a finite unit vector")));
            }
        }
        if dot(self.x_axis, self.y_axis).abs() > 1e-6 {
            return Err(DocError::Invalid("the WCS X and Y axes must be orthogonal".into()));
        }
        if !self.origin.iter().all(|x| x.is_finite() && x.abs() <= 1e6) {
            return Err(DocError::Invalid("the WCS origin must be finite and within 1e6 mm".into()));
        }
        Ok(())
    }

    pub fn z_axis(&self) -> [f64; 3] {
        [
            self.x_axis[1] * self.y_axis[2] - self.x_axis[2] * self.y_axis[1],
            self.x_axis[2] * self.y_axis[0] - self.x_axis[0] * self.y_axis[2],
            self.x_axis[0] * self.y_axis[1] - self.x_axis[1] * self.y_axis[0],
        ]
    }
}

fn is_default_wcs(wcs: &WorkCoordinateSystem) -> bool {
    *wcs == WorkCoordinateSystem::default()
}

impl StockBox {
    pub fn validate(&self) -> Result<()> {
        for (a, b) in self.min.iter().zip(self.max.iter()) {
            if !a.is_finite() || !b.is_finite() || !(b > a) {
                return Err(DocError::Invalid("stock min must be below max on each axis".into()));
            }
            if a.abs() > 1.0e6 || b.abs() > 1.0e6 {
                return Err(DocError::Invalid("stock coordinates must be within 1e6 mm".into()));
            }
        }
        Ok(())
    }
}

/// A planar region as polygon loops (outer CCW, holes CW), work XY in mm.
/// Used only when a command passes explicit polylines instead of a sketch or face.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolygonRegion {
    pub outer: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<[f64; 2]>>,
}

impl PolygonRegion {
    pub fn validate(&self) -> Result<()> {
        validate_loop(&self.outer, "outer")?;
        if self.holes.len() > MAX_HOLES {
            return Err(DocError::Invalid(format!("a region has at most {MAX_HOLES} holes")));
        }
        for (i, hole) in self.holes.iter().enumerate() {
            validate_loop(hole, &format!("hole {i}"))?;
        }
        Ok(())
    }

    pub fn to_region(&self) -> Result<Region2> {
        self.validate()?;
        let outer = Loop2::polygon(&self.outer.iter().map(|p| Vec2::new(p[0], p[1])).collect::<Vec<_>>());
        let holes = self.holes.iter().map(|h| Loop2::polygon(&h.iter().map(|p| Vec2::new(p[0], p[1])).collect::<Vec<_>>())).collect();
        Ok(Region2 { outer, holes })
    }
}

fn validate_loop(pts: &[[f64; 2]], label: &str) -> Result<()> {
    if pts.len() < 3 || pts.len() > MAX_LOOP_POINTS {
        return Err(DocError::Invalid(format!("a {label} loop needs 3 to {MAX_LOOP_POINTS} points")));
    }
    if pts.iter().any(|p| !p[0].is_finite() || !p[1].is_finite() || p[0].abs() > 1.0e6 || p[1].abs() > 1.0e6) {
        return Err(DocError::Invalid(format!("a {label} loop has non-finite or huge coordinates")));
    }
    Ok(())
}

/// Where an operation's regions come from. Resolved against the evaluated model at post time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CamGeometry {
    /// Closed profiles of a sketch (true lines and arcs, not a tessellated copy).
    Sketch {
        sketch: u64,
        #[serde(default = "profile_all")]
        profiles: ProfileSel,
    },
    /// Outlines of planar body faces (inner loops are islands).
    Faces { faces: Vec<CamFaceRef> },
    /// Explicit polylines in work XY (tests and commands that do not name a sketch).
    Polygons { regions: Vec<PolygonRegion> },
}

/// A body face: persistent name `name` on `body`, else the piece nearest `at`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamFaceRef {
    pub body: String,
    pub name: String,
    #[serde(default)]
    pub at: [f64; 3],
}

impl CamFaceRef {
    pub fn at_vec(&self) -> Vec3 {
        Vec3::new(self.at[0], self.at[1], self.at[2])
    }
}

impl CamGeometry {
    pub fn validate(&self) -> Result<()> {
        match self {
            CamGeometry::Sketch { .. } => Ok(()),
            CamGeometry::Faces { faces } => {
                if faces.is_empty() || faces.len() > MAX_REGIONS {
                    return Err(DocError::Invalid(format!("an operation needs 1 to {MAX_REGIONS} faces")));
                }
                for f in faces {
                    if f.body.is_empty() || f.body.len() > 128 || f.name.is_empty() || f.name.len() > 128 {
                        return Err(DocError::Invalid("each face needs a body and a persistent name".into()));
                    }
                    if f.at.iter().any(|x| !x.is_finite() || x.abs() > 1.0e6) {
                        return Err(DocError::Invalid("face point must be finite and within 1e6 mm".into()));
                    }
                }
                Ok(())
            }
            CamGeometry::Polygons { regions } => {
                if regions.is_empty() || regions.len() > MAX_REGIONS {
                    return Err(DocError::Invalid(format!("an operation needs 1 to {MAX_REGIONS} regions")));
                }
                for r in regions {
                    r.validate()?;
                }
                Ok(())
            }
        }
    }
}

/// Which side of a contour the tool rides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CamSide {
    #[default]
    Outside,
    Inside,
    On,
}

/// Contour settings held as expressions so the file format is not the cam crate's param struct.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamContourParams {
    #[serde(default)]
    pub side: CamSide,
    #[serde(default = "true_val")]
    pub climb: bool,
    #[serde(default = "zero_mm")]
    pub stock_to_leave: Expr,
    #[serde(default = "tol_mm")]
    pub tolerance: Expr,
    #[serde(default = "zero_deg")]
    pub ramp_angle: Expr,
}

/// Pocket settings held as expressions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPocketParams {
    pub stepover: Expr,
    #[serde(default = "true_val")]
    pub climb: bool,
    #[serde(default = "zero_mm")]
    pub stock_to_leave: Expr,
    #[serde(default = "tol_mm")]
    pub tolerance: Expr,
    #[serde(default = "zero_deg")]
    pub ramp_angle: Expr,
}

/// Heights and feeds as expressions (`depth + 1 mm`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamCut {
    #[serde(default = "clearance_mm")]
    pub clearance: Expr,
    #[serde(default = "retract_mm")]
    pub retract: Expr,
    #[serde(default = "zero_mm")]
    pub top: Expr,
    pub bottom: Expr,
    pub stepdown: Expr,
    #[serde(default = "feed_mm")]
    pub feed: Expr,
    #[serde(default = "plunge_mm")]
    pub plunge_feed: Expr,
}

fn true_val() -> bool {
    true
}

fn zero_mm() -> Expr {
    Expr::new("0 mm")
}

fn tol_mm() -> Expr {
    Expr::new("0.01 mm")
}

fn zero_deg() -> Expr {
    Expr::new("0 deg")
}

fn clearance_mm() -> Expr {
    Expr::new("10 mm")
}

fn retract_mm() -> Expr {
    Expr::new("2 mm")
}

fn feed_mm() -> Expr {
    Expr::new("600 mm")
}

fn plunge_mm() -> Expr {
    Expr::new("200 mm")
}

fn is_zero_mm(e: &Expr) -> bool {
    e.as_str() == "0 mm"
}

fn is_tabs(hold: &Hold) -> bool {
    *hold == Hold::Tabs
}

fn finish_stock_mm() -> Expr {
    Expr::new("0.2 mm")
}

fn break_through_mm() -> Expr {
    Expr::new("0.2 mm")
}

fn check_expr(e: &Expr, label: &str) -> Result<()> {
    let s = e.as_str().trim();
    if s.is_empty() || s.len() > 4096 {
        return Err(DocError::Invalid(format!("{label} must be a non-empty expression")));
    }
    Ok(())
}

/// A 2D milling operation. Geometry is linked; numeric cam-crate params are produced at post time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CamOperation {
    Contour {
        name: String,
        tool: u32,
        geometry: CamGeometry,
        params: CamContourParams,
        cut: CamCut,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spindle_rpm: Option<f64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        coolant: bool,
    },
    Pocket {
        name: String,
        tool: u32,
        geometry: CamGeometry,
        params: CamPocketParams,
        cut: CamCut,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spindle_rpm: Option<f64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        coolant: bool,
    },
    /// A whole part cut out of plate: its openings, then its outside, each roughed and
    /// finished at the machine's own feeds (`solidcraft_cam::router::auto`). The cuts are
    /// planned when posting, so they follow the sketch, the thickness and the tool.
    Part {
        name: String,
        tool: u32,
        geometry: CamGeometry,
        material: Material,
        /// Thickness of the plate.
        thickness: Expr,
        #[serde(default)]
        tier: Tier,
        /// The plate's top in the setup's Z.
        #[serde(default = "zero_mm")]
        top: Expr,
        /// Left on the walls by roughing for the finishing pass.
        #[serde(default = "finish_stock_mm")]
        finish_stock: Expr,
        /// How far below the plate the cuts go.
        #[serde(default = "break_through_mm")]
        break_through: Expr,
        #[serde(default = "true_val", skip_serializing_if = "Clone::clone")]
        coolant: bool,
        /// What keeps the part in place while its outside is cut through.
        #[serde(default, skip_serializing_if = "is_tabs")]
        hold: Hold,
        /// Recesses cut into the part before its openings.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pockets: Vec<CamPartPocket>,
        /// Round openings a thread is milled in: each is bored to its thread's size, and the
        /// threads are milled last with `thread_tool`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        threads: Vec<CamPartThread>,
        /// The thread mill's tool number; a part with threads has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_tool: Option<u32>,
        /// Added to the threads' major diameter: above 0 cuts deeper and loosens them.
        #[serde(default = "zero_mm", skip_serializing_if = "is_zero_mm")]
        thread_fit: Expr,
        /// Openings told what to do with their inside, each named by a point in it: cut round
        /// its edge with the piece left, or milled away. One not named is decided by the piece
        /// it would leave.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        openings: Vec<CamPartOpening>,
        /// What a steel part is cut from. Steel is planned from its stock, in side passes only
        /// (`solidcraft_cam::router::steel`), and has one; no other material does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stock: Option<CamPartStock>,
    },
}

/// What a steel part is cut from, its lengths as expressions
/// (`solidcraft_cam::router::steel::Stock` and the holes drilled first).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPartStock {
    #[serde(flatten)]
    pub shape: CamStockShape,
    /// The diameter of the holes drilled beforehand at the centre of every round opening the
    /// stock does not already have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drilled: Option<Expr>,
    /// Cut from both sides when the cutter's flutes do not reach through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<CamPartFlip>,
}

/// Cutting a steel part from both sides, turned over on two pins
/// (`solidcraft_cam::router::steel::Flip`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPartFlip {
    /// The pins' diameter.
    pub pin_diameter: Expr,
    /// The two round openings the pins stand in, by their centres in the setup's XY as drawn.
    /// None: the two the plan cuts that are farthest apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pins: Option<[[f64; 2]; 2]>,
}

/// The stock's shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CamStockShape {
    /// The part's own shape with at most `allowance` left on every edge, inside and out.
    Blank { allowance: Expr },
    /// A rectangle `size` (X and Y) centred on the part's bounding box.
    Block { size: [Expr; 2] },
}

/// A thread in a part: the round opening it is milled in, named by its centre, and its size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPartThread {
    /// The opening's centre in the setup's XY (mm).
    pub at: [f64; 2],
    /// The thread's name in `solidcraft_cam::router::threads` (`1/4-20`, `M6`).
    pub thread: String,
}

/// An opening of a part told what to do with its inside: left as a piece or milled away
/// (`solidcraft_cam::router::auto::Inside`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPartOpening {
    /// A point inside the opening, in the setup's XY (mm).
    pub at: [f64; 2],
    pub inside: Inside,
}

/// Recesses of one depth in a part: the closed shapes of `geometry`, cut `depth` deep from the
/// plate's top, with what is drawn inside a shape left standing as an island.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPartPocket {
    pub geometry: CamGeometry,
    pub depth: Expr,
}

impl CamOperation {
    pub fn name(&self) -> &str {
        match self {
            CamOperation::Contour { name, .. } | CamOperation::Pocket { name, .. } | CamOperation::Part { name, .. } => name,
        }
    }

    pub fn tool(&self) -> u32 {
        match self {
            CamOperation::Contour { tool, .. } | CamOperation::Pocket { tool, .. } | CamOperation::Part { tool, .. } => *tool,
        }
    }

    pub fn geometry(&self) -> &CamGeometry {
        match self {
            CamOperation::Contour { geometry, .. } | CamOperation::Pocket { geometry, .. } | CamOperation::Part { geometry, .. } => geometry,
        }
    }

    /// The heights and feeds it was given; a part has none, they are planned when posting.
    pub fn cut(&self) -> Option<&CamCut> {
        match self {
            CamOperation::Contour { cut, .. } | CamOperation::Pocket { cut, .. } => Some(cut),
            CamOperation::Part { .. } => None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let name = self.name();
        if name.is_empty() || name.len() > 128 {
            return Err(DocError::Invalid("a CAM operation name must be 1 to 128 characters".into()));
        }
        self.geometry().validate()?;
        if let Some(cut) = self.cut() {
            check_expr(&cut.clearance, "clearance")?;
            check_expr(&cut.retract, "retract")?;
            check_expr(&cut.top, "top")?;
            check_expr(&cut.bottom, "bottom")?;
            check_expr(&cut.stepdown, "stepdown")?;
            check_expr(&cut.feed, "feed")?;
            check_expr(&cut.plunge_feed, "plunge_feed")?;
        }
        match self {
            CamOperation::Contour { params, spindle_rpm, .. } => {
                check_expr(&params.stock_to_leave, "stock_to_leave")?;
                check_expr(&params.tolerance, "tolerance")?;
                check_expr(&params.ramp_angle, "ramp_angle")?;
                check_spindle(*spindle_rpm)?;
            }
            CamOperation::Pocket { params, spindle_rpm, .. } => {
                check_expr(&params.stepover, "stepover")?;
                check_expr(&params.stock_to_leave, "stock_to_leave")?;
                check_expr(&params.tolerance, "tolerance")?;
                check_expr(&params.ramp_angle, "ramp_angle")?;
                check_spindle(*spindle_rpm)?;
            }
            CamOperation::Part {
                material,
                thickness,
                top,
                finish_stock,
                break_through,
                pockets,
                threads,
                thread_tool,
                thread_fit,
                openings,
                stock,
                ..
            } => {
                match (material.side_cuts_only(), stock) {
                    (true, None) => return Err(DocError::Invalid("a steel part needs its stock told (`stock`): a blank or a block".into())),
                    (false, Some(_)) => return Err(DocError::Invalid("only a steel part is cut from a stock told (`stock`)".into())),
                    (true, Some(stock)) => {
                        if !pockets.is_empty() || !threads.is_empty() {
                            return Err(DocError::Invalid("a steel part has no pockets and no threads: steel is cut in side passes only".into()));
                        }
                        if !openings.is_empty() {
                            return Err(DocError::Invalid(
                                "a steel part's openings are cleared from holes already there: none is told to be left or milled".into(),
                            ));
                        }
                        match &stock.shape {
                            CamStockShape::Blank { allowance } => check_expr(allowance, "the stock's allowance")?,
                            CamStockShape::Block { size: [x, y] } => {
                                check_expr(x, "the block's size")?;
                                check_expr(y, "the block's size")?;
                            }
                        }
                        if let Some(drilled) = &stock.drilled {
                            check_expr(drilled, "the diameter drilled")?;
                        }
                        if let Some(flip) = &stock.flip {
                            check_expr(&flip.pin_diameter, "the pins' diameter")?;
                            if flip.pins.is_some_and(|pins| pins.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1.0e5)) {
                                return Err(DocError::Invalid("the pins' places must be finite".into()));
                            }
                        }
                    }
                    (false, None) => {}
                }
                if openings.len() > MAX_PART_OPENINGS {
                    return Err(DocError::Invalid(format!("a part has at most {MAX_PART_OPENINGS} openings told what to do")));
                }
                if openings.iter().any(|o| o.at.iter().any(|v| !v.is_finite() || v.abs() > 1.0e6)) {
                    return Err(DocError::Invalid("an opening must be named by a finite point inside it".into()));
                }
                check_expr(thread_fit, "thread_fit")?;
                if threads.len() > MAX_PART_THREADS {
                    return Err(DocError::Invalid(format!("a part has at most {MAX_PART_THREADS} threads")));
                }
                if !threads.is_empty() && thread_tool.is_none() {
                    return Err(DocError::Invalid("a part with threads needs a thread mill (`thread_tool`)".into()));
                }
                for thread in threads {
                    if thread.at.iter().any(|v| !v.is_finite() || v.abs() > 1.0e6) {
                        return Err(DocError::Invalid("a thread's hole must be at a finite point".into()));
                    }
                    if solidcraft_cam::router::threads::find(&thread.thread).is_none() {
                        let name: String = thread.thread.chars().take(32).collect();
                        return Err(DocError::Invalid(format!("unknown thread `{name}`")));
                    }
                }
                check_expr(thickness, "thickness")?;
                check_expr(top, "top")?;
                check_expr(finish_stock, "finish_stock")?;
                check_expr(break_through, "break_through")?;
                if pockets.len() > MAX_PART_POCKETS {
                    return Err(DocError::Invalid(format!("a part has at most {MAX_PART_POCKETS} pocket depths")));
                }
                for pocket in pockets {
                    pocket.geometry.validate()?;
                    check_expr(&pocket.depth, "pocket depth")?;
                }
            }
        }
        Ok(())
    }
}

fn check_spindle(spindle: Option<f64>) -> Result<()> {
    if let Some(rpm) = spindle
        && (!(rpm > 0.0) || !rpm.is_finite() || rpm > 1.0e6)
    {
        return Err(DocError::Invalid("spindle_rpm must be above 0".into()));
    }
    Ok(())
}

/// Default contour params.
pub fn default_contour_params() -> CamContourParams {
    CamContourParams { side: CamSide::Outside, climb: true, stock_to_leave: zero_mm(), tolerance: tol_mm(), ramp_angle: zero_deg() }
}

/// Default pocket params; `stepover` must still be set by the caller.
pub fn default_pocket_params(stepover: Expr) -> CamPocketParams {
    CamPocketParams { stepover, climb: true, stock_to_leave: zero_mm(), tolerance: tol_mm(), ramp_angle: zero_deg() }
}

/// Default cut expressions. `bottom` and `stepdown` come from the command.
pub fn default_cut(bottom: Expr, stepdown: Expr) -> CamCut {
    CamCut { clearance: clearance_mm(), retract: retract_mm(), top: zero_mm(), bottom, stepdown, feed: feed_mm(), plunge_feed: plunge_mm() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygon_region_roundtrips_to_region2() {
        let p = PolygonRegion { outer: vec![[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]], holes: vec![] };
        let r = p.to_region().unwrap();
        assert!((r.outer.signed_area() - 1200.0).abs() < 1e-9);
    }

    #[test]
    fn a_part_operation_reads_with_its_defaults_and_writes_what_it_was_given() {
        let text = r#"{"type":"part","name":"Plate","tool":1,"geometry":{"type":"sketch","sketch":3},"material":"aluminum","thickness":"6 mm"}"#;
        let op: CamOperation = serde_json::from_str(text).unwrap();
        let CamOperation::Part { tier, top, finish_stock, break_through, coolant, hold, .. } = &op else { panic!("not a part: {op:?}") };
        assert_eq!(
            (*tier, top.as_str(), finish_stock.as_str(), break_through.as_str(), *coolant),
            (Tier::Standard, "0 mm", "0.2 mm", "0.2 mm", true)
        );
        assert_eq!(*hold, Hold::Tabs);
        let written = serde_json::to_string(&op).unwrap();
        assert!(
            !written.contains("hold") && !written.contains("pockets") && !written.contains("thread") && !written.contains("openings"),
            "{written}"
        );
        // Threads are kept by their hole's centre and their name, with the thread mill and the fit.
        let threaded_text = text.replace(
            r#""thickness":"6 mm""#,
            r#""thickness":"6 mm","threads":[{"at":[45.0,20.0],"thread":"1/4-20"}],"thread_tool":2,"thread_fit":"0.1 mm""#,
        );
        let threaded: CamOperation = serde_json::from_str(&threaded_text).unwrap();
        threaded.validate().unwrap();
        assert_eq!(serde_json::from_str::<CamOperation>(&serde_json::to_string(&threaded).unwrap()).unwrap(), threaded);
        let CamOperation::Part { threads, thread_tool, thread_fit, .. } = &threaded else { panic!("not a part") };
        assert_eq!(
            (threads.len(), threads[0].at, threads[0].thread.as_str(), *thread_tool, thread_fit.as_str()),
            (1, [45.0, 20.0], "1/4-20", Some(2), "0.1 mm")
        );
        // A part read without them has none; one with them needs its thread mill, a known
        // thread and a finite point.
        let CamOperation::Part { threads, thread_tool, thread_fit, .. } = &op else { panic!("not a part") };
        assert_eq!((threads.len(), *thread_tool, thread_fit.as_str()), (0, None, "0 mm"));
        for (from, to) in [(r#","thread_tool":2"#, ""), ("1/4-20", "M7"), ("45.0", "1e400"), (r#""0.1 mm""#, r#"" ""#)] {
            let broken = serde_json::from_str::<CamOperation>(&threaded_text.replace(from, to));
            assert!(broken.is_err() || broken.is_ok_and(|b| b.validate().is_err()), "{from} to {to}");
        }
        // Openings told what to do with their inside are kept by a point in each and the word.
        let told_text = text.replace(
            r#""thickness":"6 mm""#,
            r#""thickness":"6 mm","openings":[{"at":[30.0,20.0],"inside":"mill"},{"at":[5.0,5.0],"inside":"leave"}]"#,
        );
        let told: CamOperation = serde_json::from_str(&told_text).unwrap();
        told.validate().unwrap();
        assert_eq!(serde_json::from_str::<CamOperation>(&serde_json::to_string(&told).unwrap()).unwrap(), told);
        let CamOperation::Part { openings, .. } = &told else { panic!("not a part") };
        assert_eq!((openings.len(), openings[0].at, openings[0].inside, openings[1].inside), (2, [30.0, 20.0], Inside::Mill, Inside::Leave));
        // A part read without them tells none; a point that is no point or an unknown word is refused.
        let CamOperation::Part { openings, .. } = &op else { panic!("not a part") };
        assert!(openings.is_empty());
        for (from, to) in [("30.0", "1e400"), (r#""mill""#, r#""melt""#)] {
            let broken = serde_json::from_str::<CamOperation>(&told_text.replace(from, to));
            assert!(broken.is_err() || broken.is_ok_and(|b| b.validate().is_err()), "{from} to {to}");
        }
        let crowd = CamOperation::Part {
            name: "Plate".into(),
            tool: 1,
            geometry: CamGeometry::Sketch { sketch: 3, profiles: profile_all() },
            material: Material::Aluminum,
            thickness: Expr::new("6 mm"),
            tier: Tier::Standard,
            top: zero_mm(),
            finish_stock: finish_stock_mm(),
            break_through: break_through_mm(),
            coolant: true,
            hold: Hold::Tabs,
            pockets: Vec::new(),
            threads: vec![CamPartThread { at: [0.0, 0.0], thread: "M6".into() }; MAX_PART_THREADS + 1],
            thread_tool: Some(2),
            thread_fit: zero_mm(),
            openings: Vec::new(),
            stock: None,
        };
        assert!(crowd.validate().is_err());
        // Pockets are kept with their sketch and their depth, and a blank depth is refused.
        let with =
            text.replace(r#""thickness":"6 mm""#, r#""thickness":"6 mm","pockets":[{"geometry":{"type":"sketch","sketch":4},"depth":"2 mm"}]"#);
        let pocketed: CamOperation = serde_json::from_str(&with).unwrap();
        pocketed.validate().unwrap();
        assert_eq!(serde_json::from_str::<CamOperation>(&serde_json::to_string(&pocketed).unwrap()).unwrap(), pocketed);
        let CamOperation::Part { pockets, .. } = &pocketed else { panic!("not a part") };
        assert_eq!((pockets.len(), pockets[0].depth.as_str()), (1, "2 mm"));
        assert!(serde_json::from_str::<CamOperation>(&with.replace("2 mm", " ")).unwrap().validate().is_err());
        assert!(op.cut().is_none());
        op.validate().unwrap();
        let back: CamOperation = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
        assert_eq!(back, op);
        let blank = CamOperation::Part {
            name: "Plate".into(),
            tool: 1,
            geometry: CamGeometry::Sketch { sketch: 3, profiles: profile_all() },
            material: Material::Aluminum,
            thickness: Expr::new(" "),
            tier: Tier::Bold,
            top: zero_mm(),
            finish_stock: finish_stock_mm(),
            break_through: break_through_mm(),
            coolant: false,
            hold: Hold::None,
            pockets: Vec::new(),
            threads: Vec::new(),
            thread_tool: None,
            thread_fit: zero_mm(),
            openings: Vec::new(),
            stock: None,
        };
        assert!(blank.validate().is_err());
    }

    #[test]
    fn a_steel_part_keeps_its_stock_and_no_other_part_has_one() {
        let text = r#"{"type":"part","name":"Plate","tool":1,"geometry":{"type":"sketch","sketch":3},"material":"steel","thickness":"6 mm","stock":{"kind":"blank","allowance":"2 mm"}}"#;
        let op: CamOperation = serde_json::from_str(text).unwrap();
        op.validate().unwrap();
        let CamOperation::Part { stock, .. } = &op else { panic!("not a part: {op:?}") };
        assert_eq!(stock, &Some(CamPartStock { shape: CamStockShape::Blank { allowance: Expr::new("2 mm") }, drilled: None, flip: None }));
        assert_eq!(serde_json::from_str::<CamOperation>(&serde_json::to_string(&op).unwrap()).unwrap(), op);
        // A block keeps its size, and either kind the holes drilled first.
        let block = text.replace(r#"{"kind":"blank","allowance":"2 mm"}"#, r#"{"kind":"block","size":["80 mm","60 mm"],"drilled":"7 mm"}"#);
        let op: CamOperation = serde_json::from_str(&block).unwrap();
        op.validate().unwrap();
        let CamOperation::Part { stock, .. } = &op else { panic!("not a part") };
        assert_eq!(
            stock,
            &Some(CamPartStock {
                shape: CamStockShape::Block { size: [Expr::new("80 mm"), Expr::new("60 mm")] },
                drilled: Some(Expr::new("7 mm")),
                flip: None
            })
        );
        let written = serde_json::to_string(&op).unwrap();
        assert!(written.contains(r#""stock":{"kind":"block","size":["80 mm","60 mm"],"drilled":"7 mm"}"#), "{written}");
        assert_eq!(serde_json::from_str::<CamOperation>(&written).unwrap(), op);
        // Steel needs its stock told; no other material has one; steel has no pockets and no threads.
        for (from, to) in [
            (r#","stock":{"kind":"block","size":["80 mm","60 mm"],"drilled":"7 mm"}"#, ""),
            (r#""material":"steel""#, r#""material":"aluminum""#),
            (r#""80 mm""#, r#"" ""#),
            (r#""7 mm""#, r#""""#),
            (r#""thickness":"6 mm""#, r#""thickness":"6 mm","pockets":[{"geometry":{"type":"sketch","sketch":4},"depth":"2 mm"}]"#),
            (r#""thickness":"6 mm""#, r#""thickness":"6 mm","threads":[{"at":[45.0,20.0],"thread":"M6"}],"thread_tool":2"#),
            (r#""kind":"block""#, r#""kind":"billet""#),
        ] {
            assert!(block.contains(from), "{from}");
            let broken = serde_json::from_str::<CamOperation>(&block.replace(from, to));
            assert!(broken.is_err() || broken.is_ok_and(|b| b.validate().is_err()), "{from} to {to}");
        }
        // Cut from both sides: the pins' diameter is kept, and the openings they stand in when named.
        for (flip, pins) in [
            (r#"{"pin_diameter":"8 mm"}"#, None),
            (r#"{"pin_diameter":"8 mm","pins":[[10.0,15.0],[30.0,15.0]]}"#, Some([[10.0, 15.0], [30.0, 15.0]])),
        ] {
            let both = block.replace(r#""drilled":"7 mm""#, &format!(r#""drilled":"7 mm","flip":{flip}"#));
            let op: CamOperation = serde_json::from_str(&both).unwrap();
            op.validate().unwrap();
            let CamOperation::Part { stock: Some(stock), .. } = &op else { panic!("no stock") };
            assert_eq!(stock.flip, Some(CamPartFlip { pin_diameter: Expr::new("8 mm"), pins }));
            let written = serde_json::to_string(&op).unwrap();
            assert!(written.contains(&format!(r#""flip":{flip}"#)), "{written}");
            assert_eq!(serde_json::from_str::<CamOperation>(&written).unwrap(), op);
        }
        for bad in [
            r#"{"pin_diameter":""}"#,
            r#"{}"#,
            r#"{"pin_diameter":"8 mm","pins":[[10.0,15.0]]}"#,
            r#"{"pin_diameter":"8 mm","pins":[[1e300,15.0],[30.0,15.0]]}"#,
        ] {
            let both = block.replace(r#""drilled":"7 mm""#, &format!(r#""drilled":"7 mm","flip":{bad}"#));
            let broken = serde_json::from_str::<CamOperation>(&both);
            assert!(broken.is_err() || broken.is_ok_and(|b| b.validate().is_err()), "{bad}");
        }
        // A part of an older design has no stock, and writes none.
        let old = r#"{"type":"part","name":"Plate","tool":1,"geometry":{"type":"sketch","sketch":3},"material":"aluminum","thickness":"6 mm"}"#;
        let op: CamOperation = serde_json::from_str(old).unwrap();
        let CamOperation::Part { stock, .. } = &op else { panic!("not a part") };
        assert!(stock.is_none() && !serde_json::to_string(&op).unwrap().contains(r#""stock""#));
    }

    #[test]
    fn empty_settings_skip_serialize() {
        assert!(CamSettings::default().is_empty());
    }
}
