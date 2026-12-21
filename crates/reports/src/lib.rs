//! GNOM3D production reports generated strictly from `&gnom3d_core::Scene`.
//!
//! User-facing text follows the current `gnom3d_i18n` language (sentence case). Electrical power and weight values
//! derived from built-in generic fixture types (`DataSource::Estimated`) are always marked
//! as estimates.

mod logo;
mod markdown;
mod pdf;
mod svg;

use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Vec3};
use gnom3d_core::dmx::{self, DmxAddress, PatchIssue};
use gnom3d_core::fixtures::{self, DataSource};
use gnom3d_core::{ObjectId, ObjectKind, Scene, SceneObject, geometry};
use gnom3d_i18n::{t, tf};
use serde::Serialize;

pub use logo::{Logo, logo_path, remove_logo, save_logo, saved_logo};
pub use markdown::{patch_csv, rider_markdown};
pub use pdf::{dossier_pdf, drawing_pdf};

/// The show's printed paperwork as (file name, bytes): the dossier, plan and elevation as PDF and
/// the patch as CSV for spreadsheets and consoles.
pub fn paperwork(info: &DocInfo, scene: &Scene) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    Ok(vec![
        ("dossier.pdf", dossier_pdf(info, scene)?),
        ("planta.pdf", drawing_pdf(info, scene, PlotView::Top)?),
        ("alzado.pdf", drawing_pdf(info, scene, PlotView::Front)?),
        ("patch.csv", patch_csv(scene).into_bytes()),
    ])
}
pub use svg::{PlotView, drawing_svg, plot_svg, plot_svg_view};

const FLOATING_THRESHOLD_M: f32 = 0.5;
pub(crate) const PHASE_VOLTAGE_V: f32 = 230.0;

/// What goes in the title block of every printed page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocInfo {
    pub show: String,
    /// As printed, e.g. `2026-12-16`.
    pub date: String,
    /// Printed on the dossier cover, page headers and drawing title blocks.
    pub logo: Option<Logo>,
}

impl DocInfo {
    /// `show` dated today (UTC), with the saved logo if there is one.
    pub fn today(show: &str) -> Self {
        let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400) as i64;
        let (y, m, d) = civil_from_days(days);
        Self {
            show: if show.trim().is_empty() { t!("Untitled show").to_owned() } else { show.to_owned() },
            date: format!("{y:04}-{m:02}-{d:02}"),
            logo: saved_logo(),
        }
    }

    pub(crate) fn untitled() -> Self {
        Self::today("")
    }
}

/// Days since 1970-01-01 to a Gregorian date (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    Fixture,
    Stage,
    Truss,
    LedScreen,
    Block,
    Steps,
    Model,
    Camera,
    HazeMachine,
    Rigging,
    Scenery,
    Audio,
}

impl EquipmentKind {
    pub fn label(self) -> &'static str {
        match self {
            EquipmentKind::Fixture => t!("Luminaire"),
            EquipmentKind::Stage => t!("Stage"),
            EquipmentKind::Truss => "Truss",
            EquipmentKind::LedScreen => t!("LED screen"),
            EquipmentKind::Block => t!("Wall / block"),
            EquipmentKind::Steps => t!("Steps / riser"),
            EquipmentKind::Model => t!("3D model"),
            EquipmentKind::Camera => t!("Camera"),
            EquipmentKind::HazeMachine => t!("Haze machine"),
            EquipmentKind::Rigging => "Rigging",
            EquipmentKind::Scenery => t!("Scenery"),
            EquipmentKind::Audio => t!("Sound"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EquipmentLine {
    pub kind: EquipmentKind,
    /// Library fixture type identifier when `kind == EquipmentKind::Fixture`.
    pub type_id: Option<String>,
    pub count: usize,
    pub model: String,
    pub manufacturer: Option<String>,
    /// Total length in metres (truss lines only).
    pub total_length_m: Option<f32>,
    /// Total electrical power in watts (known fixture types only).
    pub total_power_w: Option<f32>,
    /// Total weight in kilograms (known fixture types only).
    pub total_weight_kg: Option<f32>,
    /// True when power and weight come from `DataSource::Estimated`.
    pub estimated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PatchLine {
    pub id: ObjectId,
    pub name: String,
    pub model: String,
    pub mode: String,
    pub patch: Option<DmxAddress>,
    /// Formatted as `U.AAA` (matching `DmxAddress::Display`), or `None` if unpatched.
    pub address: Option<String>,
    /// Number of DMX channels occupied by the selected mode, or `None` if type/mode is unknown.
    pub footprint: Option<u16>,
    /// Human-readable conflict note derived from `dmx::find_conflicts`, if any.
    pub conflict: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Aviso,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => t!("Error"),
            Severity::Aviso => t!("Warning"),
            Severity::Info => t!("Info"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub severity: Severity,
    pub message: String,
    pub objects: Vec<ObjectId>,
}

pub(crate) fn fmt_num(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_owned() } else { s.to_owned() }
}

/// Summarise equipment in `scene`: one line per fixture type, plus structure and camera lines
/// (stages grouped by size, truss with total length in metres, walls/blocks, steps, models, cameras).
pub fn equipment(scene: &Scene) -> Vec<EquipmentLine> {
    struct StageGroup {
        count: usize,
        width: f32,
        depth: f32,
        height: f32,
    }
    struct ScreenGroup {
        count: usize,
        width: f32,
        height: f32,
        pixels_x: u16,
        pixels_y: u16,
    }
    let mut fixture_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut stages: BTreeMap<[i32; 3], StageGroup> = BTreeMap::new();
    let mut screens: BTreeMap<[i32; 4], ScreenGroup> = BTreeMap::new();
    // Per truss description (profile, curve): pieces and metres.
    let mut trusses: BTreeMap<String, (usize, f32)> = BTreeMap::new();
    // Rigging, scenery and audio: per (kind, description), pieces and metres when it has a length.
    let mut pieces: BTreeMap<(EquipmentKind, String), (usize, Option<f32>)> = BTreeMap::new();
    let mut block_count = 0usize;
    let mut steps_count = 0usize;
    let mut model_count = 0usize;
    let mut camera_count = 0usize;
    let mut hazer_count = 0usize;
    let mut fog_count = 0usize;
    let mut corner_count = 0usize;

    for obj in &scene.objects {
        match &obj.kind {
            ObjectKind::Fixture(f) => {
                *fixture_counts.entry(f.type_id.as_str()).or_insert(0) += 1;
            }
            ObjectKind::Stage { width, depth, height } => {
                let key = [(width * 1000.0).round() as i32, (depth * 1000.0).round() as i32, (height * 1000.0).round() as i32];
                let entry = stages.entry(key).or_insert(StageGroup { count: 0, width: *width, depth: *depth, height: *height });
                entry.count += 1;
            }
            ObjectKind::Truss { length, profile, arc_radius } => {
                let l = geometry::truss_length(*length, *arc_radius);
                let name = if *arc_radius > 0.0 {
                    cap(&tf!("Curved {profile} truss (radius {r} m)", profile = profile.label(), r = fmt_num(*arc_radius)))
                } else {
                    cap(&tf!("{profile} truss", profile = profile.label()))
                };
                let e = trusses.entry(name).or_default();
                e.0 += 1;
                e.1 += l;
            }
            ObjectKind::LedScreen { width, height, pixels_x, pixels_y, .. } => {
                let key = [(width * 1000.0).round() as i32, (height * 1000.0).round() as i32, *pixels_x as i32, *pixels_y as i32];
                let entry = screens.entry(key).or_insert(ScreenGroup {
                    count: 0,
                    width: *width,
                    height: *height,
                    pixels_x: *pixels_x,
                    pixels_y: *pixels_y,
                });
                entry.count += 1;
            }
            ObjectKind::TrussCorner => corner_count += 1,
            ObjectKind::Block { .. } => block_count += 1,
            ObjectKind::Steps { .. } => steps_count += 1,
            ObjectKind::Model { .. } => model_count += 1,
            ObjectKind::Camera { .. } => camera_count += 1,
            ObjectKind::HazeMachine { low_fog: true, .. } => fog_count += 1,
            ObjectKind::HazeMachine { .. } => hazer_count += 1,
            // People and the venue's own columns, not equipment.
            ObjectKind::Audience { .. } | ObjectKind::HazeVolume { .. } | ObjectKind::Column { .. } | ObjectKind::Splat { .. } => {}
            other => {
                if let Some((kind, name, length)) = set_piece(other) {
                    let e = pieces.entry((kind, name)).or_insert((0, None));
                    e.0 += 1;
                    if let Some(l) = length {
                        e.1 = Some(e.1.unwrap_or(0.0) + l);
                    }
                }
            }
        }
    }

    let mut out = Vec::new();

    for (type_id, count) in fixture_counts {
        if let Some(t) = fixtures::find(type_id) {
            out.push(EquipmentLine {
                kind: EquipmentKind::Fixture,
                type_id: Some(type_id.to_owned()),
                count,
                model: t.model.to_owned(),
                manufacturer: Some(t.manufacturer.to_owned()),
                total_length_m: None,
                total_power_w: Some(t.power_w * count as f32),
                total_weight_kg: Some(t.weight_kg * count as f32),
                estimated: t.data_source == DataSource::Estimated,
            });
        } else {
            out.push(EquipmentLine {
                kind: EquipmentKind::Fixture,
                type_id: Some(type_id.to_owned()),
                count,
                model: tf!("Unknown type ({type_id})", type_id = type_id),
                manufacturer: None,
                total_length_m: None,
                total_power_w: None,
                total_weight_kg: None,
                estimated: false,
            });
        }
    }

    for g in stages.into_values() {
        out.push(EquipmentLine {
            kind: EquipmentKind::Stage,
            type_id: None,
            count: g.count,
            model: tf!("Stage {w} × {d} × {h} m", w = fmt_num(g.width), d = fmt_num(g.depth), h = fmt_num(g.height)),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    for (name, (count, length)) in trusses {
        out.push(EquipmentLine {
            kind: EquipmentKind::Truss,
            type_id: None,
            count,
            model: tf!("{name} ({len} m in total)", name = name, len = fmt_num(length)),
            manufacturer: None,
            total_length_m: Some(length),
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }
    if corner_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::Truss,
            type_id: None,
            count: corner_count,
            model: t!("Truss corner (generic ~290 mm block)").to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    for g in screens.into_values() {
        out.push(EquipmentLine {
            kind: EquipmentKind::LedScreen,
            type_id: None,
            count: g.count,
            model: tf!(
                "LED screen {w} × {h} m ({px}×{py} px)",
                w = fmt_num(g.width),
                h = fmt_num(g.height),
                px = g.pixels_x,
                py = g.pixels_y
            ),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    if block_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::Block,
            type_id: None,
            count: block_count,
            model: EquipmentKind::Block.label().to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    if steps_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::Steps,
            type_id: None,
            count: steps_count,
            model: EquipmentKind::Steps.label().to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    if model_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::Model,
            type_id: None,
            count: model_count,
            model: EquipmentKind::Model.label().to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    if camera_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::Camera,
            type_id: None,
            count: camera_count,
            model: EquipmentKind::Camera.label().to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }
    if hazer_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::HazeMachine,
            type_id: None,
            count: hazer_count,
            model: t!("Haze machine (generic)").to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }
    if fog_count > 0 {
        out.push(EquipmentLine {
            kind: EquipmentKind::HazeMachine,
            type_id: None,
            count: fog_count,
            model: t!("Low fog machine (generic)").to_owned(),
            manufacturer: None,
            total_length_m: None,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    for ((kind, name), (count, length)) in pieces {
        let model = match length {
            Some(l) => tf!("{name} ({len} m in total)", name = name, len = fmt_num(l)),
            None => name,
        };
        out.push(EquipmentLine {
            kind,
            type_id: None,
            count,
            model,
            manufacturer: None,
            total_length_m: length,
            total_power_w: None,
            total_weight_kg: None,
            estimated: false,
        });
    }

    out
}

/// Equipment family, description and length (if it is counted in metres) of a rigging, scenery
/// or audio piece; `None` for every other kind. Pieces are generic: no make, model or weight.
fn set_piece(kind: &ObjectKind) -> Option<(EquipmentKind, String, Option<f32>)> {
    let f = fmt_num;
    Some(match kind {
        ObjectKind::Tower { height, .. } => (EquipmentKind::Rigging, tf!("Ground support tower, {h} m", h = f(*height)), None),
        ObjectKind::Hoist { .. } => (EquipmentKind::Rigging, t!("Chain hoist").to_owned(), None),
        ObjectKind::Stand { height } => (EquipmentKind::Rigging, tf!("Tripod stand with T-bar, {h} m", h = f(*height)), None),
        ObjectKind::Platform { width, depth, height, skirt, casters } => {
            let (nx, nz) = geometry::platform_modules(*width, *depth);
            let extra = match (skirt, casters) {
                (true, true) => t!(", with skirt and casters"),
                (true, false) => t!(", with skirt"),
                (false, true) => t!(", on casters"),
                (false, false) => "",
            };
            (
                EquipmentKind::Scenery,
                tf!(
                    "Platform {w} × {d} m at {h} m{extra} ({n} modules)",
                    w = f(*width),
                    d = f(*depth),
                    h = f(*height),
                    extra = extra,
                    n = nx * nz
                ),
                None,
            )
        }
        ObjectKind::Ramp { width, length, height } => {
            (EquipmentKind::Scenery, tf!("Ramp {w} × {l} m, rises {h} m", w = f(*width), l = f(*length), h = f(*height)), None)
        }
        ObjectKind::Railing { length, height } => (EquipmentKind::Scenery, tf!("Railing, {h} m high", h = f(*height)), Some(*length)),
        ObjectKind::Barrier { length } => (EquipmentKind::Scenery, t!("Crowd barrier").to_owned(), Some(*length)),
        ObjectKind::Lectern => (EquipmentKind::Scenery, t!("Lectern").to_owned(), None),
        ObjectKind::Table { width, depth, .. } => (EquipmentKind::Scenery, tf!("Table {w} × {d} m", w = f(*width), d = f(*depth)), None),
        ObjectKind::Tent { width, depth, .. } => (EquipmentKind::Scenery, tf!("Tent {w} × {d} m", w = f(*width), d = f(*depth)), None),
        ObjectKind::Drape { width, height, style, .. } => {
            (EquipmentKind::Scenery, format!("{} {} × {} m", cap(style.label()), f(*width), f(*height)), None)
        }
        ObjectKind::LineArray { boxes, .. } => (EquipmentKind::Audio, tf!("Line array, {boxes} boxes", boxes = boxes), None),
        ObjectKind::Speaker { model } => (EquipmentKind::Audio, cap(model.label()), None),
        _ => return None,
    })
}

/// `s` with its first letter in upper case.
fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|x| x.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
}

fn object_name(scene: &Scene, id: ObjectId) -> String {
    scene.get(id).map_or_else(|| format!("#{id}"), |o| o.name.clone())
}

/// Build the DMX patch sheet sorted by universe and address, with unpatched fixtures listed last.
pub fn patch_sheet(scene: &Scene) -> Vec<PatchLine> {
    let issues = dmx::find_conflicts(scene);
    let mut notes: BTreeMap<ObjectId, Vec<String>> = BTreeMap::new();
    for issue in &issues {
        match *issue {
            PatchIssue::Overlap { a, b, universe, first_channel } => {
                let name_a = object_name(scene, a);
                let name_b = object_name(scene, b);
                let ch = DmxAddress { universe, address: first_channel };
                notes.entry(a).or_default().push(tf!("Overlaps {name} at {ch}", name = name_b, ch = ch));
                notes.entry(b).or_default().push(tf!("Overlaps {name} at {ch}", name = name_a, ch = ch));
            }
            PatchIssue::OutOfUniverse { id, universe, last_channel } => {
                notes.entry(id).or_default().push(tf!(
                    "Exceeds universe {universe} (last channel {last})",
                    universe = universe,
                    last = last_channel
                ));
            }
        }
    }

    let mut rows: Vec<PatchLine> = scene
        .fixtures()
        .map(|(obj, f)| {
            let (model, mode) = match fixtures::find(&f.type_id) {
                Some(t) => {
                    let mode_name = t.mode(f.mode).map_or_else(|| tf!("Unknown mode ({mode})", mode = f.mode), |m| m.name.to_owned());
                    (t.model.to_owned(), mode_name)
                }
                None => (tf!("Unknown type ({type_id})", type_id = f.type_id), t!("Unknown").to_owned()),
            };
            let conflict = notes.get(&obj.id).map(|v| v.join("; "));
            PatchLine {
                id: obj.id,
                name: obj.name.clone(),
                model,
                mode,
                patch: f.patch,
                address: f.patch.map(|p| p.to_string()),
                footprint: dmx::footprint(f),
                conflict,
            }
        })
        .collect();
    // Haze machines take one channel and are patched on the console like any fixture.
    for o in &scene.objects {
        if let ObjectKind::HazeMachine { patch, low_fog, .. } = o.kind {
            let model = if low_fog { t!("Low fog machine (generic)") } else { t!("Haze machine (generic)") };
            rows.push(PatchLine {
                id: o.id,
                name: o.name.clone(),
                model: model.to_owned(),
                mode: t!("1 channel").to_owned(),
                patch,
                address: patch.map(|p| p.to_string()),
                footprint: Some(1),
                conflict: notes.get(&o.id).map(|v| v.join("; ")),
            });
        }
    }

    rows.sort_by(|a, b| {
        a.patch
            .is_none()
            .cmp(&b.patch.is_none())
            .then_with(|| a.patch.cmp(&b.patch))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    rows
}

/// Something a fixture can stand on or hang from.
fn is_structure(kind: &ObjectKind) -> bool {
    !matches!(
        kind,
        ObjectKind::Fixture(_)
            | ObjectKind::Camera { .. }
            | ObjectKind::Audience { .. }
            | ObjectKind::HazeVolume { .. }
            | ObjectKind::HazeMachine { .. }
            | ObjectKind::Drape { .. }
    )
}

/// Shortest Euclidean distance from `point` to the transformed unit cube `[-0.5, 0.5]^3`.
fn point_to_part_distance(point: Vec3, m: Mat4) -> f32 {
    let center = m.col(3).truncate();
    let cols = [m.col(0).truncate(), m.col(1).truncate(), m.col(2).truncate()];
    let lens = cols.map(Vec3::length);
    if lens.iter().all(|&l| l > 1e-9) {
        let axes = [cols[0] / lens[0], cols[1] / lens[1], cols[2] / lens[2]];
        let ortho = axes[0].dot(axes[1]).abs() < 1e-3 && axes[0].dot(axes[2]).abs() < 1e-3 && axes[1].dot(axes[2]).abs() < 1e-3;
        if ortho {
            let d = point - center;
            let mut dist_sq = 0.0f32;
            for i in 0..3 {
                let half = 0.5 * lens[i];
                let proj = d.dot(axes[i]);
                let excess = proj - proj.clamp(-half, half);
                dist_sq += excess * excess;
            }
            return dist_sq.sqrt();
        }
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for sx in [-0.5f32, 0.5] {
        for sy in [-0.5f32, 0.5] {
            for sz in [-0.5f32, 0.5] {
                let p = m.transform_point3(Vec3::new(sx, sy, sz));
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    (point - point.clamp(lo, hi)).length()
}

/// Production checks for a lighting designer / production manager:
/// DMX conflicts, unknown fixture types, unpatched fixtures, potentially floating fixtures,
/// universes in use, and estimated total power and current on a 230 V phase.
/// Fixtures hung on one truss (the nearest truss above them) and their weight.
pub(crate) struct TrussLoad {
    pub id: ObjectId,
    pub length: f32,
    pub count: usize,
    pub kg: f32,
    pub estimated: bool,
    /// Fixtures of unknown type, whose weight is not added.
    pub unknown: usize,
}

pub(crate) fn truss_loads(scene: &Scene) -> Vec<TrussLoad> {
    let mut loads: BTreeMap<ObjectId, (usize, f32, bool, usize)> = BTreeMap::new();
    for (obj, f) in scene.fixtures() {
        let mut up = obj.parent;
        while let Some(p) = up.and_then(|id| scene.get(id)) {
            if matches!(p.kind, ObjectKind::Truss { .. }) {
                let e = loads.entry(p.id).or_default();
                e.0 += 1;
                match fixtures::find(&f.type_id) {
                    Some(t) => {
                        e.1 += t.weight_kg;
                        e.2 |= t.data_source == DataSource::Estimated;
                    }
                    None => e.3 += 1,
                }
                break;
            }
            up = p.parent;
        }
    }
    loads
        .into_iter()
        .filter_map(|(id, (count, kg, estimated, unknown))| match scene.get(id).map(|o| &o.kind) {
            Some(ObjectKind::Truss { length, arc_radius, .. }) => {
                Some(TrussLoad { id, length: geometry::truss_length(*length, *arc_radius), count, kg, estimated, unknown })
            }
            _ => None,
        })
        .collect()
}

pub fn checks(scene: &Scene) -> Vec<Check> {
    checks_with(scene, true)
}

/// [`checks`], with or without the per-truss load lines (the dossier prints those as a table).
pub(crate) fn checks_with(scene: &Scene, with_truss_loads: bool) -> Vec<Check> {
    let mut out = Vec::new();

    // 1. DMX patch overlaps and out-of-universe errors.
    for issue in dmx::find_conflicts(scene) {
        match issue {
            PatchIssue::Overlap { a, b, universe, first_channel } => {
                let ch = DmxAddress { universe, address: first_channel };
                out.push(Check {
                    severity: Severity::Error,
                    message: tf!(
                        "DMX overlap between “{a}” and “{b}” at channel {ch}.",
                        a = object_name(scene, a),
                        b = object_name(scene, b),
                        ch = ch
                    ),
                    objects: vec![a, b],
                });
            }
            PatchIssue::OutOfUniverse { id, universe, last_channel } => {
                out.push(Check {
                    severity: Severity::Error,
                    message: tf!(
                        "Fixture “{name}” exceeds universe {universe} (reaches channel {last}).",
                        name = object_name(scene, id),
                        universe = universe,
                        last = last_channel
                    ),
                    objects: vec![id],
                });
            }
        }
    }

    // 2. Unknown fixture types (and invalid DMX modes).
    let mut unknown_count = 0usize;
    let mut total_power_w = 0.0f32;
    let mut any_estimated = false;
    let mut unpatched: Vec<(ObjectId, String)> = Vec::new();
    let mut universes: BTreeSet<u16> = dmx::scene_universes(scene);

    for (obj, f) in scene.fixtures() {
        if let Some(p) = f.patch {
            universes.insert(p.universe);
        } else {
            unpatched.push((obj.id, obj.name.clone()));
        }
        match fixtures::find(&f.type_id) {
            Some(t) => {
                total_power_w += t.power_w;
                if t.data_source == DataSource::Estimated {
                    any_estimated = true;
                }
                if t.mode(f.mode).is_none() {
                    out.push(Check {
                        severity: Severity::Error,
                        message: tf!("Fixture “{name}” has an invalid DMX mode ({mode}).", name = obj.name, mode = f.mode),
                        objects: vec![obj.id],
                    });
                }
            }
            None => {
                unknown_count += 1;
                out.push(Check {
                    severity: Severity::Error,
                    message: tf!("Fixture “{name}” uses an unknown type (“{type_id}”).", name = obj.name, type_id = f.type_id),
                    objects: vec![obj.id],
                });
            }
        }
    }

    // 3. Unpatched fixtures.
    if !unpatched.is_empty() {
        let ids: Vec<ObjectId> = unpatched.iter().map(|(id, _)| *id).collect();
        let message = if unpatched.len() == 1 {
            tf!("Fixture “{name}” is not patched.", name = unpatched[0].1)
        } else {
            let names: Vec<&str> = unpatched.iter().take(8).map(|(_, n)| n.as_str()).collect();
            let suffix = if unpatched.len() > 8 { tf!(" and {n} more", n = unpatched.len() - 8) } else { String::new() };
            tf!("{n} fixtures not patched: {names}{more}.", n = unpatched.len(), names = names.join(", "), more = suffix)
        };
        out.push(Check { severity: Severity::Aviso, message, objects: ids });
    }

    // 4. Fixtures not hung near any structure (> 0.5 m from every structure bounding box).
    let worlds = scene.world_transforms();
    let mut structure_parts: Vec<geometry::Part> = Vec::new();
    for obj in &scene.objects {
        if is_structure(&obj.kind) {
            let m = worlds.get(&obj.id).copied().unwrap_or(obj.transform).matrix();
            geometry::parts_at(scene, obj, m, &mut structure_parts);
        }
    }

    for (obj, _) in scene.fixtures() {
        let pos = worlds.get(&obj.id).copied().unwrap_or(obj.transform).position;
        let min_dist = structure_parts.iter().map(|part| point_to_part_distance(pos, part.matrix)).fold(f32::INFINITY, f32::min);
        if min_dist > FLOATING_THRESHOLD_M {
            let message = if min_dist.is_finite() {
                tf!("Fixture “{name}” is {d} m from the nearest structure (it may be floating).", name = obj.name, d = fmt_num(min_dist))
            } else {
                tf!("Fixture “{name}” has no structure nearby (it may be floating).", name = obj.name)
            };
            out.push(Check { severity: Severity::Aviso, message, objects: vec![obj.id] });
        }
    }

    // 4b. Hierarchy integrity (cycles or dangling parent links).
    for issue in scene.hierarchy_issues() {
        out.push(Check { severity: Severity::Error, message: tf!("Hierarchy error: {issue}.", issue = issue), objects: Vec::new() });
    }

    // 5. Universes in use.
    if universes.is_empty() {
        out.push(Check { severity: Severity::Info, message: t!("No DMX universes in use.").to_owned(), objects: Vec::new() });
    } else {
        let list = universes.iter().map(|u| format!("U{u}")).collect::<Vec<_>>().join(", ");
        let msg = if universes.len() == 1 {
            tf!("DMX universe in use: {list}.", list = list)
        } else {
            tf!("DMX universes in use ({n}): {list}.", n = universes.len(), list = list)
        };
        out.push(Check { severity: Severity::Info, message: msg, objects: Vec::new() });
    }

    // 5b. Other DMX equipment without a patch: it shows nothing from the console.
    let idle: Vec<&SceneObject> = scene
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjectKind::HazeMachine { patch: None, .. } | ObjectKind::LedScreen { patch: None, .. }))
        .collect();
    if !idle.is_empty() {
        let names: Vec<&str> = idle.iter().take(8).map(|o| o.name.as_str()).collect();
        let suffix = if idle.len() > 8 { tf!(" and {n} more", n = idle.len() - 8) } else { String::new() };
        out.push(Check {
            severity: Severity::Aviso,
            message: tf!(
                "LED screens or machines not patched (they do not follow the console): {names}{more}.",
                names = names.join(", "),
                more = suffix
            ),
            objects: idle.iter().map(|o| o.id).collect(),
        });
    }

    // 5c. Weight hung on each truss (fixtures whose nearest truss ancestor it is). Data only: the
    // allowed load depends on the truss model and span, which GNOM3D does not know.
    let loads = if with_truss_loads { truss_loads(scene) } else { Vec::new() };
    for TrussLoad { id, length, count, kg, estimated, unknown } in loads {
        let length = &length;
        let source = if estimated { t!("estimated weights") } else { t!("library weights") };
        let unknown = if unknown > 0 { tf!(", {n} with no known weight (not added)", n = unknown) } else { String::new() };
        out.push(Check {
            severity: Severity::Info,
            message: tf!(
                "Load hung on “{truss}” ({len} m): {count} fixture(s){unknown}, {kg} kg ({kgm} kg/m; {source}; without screens, machines, cabling or accessories). Compare it with the load table of that truss's manufacturer.",
                truss = object_name(scene, id),
                len = fmt_num(*length),
                count = count,
                unknown = unknown,
                kg = format!("{kg:.0}"),
                kgm = format!("{:.1}", kg / length),
                source = source
            ),
            objects: vec![id],
        });
    }

    // 6. Total estimated power and 230 V phase current (I = P / 230).
    let current_a = total_power_w / PHASE_VOLTAGE_V;
    let source_note = if any_estimated { t!("estimated library data") } else { t!("estimated calculation I = P/230") };
    let missing_note =
        if unknown_count > 0 { tf!(" Does not include {n} fixture(s) of unknown type.", n = unknown_count) } else { String::new() };
    out.push(Check {
        severity: Severity::Info,
        message: tf!(
            "Estimated total power: {w} W ({a} A on a 230 V phase; {source}).{missing}",
            w = format!("{total_power_w:.0}"),
            a = format!("{current_a:.1}"),
            source = source_note,
            missing = missing_note
        ),
        objects: Vec::new(),
    });

    out
}

/// Tests that check text hold this: the language is process-wide and tests run in parallel.
#[cfg(test)]
pub(crate) fn lang_lock(lang: gnom3d_i18n::Language) -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    gnom3d_i18n::use_language(lang);
    guard
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnom3d_core::{Fixture, FixtureState, SceneObject, Transform, templates};
    use gnom3d_i18n::Language;

    /// Simple well-formedness check for our generated standalone SVG:
    /// verifies `<svg ...>` root, balanced open/close tags, and no unescaped `<` inside text.
    fn assert_svg_balanced(svg: &str) {
        assert!(svg.starts_with("<svg "), "SVG must start with <svg");
        assert!(svg.contains("xmlns=\"http://www.w3.org/2000/svg\""), "SVG must declare xmlns");
        assert!(svg.trim_end().ends_with("</svg>"), "SVG must end with </svg>");

        let mut stack: Vec<String> = Vec::new();
        let bytes = svg.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'<' {
                let end = svg[i + 1..].find('>').expect("unclosed tag in SVG") + i + 1;
                let inner = svg[i + 1..end].trim();
                assert!(!inner.contains('<'), "unexpected '<' inside tag: {inner}");
                if let Some(closing) = inner.strip_prefix('/') {
                    let name = closing.trim();
                    let open = stack.pop().unwrap_or_else(|| panic!("unexpected closing tag </{name}>"));
                    assert_eq!(open, name, "mismatched tag: expected </{open}>, got </{name}>");
                } else if !inner.ends_with('/') && !inner.starts_with('?') && !inner.starts_with('!') {
                    let name = inner.split_whitespace().next().expect("empty tag name");
                    stack.push(name.to_owned());
                }
                i = end + 1;
            } else {
                i += 1;
            }
        }
        assert!(stack.is_empty(), "unclosed SVG tags: {stack:?}");
    }

    #[test]
    fn concert_totals_match_scene_and_mark_estimates() {
        let _lang = lang_lock(Language::Spanish);
        let scene = templates::concert(8);
        let equip = equipment(&scene);

        let fixture_count: usize = equip.iter().filter(|l| l.kind == EquipmentKind::Fixture).map(|l| l.count).sum();
        assert_eq!(fixture_count, scene.fixtures().count());

        let expected_power: f32 = scene.fixtures().filter_map(|(_, f)| fixtures::find(&f.type_id).map(|t| t.power_w)).sum();
        let reported_power: f32 = equip.iter().filter_map(|l| l.total_power_w).sum();
        assert!((reported_power - expected_power).abs() < 1e-3, "power {reported_power} != {expected_power}");

        let expected_weight: f32 = scene.fixtures().filter_map(|(_, f)| fixtures::find(&f.type_id).map(|t| t.weight_kg)).sum();
        let reported_weight: f32 = equip.iter().filter_map(|l| l.total_weight_kg).sum();
        assert!((reported_weight - expected_weight).abs() < 1e-3);

        for line in equip.iter().filter(|l| l.kind == EquipmentKind::Fixture) {
            assert!(line.estimated, "built-in generic types must be flagged as estimated");
        }

        // Truss total length matches sum of trusses in scene.
        let truss = equip.iter().find(|l| l.kind == EquipmentKind::Truss).expect("concert has truss");
        let expected_truss: f32 = scene
            .objects
            .iter()
            .filter_map(|o| match o.kind {
                ObjectKind::Truss { length, .. } => Some(length),
                _ => None,
            })
            .sum();
        assert!((truss.total_length_m.unwrap() - expected_truss).abs() < 1e-3);

        let md = rider_markdown("Concierto de prueba", &scene);
        assert!(md.contains("# Rider técnico — Concierto de prueba"));
        assert!(md.contains("estimad"));
        assert!(!md.contains("YYYY") && !md.contains("____"), "must not contain date placeholders");

        // Verify JSON serialisability of public report structs.
        assert!(serde_json::to_value(&equip).is_ok());
        assert!(serde_json::to_value(patch_sheet(&scene)).is_ok());
        assert!(serde_json::to_value(checks(&scene)).is_ok());
    }

    #[test]
    fn theatre_totals_structures_and_clean_checks() {
        let _lang = lang_lock(Language::Spanish);
        let scene = templates::theatre();
        let equip = equipment(&scene);

        let fixture_count: usize = equip.iter().filter(|l| l.kind == EquipmentKind::Fixture).map(|l| l.count).sum();
        assert_eq!(fixture_count, scene.fixtures().count());
        assert_eq!(fixture_count, 12);

        let expected_power: f32 = scene.fixtures().filter_map(|(_, f)| fixtures::find(&f.type_id).map(|t| t.power_w)).sum();
        let reported_power: f32 = equip.iter().filter_map(|l| l.total_power_w).sum();
        assert!((reported_power - expected_power).abs() < 1e-3);

        // Theatre has stage, 2 trusses (20 m total), 3 walls (blocks), 3 steps.
        let stage = equip.iter().find(|l| l.kind == EquipmentKind::Stage).unwrap();
        assert!(stage.model.contains("10 × 7 × 1"));
        let truss = equip.iter().find(|l| l.kind == EquipmentKind::Truss).unwrap();
        assert_eq!(truss.count, 2);
        assert!((truss.total_length_m.unwrap() - 20.0).abs() < 1e-3);
        assert_eq!(equip.iter().find(|l| l.kind == EquipmentKind::Block).unwrap().count, 3);
        assert_eq!(equip.iter().find(|l| l.kind == EquipmentKind::Steps).unwrap().count, 3);

        // Every theatre fixture is hung on FOH bar or Wash truss, and patched cleanly.
        let c = checks(&scene);
        assert!(c.iter().all(|x| x.severity == Severity::Info), "unexpected warnings/errors in theatre(): {c:?}");
        assert!(c.iter().any(|x| x.message.contains("U1")));
        let expected_amps = expected_power / 230.0;
        assert!(c.iter().any(|x| x.message.contains(&format!("{expected_amps:.1} A"))));
    }

    #[test]
    fn csv_header_and_rfc4180_quoting() {
        let _lang = lang_lock(Language::Spanish);
        let mut scene = templates::theatre();
        scene.objects.iter_mut().find(|o| o.fixture().is_some()).unwrap().name = "FOH 1, \"principal\"".to_owned();

        let csv = patch_csv(&scene);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "\u{feff}Universo;Canal;Luminaria;Modelo;Modo;Canales;Posición;Conflicto");
        assert_eq!(lines.len(), 1 + scene.fixtures().count());
        assert!(
            lines.iter().any(|l| l.contains("\"FOH 1, \"\"principal\"\"\"")),
            "name with comma and quotes must be RFC 4180 escaped:\n{csv}"
        );
    }

    #[test]
    fn overlapping_patch_and_unpatched_and_unknown_type_show_up() {
        let _lang = lang_lock(Language::Spanish);
        let mut scene = templates::concert(8);
        // Deliberately overlap two fixtures on universe 1, address 1.
        let mut fixtures_mut = scene.objects.iter_mut().filter_map(|o| match &mut o.kind {
            ObjectKind::Fixture(f) => Some(f),
            _ => None,
        });
        let first = fixtures_mut.next().unwrap();
        first.patch = Some(DmxAddress { universe: 1, address: 1 });
        let second = fixtures_mut.next().unwrap();
        second.patch = Some(DmxAddress { universe: 1, address: 5 });
        // Leave the third unpatched.
        let third = fixtures_mut.next().unwrap();
        third.patch = None;

        // Add an unknown fixture type.
        let mut unknown = SceneObject::new(
            "Desconocida 1",
            Transform::at(Vec3::new(0.0, 1.2, 0.0)),
            ObjectKind::Fixture(Fixture {
                type_id: "vendor.mystery".into(),
                mode: 0,
                patch: Some(DmxAddress { universe: 2, address: 1 }),
                state: FixtureState::default(),
            }),
        );
        unknown.id = scene.alloc_id();
        scene.objects.push(unknown);
        let mut hazer = SceneObject::new(
            "Hazer",
            Transform::default(),
            ObjectKind::HazeMachine { output: 0.0, patch: Some(DmxAddress { universe: 3, address: 7 }), low_fog: false, fill: 0.0 },
        );
        hazer.id = scene.alloc_id();
        scene.objects.push(hazer);

        let patch = patch_sheet(&scene);
        assert!(patch.iter().any(|p| p.name == "Hazer" && p.address.as_deref() == Some("3.007")), "haze machines are on the sheet");
        assert!(patch.last().unwrap().patch.is_none(), "unpatched fixtures must be listed last");
        assert!(patch.iter().any(|p| p.conflict.as_deref().is_some_and(|c| c.contains("Solape"))));

        let c = checks(&scene);
        assert!(c.iter().any(|x| x.severity == Severity::Error && x.message.contains("Solape DMX")));
        assert!(!c.iter().any(|x| x.message.contains("máquinas sin parchear")), "the hazer here is patched");
        assert!(c.iter().any(|x| x.severity == Severity::Error && x.message.contains("vendor.mystery")));
        assert!(c.iter().any(|x| x.severity == Severity::Aviso && x.message.contains("sin parchear")));
    }

    #[test]
    fn truss_loads_and_unpatched_screens_are_reported() {
        let _lang = lang_lock(Language::Spanish);
        let mut scene = templates::concert(8);
        let mut screen = SceneObject::new(
            "Pantalla",
            Transform::default(),
            ObjectKind::LedScreen { width: 4.0, height: 2.0, pixels_x: 8, pixels_y: 4, patch: None, pixels: Vec::new(), media: None },
        );
        screen.id = scene.alloc_id();
        scene.objects.push(screen);
        let c = checks(&scene);
        let load = c.iter().find(|x| x.message.starts_with("Carga colgada en")).expect("the rig truss carries fixtures");
        assert_eq!(load.severity, Severity::Info);
        assert!(load.message.contains("kg/m") && !load.message.contains(" 0 kg"), "{}", load.message);
        assert!(c.iter().any(|x| x.severity == Severity::Aviso && x.message.contains("Pantalla")));

        let hung = scene.objects.iter_mut().find(|o| o.parent.is_some() && matches!(o.kind, ObjectKind::Fixture(_))).unwrap();
        let ObjectKind::Fixture(f) = &mut hung.kind else { unreachable!() };
        f.type_id = "unknown.type".into();
        let c = checks(&scene);
        assert!(c.iter().any(|x| x.message.starts_with("Carga colgada en") && x.message.contains("1 sin peso conocido")));
    }

    #[test]
    fn floating_fixture_5m_away_is_flagged() {
        let _lang = lang_lock(Language::Spanish);
        let mut scene = templates::theatre();
        let mut floater = SceneObject::new(
            "Spot flotante",
            Transform::at(Vec3::new(0.0, 13.0, 0.0)), // > 5 m above every truss, wall and stage
            ObjectKind::Fixture(Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: Some(DmxAddress { universe: 2, address: 1 }),
                state: FixtureState::default(),
            }),
        );
        floater.id = scene.alloc_id();
        let floater_id = floater.id;
        scene.objects.push(floater);

        let c = checks(&scene);
        let flagged =
            c.iter().find(|x| x.severity == Severity::Aviso && x.objects.contains(&floater_id)).expect("floating fixture must be flagged");
        assert!(flagged.message.contains("puede estar flotando"), "unexpected message: {}", flagged.message);
    }

    #[test]
    fn svg_plot_is_valid_balanced_and_contains_every_fixture() {
        let _lang = lang_lock(Language::Spanish);
        for mut scene in [templates::concert(8), templates::theatre()] {
            // Also include a camera, an LED bar, and special XML characters in a name.
            let mut cam =
                SceneObject::new("Cámara FOH <1>", Transform::at(Vec3::new(0.0, 2.0, 3.0)), ObjectKind::Camera { fov_y_deg: 50.0 });
            cam.id = scene.alloc_id();
            scene.objects.push(cam);

            let mut bar = SceneObject::new(
                "Barra L&R",
                Transform::at(Vec3::new(0.0, 1.2, -3.5)),
                ObjectKind::Fixture(Fixture {
                    type_id: "generic.ledbar".into(),
                    mode: 0,
                    patch: Some(DmxAddress { universe: 2, address: 10 }),
                    state: FixtureState::default(),
                }),
            );
            bar.id = scene.alloc_id();
            scene.objects.push(bar);

            let mut wall = SceneObject::new(
                "Pantalla fondo",
                Transform::at(Vec3::new(0.0, 3.0, -4.0)),
                ObjectKind::LedScreen {
                    width: 6.0,
                    height: 3.0,
                    pixels_x: 16,
                    pixels_y: 9,
                    patch: Some(DmxAddress { universe: 3, address: 1 }),
                    pixels: Vec::new(),
                    media: None,
                },
            );
            wall.id = scene.alloc_id();
            scene.objects.push(wall);

            let equip = equipment(&scene);
            assert!(equip.iter().any(|l| l.kind == EquipmentKind::LedScreen && l.model.contains("16×9 px")));

            let svg = plot_svg(&scene);
            assert_svg_balanced(&svg);
            assert!(svg.contains("Planta de iluminación") && svg.contains("LEYENDA"));
            assert!(svg.contains("Cámara FOH &lt;1&gt;"), "names are escaped");
            for (_, f) in scene.fixtures() {
                let addr = f.patch.map_or_else(|| "—".to_owned(), |p| p.to_string());
                assert!(svg.contains(&format!(">{addr}</text>")), "plan is missing address {addr}");
            }
        }

        // Empty scene also produces a valid sheet.
        assert_svg_balanced(&plot_svg(&templates::empty()));
        // The front elevation puts the truss above the floor line: smaller page y is higher up.
        let scene = templates::concert(4);
        let front = plot_svg_view(&scene, PlotView::Front);
        assert_svg_balanced(&front);
        assert!(front.contains("Alzado frontal") && front.contains("ALTURAS"));
        let attr = |from: &str, name: &str| -> f32 {
            let k = from.find(name).unwrap() + name.len();
            from[k..k + from[k..].find('"').unwrap()].parse().unwrap()
        };
        let drawing = &front[front.find("<g id=\"drawing\"").unwrap()..];
        let floor_y =
            attr(&drawing[drawing.find("stroke-width=\"1.4\"").map(|i| drawing[..i].rfind("<line").unwrap()).unwrap()..], "y1=\"");
        let truss_y =
            attr(&drawing[drawing.find("stroke=\"#222\" stroke-width").map(|i| drawing[..i].rfind("<line").unwrap()).unwrap()..], "y1=\"");
        assert!(truss_y < floor_y - 50.0, "the truss is drawn metres above the floor: {truss_y} vs {floor_y}");
    }

    #[test]
    fn set_pieces_are_listed_without_weights_and_plotted() {
        let _lang = lang_lock(Language::Spanish);
        let s = templates::outdoor();
        let eq = equipment(&s);
        let line = |kind: EquipmentKind, model: &str| eq.iter().find(|l| l.kind == kind && l.model.contains(model));
        // One line per tower height: 6 roof towers of 13.5 m and 2 PA towers of 13 m.
        let towers: Vec<_> =
            eq.iter().filter(|l| l.model.starts_with("Torre ground support")).map(|l| (l.model.as_str(), l.count)).collect();
        assert_eq!(towers, [("Torre ground support de 13 m", 2), ("Torre ground support de 13.5 m", 6)]);
        assert_eq!(line(EquipmentKind::Rigging, "Motor de cadena").map(|l| l.count), Some(8));
        assert_eq!(line(EquipmentKind::Audio, "Line array de 14 cajas").map(|l| l.count), Some(2));
        assert_eq!(line(EquipmentKind::Scenery, "Valla antiavalancha").and_then(|l| l.total_length_m), Some(24.0));
        assert!(eq.iter().filter(|l| l.kind != EquipmentKind::Fixture).all(|l| l.total_weight_kg.is_none()), "no invented weights");
        for view in [PlotView::Top, PlotView::Front] {
            assert_svg_balanced(&plot_svg_view(&s, view));
        }
        // An arc truss is plotted as a polyline.
        let mut ring = Scene::default();
        let kind = ObjectKind::Truss { length: 20.0, profile: gnom3d_core::TrussProfile::Box, arc_radius: 2.0 };
        let mut o = SceneObject::new("Ring", Transform::at(glam::Vec3::Y * 6.0), kind);
        o.id = ObjectId(1);
        ring.objects.push(o);
        // A stage around it gives the sheet a realistic scale (a lone 4 m ring fills the page).
        let mut stage = SceneObject::new("Stage", Transform::default(), ObjectKind::Stage { width: 16.0, depth: 10.0, height: 1.5 });
        stage.id = ObjectId(2);
        ring.objects.push(stage);
        let svg = plot_svg(&ring);
        assert!(svg.contains("<polyline") && svg.contains("Ring · +6 m"), "a closed ring is drawn and labelled");
        assert!(equipment(&ring).iter().any(|l| l.model.contains("curvo")));
    }

    #[test]
    fn english_text_when_english_is_chosen() {
        let _lang = lang_lock(Language::English);
        let scene = templates::concert(8);
        let md = rider_markdown("Test", &scene);
        assert!(md.contains("# Technical rider — Test") && md.contains("## DMX patch sheet"), "{md}");
        assert!(patch_csv(&scene).starts_with("\u{feff}Universe,Channel,Fixture,Model,Mode,Channels,Position,Conflict\r\n"));
        assert!(checks(&scene).iter().any(|c| c.message.starts_with("Load hung on")));
        let svg = plot_svg(&scene);
        assert!(svg.contains("Lighting plan") && svg.contains("LEGEND"));
    }
}
