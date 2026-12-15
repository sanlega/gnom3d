use std::fmt::Write as _;

use glam::{Mat4, Vec2, Vec3};
use gnom3d_core::fixtures::{self, Body};
use gnom3d_core::{Fixture, ObjectId, ObjectKind, Scene, SceneObject, Transform, geometry};
use std::collections::BTreeMap;

const SVG_WIDTH: f32 = 1600.0;
const PAD_X: f32 = 64.0;
const PAD_TOP: f32 = 64.0;
const PAD_BOTTOM: f32 = 88.0;
const MAX_PLOT_HEIGHT: f32 = 2200.0;

pub(crate) fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Which plan to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotView {
    /// From above: +X right, +Z (audience) down the page.
    Top,
    /// Front elevation, seen from the audience: +X right, +Y up.
    Front,
}

impl PlotView {
    /// World point or direction on the page plane (page y grows downwards).
    fn proj(self, p: Vec3) -> Vec2 {
        match self {
            PlotView::Top => Vec2::new(p.x, p.z),
            PlotView::Front => Vec2::new(p.x, -p.y),
        }
    }

    /// Metres shown on the vertical axis for page coordinate `v`.
    fn vertical_metres(self, v: i32) -> i32 {
        match self {
            PlotView::Top => v,
            PlotView::Front => -v,
        }
    }
}

fn part_corners(m: Mat4, view: PlotView) -> [Vec2; 8] {
    let mut pts = [Vec2::ZERO; 8];
    let mut idx = 0;
    for sx in [-0.5f32, 0.5] {
        for sy in [-0.5f32, 0.5] {
            for sz in [-0.5f32, 0.5] {
                let p = m.transform_point3(Vec3::new(sx, sy, sz));
                pts[idx] = view.proj(p);
                idx += 1;
            }
        }
    }
    pts
}

fn cross2(o: Vec2, a: Vec2, b: Vec2) -> f32 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// 2D convex hull (Andrew's monotone chain) for projecting a rotated 3D box onto the XZ plane.
fn convex_hull_2d(pts: &[Vec2]) -> Vec<Vec2> {
    let mut sorted: Vec<Vec2> = pts.iter().copied().filter(|p| p.is_finite()).collect();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    let mut unique: Vec<Vec2> = Vec::with_capacity(sorted.len());
    for p in sorted {
        if unique.last().is_none_or(|&q| q.distance_squared(p) > 1e-8) {
            unique.push(p);
        }
    }
    if unique.len() <= 2 {
        return unique;
    }
    let mut lower: Vec<Vec2> = Vec::new();
    for &p in &unique {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-6 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Vec2> = Vec::new();
    for &p in unique.iter().rev() {
        while upper.len() >= 2 && cross2(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 1e-6 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn scene_bounds(scene: &Scene, worlds: &BTreeMap<ObjectId, Transform>, view: PlotView) -> (Vec2, Vec2) {
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    let mut include = |p: Vec2| {
        if p.is_finite() {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    };

    let mut parts = Vec::new();
    for obj in &scene.objects {
        let w = worlds.get(&obj.id).copied().unwrap_or(obj.transform);
        include(view.proj(w.position));
        parts.clear();
        geometry::parts_at(scene, obj, w.matrix(), &mut parts);
        for part in &parts {
            for c in part_corners(part.matrix, view) {
                include(c);
            }
        }
    }

    if !lo.is_finite() || !hi.is_finite() {
        return (Vec2::new(-5.0, -5.0), Vec2::new(5.0, 5.0));
    }

    let span = (hi - lo).max(Vec2::splat(2.0));
    let margin = (span.x.max(span.y) * 0.1).clamp(1.5, 4.0);
    let min_x = (lo.x - margin).floor();
    let max_x = (hi.x + margin).ceil();
    let min_z = (lo.y - margin).floor();
    let max_z = (hi.y + margin).ceil();
    (Vec2::new(min_x, min_z), Vec2::new(max_x.max(min_x + 2.0), max_z.max(min_z + 2.0)))
}

fn fixture_heading(obj: &SceneObject, f: &Fixture, world: Transform, view: PlotView) -> Vec2 {
    let wm = world.matrix();
    if let Some(beam) = geometry::fixture_beam_at(obj, wm) {
        let h = view.proj(beam.direction);
        if h.length_squared() > 0.0025 {
            return h.normalize();
        }
    }
    let m = wm * Mat4::from_rotation_y(f.state.pan_deg.to_radians());
    let h = view.proj(m.transform_vector3(Vec3::Z));
    if h.length_squared() > 0.0025 { h.normalize() } else { Vec2::new(0.0, 1.0) }
}

fn camera_heading(world: Transform, view: PlotView) -> Vec2 {
    let h = view.proj(world.rotation() * (-Vec3::Z));
    if h.length_squared() > 0.0025 { h.normalize() } else { Vec2::new(0.0, -1.0) }
}

fn choose_scale_bar_metres(px_per_m: f32) -> f32 {
    let candidates = [0.5f32, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
    let target_px = 180.0;
    let mut best = candidates[0];
    let mut best_err = f32::INFINITY;
    for c in candidates {
        let px = c * px_per_m;
        let err = (px - target_px).abs();
        if err < best_err {
            best_err = err;
            best = c;
        }
    }
    best
}

/// Generate a standalone black-on-white top-view lighting plot in SVG (`1600` px wide).
///
/// Coordinate convention: `+X` to the right, `+Z` down the page (downstage / audience).
pub fn plot_svg(scene: &Scene) -> String {
    plot_svg_view(scene, PlotView::Top)
}

/// The lighting plot from above (`Top`) or as a front elevation seen from the audience (`Front`).
pub fn plot_svg_view(scene: &Scene, view: PlotView) -> String {
    let worlds = scene.world_transforms();
    let (min_w, max_w) = scene_bounds(scene, &worlds, view);
    let (title, axes) = match view {
        PlotView::Top => ("Planta de iluminación (vista superior)", "Fondo (-Z) ↑ · Público (+Z) ↓ · Cuadrícula: 1 m"),
        PlotView::Front => ("Alzado frontal (visto desde el público)", "Altura (+Y) ↑ · Cuadrícula: 1 m"),
    };
    let world_w = (max_w.x - min_w.x).max(2.0);
    let world_h = (max_w.y - min_w.y).max(2.0);

    let avail_w = SVG_WIDTH - 2.0 * PAD_X;
    let px_per_m = (avail_w / world_w).min(MAX_PLOT_HEIGHT / world_h);
    let plot_w = world_w * px_per_m;
    let plot_h = world_h * px_per_m;
    let origin_x = PAD_X + (avail_w - plot_w) * 0.5;
    let origin_y = PAD_TOP;
    let svg_height = (PAD_TOP + plot_h + PAD_BOTTOM).ceil();

    let to_svg = |p: Vec2| -> Vec2 { Vec2::new(origin_x + (p.x - min_w.x) * px_per_m, origin_y + (p.y - min_w.y) * px_per_m) };

    let mut out = String::with_capacity(8192);
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{SVG_WIDTH:.0}\" height=\"{svg_height:.0}\" viewBox=\"0 0 {SVG_WIDTH:.0} {svg_height:.0}\">"
    );
    let _ = writeln!(out, "  <style>");
    let _ = writeln!(
        out,
        "    text {{ font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Helvetica, Arial, sans-serif; fill: #000000; }}"
    );
    let _ = writeln!(out, "    .halo {{ paint-order: stroke; stroke: #ffffff; stroke-width: 3px; stroke-linejoin: round; }}");
    let _ = writeln!(out, "  </style>");
    let _ = writeln!(out, "  <rect x=\"0\" y=\"0\" width=\"{SVG_WIDTH:.0}\" height=\"{svg_height:.0}\" fill=\"#ffffff\"/>");

    // Header text.
    let _ = writeln!(out, "  <text x=\"{origin_x:.1}\" y=\"38\" font-size=\"18\" font-weight=\"600\">{title}</text>");
    let right_x = origin_x + plot_w;
    let _ = writeln!(out, "  <text x=\"{right_x:.1}\" y=\"38\" font-size=\"13\" text-anchor=\"end\">{axes}</text>");

    // 1 m metric grid.
    let _ = writeln!(out, "  <g id=\"grid\">");
    let x_start = min_w.x.ceil() as i32;
    let x_end = max_w.x.floor() as i32;
    for x in x_start..=x_end {
        let sx = origin_x + (x as f32 - min_w.x) * px_per_m;
        let major = x % 5 == 0;
        let (stroke, width) = if major { ("#b8b8b8", "1.0") } else { ("#e2e2e2", "0.75") };
        let _ = writeln!(
            out,
            "    <line x1=\"{sx:.1}\" y1=\"{origin_y:.1}\" x2=\"{sx:.1}\" y2=\"{:.1}\" stroke=\"{stroke}\" stroke-width=\"{width}\"/>",
            origin_y + plot_h
        );
        if major {
            let _ =
                writeln!(out, "    <text x=\"{sx:.1}\" y=\"{:.1}\" font-size=\"10\" text-anchor=\"middle\">{x} m</text>", origin_y - 6.0);
        }
    }
    let z_start = min_w.y.ceil() as i32;
    let z_end = max_w.y.floor() as i32;
    for z in z_start..=z_end {
        let sy = origin_y + (z as f32 - min_w.y) * px_per_m;
        let major = z % 5 == 0;
        let (stroke, width) = if major { ("#b8b8b8", "1.0") } else { ("#e2e2e2", "0.75") };
        let _ = writeln!(
            out,
            "    <line x1=\"{origin_x:.1}\" y1=\"{sy:.1}\" x2=\"{right_x:.1}\" y2=\"{sy:.1}\" stroke=\"{stroke}\" stroke-width=\"{width}\"/>"
        );
        if major {
            let _ = writeln!(
                out,
                "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"10\" text-anchor=\"end\">{} m</text>",
                origin_x - 8.0,
                sy + 3.5,
                view.vertical_metres(z)
            );
        }
    }
    let _ = writeln!(
        out,
        "    <rect x=\"{origin_x:.1}\" y=\"{origin_y:.1}\" width=\"{plot_w:.1}\" height=\"{plot_h:.1}\" fill=\"none\" stroke=\"#000000\" stroke-width=\"1.2\"/>"
    );
    let _ = writeln!(out, "  </g>");

    // Layer 1: Stages, steps, blocks (walls), models as outlined floor-projected polygons.
    let _ = writeln!(out, "  <g id=\"structures\">");
    let mut parts = Vec::new();
    for obj in &scene.objects {
        let (stroke_width, dash) = match &obj.kind {
            ObjectKind::Stage { .. } => (2.2f32, ""),
            ObjectKind::LedScreen { .. } => (2.0, ""),
            ObjectKind::Block { .. } | ObjectKind::TrussCorner => (1.6, ""),
            ObjectKind::Steps { .. } => (1.0, ""),
            ObjectKind::Model { .. } => (1.2, " stroke-dasharray=\"6,4\""),
            ObjectKind::HazeMachine { .. } => (1.2, ""),
            ObjectKind::Truss { .. }
            | ObjectKind::Fixture(_)
            | ObjectKind::Camera { .. }
            | ObjectKind::Audience { .. }
            | ObjectKind::HazeVolume { .. } => continue,
        };
        let wm = worlds.get(&obj.id).copied().unwrap_or(obj.transform).matrix();
        parts.clear();
        geometry::parts_at(scene, obj, wm, &mut parts);
        for part in &parts {
            let hull = convex_hull_2d(&part_corners(part.matrix, view));
            if hull.len() < 3 {
                continue;
            }
            let points = hull
                .iter()
                .map(|&p| {
                    let s = to_svg(p);
                    format!("{:.1},{:.1}", s.x, s.y)
                })
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(
                out,
                "    <polygon points=\"{points}\" fill=\"none\" stroke=\"#000000\" stroke-width=\"{stroke_width:.1}\"{dash}/>"
            );
        }
        if let ObjectKind::Stage { depth, .. } = obj.kind {
            let p = wm.transform_point3(Vec3::new(0.0, 0.0, depth * 0.5));
            let c = to_svg(view.proj(p));
            let label = escape_xml(&obj.name);
            let _ = writeln!(
                out,
                "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"12\" font-weight=\"600\" text-anchor=\"middle\" class=\"halo\">{label}</text>",
                c.x,
                c.y - 8.0
            );
        }
    }
    let _ = writeln!(out, "  </g>");

    // Layer 2: Trusses as thick lines.
    let _ = writeln!(out, "  <g id=\"trusses\">");
    for obj in &scene.objects {
        let ObjectKind::Truss { length } = obj.kind else { continue };
        let m = worlds.get(&obj.id).copied().unwrap_or(obj.transform).matrix();
        let p0 = m.transform_point3(Vec3::new(-length * 0.5, 0.0, 0.0));
        let p1 = m.transform_point3(Vec3::new(length * 0.5, 0.0, 0.0));
        let s0 = to_svg(view.proj(p0));
        let s1 = to_svg(view.proj(p1));
        if s0.distance_squared(s1) < 4.0 {
            // A truss seen end-on (vertical from above, running away from the audience in front).
            let _ =
                writeln!(out, "    <rect x=\"{:.1}\" y=\"{:.1}\" width=\"10\" height=\"10\" fill=\"#000000\"/>", s0.x - 5.0, s0.y - 5.0);
        } else {
            let _ = writeln!(
                out,
                "    <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#000000\" stroke-width=\"5.5\" stroke-linecap=\"butt\"/>",
                s0.x, s0.y, s1.x, s1.y
            );
        }
        let label = escape_xml(&obj.name);
        let left = if s0.x <= s1.x { s0 } else { s1 };
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" font-weight=\"600\" class=\"halo\">{label}</text>",
            left.x + 4.0,
            left.y - 8.0
        );
    }
    let _ = writeln!(out, "  </g>");

    // Layer 3: Fixtures as small circles or rectangles oriented by pan/rotation, labelled with name + DMX address.
    let _ = writeln!(out, "  <g id=\"fixtures\">");
    for (obj, f) in scene.fixtures() {
        let w = worlds.get(&obj.id).copied().unwrap_or(obj.transform);
        let c = to_svg(view.proj(w.position));
        let dir = fixture_heading(obj, f, w, view);
        let body = fixtures::find(&f.type_id).map(|t| t.body);

        match body {
            Some(Body::Bar { length, width, .. }) => {
                let m = w.matrix();
                let hx = m.transform_vector3(Vec3::X * (length * 0.5));
                let hz = m.transform_vector3(Vec3::Z * (width * 0.5));
                let ax = view.proj(hx) * px_per_m;
                let az = view.proj(hz) * px_per_m;
                let ax = if ax.length() < 12.0 {
                    let u = if ax.length() > 1e-4 { ax.normalize() } else { Vec2::new(1.0, 0.0) };
                    u * 12.0
                } else {
                    ax
                };
                let az = if az.length() < 4.5 {
                    let u = if az.length() > 1e-4 { az.normalize() } else { Vec2::new(-ax.y, ax.x).normalize() };
                    u * 4.5
                } else {
                    az
                };
                let corners = [c - ax - az, c + ax - az, c + ax + az, c - ax + az];
                let pts = corners.iter().map(|p| format!("{:.1},{:.1}", p.x, p.y)).collect::<Vec<_>>().join(" ");
                let _ = writeln!(out, "    <polygon points=\"{pts}\" fill=\"#ffffff\" stroke=\"#000000\" stroke-width=\"1.6\"/>");
                let tip = c + dir * (az.length() + 8.0);
                let _ = writeln!(
                    out,
                    "    <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#000000\" stroke-width=\"1.6\"/>",
                    c.x, c.y, tip.x, tip.y
                );
            }
            Some(Body::MovingHead { .. }) => {
                let r = 10.0f32;
                let tip = c + dir * (r + 8.0);
                let perp = Vec2::new(-dir.y, dir.x);
                let base_l = c + dir * (r - 1.0) + perp * 4.0;
                let base_r = c + dir * (r - 1.0) - perp * 4.0;
                let _ = writeln!(
                    out,
                    "    <circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{r:.1}\" fill=\"#ffffff\" stroke=\"#000000\" stroke-width=\"1.8\"/>",
                    c.x, c.y
                );
                let _ = writeln!(
                    out,
                    "    <polygon points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"#000000\"/>",
                    tip.x, tip.y, base_l.x, base_l.y, base_r.x, base_r.y
                );
            }
            _ => {
                let r = 8.0f32;
                let tip = c + dir * (r + 7.0);
                let _ = writeln!(
                    out,
                    "    <circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{r:.1}\" fill=\"#ffffff\" stroke=\"#000000\" stroke-width=\"1.5\"/>",
                    c.x, c.y
                );
                let _ = writeln!(
                    out,
                    "    <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#000000\" stroke-width=\"1.6\"/>",
                    c.x, c.y, tip.x, tip.y
                );
            }
        }

        let name = escape_xml(&obj.name);
        let addr = f.patch.map_or_else(|| "Sin patch".to_owned(), |p| p.to_string());
        let addr = escape_xml(&addr);
        // Labels go on the side the beam does not point to; in the elevation a hung fixture sits
        // under its truss, so its labels go below, past the beam marker.
        let (name_y, addr_y) = match (dir.y > 0.35, view) {
            (true, PlotView::Front) => (c.y + 36.0, c.y + 47.0),
            (true, PlotView::Top) => (c.y - 25.0, c.y - 14.0),
            (false, _) => (c.y + 22.0, c.y + 33.0),
        };
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{name_y:.1}\" font-size=\"10\" font-weight=\"600\" text-anchor=\"middle\" class=\"halo\">{name}</text>",
            c.x
        );
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{addr_y:.1}\" font-size=\"9\" text-anchor=\"middle\" class=\"halo\">{addr}</text>",
            c.x
        );
    }
    let _ = writeln!(out, "  </g>");

    // Layer 4: Cameras as small oriented triangles.
    let _ = writeln!(out, "  <g id=\"cameras\">");
    for obj in &scene.objects {
        if !matches!(obj.kind, ObjectKind::Camera { .. }) {
            continue;
        }
        let w = worlds.get(&obj.id).copied().unwrap_or(obj.transform);
        let c = to_svg(view.proj(w.position));
        let dir = camera_heading(w, view);
        let perp = Vec2::new(-dir.y, dir.x);
        let tip = c + dir * 13.0;
        let back_l = c - dir * 8.0 + perp * 8.0;
        let back_r = c - dir * 8.0 - perp * 8.0;
        let _ = writeln!(
            out,
            "    <polygon points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"#ffffff\" stroke=\"#000000\" stroke-width=\"1.6\"/>",
            tip.x, tip.y, back_l.x, back_l.y, back_r.x, back_r.y
        );
        let label = escape_xml(&obj.name);
        let _ = writeln!(
            out,
            "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"10\" text-anchor=\"middle\" class=\"halo\">{label}</text>",
            c.x,
            c.y + 22.0
        );
    }
    let _ = writeln!(out, "  </g>");

    // Scale bar and compact legend in the bottom margin.
    let bar_m = choose_scale_bar_metres(px_per_m);
    let bar_px = bar_m * px_per_m;
    let bar_y = origin_y + plot_h + 36.0;
    let _ = writeln!(out, "  <g id=\"scale-bar\">");
    let _ = writeln!(
        out,
        "    <rect x=\"{origin_x:.1}\" y=\"{bar_y:.1}\" width=\"{:.1}\" height=\"7\" fill=\"#000000\" stroke=\"#000000\" stroke-width=\"1\"/>",
        bar_px * 0.5
    );
    let _ = writeln!(
        out,
        "    <rect x=\"{:.1}\" y=\"{bar_y:.1}\" width=\"{:.1}\" height=\"7\" fill=\"#ffffff\" stroke=\"#000000\" stroke-width=\"1\"/>",
        origin_x + bar_px * 0.5,
        bar_px * 0.5
    );
    let _ = writeln!(out, "    <text x=\"{origin_x:.1}\" y=\"{:.1}\" font-size=\"11\">0</text>", bar_y + 22.0);
    let _ = writeln!(
        out,
        "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" text-anchor=\"middle\">{} m</text>",
        origin_x + bar_px * 0.5,
        bar_y + 22.0,
        crate::fmt_num(bar_m * 0.5)
    );
    let _ = writeln!(
        out,
        "    <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" text-anchor=\"end\">{} m</text>",
        origin_x + bar_px,
        bar_y + 22.0,
        crate::fmt_num(bar_m)
    );
    let _ = writeln!(
        out,
        "    <text x=\"{right_x:.1}\" y=\"{:.1}\" font-size=\"11\" text-anchor=\"end\">Escala: 1 m = {:.1} px · Contornos: escenario/muros · Línea gruesa: truss · Círculo: luminaria · Triángulo: cámara</text>",
        bar_y + 12.0,
        px_per_m
    );
    let _ = writeln!(out, "  </g>");

    let _ = writeln!(out, "</svg>");
    out
}
