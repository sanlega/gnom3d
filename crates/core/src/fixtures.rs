//! GNOM3D Library: fixture type definitions.
//!
//! The built-in catalogue only contains *generic* types with estimated data. Real manufacturer
//! models will come from GDTF files (see ROADMAP.md) so that no unverified manufacturer
//! specification is ever shipped as if it were documented.

use serde::{Deserialize, Serialize};
use std::sync::{OnceLock, RwLock};

/// Maximum number of slots accepted on a single colour wheel channel (untrusted data bound).
pub const MAX_COLOR_WHEEL_SLOTS: usize = 64;
/// Maximum number of individually addressable pixel cells on a fixture (untrusted data bound).
pub const MAX_PIXEL_CELLS: usize = 128;

/// One discrete slot on a colour wheel: active from `start_dmx` up to the next slot's `start_dmx`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorSlot {
    pub start_dmx: u8,
    /// Linear sRGB transmission tint, each component in 0..=1.
    pub color: [f32; 3],
}

/// One DMX range of an imported function table: active from `start_dmx` up to the next range.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DmxRange {
    pub start_dmx: u8,
    pub effect: RangeEffect,
}

/// What a function-table range does; speeds are interpolated across the range.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RangeEffect {
    Closed,
    Open,
    Strobe {
        from_hz: f32,
        to_hz: f32,
    },
    /// Gobo `index` (0 = open), spinning from `from_rpm` to `to_rpm` (both 0 = static).
    Gobo {
        index: u8,
        from_rpm: f32,
        to_rpm: f32,
    },
    PrismOut,
    /// Prism in, rotating from `from_rpm` to `to_rpm` (both 0 = static).
    PrismIn {
        from_rpm: f32,
        to_rpm: f32,
    },
}

impl RangeEffect {
    pub(crate) fn speeds(&self) -> [f32; 2] {
        match *self {
            RangeEffect::Strobe { from_hz, to_hz } => [from_hz, to_hz],
            RangeEffect::Gobo { from_rpm, to_rpm, .. } | RangeEffect::PrismIn { from_rpm, to_rpm } => [from_rpm, to_rpm],
            _ => [0.0, 0.0],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribute {
    Pan,
    Tilt,
    Dimmer,
    Shutter,
    Red,
    Green,
    Blue,
    White,
    /// Subtractive cyan filter: 0 = white (open), full = red removed.
    Cyan,
    /// Subtractive magenta filter: 0 = white (open), full = green removed.
    Magenta,
    /// Subtractive yellow filter: 0 = white (open), full = blue removed.
    Yellow,
    /// Colour temperature orange: 0 = lamp white, full = warm white (~3200 K).
    Cto,
    /// Extra additive LED colours, mixed into the beam with `ADDITIVE_TINTS`.
    Amber,
    Lime,
    Uv,
    /// Discrete colour wheel with sorted `(start_dmx, linear sRGB)` slots.
    ColorWheel {
        slots: Vec<ColorSlot>,
    },
    Zoom,
    Iris,
    Frost,
    Gobo,
    GoboRotation,
    Prism,
    /// Imported shutter function table (GDTF `Shutter1` channel sets): closed / open / strobe ranges.
    ShutterTable {
        ranges: Vec<DmxRange>,
    },
    /// Imported gobo function table (GDTF `Gobo1`): gobo index per range, optionally spinning.
    GoboTable {
        ranges: Vec<DmxRange>,
    },
    /// Imported prism function table (GDTF `Prism1`): out / in / rotating ranges.
    PrismTable {
        ranges: Vec<DmxRange>,
    },
    /// Per-cell additive colour channels (0-based cell index, bounded by `MAX_PIXEL_CELLS`).
    CellRed {
        cell: u16,
    },
    CellGreen {
        cell: u16,
    },
    CellBlue {
        cell: u16,
    },
    CellWhite {
        cell: u16,
    },
    /// A channel the fixture has but GNOM3D does not simulate (imported types): it keeps its slot
    /// in the footprint, sends 0 and is ignored on input.
    Other,
}

impl Attribute {
    /// Whether this channel gives the fixture `wanted` (function tables count as the feature they drive).
    pub fn provides(&self, wanted: &Attribute) -> bool {
        use std::mem::discriminant as d;
        let speed = |r: &Vec<DmxRange>| r.iter().any(|r| r.effect.speeds() != [0.0, 0.0]);
        match self {
            Attribute::ShutterTable { .. } => matches!(wanted, Attribute::Shutter),
            Attribute::GoboTable { ranges } => {
                matches!(wanted, Attribute::Gobo) || (matches!(wanted, Attribute::GoboRotation) && speed(ranges))
            }
            Attribute::PrismTable { .. } => matches!(wanted, Attribute::Prism),
            a => d(a) == d(wanted),
        }
    }

    /// The ranges of a function-table channel.
    pub fn ranges(&self) -> Option<&[DmxRange]> {
        match self {
            Attribute::ShutterTable { ranges } | Attribute::GoboTable { ranges } | Attribute::PrismTable { ranges } => Some(ranges),
            _ => None,
        }
    }

    /// 0-based cell index if this attribute drives an individual pixel cell.
    pub fn cell_index(&self) -> Option<usize> {
        match *self {
            Attribute::CellRed { cell } | Attribute::CellGreen { cell } | Attribute::CellBlue { cell } | Attribute::CellWhite { cell } => {
                Some(cell as usize)
            }
            _ => None,
        }
    }
}

/// Generic optics shared by the built-in types (engineering estimates, like the rest of their data).
pub const GOBO_COUNT: u8 = 5;
pub const MAX_STROBE_HZ: f32 = 20.0;
pub const MAX_GOBO_RPM: f32 = 60.0;
pub const MAX_PRISM_RPM: f32 = 30.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelDef {
    pub attribute: Attribute,
    /// 16-bit: coarse channel followed by fine channel.
    pub fine: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DmxMode {
    pub name: String,
    pub channels: Vec<ChannelDef>,
}

impl DmxMode {
    pub fn footprint(&self) -> u16 {
        self.channels.iter().map(|c| if c.fine { 2 } else { 1 }).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    MovingSpot,
    MovingBeam,
    MovingWash,
    Par,
    LedBar,
}

/// Where a number comes from. Shown to the user; never upgrade `Estimated` without evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    Measured,
    Manufacturer,
    Estimated,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    /// Base box (w, h, d), yoke and cylindrical head.
    MovingHead {
        base: [f32; 3],
        head_radius: f32,
        head_length: f32,
    },
    Can {
        radius: f32,
        length: f32,
    },
    Bar {
        length: f32,
        width: f32,
        height: f32,
        cells: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColorSystem {
    Rgb,
    Rgbw,
    /// Subtractive cyan/magenta/yellow mixing (optionally with CTO and/or a colour wheel).
    Cmy,
    /// Discrete colour wheel.
    ColorWheel,
    /// Fixed white source with this correlated colour temperature.
    FixedCct {
        kelvin: f32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureType {
    pub id: String,
    pub manufacturer: String,
    pub model: String,
    pub category: Category,
    pub data_source: DataSource,
    pub notes: String,
    pub body: Body,
    pub weight_kg: f32,
    pub power_w: f32,
    /// Output lumens (after optics).
    pub luminous_flux_lm: f32,
    /// Beam angle range (full angle, 50 % of peak). min == max means fixed optics.
    pub beam_angle_deg: (f32, f32),
    /// Total mechanical range; 0 for static fixtures.
    pub pan_range_deg: f32,
    pub tilt_range_deg: f32,
    pub pan_speed_deg_s: f32,
    pub tilt_speed_deg_s: f32,
    pub color: ColorSystem,
    pub modes: Vec<DmxMode>,
    /// Measured beam shape (IES/LDT): `PROFILE_SAMPLES` relative intensities at
    /// x = i / (n - 1) × `photometry::CUTOFF_TO_BEAM`, x being angle / half beam angle, so zoom,
    /// frost and iris scale it like the analytic beam. `None`: analytic Gaussian beam.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beam_profile: Option<Vec<f32>>,
    /// Gobo wheel images: `GOBO_IMAGE_SIZE`² bytes each, row-major, 0 blocks and 255 lets light
    /// through. Gobo index n shows image n - 1; indices past the images use the generic gobos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gobo_images: Vec<Vec<u8>>,
    /// Family model that draws the type (`assets/families/<family>.glb`, stretched to `body`);
    /// `None` or a family that is not bundled: the procedural body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// Light-emitting cells drawn on the family model's front face. `None`: one cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitters: Option<Emitters>,
}

/// Most visible LED cells one fixture can draw.
pub const MAX_EMITTERS: u16 = 256;

/// The visible LEDs of a fixture. Pixel cells (`CellRed`…) are spread over them in order.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emitters {
    pub count: u16,
    pub layout: EmitterLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EmitterLayout {
    /// `cols` × `rows` across the face, row by row from the left (−X) and top (−Z).
    Grid { cols: u16, rows: u16 },
    /// Concentric rings from the centre (round faces).
    Rings,
    /// One row along X (bars, strobes).
    Line,
}

pub const PROFILE_SAMPLES: usize = 64;
/// Side of a gobo image in pixels.
pub const GOBO_IMAGE_SIZE: usize = 64;
/// Gobo images one fixture type can carry.
pub const MAX_GOBO_IMAGES: usize = 16;

impl FixtureType {
    /// Highest gobo index: the generic gobos, or more when the type carries more images.
    pub fn max_gobo(&self) -> u8 {
        GOBO_COUNT.max(self.gobo_images.len().min(MAX_GOBO_IMAGES) as u8)
    }

    /// Imported types are untrusted data: refuse anything the simulation cannot use safely.
    pub fn validate(&self) -> Result<(), String> {
        let bad = |what: &str| Err(format!("'{}': {what}", self.id));
        if self.gobo_images.len() > MAX_GOBO_IMAGES || self.gobo_images.iter().any(|g| g.len() != GOBO_IMAGE_SIZE * GOBO_IMAGE_SIZE) {
            return bad(&format!("at most {MAX_GOBO_IMAGES} gobo images of {GOBO_IMAGE_SIZE}×{GOBO_IMAGE_SIZE} pixels"));
        }
        if self.id.trim().is_empty() || self.id.len() > 200 {
            return Err("fixture type id must be 1..200 characters".into());
        }
        if self.modes.is_empty() {
            return bad("no DMX mode");
        }
        if let Some(m) = self.modes.iter().find(|m| m.channels.is_empty() || m.footprint() > 512) {
            return bad(&format!("mode '{}' must use 1..512 channels", m.name));
        }
        if let Body::Bar { length, width, height, cells } = self.body {
            if !length.is_finite() || length <= 0.0 || !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
                return bad("bar dimensions must be finite and positive");
            }
            if cells == 0 || (cells as usize) > MAX_PIXEL_CELLS {
                return bad(&format!("bar cell count must be within 1..={MAX_PIXEL_CELLS}"));
            }
        }
        let max_cell = match self.body {
            Body::Bar { cells, .. } => (cells as usize).min(MAX_PIXEL_CELLS),
            _ => MAX_PIXEL_CELLS,
        };
        for m in &self.modes {
            for c in &m.channels {
                if let Some(cell) = c.attribute.cell_index()
                    && cell >= max_cell
                {
                    return bad(&format!("mode '{}': pixel cell index {cell} out of range 0..{max_cell}", m.name));
                }
                if let Some(ranges) = c.attribute.ranges() {
                    if ranges.is_empty() || ranges.len() > MAX_COLOR_WHEEL_SLOTS {
                        return bad(&format!("mode '{}': function table must have 1..={MAX_COLOR_WHEEL_SLOTS} ranges", m.name));
                    }
                    if ranges.windows(2).any(|w| w[0].start_dmx >= w[1].start_dmx) {
                        return bad(&format!("mode '{}': function table ranges must have strictly increasing start_dmx", m.name));
                    }
                    if ranges[0].start_dmx != 0 {
                        return bad(&format!("mode '{}': the first function table range must start at DMX 0", m.name));
                    }
                    let fits = |e: &RangeEffect| match (&c.attribute, e) {
                        (Attribute::ShutterTable { .. }, RangeEffect::Closed | RangeEffect::Open) => true,
                        (Attribute::ShutterTable { .. }, RangeEffect::Strobe { .. }) => {
                            e.speeds().iter().all(|v| (0.0..=MAX_STROBE_HZ).contains(v))
                        }
                        (Attribute::GoboTable { .. }, RangeEffect::Gobo { index, .. }) => {
                            *index <= self.max_gobo() && e.speeds().iter().all(|v| (-MAX_GOBO_RPM..=MAX_GOBO_RPM).contains(v))
                        }
                        (Attribute::PrismTable { .. }, RangeEffect::PrismOut) => true,
                        (Attribute::PrismTable { .. }, RangeEffect::PrismIn { .. }) => {
                            e.speeds().iter().all(|v| (0.0..=MAX_PRISM_RPM).contains(v))
                        }
                        _ => false,
                    };
                    if !ranges.iter().all(|r| fits(&r.effect)) {
                        return bad(&format!("mode '{}': function table range does not fit its channel or is out of bounds", m.name));
                    }
                }
                if let Attribute::ColorWheel { slots } = &c.attribute {
                    if slots.is_empty() || slots.len() > MAX_COLOR_WHEEL_SLOTS {
                        return bad(&format!("mode '{}': colour wheel must have 1..={MAX_COLOR_WHEEL_SLOTS} slots", m.name));
                    }
                    if slots.windows(2).any(|w| w[0].start_dmx >= w[1].start_dmx) {
                        return bad(&format!("mode '{}': colour wheel slots must have strictly increasing start_dmx", m.name));
                    }
                    if slots.iter().any(|s| s.color.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))) {
                        return bad(&format!("mode '{}': colour wheel slot colours must be finite values within 0..=1", m.name));
                    }
                }
            }
        }
        let finite = [
            self.weight_kg,
            self.power_w,
            self.luminous_flux_lm,
            self.beam_angle_deg.0,
            self.beam_angle_deg.1,
            self.pan_range_deg,
            self.tilt_range_deg,
            self.pan_speed_deg_s,
            self.tilt_speed_deg_s,
        ];
        if finite.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return bad("numbers must be finite and not negative");
        }
        if let Some(p) = &self.beam_profile
            && (p.len() != PROFILE_SAMPLES || p.iter().any(|v| !(0.0..=1.0).contains(v)) || p.iter().all(|v| *v == 0.0))
        {
            return bad("beam profile must have 64 values within 0..1, not all zero");
        }
        if let Some(e) = self.emitters
            && (e.count == 0
                || e.count > MAX_EMITTERS
                || matches!(e.layout, EmitterLayout::Grid { cols, rows } if cols == 0 || rows == 0 || u32::from(cols) * u32::from(rows) < u32::from(e.count)))
        {
            return bad(&format!("emitters must be 1..={MAX_EMITTERS} and fit their grid"));
        }
        let (lo, hi) = self.beam_angle_deg;
        if !(0.1..=180.0).contains(&lo) || !(lo..=180.0).contains(&hi) {
            return bad("beam angle must be within 0.1..180 degrees, min <= max");
        }
        Ok(())
    }

    pub fn is_moving(&self) -> bool {
        self.pan_range_deg > 0.0
    }
    pub fn has_zoom(&self) -> bool {
        self.beam_angle_deg.1 > self.beam_angle_deg.0
    }
    pub fn mode(&self, index: usize) -> Option<&DmxMode> {
        self.modes.get(index)
    }
    /// Number of physical LED cells on the fixture (1 for non-bar fixtures).
    pub fn cell_count(&self) -> usize {
        match self.body {
            Body::Bar { cells, .. } => (cells as usize).clamp(1, MAX_PIXEL_CELLS),
            _ => self
                .modes
                .iter()
                .flat_map(|m| m.channels.iter())
                .filter_map(|c| c.attribute.cell_index())
                .max()
                .map_or(1, |m| (m + 1).min(MAX_PIXEL_CELLS)),
        }
    }
    /// Number of pixel cells addressed by `mode_index` (0 if that mode is single-cell).
    pub fn mode_cell_count(&self, mode_index: usize) -> usize {
        self.mode(mode_index)
            .and_then(|m| m.channels.iter().filter_map(|c| c.attribute.cell_index()).max())
            .map_or(0, |m| (m + 1).min(MAX_PIXEL_CELLS))
    }
    /// True if any DMX mode addresses individual pixel cells.
    pub fn is_pixel(&self) -> bool {
        self.modes.iter().any(|m| m.channels.iter().any(|c| c.attribute.cell_index().is_some()))
    }
    /// True if any DMX mode of the type controls `attr` (the hardware has that feature).
    pub fn supports(&self, attr: &Attribute) -> bool {
        self.modes.iter().any(|m| m.channels.iter().any(|c| c.attribute.provides(attr)))
    }
    /// Clamp a requested state into what the hardware can physically do.
    pub fn clamp_state(&self, s: &mut crate::FixtureState) {
        let half_pan = self.pan_range_deg / 2.0;
        let half_tilt = self.tilt_range_deg / 2.0;
        s.pan_deg = finite_or(s.pan_deg, 0.0).clamp(-half_pan, half_pan);
        s.tilt_deg = finite_or(s.tilt_deg, 0.0).clamp(-half_tilt, half_tilt);
        s.dimmer = finite_or(s.dimmer, 0.0).clamp(0.0, 1.0);
        for c in &mut s.color {
            *c = finite_or(*c, 0.0).clamp(0.0, 1.0);
        }
        if let ColorSystem::FixedCct { .. } = self.color {
            s.color = [1.0; 3];
        }
        if self.is_pixel() {
            let max_cells = self.cell_count();
            if s.cell_colors.len() > max_cells {
                s.cell_colors.truncate(max_cells);
            }
            for cell in &mut s.cell_colors {
                for c in cell {
                    *c = finite_or(*c, 0.0).clamp(0.0, 1.0);
                }
            }
        } else {
            s.cell_colors.clear();
        }
        s.zoom_deg = finite_or(s.zoom_deg, self.beam_angle_deg.0).clamp(self.beam_angle_deg.0, self.beam_angle_deg.1);
        // Features the hardware does not have stay at rest.
        let has = |a: &Attribute| self.supports(a);
        s.strobe_hz = if has(&Attribute::Shutter) { finite_or(s.strobe_hz, 0.0).clamp(0.0, MAX_STROBE_HZ) } else { 0.0 };
        s.iris = if has(&Attribute::Iris) { finite_or(s.iris, 0.0).clamp(0.0, 1.0) } else { 0.0 };
        s.frost = if has(&Attribute::Frost) { finite_or(s.frost, 0.0).clamp(0.0, 1.0) } else { 0.0 };
        s.gobo = if has(&Attribute::Gobo) { s.gobo.min(self.max_gobo()) } else { 0 };
        s.gobo_rpm = if has(&Attribute::GoboRotation) { finite_or(s.gobo_rpm, 0.0).clamp(-MAX_GOBO_RPM, MAX_GOBO_RPM) } else { 0.0 };
        s.prism &= has(&Attribute::Prism);
        s.prism_rpm = if s.prism { finite_or(s.prism_rpm, 0.0).clamp(0.0, MAX_PRISM_RPM) } else { 0.0 };
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

fn ch(attribute: Attribute) -> ChannelDef {
    ChannelDef { attribute, fine: false }
}
fn ch16(attribute: Attribute) -> ChannelDef {
    ChannelDef { attribute, fine: true }
}

fn built_in() -> &'static [FixtureType] {
    static LIB: OnceLock<Vec<FixtureType>> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut v = build_library();
        v.extend(ofl_library());
        v
    })
}

/// Real fixtures converted from the Open Fixture Library (MIT) by `tools/ofl/convert.py`.
fn ofl_library() -> Vec<FixtureType> {
    let all: Vec<FixtureType> = serde_json::from_str(include_str!("../data/ofl_library.json")).expect("bundled OFL library is valid JSON");
    // Every bundled type passes validation (tested); this only guards against a bad regeneration.
    all.into_iter().filter(|t| t.validate().is_ok()).collect()
}

fn built_in_index() -> &'static std::collections::HashMap<&'static str, usize> {
    static INDEX: OnceLock<std::collections::HashMap<&'static str, usize>> = OnceLock::new();
    INDEX.get_or_init(|| built_in().iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect())
}

/// Types imported at runtime (GDTF), shared by every open scene.
// shortcut: imported types are leaked so `find` can keep returning `&'static`; a few KB per import, fine until shows import hundreds of revisions in one session.
static IMPORTED: RwLock<Vec<&'static FixtureType>> = RwLock::new(Vec::new());

/// Built-in types first, then imported ones.
pub fn library() -> Vec<&'static FixtureType> {
    let imported = IMPORTED.read().map(|v| v.clone()).unwrap_or_default();
    built_in().iter().chain(imported).collect()
}

pub fn find(id: &str) -> Option<&'static FixtureType> {
    built_in_index().get(id).map(|&i| &built_in()[i]).or_else(|| IMPORTED.read().ok()?.iter().copied().find(|t| t.id == id))
}

pub fn is_built_in(id: &str) -> bool {
    built_in_index().contains_key(id)
}

/// Makes an imported type available to `find`. A type with the same id replaces the previous one;
/// built-in ids are refused.
pub fn register(t: FixtureType) -> Result<&'static FixtureType, String> {
    if is_built_in(&t.id) {
        return Err(format!("'{}' is a built-in type", t.id));
    }
    t.validate()?;
    let mut list = IMPORTED.write().map_err(|_| "fixture registry poisoned".to_owned())?;
    if let Some(old) = list.iter().copied().find(|o| o.id == t.id)
        && *old == t
    {
        return Ok(old);
    }
    let t: &'static FixtureType = Box::leak(Box::new(t));
    list.retain(|o| o.id != t.id);
    list.push(t);
    Ok(t)
}

/// Puts back what `find(id)` returned before a `register` (removing `id` if it was `None`), so a
/// file that fails to load leaves the open show's types as they were.
pub(crate) fn restore(id: &str, previous: Option<&'static FixtureType>) {
    if is_built_in(id) {
        return;
    }
    let Ok(mut list) = IMPORTED.write() else { return };
    list.retain(|o| o.id != id);
    list.extend(previous);
}

/// Older builds accepted function tables whose first range started above DMX 0; such a range now
/// starts at 0 (values below it used to pick nothing).
pub(crate) fn migrate(t: &mut FixtureType) {
    for c in t.modes.iter_mut().flat_map(|m| m.channels.iter_mut()) {
        if let Attribute::ShutterTable { ranges } | Attribute::GoboTable { ranges } | Attribute::PrismTable { ranges } = &mut c.attribute
            && let Some(first) = ranges.first_mut()
        {
            first.start_dmx = 0;
        }
    }
}

/// Case-insensitive search over id, manufacturer, model and category.
pub fn search(query: &str) -> Vec<&'static FixtureType> {
    let q = query.to_lowercase();
    library()
        .into_iter()
        .filter(|t| {
            q.is_empty()
                || t.id.contains(&q)
                || t.model.to_lowercase().contains(&q)
                || t.manufacturer.to_lowercase().contains(&q)
                || format!("{:?}", t.category).to_lowercase().contains(&q)
        })
        .collect()
}

fn build_library() -> Vec<FixtureType> {
    use Attribute::*;
    let moving_rgbw = |zoom: bool| {
        let mut c = vec![ch16(Pan), ch16(Tilt), ch(Dimmer), ch(Shutter), ch(Red), ch(Green), ch(Blue), ch(White)];
        if zoom {
            c.push(ch(Zoom));
        }
        DmxMode { name: if zoom { "Standard 11ch" } else { "Standard 10ch" }.into(), channels: c }
    };
    // Extended modes add the optics. Channel conventions are GNOM3D's own for these generic types.
    let extended = |name: &str, base: DmxMode, extra: &[Attribute]| DmxMode {
        name: name.into(),
        channels: base.channels.into_iter().chain(extra.iter().cloned().map(ch)).collect(),
    };
    let beam_std = DmxMode {
        name: "Standard 9ch".into(),
        channels: vec![ch16(Pan), ch16(Tilt), ch(Dimmer), ch(Shutter), ch(Red), ch(Green), ch(Blue)],
    };
    let cmy_std = DmxMode {
        name: "Standard 11ch".into(),
        channels: vec![ch16(Pan), ch16(Tilt), ch(Dimmer), ch(Shutter), ch(Cyan), ch(Magenta), ch(Yellow), ch(Cto), ch(Zoom)],
    };
    // Plain 32-value DMX ranges for the generic colour wheel (8 slots, linear sRGB tints).
    let generic_wheel = ColorWheel {
        slots: vec![
            ColorSlot { start_dmx: 0, color: [1.0, 1.0, 1.0] },     // Open / white (0–31)
            ColorSlot { start_dmx: 32, color: [1.0, 0.04, 0.02] },  // Red (32–63)
            ColorSlot { start_dmx: 64, color: [0.04, 1.0, 0.08] },  // Green (64–95)
            ColorSlot { start_dmx: 96, color: [0.03, 0.12, 1.0] },  // Blue (96–127)
            ColorSlot { start_dmx: 128, color: [1.0, 0.45, 0.02] }, // Amber (128–159)
            ColorSlot { start_dmx: 160, color: [0.02, 0.85, 1.0] }, // Cyan (160–191)
            ColorSlot { start_dmx: 192, color: [1.0, 0.04, 0.75] }, // Magenta (192–223)
            ColorSlot { start_dmx: 224, color: [1.0, 0.90, 0.02] }, // Yellow (224–255)
        ],
    };
    let wheel_std = DmxMode {
        name: "Standard 8ch".into(),
        channels: vec![ch16(Pan), ch16(Tilt), ch(Dimmer), ch(Shutter), ch(generic_wheel), ch(Zoom)],
    };
    let pixel_channels = |cells: u16, rgbw: bool, master_dimmer: bool| {
        let mut c = Vec::with_capacity(cells as usize * if rgbw { 4 } else { 3 } + usize::from(master_dimmer));
        if master_dimmer {
            c.push(ch(Dimmer));
        }
        for cell in 0..cells {
            c.push(ch(CellRed { cell }));
            c.push(ch(CellGreen { cell }));
            c.push(ch(CellBlue { cell }));
            if rgbw {
                c.push(ch(CellWhite { cell }));
            }
        }
        c
    };
    const NOTE: &str = "Generic class-representative type. All figures are engineering estimates, not manufacturer data.";
    vec![
        FixtureType {
            id: "generic.spot".into(),
            manufacturer: "Generic".into(),
            model: "LED Moving Spot (400 W class)".into(),
            category: Category::MovingSpot,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::MovingHead { base: [0.40, 0.14, 0.30], head_radius: 0.15, head_length: 0.42 },
            weight_kg: 25.0,
            power_w: 550.0,
            luminous_flux_lm: 14_000.0,
            beam_angle_deg: (8.0, 40.0),
            pan_range_deg: 540.0,
            tilt_range_deg: 270.0,
            pan_speed_deg_s: 200.0,
            tilt_speed_deg_s: 170.0,
            color: ColorSystem::Rgbw,
            modes: vec![moving_rgbw(true), extended("Extended 16ch", moving_rgbw(true), &[Iris, Frost, Gobo, GoboRotation, Prism])],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("moving_spot".into()),
            emitters: None,
        },
        FixtureType {
            id: "generic.beam".into(),
            manufacturer: "Generic".into(),
            model: "Discharge Moving Beam (300 W class)".into(),
            category: Category::MovingBeam,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::MovingHead { base: [0.34, 0.12, 0.26], head_radius: 0.12, head_length: 0.36 },
            weight_kg: 18.0,
            power_w: 420.0,
            luminous_flux_lm: 6_500.0,
            beam_angle_deg: (2.5, 2.5),
            pan_range_deg: 540.0,
            tilt_range_deg: 250.0,
            pan_speed_deg_s: 300.0,
            tilt_speed_deg_s: 250.0,
            color: ColorSystem::Rgb,
            modes: vec![beam_std.clone(), extended("Extended 12ch", beam_std, &[Gobo, GoboRotation, Prism])],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("moving_beam".into()),
            emitters: None,
        },
        FixtureType {
            id: "generic.wash".into(),
            manufacturer: "Generic".into(),
            model: "LED Moving Wash (19x15 W class)".into(),
            category: Category::MovingWash,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::MovingHead { base: [0.36, 0.13, 0.28], head_radius: 0.17, head_length: 0.26 },
            weight_kg: 14.0,
            power_w: 400.0,
            luminous_flux_lm: 9_000.0,
            beam_angle_deg: (7.0, 50.0),
            pan_range_deg: 540.0,
            tilt_range_deg: 270.0,
            pan_speed_deg_s: 220.0,
            tilt_speed_deg_s: 180.0,
            color: ColorSystem::Rgbw,
            modes: vec![moving_rgbw(true), extended("Extended 12ch", moving_rgbw(true), &[Frost])],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("moving_wash_led".into()),
            emitters: Some(Emitters { count: 19, layout: EmitterLayout::Rings }),
        },
        FixtureType {
            id: "generic.par64".into(),
            manufacturer: "Generic".into(),
            model: "PAR 64 (1000 W tungsten, CP62)".into(),
            category: Category::Par,
            data_source: DataSource::Estimated,
            notes: "Conventional tungsten can on a dimmer channel. Real CP62 beams are oval; modelled as round.".into(),
            body: Body::Can { radius: 0.12, length: 0.45 },
            weight_kg: 4.0,
            power_w: 1000.0,
            luminous_flux_lm: 12_000.0,
            beam_angle_deg: (20.0, 20.0),
            pan_range_deg: 0.0,
            tilt_range_deg: 0.0,
            pan_speed_deg_s: 0.0,
            tilt_speed_deg_s: 0.0,
            color: ColorSystem::FixedCct { kelvin: 3200.0 },
            modes: vec![DmxMode { name: "Dimmer 1ch".into(), channels: vec![ch(Dimmer)] }],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("par_can".into()),
            emitters: None,
        },
        FixtureType {
            id: "generic.ledpar".into(),
            manufacturer: "Generic".into(),
            model: "LED PAR RGBW (7x10 W class)".into(),
            category: Category::Par,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::Can { radius: 0.11, length: 0.22 },
            weight_kg: 3.5,
            power_w: 90.0,
            luminous_flux_lm: 2_200.0,
            beam_angle_deg: (25.0, 25.0),
            pan_range_deg: 0.0,
            tilt_range_deg: 0.0,
            pan_speed_deg_s: 0.0,
            tilt_speed_deg_s: 0.0,
            color: ColorSystem::Rgbw,
            modes: vec![DmxMode {
                name: "Standard 6ch".into(),
                channels: vec![ch(Dimmer), ch(Red), ch(Green), ch(Blue), ch(White), ch(Shutter)],
            }],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("par_led".into()),
            emitters: Some(Emitters { count: 7, layout: EmitterLayout::Rings }),
        },
        FixtureType {
            id: "generic.ledbar".into(),
            manufacturer: "Generic".into(),
            model: "LED Batten RGB 1 m (12 cells)".into(),
            category: Category::LedBar,
            data_source: DataSource::Estimated,
            notes: "Generic class-representative 1 m batten (12 RGB cells). Standard 4ch drives the whole bar as one source; Pixel modes drive each cell individually.".into(),
            body: Body::Bar { length: 1.0, width: 0.09, height: 0.10, cells: 12 },
            weight_kg: 4.5,
            power_w: 150.0,
            luminous_flux_lm: 3_000.0,
            beam_angle_deg: (25.0, 25.0),
            pan_range_deg: 0.0,
            tilt_range_deg: 0.0,
            pan_speed_deg_s: 0.0,
            tilt_speed_deg_s: 0.0,
            color: ColorSystem::Rgb,
            modes: vec![
                DmxMode { name: "Standard 4ch".into(), channels: vec![ch(Dimmer), ch(Red), ch(Green), ch(Blue)] },
                DmxMode { name: "Pixel 12xRGB 36ch".into(), channels: pixel_channels(12, false, false) },
                DmxMode { name: "Pixel 12xRGB+Dim 37ch".into(), channels: pixel_channels(12, false, true) },
            ],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("bar_led".into()),
            emitters: Some(Emitters { count: 12, layout: EmitterLayout::Line }),
        },
        FixtureType {
            id: "generic.pixelbar".into(),
            manufacturer: "Generic".into(),
            model: "LED Pixel Bar RGBW 1 m (8 cells)".into(),
            category: Category::LedBar,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::Bar { length: 1.0, width: 0.08, height: 0.09, cells: 8 },
            weight_kg: 4.0,
            power_w: 160.0,
            luminous_flux_lm: 3_200.0,
            beam_angle_deg: (25.0, 25.0),
            pan_range_deg: 0.0,
            tilt_range_deg: 0.0,
            pan_speed_deg_s: 0.0,
            tilt_speed_deg_s: 0.0,
            color: ColorSystem::Rgbw,
            modes: vec![
                DmxMode { name: "Pixel 8xRGBW 32ch".into(), channels: pixel_channels(8, true, false) },
                DmxMode { name: "Pixel 8xRGBW+Dim 33ch".into(), channels: pixel_channels(8, true, true) },
                DmxMode { name: "Single-cell 5ch".into(), channels: vec![ch(Dimmer), ch(Red), ch(Green), ch(Blue), ch(White)] },
            ],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("bar_led".into()),
            emitters: Some(Emitters { count: 8, layout: EmitterLayout::Line }),
        },
        FixtureType {
            id: "generic.cmy_spot".into(),
            manufacturer: "Generic".into(),
            model: "CMY Moving Spot (600 W class)".into(),
            category: Category::MovingSpot,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::MovingHead { base: [0.42, 0.15, 0.32], head_radius: 0.16, head_length: 0.46 },
            weight_kg: 28.0,
            power_w: 750.0,
            luminous_flux_lm: 18_000.0,
            beam_angle_deg: (6.0, 45.0),
            pan_range_deg: 540.0,
            tilt_range_deg: 270.0,
            pan_speed_deg_s: 190.0,
            tilt_speed_deg_s: 160.0,
            color: ColorSystem::Cmy,
            modes: vec![cmy_std.clone(), extended("Extended 16ch", cmy_std, &[Iris, Frost, Gobo, GoboRotation, Prism])],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("moving_spot".into()),
            emitters: None,
        },
        FixtureType {
            id: "generic.wheel_spot".into(),
            manufacturer: "Generic".into(),
            model: "Discharge Moving Spot, Colour Wheel (250 W class)".into(),
            category: Category::MovingSpot,
            data_source: DataSource::Estimated,
            notes: NOTE.into(),
            body: Body::MovingHead { base: [0.36, 0.13, 0.28], head_radius: 0.13, head_length: 0.38 },
            weight_kg: 19.0,
            power_w: 350.0,
            luminous_flux_lm: 8_500.0,
            beam_angle_deg: (10.0, 28.0),
            pan_range_deg: 540.0,
            tilt_range_deg: 270.0,
            pan_speed_deg_s: 230.0,
            tilt_speed_deg_s: 190.0,
            color: ColorSystem::ColorWheel,
            modes: vec![wheel_std.clone(), extended("Extended 13ch", wheel_std, &[Iris, Frost, Gobo, GoboRotation, Prism])],
            beam_profile: None,
            gobo_images: Vec::new(),
            family: Some("moving_spot".into()),
            emitters: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn bundled_ofl_library_loads_and_validates() {
        let all: Vec<FixtureType> = serde_json::from_str(include_str!("../data/ofl_library.json")).unwrap();
        let bad: Vec<String> = all.iter().filter_map(|t| t.validate().err()).collect();
        assert!(bad.is_empty(), "{} invalid: {:?}", bad.len(), &bad[..bad.len().min(5)]);
        assert!(all.len() > 400);
        let sharpy = find("ofl.clay-paky.sharpy").expect("Clay Paky Sharpy is in the library");
        assert_eq!(sharpy.manufacturer, "Clay Paky");
        assert_eq!(sharpy.category, Category::MovingBeam);
        assert!(sharpy.supports(&Attribute::Pan) && sharpy.supports(&Attribute::Gobo));
        assert!(find("generic.spot").is_some(), "the generic types stay");
    }

    use super::*;

    #[test]
    fn library_ids_are_unique_and_footprints_match_channels() {
        let lib = library();
        for (i, a) in lib.iter().enumerate() {
            assert!(lib[i + 1..].iter().all(|b| b.id != a.id), "duplicate id {}", a.id);
            if a.id.starts_with("generic.") {
                assert_eq!(a.data_source, DataSource::Estimated, "generic types must stay labelled as estimates");
            }
            a.validate().unwrap_or_else(|e| panic!("built-in {} failed validation: {e}", a.id));
            for m in &a.modes {
                assert!(m.footprint() > 0 && m.footprint() <= 512);
            }
        }
        assert_eq!(find("generic.spot").unwrap().modes[0].footprint(), 11);
        assert_eq!(find("generic.beam").unwrap().modes[0].footprint(), 9);
        assert_eq!(find("generic.spot").unwrap().modes[1].footprint(), 16);
        assert_eq!(find("generic.beam").unwrap().modes[1].footprint(), 12);
        assert_eq!(find("generic.wash").unwrap().modes[1].footprint(), 12);
        assert_eq!(find("generic.cmy_spot").unwrap().modes[0].footprint(), 11);
        assert_eq!(find("generic.cmy_spot").unwrap().modes[1].footprint(), 16);
        assert_eq!(find("generic.wheel_spot").unwrap().modes[0].footprint(), 8);
        assert_eq!(find("generic.wheel_spot").unwrap().modes[1].footprint(), 13);
        assert_eq!(find("generic.ledbar").unwrap().modes[1].footprint(), 36);
        assert_eq!(find("generic.ledbar").unwrap().modes[2].footprint(), 37);
        assert_eq!(find("generic.pixelbar").unwrap().modes[0].footprint(), 32);
        assert_eq!(find("generic.pixelbar").unwrap().modes[1].footprint(), 33);
        assert_eq!(find("generic.pixelbar").unwrap().modes[2].footprint(), 5);
    }

    #[test]
    fn pixel_cell_validation_rejects_out_of_bounds_counts_and_indices() {
        let mut bad_cells = find("generic.pixelbar").unwrap().clone();
        bad_cells.id = "custom.pixel_zero".into();
        bad_cells.body = Body::Bar { length: 1.0, width: 0.08, height: 0.09, cells: 0 };
        assert!(bad_cells.validate().is_err(), "zero cells");

        bad_cells.body = Body::Bar { length: 1.0, width: 0.08, height: 0.09, cells: (MAX_PIXEL_CELLS + 1) as u32 };
        assert!(bad_cells.validate().is_err(), "cells above MAX_PIXEL_CELLS");

        let mut bad_idx = find("generic.pixelbar").unwrap().clone();
        bad_idx.id = "custom.pixel_oob".into();
        bad_idx.modes = vec![DmxMode { name: "oob".into(), channels: vec![ch(Attribute::CellRed { cell: 8 })] }];
        assert!(bad_idx.validate().is_err(), "cell index >= bar.cells");

        let mut bad_nonbar = find("generic.ledpar").unwrap().clone();
        bad_nonbar.id = "custom.nonbar_oob".into();
        bad_nonbar.modes = vec![DmxMode { name: "oob".into(), channels: vec![ch(Attribute::CellRed { cell: MAX_PIXEL_CELLS as u16 })] }];
        assert!(bad_nonbar.validate().is_err(), "cell index >= MAX_PIXEL_CELLS");

        let mut ok_bar = find("generic.pixelbar").unwrap().clone();
        ok_bar.id = "custom.pixel_ok".into();
        ok_bar.modes = vec![DmxMode { name: "last".into(), channels: vec![ch(Attribute::CellRed { cell: 7 })] }];
        assert!(ok_bar.validate().is_ok());
    }

    #[test]
    fn gobo_images_are_bounded_and_extend_the_gobo_range() {
        let mut t = find("generic.spot").unwrap().clone();
        t.id = "custom.gobo_images".into();
        let img = vec![255u8; GOBO_IMAGE_SIZE * GOBO_IMAGE_SIZE];
        t.gobo_images = vec![img.clone(); 8];
        assert!(t.validate().is_ok());
        assert_eq!(t.max_gobo(), 8, "more images than generic gobos raise the range");
        let mut s = crate::FixtureState { gobo: 200, ..Default::default() };
        t.clamp_state(&mut s);
        assert_eq!(s.gobo, 8);
        t.gobo_images.push(vec![0; 10]);
        assert!(t.validate().is_err(), "wrong image size");
        t.gobo_images = vec![img; MAX_GOBO_IMAGES + 1];
        assert!(t.validate().is_err(), "too many images");
    }

    #[test]
    fn color_wheel_validation_rejects_untrusted_slots() {
        // Imported function tables are untrusted: sorted, bounded and of the right kind.
        let table = |attribute: Attribute| {
            let mut t = find("generic.spot").unwrap().clone();
            t.id = "custom.table_test".into();
            t.modes = vec![DmxMode { name: "1ch".into(), channels: vec![ch(attribute)] }];
            t.validate()
        };
        let r = |start_dmx: u8, effect: RangeEffect| DmxRange { start_dmx, effect };
        let strobe = |to_hz: f32| RangeEffect::Strobe { from_hz: 1.0, to_hz };
        assert!(table(Attribute::ShutterTable { ranges: vec![r(0, RangeEffect::Closed), r(64, strobe(20.0))] }).is_ok());
        assert!(table(Attribute::ShutterTable { ranges: vec![] }).is_err(), "empty table");
        assert!(table(Attribute::ShutterTable { ranges: vec![r(64, RangeEffect::Open), r(0, RangeEffect::Closed)] }).is_err(), "unsorted");
        assert!(table(Attribute::ShutterTable { ranges: vec![r(0, strobe(f32::NAN))] }).is_err(), "NaN speed");
        assert!(table(Attribute::ShutterTable { ranges: vec![r(0, strobe(500.0))] }).is_err(), "strobe too fast");
        assert!(table(Attribute::ShutterTable { ranges: vec![r(0, RangeEffect::PrismOut)] }).is_err(), "prism effect on a shutter");
        let gobo = |index| RangeEffect::Gobo { index, from_rpm: 0.0, to_rpm: 0.0 };
        assert!(table(Attribute::GoboTable { ranges: vec![r(0, gobo(GOBO_COUNT + 1))] }).is_err(), "gobo index out of range");

        let base_with = |slots: Vec<ColorSlot>| {
            let mut t = find("generic.wheel_spot").unwrap().clone();
            t.id = "custom.wheel_test".into();
            t.modes = vec![DmxMode { name: "1ch".into(), channels: vec![ch(Attribute::ColorWheel { slots })] }];
            t
        };
        assert!(base_with(vec![]).validate().is_err(), "empty wheel");
        let too_many: Vec<_> = (0..=MAX_COLOR_WHEEL_SLOTS).map(|i| ColorSlot { start_dmx: i as u8, color: [1.0; 3] }).collect();
        assert!(base_with(too_many).validate().is_err(), "too many slots");
        assert!(
            base_with(vec![ColorSlot { start_dmx: 32, color: [1.0; 3] }, ColorSlot { start_dmx: 16, color: [1.0, 0.0, 0.0] }])
                .validate()
                .is_err(),
            "unsorted start_dmx"
        );
        assert!(
            base_with(vec![ColorSlot { start_dmx: 10, color: [1.0; 3] }, ColorSlot { start_dmx: 10, color: [1.0, 0.0, 0.0] }])
                .validate()
                .is_err(),
            "duplicate start_dmx"
        );
        assert!(base_with(vec![ColorSlot { start_dmx: 0, color: [f32::NAN, 0.0, 0.0] }]).validate().is_err(), "NaN colour");
        assert!(base_with(vec![ColorSlot { start_dmx: 0, color: [-0.1, 0.0, 0.0] }]).validate().is_err(), "negative colour");
        assert!(base_with(vec![ColorSlot { start_dmx: 0, color: [1.1, 0.0, 0.0] }]).validate().is_err(), "out-of-range colour");
        assert!(
            base_with(vec![ColorSlot { start_dmx: 0, color: [1.0; 3] }, ColorSlot { start_dmx: 128, color: [1.0, 0.0, 0.0] }])
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn clamp_keeps_missing_features_at_rest() {
        let s0 = crate::FixtureState {
            strobe_hz: 99.0,
            iris: 0.5,
            frost: 0.5,
            gobo: 9,
            gobo_rpm: -500.0,
            prism: true,
            prism_rpm: 99.0,
            ..Default::default()
        };
        let mut s = s0.clone();
        find("generic.spot").unwrap().clamp_state(&mut s);
        assert_eq!(
            (s.strobe_hz, s.gobo, s.gobo_rpm, s.prism, s.prism_rpm),
            (MAX_STROBE_HZ, GOBO_COUNT, -MAX_GOBO_RPM, true, MAX_PRISM_RPM)
        );
        let mut p = s0;
        find("generic.par64").unwrap().clamp_state(&mut p);
        assert_eq!((p.strobe_hz, p.iris, p.frost, p.gobo, p.prism), (0.0, 0.0, 0.0, 0, false), "a PAR 64 has no shutter or optics");
    }

    #[test]
    fn clamp_respects_mechanical_limits() {
        let t = find("generic.spot").unwrap();
        let mut s = crate::FixtureState { pan_deg: 900.0, tilt_deg: -400.0, dimmer: 2.0, zoom_deg: 1.0, ..Default::default() };
        t.clamp_state(&mut s);
        assert_eq!((s.pan_deg, s.tilt_deg, s.dimmer, s.zoom_deg), (270.0, -135.0, 1.0, 8.0));
    }
}
