//! Print-ready drawings: the lighting plan and the front elevation as one A3 landscape sheet each,
//! at a standard architectural scale, with a legend of fixture symbols and a title block.
//! Units are PDF points (1/72 in), so the same SVG goes into the PDF unchanged.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use glam::{Mat4, Vec2, Vec3};
use gnom3d_core::fixtures::{self, Body, Category};
use gnom3d_core::{Fixture, ObjectId, ObjectKind, Scene, SceneObject, Transform, geometry};
use gnom3d_i18n::{t, tf};

use crate::DocInfo;

/// A3 landscape in points.
pub(crate) const A3_W: f32 = 1190.55;
pub(crate) const A3_H: f32 = 841.89;
const MARGIN: f32 = 22.0;
const PANEL_W: f32 = 238.0;
/// Points per metre at 1:1.
const PT_PER_M: f32 = 72.0 / 0.0254;
const SCALES: [f32; 15] = [20.0, 25.0, 50.0, 75.0, 100.0, 125.0, 150.0, 200.0, 250.0, 300.0, 400.0, 500.0, 750.0, 1000.0, 2000.0];
pub(crate) const FONT: &str = "Arial, Helvetica, 'Liberation Sans', 'DejaVu Sans', sans-serif";

pub(crate) fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Rough advance width of `s` in a sans-serif face (no font metrics at layout time).
pub(crate) fn text_w(s: &str, size: f32, bold: bool) -> f32 {
    s.chars().count() as f32 * size * if bold { 0.6 } else { 0.55 }
}

/// Splits `s` into lines no wider than `width` (whole words; long words are cut).
pub(crate) fn wrap(s: &str, size: f32, bold: bool, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if text_w(&candidate, size, bold) <= width || line.is_empty() {
            line = candidate;
        } else {
            lines.push(std::mem::replace(&mut line, word.to_owned()));
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Cuts `s` with an ellipsis so it fits `width`.
/// "Halo 7" -> "Halo": the name without its trailing number, or "" when it has none.
pub(crate) fn series(name: &str) -> String {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if base.len() == name.len() { String::new() } else { base.trim_end().to_owned() }
}

pub(crate) fn fit(s: &str, size: f32, bold: bool, width: f32) -> String {
    if text_w(s, size, bold) <= width {
        return s.to_owned();
    }
    let max = ((width / (size * if bold { 0.6 } else { 0.55 })) as usize).saturating_sub(1);
    format!("{}…", s.chars().take(max).collect::<String>())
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

    pub(crate) fn title(self) -> &'static str {
        match self {
            PlotView::Top => t!("Lighting plan"),
            PlotView::Front => t!("Front elevation"),
        }
    }
}

fn part_corners(m: Mat4, view: PlotView) -> [Vec2; 8] {
    let mut pts = [Vec2::ZERO; 8];
    let mut idx = 0;
    for sx in [-0.5f32, 0.5] {
        for sy in [-0.5f32, 0.5] {
            for sz in [-0.5f32, 0.5] {
                pts[idx] = view.proj(m.transform_point3(Vec3::new(sx, sy, sz)));
                idx += 1;
            }
        }
    }
    pts
}

fn cross2(o: Vec2, a: Vec2, b: Vec2) -> f32 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// 2D convex hull (Andrew's monotone chain) of a projected box.
fn convex_hull_2d(pts: &[Vec2]) -> Vec<Vec2> {
    let mut sorted: Vec<Vec2> = pts.iter().copied().filter(|p| p.is_finite()).collect();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    sorted.dedup_by(|a, b| a.distance_squared(*b) <= 1e-8);
    if sorted.len() <= 2 {
        return sorted;
    }
    let mut lower: Vec<Vec2> = Vec::new();
    for &p in &sorted {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-6 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Vec2> = Vec::new();
    for &p in sorted.iter().rev() {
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

/// Objects that define what the sheet is about: the rig and the stage, not the venue around it.
fn in_focus(kind: &ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Fixture(_)
            | ObjectKind::Truss { .. }
            | ObjectKind::TrussCorner
            | ObjectKind::Stage { .. }
            | ObjectKind::LedScreen { .. }
            | ObjectKind::HazeMachine { .. }
    )
}

fn focus_bounds(scene: &Scene, worlds: &BTreeMap<ObjectId, Transform>, view: PlotView) -> (Vec2, Vec2) {
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    let mut parts = Vec::new();
    for pass_all in [false, true] {
        for obj in scene.objects.iter().filter(|o| pass_all || in_focus(&o.kind)) {
            if matches!(obj.kind, ObjectKind::Audience { .. } | ObjectKind::HazeVolume { .. }) {
                continue;
            }
            let w = worlds.get(&obj.id).copied().unwrap_or(obj.transform);
            parts.clear();
            geometry::parts_at(scene, obj, w.matrix(), &mut parts);
            let pts = parts.iter().flat_map(|p| part_corners(p.matrix, view)).chain([view.proj(w.position)]);
            for p in pts.filter(|p| p.is_finite()) {
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        if lo.is_finite() {
            break; // a scene without rig or stage falls back to everything
        }
    }
    if !lo.is_finite() {
        return (Vec2::splat(-5.0), Vec2::splat(5.0));
    }
    if view == PlotView::Front {
        hi.y = hi.y.max(0.5); // always show the floor line
    }
    (lo - Vec2::splat(1.0), hi + Vec2::splat(1.0))
}

fn fixture_heading(obj: &SceneObject, f: &Fixture, world: Transform, view: PlotView) -> Vec2 {
    let wm = world.matrix();
    if let Some(beam) = geometry::fixture_beam_at(obj, wm) {
        let h = view.proj(beam.direction);
        if h.length_squared() > 0.0025 {
            return h.normalize();
        }
    }
    let h = view.proj((wm * Mat4::from_rotation_y(f.state.pan_deg.to_radians())).transform_vector3(Vec3::Z));
    if h.length_squared() > 0.0025 { h.normalize() } else { Vec2::Y }
}

/// Spreadsheet-style letter code: A..Z, AA, AB…
pub(crate) fn type_letter(i: usize) -> String {
    let mut n = i + 1;
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    s.iter().rev().collect()
}

/// Colour of the type with legend index `i` and the text colour readable on it. Print-safe hues that
/// stay apart from each other; past 12 types they repeat and only the letter tells them apart.
pub(crate) fn type_color(i: usize) -> (&'static str, &'static str) {
    const PALETTE: [(&str, &str); 12] = [
        ("#2b6cb0", "#fff"),
        ("#e03131", "#fff"),
        ("#2f9e44", "#fff"),
        ("#f08c00", "#000"),
        ("#7048e8", "#fff"),
        ("#0c8599", "#fff"),
        ("#d6336c", "#fff"),
        ("#fcc419", "#000"),
        ("#8d5b3a", "#fff"),
        ("#74c0fc", "#000"),
        ("#a9e34b", "#000"),
        ("#868e96", "#fff"),
    ];
    PALETTE[i % PALETTE.len()]
}

/// Fixture types in the scene, most used first, with their legend letter.
pub(crate) fn fixture_types(scene: &Scene) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, f) in scene.fixtures() {
        *counts.entry(&f.type_id).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = counts.into_iter().map(|(k, n)| (k.to_owned(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

/// Symbol of a fixture category, centred on (0, 0), `r` its radius.
fn symbol(out: &mut String, category: Option<Category>, body: Option<Body>, r: f32, fill: &str) {
    match (category, body) {
        (Some(Category::Par), _) | (None, Some(Body::Can { .. })) => {
            let _ = write!(
                out,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\" fill=\"{fill}\" stroke=\"#000\" stroke-width=\"0.9\"/>",
                -r * 0.75,
                -r * 1.05,
                r * 1.5,
                r * 2.1,
                r * 0.35
            );
        }
        (Some(Category::LedBar), _) | (None, Some(Body::Bar { .. })) => {
            let _ = write!(
                out,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"{fill}\" stroke=\"#000\" stroke-width=\"0.9\"/>",
                -r * 1.6,
                -r * 0.6,
                r * 3.2,
                r * 1.2
            );
        }
        (Some(Category::MovingWash), _) => {
            let _ = write!(out, "<circle r=\"{r:.2}\" fill=\"{fill}\" stroke=\"#000\" stroke-width=\"0.9\"/>");
        }
        (Some(Category::MovingBeam), _) => {
            let _ = write!(out, "<circle r=\"{r:.2}\" fill=\"{fill}\" stroke=\"#000\" stroke-width=\"1.8\"/>");
        }
        _ => {
            let _ = write!(
                out,
                "<circle r=\"{r:.2}\" fill=\"{fill}\" stroke=\"#000\" stroke-width=\"0.9\"/><circle r=\"{:.2}\" fill=\"none\" stroke=\"#000\" stroke-width=\"0.5\"/>",
                r * 0.72
            );
        }
    }
}

/// Greedy label placement: a box is accepted only where it overlaps nothing placed before.
struct Placer {
    taken: Vec<[f32; 4]>,
    area: [f32; 4],
}

impl Placer {
    fn free(&self, b: [f32; 4]) -> bool {
        b[0] >= self.area[0]
            && b[1] >= self.area[1]
            && b[2] <= self.area[2]
            && b[3] <= self.area[3]
            && !self.taken.iter().any(|t| b[0] < t[2] && b[2] > t[0] && b[1] < t[3] && b[3] > t[1])
    }

    /// First free spot among `candidates` (text anchor centre points), for a `w` × `h` label.
    fn place(&mut self, candidates: &[Vec2], w: f32, h: f32) -> Option<Vec2> {
        let found = candidates.iter().copied().find(|c| self.free([c.x - w / 2.0, c.y - h / 2.0, c.x + w / 2.0, c.y + h / 2.0]))?;
        self.taken.push([found.x - w / 2.0, found.y - h / 2.0, found.x + w / 2.0, found.y + h / 2.0]);
        Some(found)
    }
}

/// Centred text with a white halo so it stays readable over lines.
fn label(out: &mut String, at: Vec2, h: f32, size: f32, bold: bool, text: &str) {
    let _ = writeln!(
        out,
        "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"{size}\" text-anchor=\"middle\"{} stroke=\"#fff\" stroke-width=\"2\" stroke-linejoin=\"round\" paint-order=\"stroke\">{}</text>",
        at.x,
        at.y + h * 0.35,
        if bold { " font-weight=\"bold\"" } else { "" },
        escape_xml(text)
    );
}

/// The standalone A3 sheet (`plot_svg_view` with an untitled show).
pub fn plot_svg(scene: &Scene) -> String {
    plot_svg_view(scene, PlotView::Top)
}

/// The plan (`Top`) or the front elevation (`Front`) as an A3 sheet without a show name.
pub fn plot_svg_view(scene: &Scene, view: PlotView) -> String {
    drawing_svg(&DocInfo::untitled(), scene, view)
}

/// One A3 landscape drawing sheet (SVG in points): the plan or the front elevation at a standard
/// scale, with fixture symbols, DMX addresses (plan), heights (elevation), legend and title block.
pub fn drawing_svg(info: &DocInfo, scene: &Scene, view: PlotView) -> String {
    let worlds = scene.world_transforms();
    let world_of = |o: &SceneObject| worlds.get(&o.id).copied().unwrap_or(o.transform);
    let types = fixture_types(scene);
    let index_of: BTreeMap<&str, usize> = types.iter().enumerate().map(|(i, (t, _))| (t.as_str(), i)).collect();

    // Drawing area (left of the panel) and scale.
    let area = [MARGIN + 34.0, MARGIN + 26.0, A3_W - MARGIN - PANEL_W - 12.0, A3_H - MARGIN - 14.0];
    let (lo, hi) = focus_bounds(scene, &worlds, view);
    let span = hi - lo;
    let (aw, ah) = (area[2] - area[0], area[3] - area[1]);
    let scale = SCALES.iter().copied().find(|s| span.x * PT_PER_M / s <= aw && span.y * PT_PER_M / s <= ah).unwrap_or(5000.0);
    let ppm = PT_PER_M / scale;
    let mid = (lo + hi) * 0.5;
    let centre = Vec2::new((area[0] + area[2]) * 0.5, (area[1] + area[3]) * 0.5);
    let to_page = |p: Vec2| centre + (p - mid) * ppm;
    let to_world = |x: f32, y: f32| mid + (Vec2::new(x, y) - centre) / ppm;
    let (wlo, whi) = (to_world(area[0], area[1]), to_world(area[2], area[3]));

    let mut out = String::with_capacity(64 * 1024);
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{A3_W}\" height=\"{A3_H}\" viewBox=\"0 0 {A3_W} {A3_H}\" font-family=\"{FONT}\">"
    );
    let _ = writeln!(out, "<rect width=\"{A3_W}\" height=\"{A3_H}\" fill=\"#ffffff\"/>");
    let _ = writeln!(
        out,
        "<defs><clipPath id=\"area\"><rect x=\"{}\" y=\"{}\" width=\"{aw}\" height=\"{ah}\"/></clipPath>\
<pattern id=\"hatch\" width=\"4\" height=\"4\" patternUnits=\"userSpaceOnUse\" patternTransform=\"rotate(45)\"><line x1=\"0\" y1=\"0\" x2=\"0\" y2=\"4\" stroke=\"#9a9a9a\" stroke-width=\"0.6\"/></pattern></defs>",
        area[0], area[1]
    );

    // Grid: 1 m when it is at least 6 pt apart, otherwise 5 m; axis figures every 5 m.
    let step = if ppm >= 6.0 { 1 } else { 5 };
    let _ = writeln!(out, "<g id=\"grid\" clip-path=\"url(#area)\">");
    for x in (wlo.x.ceil() as i32..=whi.x.floor() as i32).filter(|x| x % step == 0) {
        let sx = to_page(Vec2::new(x as f32, 0.0)).x;
        let c = if x % 5 == 0 { "#c8c8c8" } else { "#ececec" };
        let _ = writeln!(
            out,
            "<line x1=\"{sx:.2}\" y1=\"{}\" x2=\"{sx:.2}\" y2=\"{}\" stroke=\"{c}\" stroke-width=\"0.4\"/>",
            area[1], area[3]
        );
    }
    for y in (wlo.y.ceil() as i32..=whi.y.floor() as i32).filter(|y| y % step == 0) {
        let sy = to_page(Vec2::new(0.0, y as f32)).y;
        let c = if y % 5 == 0 { "#c8c8c8" } else { "#ececec" };
        let _ = writeln!(
            out,
            "<line x1=\"{}\" y1=\"{sy:.2}\" x2=\"{}\" y2=\"{sy:.2}\" stroke=\"{c}\" stroke-width=\"0.4\"/>",
            area[0], area[2]
        );
    }
    let _ = writeln!(out, "</g>");
    let _ = writeln!(out, "<g id=\"axes\" font-size=\"6.5\" fill=\"#555\">");
    for x in (wlo.x.ceil() as i32..=whi.x.floor() as i32).filter(|x| x % 5 == 0) {
        let sx = to_page(Vec2::new(x as f32, 0.0)).x;
        let _ = writeln!(out, "<text x=\"{sx:.2}\" y=\"{}\" text-anchor=\"middle\">{x}</text>", area[1] - 4.0);
    }
    for y in (wlo.y.ceil() as i32..=whi.y.floor() as i32).filter(|y| y % 5 == 0) {
        let sy = to_page(Vec2::new(0.0, y as f32)).y;
        let v = if view == PlotView::Front { -y } else { y };
        let _ = writeln!(out, "<text x=\"{}\" y=\"{:.2}\" text-anchor=\"end\">{v}</text>", area[0] - 4.0, sy + 2.2);
    }
    let _ = writeln!(out, "<text x=\"{}\" y=\"{}\" text-anchor=\"end\">m</text>", area[0] - 4.0, area[1] - 4.0);
    let _ = writeln!(out, "</g>");
    let _ = writeln!(
        out,
        "<rect x=\"{}\" y=\"{}\" width=\"{aw}\" height=\"{ah}\" fill=\"none\" stroke=\"#000\" stroke-width=\"0.8\"/>",
        area[0], area[1]
    );

    let mut placer = Placer { taken: Vec::new(), area };
    let _ = writeln!(out, "<g id=\"drawing\" clip-path=\"url(#area)\">");

    // Centre line.
    let cl = to_page(Vec2::ZERO).x;
    if cl > area[0] && cl < area[2] {
        let _ = writeln!(
            out,
            "<line x1=\"{cl:.2}\" y1=\"{}\" x2=\"{cl:.2}\" y2=\"{}\" stroke=\"#666\" stroke-width=\"0.5\" stroke-dasharray=\"10 3 2 3\"/>",
            area[1], area[3]
        );
        let _ = writeln!(out, "<text x=\"{:.2}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\">CL</text>", cl + 3.0, area[1] + 9.0);
        placer.taken.push([cl, area[1], cl + 14.0, area[1] + 11.0]);
    }
    if view == PlotView::Front {
        let fy = to_page(Vec2::ZERO).y;
        let _ = writeln!(
            out,
            "<line x1=\"{}\" y1=\"{fy:.2}\" x2=\"{}\" y2=\"{fy:.2}\" stroke=\"#000\" stroke-width=\"1.4\"/>",
            area[0], area[2]
        );
    }

    // Draw order: venue context, decks, screens, trusses, then fixtures on top; in the elevation
    // nearer objects (larger z) go last so they cover what is behind.
    let mut order: Vec<&SceneObject> = scene.objects.iter().filter(|o| o.visible).collect();
    let rank = |o: &SceneObject| match o.kind {
        ObjectKind::Block { .. }
        | ObjectKind::Steps { .. }
        | ObjectKind::Model { .. }
        | ObjectKind::Splat { .. }
        | ObjectKind::Column { .. }
        | ObjectKind::Ramp { .. }
        | ObjectKind::Tent { .. } => 0,
        ObjectKind::Stage { .. } | ObjectKind::Platform { .. } => 1,
        ObjectKind::LedScreen { .. }
        | ObjectKind::HazeMachine { .. }
        | ObjectKind::Drape { .. }
        | ObjectKind::Railing { .. }
        | ObjectKind::Barrier { .. }
        | ObjectKind::Lectern
        | ObjectKind::Table { .. }
        | ObjectKind::Speaker { .. }
        | ObjectKind::LineArray { .. } => 2,
        ObjectKind::Truss { .. }
        | ObjectKind::TrussCorner
        | ObjectKind::Tower { .. }
        | ObjectKind::Hoist { .. }
        | ObjectKind::Stand { .. } => 3,
        ObjectKind::Fixture(_) => 4,
        ObjectKind::Camera { .. } => 5,
        ObjectKind::Audience { .. } | ObjectKind::HazeVolume { .. } => 6,
    };
    order.sort_by(|a, b| {
        let key = |o: &SceneObject| if view == PlotView::Front { world_of(o).position.z } else { 0.0 };
        rank(a).cmp(&rank(b)).then_with(|| key(a).total_cmp(&key(b)))
    });

    let r = (0.2 * ppm).clamp(3.2, 7.0);
    let mut parts = Vec::new();
    let mut fixture_labels: Vec<(Vec2, String)> = Vec::new();
    let mut truss_labels: Vec<(Vec2, Vec2, String)> = Vec::new();
    let mut truss_runs: Vec<(String, i32)> = Vec::new();
    let mut deck_labels: Vec<(Vec2, String)> = Vec::new();
    let mut heights: BTreeMap<i32, Vec<String>> = BTreeMap::new();
    for obj in order {
        let w = world_of(obj);
        let m = w.matrix();
        match &obj.kind {
            ObjectKind::Audience { .. } | ObjectKind::HazeVolume { .. } => {}
            ObjectKind::Fixture(f) => {
                let c = to_page(view.proj(w.position));
                let t = fixtures::find(&f.type_id);
                let dir = fixture_heading(obj, f, w, view);
                let angle = if matches!(t.map(|t| t.body), Some(Body::Bar { .. })) {
                    let ax = view.proj(m.transform_vector3(Vec3::X));
                    if ax.length_squared() > 1e-4 { ax.y.atan2(ax.x).to_degrees() } else { 0.0 }
                } else {
                    0.0
                };
                let _ = write!(out, "<g transform=\"translate({:.2} {:.2}) rotate({angle:.1})\">", c.x, c.y);
                let idx = index_of.get(f.type_id.as_str()).copied();
                let (fill, ink) = idx.map_or(("#fff", "#000"), type_color);
                symbol(&mut out, t.map(|t| t.category), t.map(|t| t.body), r, fill);
                let _ = write!(out, "</g>");
                // Fixed fixtures show where they point; moving heads are re-aimed show by show.
                if matches!(t.map(|t| t.category), Some(Category::Par | Category::LedBar)) && view == PlotView::Top {
                    let tip = c + dir * (r * 1.9);
                    let _ = write!(
                        out,
                        "<line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"#000\" stroke-width=\"0.7\"/>",
                        c.x + dir.x * r,
                        c.y + dir.y * r,
                        tip.x,
                        tip.y
                    );
                }
                if let Some(l) = idx.map(type_letter) {
                    let _ = write!(
                        out,
                        "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"{:.1}\" font-weight=\"bold\" fill=\"{ink}\" text-anchor=\"middle\">{l}</text>",
                        c.x,
                        c.y + r * 0.36,
                        (r * 1.05).min(6.5)
                    );
                }
                writeln!(out).ok();
                placer.taken.push([c.x - r, c.y - r, c.x + r, c.y + r]);
                if view == PlotView::Top {
                    fixture_labels.push((c, f.patch.map_or_else(|| "—".to_owned(), |p| p.to_string())));
                }
            }
            ObjectKind::Truss { length, arc_radius, .. } => {
                let l = geometry::truss_length(*length, *arc_radius);
                let at = |x: f32| to_page(view.proj(m.transform_point3(geometry::truss_point(*arc_radius, Vec3::X * x))));
                // An arc is labelled along the chord of its middle half: a closed ring's ends meet.
                let (pa, pb) = if *arc_radius > 0.0 { (at(-l * 0.25), at(l * 0.25)) } else { (at(-l * 0.5), at(l * 0.5)) };
                let thick = (0.29 * ppm).max(2.4);
                // shortcut: only the chord is kept clear for labels, not the arc itself; reserve the
                // outline if labels start landing on curved trusses.
                let reserved = [pa.x.min(pb.x), pa.y.min(pb.y), pa.x.max(pb.x), pa.y.max(pb.y)];
                if *arc_radius > 0.0 {
                    let n = ((l / arc_radius).to_degrees() / 5.0).ceil().max(2.0) as usize;
                    let pts: Vec<_> = (0..=n).map(|i| at(-l * 0.5 + l * i as f32 / n as f32)).collect();
                    let pts = pts.iter().map(|p| format!("{:.2},{:.2}", p.x, p.y)).collect::<Vec<_>>().join(" ");
                    let _ = writeln!(
                        out,
                        "<polyline points=\"{pts}\" fill=\"none\" stroke=\"#222\" stroke-width=\"{thick:.2}\"/>\
<polyline points=\"{pts}\" fill=\"none\" stroke=\"#fff\" stroke-width=\"{:.2}\" stroke-dasharray=\"2 2\"/>",
                        (thick * 0.3).max(0.5)
                    );
                } else if pa.distance(pb) < thick {
                    let _ = writeln!(
                        out,
                        "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{thick:.2}\" height=\"{thick:.2}\" fill=\"#222\"/>",
                        pa.x - thick / 2.0,
                        pa.y - thick / 2.0
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "<line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"#222\" stroke-width=\"{thick:.2}\"/>\
<line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"#fff\" stroke-width=\"{:.2}\" stroke-dasharray=\"2 2\"/>",
                        pa.x,
                        pa.y,
                        pb.x,
                        pb.y,
                        pa.x,
                        pa.y,
                        pb.x,
                        pb.y,
                        (thick * 0.3).max(0.5)
                    );
                }
                let world_dir = m.transform_vector3(Vec3::X).normalize_or_zero();
                let horizontal = world_dir.y.abs() < 0.3;
                if horizontal {
                    let y = (w.position.y * 100.0).round() as i32;
                    heights.entry(y).or_default().push(obj.name.clone());
                }
                if view == PlotView::Top && pa.distance(pb) >= thick {
                    truss_labels.push((pa, pb, format!("{} · +{} m", obj.name, crate::fmt_num(w.position.y))));
                    truss_runs.push((series(&obj.name), (w.position.y * 100.0).round() as i32));
                }
                placer.taken.push([
                    reserved[0] - thick / 2.0,
                    reserved[1] - thick / 2.0,
                    reserved[2] + thick / 2.0,
                    reserved[3] + thick / 2.0,
                ]);
            }
            _ => {
                parts.clear();
                geometry::parts_at(scene, obj, m, &mut parts);
                let (fill, stroke, width) = match obj.kind {
                    ObjectKind::Stage { .. } => ("#f1f1f1", "#000", 1.0),
                    ObjectKind::LedScreen { .. } => ("url(#hatch)", "#000", 1.2),
                    ObjectKind::TrussCorner => ("#222", "#222", 0.5),
                    ObjectKind::HazeMachine { .. } => ("#fff", "#000", 0.8),
                    _ => ("none", "#9a9a9a", 0.5),
                };
                for part in &parts {
                    let hull = convex_hull_2d(&part_corners(part.matrix, view));
                    if hull.len() < 3 {
                        continue;
                    }
                    let pts = hull.iter().map(|&p| to_page(p)).map(|p| format!("{:.2},{:.2}", p.x, p.y)).collect::<Vec<_>>().join(" ");
                    let _ = writeln!(out, "<polygon points=\"{pts}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{width}\"/>");
                }
                let c = to_page(view.proj(w.position));
                match &obj.kind {
                    ObjectKind::Stage { width, depth, height } => {
                        let at = match view {
                            PlotView::Top => to_page(view.proj(m.transform_point3(Vec3::new(0.0, 0.0, depth * 0.5)))) - Vec2::Y * 8.0,
                            PlotView::Front => to_page(view.proj(m.transform_point3(Vec3::new(0.0, height * 0.5, 0.0)))),
                        };
                        deck_labels.push((
                            at,
                            format!(
                                "{} · {}×{} m, h {} m",
                                obj.name,
                                crate::fmt_num(*width),
                                crate::fmt_num(*depth),
                                crate::fmt_num(*height)
                            ),
                        ));
                        let top = ((w.position.y + height) * 100.0).round() as i32;
                        heights.entry(top).or_default().push(obj.name.clone());
                    }
                    ObjectKind::LedScreen { width, height, .. } => {
                        let at = if view == PlotView::Front { c } else { c - Vec2::Y * 9.0 };
                        deck_labels.push((at, format!("{} · {}×{} m", obj.name, crate::fmt_num(*width), crate::fmt_num(*height))));
                    }
                    ObjectKind::HazeMachine { low_fog, .. } => {
                        let _ = writeln!(
                            out,
                            "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"5\" font-weight=\"bold\" text-anchor=\"middle\">{}</text>",
                            c.x,
                            c.y + 1.8,
                            if *low_fog { "HB" } else { "HZ" }
                        );
                    }
                    ObjectKind::Camera { .. } if view == PlotView::Top => {
                        deck_labels.push((c + Vec2::Y * 10.0, obj.name.clone()));
                    }
                    _ => {}
                }
            }
        }
    }

    // Labels, most important first: decks and screens, trusses, then every fixture address.
    for (at, text) in &deck_labels {
        let w = text_w(text, 7.0, true) + 4.0;
        let cands = [*at, *at + Vec2::Y * 10.0, *at - Vec2::Y * 10.0, *at + Vec2::Y * 20.0, *at - Vec2::Y * 20.0];
        if let Some(p) = placer.place(&cands, w, 9.0) {
            label(&mut out, p, 9.0, 7.0, true, text);
        }
    }
    // A run of 3+ numbered segments at one height (a halo, a circle) gets one label, not one per piece.
    let mut seen = std::collections::BTreeSet::new();
    let truss_labels: Vec<_> = truss_labels
        .into_iter()
        .zip(&truss_runs)
        .filter_map(|((a, b, text), run)| {
            let n = truss_runs.iter().filter(|r| *r == run).count();
            if n < 3 || run.0.is_empty() {
                return Some((a, b, text));
            }
            seen.insert(run.clone())
                .then(|| (a, b, tf!("{name} ({n} sections) · +{h} m", name = run.0, n = n, h = crate::fmt_num(run.1 as f32 / 100.0))))
        })
        .collect();
    for (a, b, text) in &truss_labels {
        let w = text_w(text, 6.5, true) + 4.0;
        let along = (*b - *a).normalize_or_zero();
        let normal = Vec2::new(-along.y, along.x);
        let (l, rgt) = if a.x <= b.x { (*a, *b) } else { (*b, *a) };
        let cands = [
            l - Vec2::X * (w / 2.0 + 6.0),
            rgt + Vec2::X * (w / 2.0 + 6.0),
            l + Vec2::X * (w / 2.0) - normal * 10.0,
            rgt - Vec2::X * (w / 2.0) - normal * 10.0,
            (l + rgt) * 0.5 - normal * 10.0,
            (l + rgt) * 0.5 + normal * 10.0,
        ];
        if let Some(p) = placer.place(&cands, w, 8.0) {
            label(&mut out, p, 8.0, 6.5, true, text);
        }
    }
    let mut lost = 0;
    for (c, text) in &fixture_labels {
        let w = text_w(text, 5.6, false) + 2.0;
        let d = r + 4.5;
        let cands = [
            *c + Vec2::Y * d,
            *c - Vec2::Y * d,
            *c + Vec2::X * (r + w / 2.0 + 1.5),
            *c - Vec2::X * (r + w / 2.0 + 1.5),
            *c + Vec2::new(r + w / 2.0, d),
            *c + Vec2::new(-r - w / 2.0, d),
            *c + Vec2::new(r + w / 2.0, -d),
            *c + Vec2::new(-r - w / 2.0, -d),
            *c + Vec2::Y * (d + 7.0),
            *c - Vec2::Y * (d + 7.0),
        ];
        match placer.place(&cands, w, 6.5) {
            Some(p) => label(&mut out, p, 6.5, 5.6, false, text),
            None => lost += 1,
        }
    }
    let _ = writeln!(out, "</g>");

    // Heights in the elevation: a tick and figure at the right edge for each level.
    if view == PlotView::Front {
        let mut last = f32::INFINITY;
        for (&cm, _) in heights.iter().rev() {
            let y = to_page(Vec2::new(0.0, -(cm as f32) / 100.0)).y;
            if y < area[1] || y > area[3] || (last - y).abs() < 9.0 {
                continue;
            }
            last = y;
            let _ = writeln!(
                out,
                "<line x1=\"{:.2}\" y1=\"{y:.2}\" x2=\"{:.2}\" y2=\"{y:.2}\" stroke=\"#000\" stroke-width=\"0.6\"/>\
<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"7\" font-weight=\"bold\" text-anchor=\"end\" stroke=\"#fff\" stroke-width=\"2\" paint-order=\"stroke\">+{} m</text>",
                area[2] - 40.0,
                area[2],
                area[2] - 2.0,
                y - 2.0,
                crate::fmt_num(cm as f32 / 100.0)
            );
        }
    }

    panel(&mut out, info, scene, view, &types, scale, &heights, lost);
    let _ = writeln!(out, "</svg>");
    out
}

/// Legend and title block in the right-hand panel.
#[allow(clippy::too_many_arguments)]
fn panel(
    out: &mut String,
    info: &DocInfo,
    scene: &Scene,
    view: PlotView,
    types: &[(String, usize)],
    scale: f32,
    heights: &BTreeMap<i32, Vec<String>>,
    lost: usize,
) {
    let x0 = A3_W - MARGIN - PANEL_W;
    let x1 = A3_W - MARGIN;
    let (top, bottom) = (MARGIN, A3_H - MARGIN);
    let _ = writeln!(
        out,
        "<rect x=\"{MARGIN}\" y=\"{MARGIN}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#000\" stroke-width=\"1.2\"/>",
        A3_W - 2.0 * MARGIN,
        A3_H - 2.0 * MARGIN
    );
    let _ = writeln!(out, "<line x1=\"{x0}\" y1=\"{top}\" x2=\"{x0}\" y2=\"{bottom}\" stroke=\"#000\" stroke-width=\"1.2\"/>");

    let tx = x0 + 10.0;
    let width = PANEL_W - 20.0;
    let mut y = top + 20.0;
    let _ = writeln!(out, "<text x=\"{tx}\" y=\"{y}\" font-size=\"10\" font-weight=\"bold\">{}</text>", t!("LEGEND"));
    y += 8.0;

    // Title block height, reserved at the bottom.
    let block_h = if info.logo.is_some() { 196.0 } else { 150.0 };
    let limit = bottom - block_h - (if view == PlotView::Front { 90.0 } else { 70.0 });
    let mut shown = 0;
    for (i, (type_id, n)) in types.iter().enumerate() {
        let t = fixtures::find(type_id);
        let name = t.map_or_else(|| tf!("Unknown type ({type_id})", type_id = type_id), |t| format!("{} {}", t.manufacturer, t.model));
        let lines = wrap(&name, 7.0, false, width - 52.0);
        let lines = &lines[..lines.len().min(2)];
        let row_h = 8.0 + 9.0 * lines.len() as f32;
        if y + row_h > limit {
            break;
        }
        let cy = y + row_h / 2.0;
        let _ = write!(out, "<g transform=\"translate({} {cy:.2})\">", tx + 8.0);
        let (fill, ink) = type_color(i);
        symbol(out, t.map(|t| t.category), t.map(|t| t.body), 6.0, fill);
        let _ = write!(
            out,
            "</g><text x=\"{}\" y=\"{:.2}\" font-size=\"6.3\" font-weight=\"bold\" fill=\"{ink}\" text-anchor=\"middle\">{}</text>",
            tx + 8.0,
            cy + 2.2,
            type_letter(i)
        );
        for (k, l) in lines.iter().enumerate() {
            let _ =
                write!(out, "<text x=\"{}\" y=\"{:.2}\" font-size=\"7\">{}</text>", tx + 22.0, y + 11.0 + 9.0 * k as f32, escape_xml(l));
        }
        let _ = writeln!(
            out,
            "<text x=\"{}\" y=\"{:.2}\" font-size=\"8\" font-weight=\"bold\" text-anchor=\"end\">{n}</text>",
            x1 - 10.0,
            y + 11.0
        );
        y += row_h;
        shown += 1;
    }
    if shown < types.len() {
        let _ = writeln!(
            out,
            "<text x=\"{tx}\" y=\"{:.2}\" font-size=\"7\" font-style=\"italic\">{}</text>",
            y + 9.0,
            tf!("… and {n} more types (see the dossier)", n = types.len() - shown)
        );
        y += 12.0;
    }
    let total: usize = types.iter().map(|t| t.1).sum();
    let _ = writeln!(
        out,
        "<line x1=\"{tx}\" y1=\"{:.2}\" x2=\"{}\" y2=\"{:.2}\" stroke=\"#000\" stroke-width=\"0.4\"/>",
        y + 3.0,
        x1 - 10.0,
        y + 3.0
    );
    let _ = writeln!(
        out,
        "<text x=\"{tx}\" y=\"{:.2}\" font-size=\"7.5\" font-weight=\"bold\">{}</text><text x=\"{}\" y=\"{:.2}\" font-size=\"8\" font-weight=\"bold\" text-anchor=\"end\">{total}</text>",
        y + 13.0,
        t!("Total fixtures"),
        x1 - 10.0,
        y + 13.0
    );
    y += 24.0;

    // Other symbols.
    let row = |out: &mut String, y: f32, sym: &str, text: &str| {
        let _ = writeln!(out, "{sym}<text x=\"{}\" y=\"{:.2}\" font-size=\"7\">{text}</text>", tx + 22.0, y + 2.5);
    };
    row(
        out,
        y,
        &format!("<line x1=\"{}\" y1=\"{y}\" x2=\"{}\" y2=\"{y}\" stroke=\"#222\" stroke-width=\"3\"/>", tx, tx + 16.0),
        t!("Truss (with height to its axis)"),
    );
    y += 11.0;
    row(
        out,
        y,
        &format!(
            "<rect x=\"{}\" y=\"{}\" width=\"16\" height=\"6\" fill=\"url(#hatch)\" stroke=\"#000\" stroke-width=\"0.8\"/>",
            tx,
            y - 3.0
        ),
        t!("LED screen"),
    );
    y += 11.0;
    row(
        out,
        y,
        &format!("<rect x=\"{}\" y=\"{}\" width=\"16\" height=\"6\" fill=\"#f1f1f1\" stroke=\"#000\" stroke-width=\"0.8\"/>", tx, y - 3.0),
        t!("Stage / platform"),
    );
    y += 11.0;
    if view == PlotView::Top {
        row(
            out,
            y,
            &format!("<text x=\"{}\" y=\"{}\" font-size=\"5.6\" text-anchor=\"middle\">1.001</text>", tx + 8.0, y + 2.0),
            t!("DMX universe.channel (— not patched)"),
        );
        y += 11.0;
    }
    row(
        out,
        y,
        &format!(
            "<rect x=\"{}\" y=\"{}\" width=\"9\" height=\"7\" fill=\"#fff\" stroke=\"#000\" stroke-width=\"0.8\"/>",
            tx + 3.5,
            y - 3.5
        ),
        t!("Haze machine (HZ) / low fog (HB)"),
    );
    y += 11.0;
    if lost > 0 {
        let _ = writeln!(
            out,
            "<text x=\"{tx}\" y=\"{:.2}\" font-size=\"6.5\" font-style=\"italic\">{}</text>",
            y + 2.0,
            tf!("{n} addresses do not fit at this scale: see the patch sheet.", n = lost)
        );
        y += 10.0;
    }

    if view == PlotView::Front {
        y += 6.0;
        let _ = writeln!(out, "<text x=\"{tx}\" y=\"{y:.2}\" font-size=\"9\" font-weight=\"bold\">{}</text>", t!("HEIGHTS"));
        y += 4.0;
        for (cm, names) in heights.iter().rev() {
            // Runs of 3+ numbered pieces ("Halo 1".."Halo 12") collapse to "Halo ×12".
            let mut list: Vec<String> = Vec::new();
            for n in names {
                let base = series(n);
                let c = if base.is_empty() { 1 } else { names.iter().filter(|m| series(m) == base).count() };
                let item = if c >= 3 { format!("{base} ×{c}") } else { n.clone() };
                if !list.contains(&item) {
                    list.push(item);
                }
            }
            let text = format!("+{} m  {}", crate::fmt_num(*cm as f32 / 100.0), list.join(", "));
            for line in wrap(&text, 6.5, false, width) {
                if y + 9.0 > bottom - block_h - 8.0 {
                    break;
                }
                y += 9.0;
                let _ = writeln!(out, "<text x=\"{tx}\" y=\"{y:.2}\" font-size=\"6.5\">{}</text>", escape_xml(&line));
            }
        }
    }

    // Title block.
    let by = bottom - block_h;
    let _ = writeln!(out, "<line x1=\"{x0}\" y1=\"{by}\" x2=\"{x1}\" y2=\"{by}\" stroke=\"#000\" stroke-width=\"1.2\"/>");
    let mut ty = by + 18.0;
    if let Some(logo) = &info.logo {
        out.push_str(&logo.svg_image(tx, by + 10.0, width, 36.0, "xMinYMid"));
        ty += 46.0;
    }
    for l in wrap(&info.show, 12.0, true, width).iter().take(2) {
        let _ = writeln!(out, "<text x=\"{tx}\" y=\"{ty:.2}\" font-size=\"12\" font-weight=\"bold\">{}</text>", escape_xml(l));
        ty += 14.0;
    }
    let _ = writeln!(out, "<text x=\"{tx}\" y=\"{ty:.2}\" font-size=\"10\">{}</text>", view.title());
    ty += 8.0;
    let cells = [
        (t!("Scale"), format!("1:{scale:.0} (A3)")),
        (t!("Date"), info.date.clone()),
        (t!("Luminaires"), scene.fixtures().count().to_string()),
        (t!("Drawing view"), if view == PlotView::Top { t!("Top, audience below") } else { t!("From the audience") }.to_owned()),
    ];
    for (k, (key, value)) in cells.iter().enumerate() {
        let cx = tx + (k % 2) as f32 * (width / 2.0);
        let cy = ty + 6.0 + (k / 2) as f32 * 24.0;
        let _ = writeln!(
            out,
            "<text x=\"{cx:.2}\" y=\"{cy:.2}\" font-size=\"6\" fill=\"#666\">{key}</text><text x=\"{cx:.2}\" y=\"{:.2}\" font-size=\"8\">{}</text>",
            cy + 10.0,
            escape_xml(&fit(value, 8.0, false, width / 2.0 - 4.0))
        );
    }
    let note = wrap(t!("Made with GNOM3D. Library data are estimates unless stated. Check on site."), 5.5, false, width);
    for (i, l) in note.iter().enumerate() {
        let _ = writeln!(
            out,
            "<text x=\"{tx}\" y=\"{:.2}\" font-size=\"5.5\" fill=\"#666\">{}</text>",
            bottom - 8.0 - (note.len() - 1 - i) as f32 * 7.0,
            escape_xml(l)
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn series_strips_trailing_number_only() {
        assert_eq!(super::series("Halo 12"), "Halo");
        assert_eq!(super::series("Truss FOH"), "");
        assert_eq!(super::series("12"), "");
    }
}
