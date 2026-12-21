//! Library window content: what can be added, and the small scene each item is previewed in.

use glam::Vec3;
use gnom3d_core::camera::Camera;
use gnom3d_core::fixtures::{self, Category, DataSource, FixtureType};
use gnom3d_core::{
    Atmosphere, DrapeStyle, Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, SpeakerModel, Transform, TrussProfile,
    geometry,
};
use gnom3d_i18n::{t, tf};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Fixture(&'static str),
    Structure(usize),
    /// An embedded model asset of the open project.
    Model(String),
}

impl Item {
    pub fn key(&self) -> String {
        format!("{self:?}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Moving,
    Static,
    Structures,
    Models,
}

/// The library's filters with their names in the current language.
pub fn filters() -> [(Filter, &'static str); 5] {
    [
        (Filter::All, t!("All")),
        (Filter::Moving, t!("Moving heads")),
        (Filter::Static, t!("PARs and bars")),
        (Filter::Structures, t!("Structures")),
        (Filter::Models, t!("Models")),
    ]
}

pub struct Structure {
    /// Name and one-line description, in the current language.
    pub name: fn() -> &'static str,
    pub hint: fn() -> &'static str,
    /// Default height of its origin and its parametric definition.
    pub make: fn() -> (f32, ObjectKind),
}

pub const STRUCTURES: &[Structure] = &[
    Structure {
        name: || t!("Stage"),
        hint: || t!("12 × 8 m deck, 1.2 m high"),
        make: || (0.0, ObjectKind::Stage { width: 12.0, depth: 8.0, height: 1.2 }),
    },
    Structure { name: || t!("Truss"), hint: || t!("6 m box truss, hung at 6 m"), make: || (6.0, ObjectKind::truss(6.0)) },
    Structure {
        name: || t!("Truss corner"),
        hint: || t!("~290 mm junction block for corners, Ts and crosses, at 6 m"),
        make: || (6.0, ObjectKind::TrussCorner),
    },
    Structure {
        name: || t!("Block"),
        hint: || t!("1 m cube: plinths, flight cases, set pieces"),
        make: || (0.5, ObjectKind::Block { size: Vec3::ONE, color: [0.4, 0.4, 0.42] }),
    },
    Structure {
        name: || t!("Wall"),
        hint: || t!("6 × 3 m, 20 cm thick"),
        make: || (1.5, ObjectKind::Block { size: Vec3::new(6.0, 3.0, 0.2), color: [0.2, 0.19, 0.22] }),
    },
    Structure {
        name: || t!("Stairs"),
        hint: || t!("6 steps, 1.2 m wide"),
        make: || (0.0, ObjectKind::Steps { width: 1.2, count: 6, step_depth: 0.3, step_height: 0.2 }),
    },
    Structure {
        name: || t!("Bleachers"),
        hint: || t!("Audience bleachers, 6 rows"),
        make: || (0.0, ObjectKind::Steps { width: 10.0, count: 6, step_depth: 0.9, step_height: 0.35 }),
    },
    Structure {
        name: || t!("Audience"),
        hint: || t!("Standing audience area, 12 × 8 m, one person every 0.8 m"),
        make: || (0.0, ObjectKind::Audience { width: 12.0, depth: 8.0, spacing: 0.8 }),
    },
    Structure {
        name: || t!("Local haze"),
        hint: || t!("8 × 5 × 8 m haze volume added to the overall haze"),
        make: || (2.5, ObjectKind::HazeVolume { size: Vec3::new(8.0, 5.0, 8.0), density: 0.08 }),
    },
    Structure {
        name: || t!("Haze machine"),
        hint: || t!("Floor hazer blowing towards +Z, at 50 %"),
        make: || (0.0, ObjectKind::HazeMachine { output: 0.5, patch: None, low_fog: false, fill: 0.0 }),
    },
    Structure {
        name: || t!("Low fog machine"),
        hint: || t!("Low fog: a dense layer at floor level towards +Z, at 50 %"),
        make: || (0.0, ObjectKind::HazeMachine { output: 0.5, patch: None, low_fog: true, fill: 0.0 }),
    },
    Structure {
        name: || t!("LED screen"),
        hint: || t!("4 × 2.25 m DMX LED screen (16 × 9 px)"),
        make: || {
            (
                2.5,
                ObjectKind::LedScreen { width: 4.0, height: 2.25, pixels_x: 16, pixels_y: 9, patch: None, pixels: Vec::new(), media: None },
            )
        },
    },
    Structure {
        name: || t!("Triangle truss"),
        hint: || t!("6 m three-chord truss, hung at 6 m"),
        make: || (6.0, ObjectKind::Truss { length: 6.0, profile: TrussProfile::Triangle, arc_radius: 0.0 }),
    },
    Structure {
        name: || t!("Ladder truss"),
        hint: || t!("6 m ladder truss (2 chords), hung at 6 m"),
        make: || (6.0, ObjectKind::Truss { length: 6.0, profile: TrussProfile::Ladder, arc_radius: 0.0 }),
    },
    Structure {
        name: || t!("Bar / pipe"),
        hint: || t!("6 m, 48 mm pipe (theater bar), at 6 m"),
        make: || (6.0, ObjectKind::Truss { length: 6.0, profile: TrussProfile::Pipe, arc_radius: 0.0 }),
    },
    Structure {
        name: || t!("Circular truss"),
        hint: || t!("Ø 4 m box truss circle, at 6 m; the origin is the center"),
        make: || (6.0, ObjectKind::Truss { length: std::f32::consts::TAU * 2.0, profile: TrussProfile::Box, arc_radius: 2.0 }),
    },
    Structure {
        name: || t!("Ground support tower"),
        hint: || t!("7 m tower with sleeve block at 6 m"),
        make: || (0.0, ObjectKind::Tower { height: 7.0, sleeve: 6.0 }),
    },
    Structure {
        name: || t!("Chain hoist"),
        hint: || t!("Hoist with the hook at 6 m and 2 m of chain"),
        make: || (6.0, ObjectKind::Hoist { chain: 2.0 }),
    },
    Structure { name: || t!("Tripod"), hint: || t!("Tripod with a T-bar at 3 m"), make: || (0.0, ObjectKind::Stand { height: 3.0 }) },
    Structure {
        name: || t!("Platform"),
        hint: || t!("2 × 1 m platform at 40 cm, on legs"),
        make: || (0.0, ObjectKind::Platform { width: 2.0, depth: 1.0, height: 0.4, skirt: false, casters: false }),
    },
    Structure {
        name: || t!("Drum riser"),
        hint: || t!("2 × 2 m platform at 40 cm, with skirt and casters"),
        make: || (0.0, ObjectKind::Platform { width: 2.0, depth: 2.0, height: 0.4, skirt: true, casters: true }),
    },
    Structure {
        name: || t!("Ramp"),
        hint: || t!("1.2 m wide ramp rising 60 cm over 4 m"),
        make: || (0.0, ObjectKind::Ramp { width: 1.2, length: 4.0, height: 0.6 }),
    },
    Structure {
        name: || t!("Railing"),
        hint: || t!("3 m railing, 1.1 m high"),
        make: || (0.0, ObjectKind::Railing { length: 3.0, height: 1.1 }),
    },
    Structure {
        name: || t!("Crowd barrier"),
        hint: || t!("10 m pit barrier; audience on its +Z side"),
        make: || (0.0, ObjectKind::Barrier { length: 10.0 }),
    },
    Structure { name: || t!("Lectern"), hint: || t!("Speaker's lectern facing +Z"), make: || (0.0, ObjectKind::Lectern) },
    Structure {
        name: || t!("Table"),
        hint: || t!("2 × 0.8 m table (FOH, catering)"),
        make: || (0.0, ObjectKind::Table { width: 2.0, depth: 0.8, height: 0.75 }),
    },
    Structure {
        name: || t!("FOH tent"),
        hint: || t!("4 × 4 m tent, eaves at 2.5 m"),
        make: || (0.0, ObjectKind::Tent { width: 4.0, depth: 4.0, height: 2.5 }),
    },
    Structure {
        name: || t!("Black drape"),
        hint: || t!("8 × 6 m pleated drape"),
        make: || (0.0, ObjectKind::Drape { width: 8.0, height: 6.0, style: DrapeStyle::Pleated, color: [0.02, 0.02, 0.025] }),
    },
    Structure {
        name: || t!("Cyclorama"),
        hint: || t!("10 × 6 m plain white cloth to light onto"),
        make: || (0.0, ObjectKind::Drape { width: 10.0, height: 6.0, style: DrapeStyle::Flat, color: [0.85, 0.85, 0.85] }),
    },
    Structure {
        name: || t!("String curtain"),
        hint: || t!("6 × 5 m silver string curtain"),
        make: || (0.0, ObjectKind::Drape { width: 6.0, height: 5.0, style: DrapeStyle::Threads, color: [0.75, 0.75, 0.8] }),
    },
    Structure {
        name: || t!("Scrim"),
        hint: || t!("8 × 6 m scrim (see-through)"),
        make: || (0.0, ObjectKind::Drape { width: 8.0, height: 6.0, style: DrapeStyle::Gauze, color: [0.6, 0.6, 0.62] }),
    },
    Structure {
        name: || t!("Line array"),
        hint: || t!("12 boxes hung at 9 m, 3° between boxes"),
        make: || (9.0, ObjectKind::LineArray { boxes: 12, splay_deg: 3.0 }),
    },
    Structure {
        name: || t!("Subwoofer"),
        hint: || t!("Subwoofer on the floor"),
        make: || (0.0, ObjectKind::Speaker { model: SpeakerModel::Sub }),
    },
    Structure {
        name: || t!("Floor monitor"),
        hint: || t!("Stage wedge"),
        make: || (0.0, ObjectKind::Speaker { model: SpeakerModel::Wedge }),
    },
    Structure {
        name: || t!("Speaker"),
        hint: || t!("Point source speaker"),
        make: || (0.0, ObjectKind::Speaker { model: SpeakerModel::PointSource }),
    },
    Structure {
        name: || t!("Column"),
        hint: || t!("6 m venue pillar, Ø 50 cm"),
        make: || (0.0, ObjectKind::Column { height: 6.0, diameter: 0.5 }),
    },
];

/// Fixture manufacturers in the library, alphabetical, with how many types each has.
pub fn manufacturers() -> Vec<(&'static str, usize)> {
    let mut m: std::collections::BTreeMap<&'static str, usize> = std::collections::BTreeMap::new();
    for t in fixtures::library() {
        *m.entry(t.manufacturer.as_str()).or_default() += 1;
    }
    m.into_iter().collect()
}

/// Items shown for a search, filter and manufacturer (empty = all), fixtures first.
pub fn items(scene: &Scene, filter: Filter, query: &str, maker: &str) -> Vec<Item> {
    let q = query.to_lowercase();
    let hit = |s: &str| q.is_empty() || s.to_lowercase().contains(&q);
    let mut out = Vec::new();
    for t in fixtures::library() {
        let moving = t.is_moving();
        let shown = match filter {
            Filter::All => true,
            Filter::Moving => moving,
            Filter::Static => !moving,
            _ => false,
        };
        if shown
            && (maker.is_empty() || t.manufacturer == maker)
            && (hit(&t.model) || hit(&t.manufacturer) || hit(category(t.category)) || hit(&t.id))
        {
            out.push(Item::Fixture(&t.id));
        }
    }
    if !maker.is_empty() {
        return out;
    }
    if matches!(filter, Filter::All | Filter::Structures) {
        out.extend(STRUCTURES.iter().enumerate().filter(|(_, s)| hit((s.name)()) || hit((s.hint)())).map(|(i, _)| Item::Structure(i)));
    }
    if matches!(filter, Filter::All | Filter::Models) {
        out.extend(scene.assets.keys().filter(|k| hit(k)).map(|k| Item::Model(k.clone())));
    }
    out
}

pub fn category(c: Category) -> &'static str {
    match c {
        Category::MovingSpot => t!("Moving head spot"),
        Category::MovingBeam => t!("Moving head beam"),
        Category::MovingWash => t!("Moving head wash"),
        Category::Par => "PAR",
        Category::LedBar => t!("LED bar"),
    }
}

/// Names of the gobo slots (0 = open), in the order of `fixtures::GOBO_COUNT`.
pub fn gobos() -> [&'static str; 1 + gnom3d_core::fixtures::GOBO_COUNT as usize] {
    [t!("Open"), t!("Dots"), t!("Star"), "Breakup", t!("Ring"), t!("Bars")]
}

pub fn source_short(d: DataSource) -> &'static str {
    match d {
        DataSource::Estimated => t!("Estimated"),
        DataSource::Manufacturer => t!("Manufacturer"),
        DataSource::Measured => t!("Measured"),
    }
}

pub fn source(d: DataSource) -> &'static str {
    match d {
        DataSource::Estimated => t!("Values estimated for the class, not a specific product"),
        DataSource::Manufacturer => t!("Manufacturer data"),
        DataSource::Measured => t!("Measured"),
    }
}

/// Card title and one-line summary.
pub fn caption(scene: &Scene, item: &Item) -> (String, String) {
    match item {
        Item::Fixture(id) => match fixtures::find(id) {
            Some(t) => (t.model.to_owned(), format!("{} · {:.0} W · {}", category(t.category), t.power_w, beam(t))),
            None => ((*id).to_owned(), String::new()),
        },
        Item::Structure(i) => ((STRUCTURES[*i].name)().to_owned(), (STRUCTURES[*i].hint)().to_owned()),
        Item::Model(k) => {
            let tris = scene.assets.get(k).map_or(0, |m| m.indices.len() / 3);
            (k.split('#').next().unwrap_or(k).to_owned(), tf!("Imported model · {tris} triangles", tris = tris))
        }
    }
}

pub fn beam(t: &FixtureType) -> String {
    let (a, b) = t.beam_angle_deg;
    if b > a { format!("zoom {a:.0}–{b:.0}°") } else { tf!("beam {a}°", a = format!("{a:.0}")) }
}

/// The object the item adds, at the origin (structures at their usual height).
pub fn object(scene: &Scene, item: &Item) -> Option<SceneObject> {
    match item {
        Item::Fixture(id) => {
            let t = fixtures::find(id)?;
            let state = FixtureState { dimmer: 1.0, zoom_deg: t.beam_angle_deg.0.max(t.beam_angle_deg.1.min(20.0)), ..Default::default() };
            Some(SceneObject::new(
                t.model.clone(),
                Transform::default(),
                ObjectKind::Fixture(Fixture { type_id: (*id).into(), mode: 0, patch: None, state }),
            ))
        }
        Item::Structure(i) => {
            let (y, kind) = (STRUCTURES.get(*i)?.make)();
            Some(SceneObject::new((STRUCTURES[*i].name)(), Transform::at(Vec3::Y * y), kind))
        }
        Item::Model(k) => {
            scene.assets.get(k)?;
            Some(SceneObject::new(
                k.split('#').next().unwrap_or(k),
                Transform::default(),
                ObjectKind::Model { asset: k.clone(), color: [0.7, 0.7, 0.72] },
            ))
        }
    }
}

/// Height a fixture hangs at in its preview: low, so body, beam and floor spot all fit the frame.
const PREVIEW_HANG: f32 = 0.9;

/// A small scene with only this item: fixtures hang on and shine into light haze.
pub fn preview_scene(scene: &Scene, item: &Item) -> Option<Scene> {
    let mut obj = object(scene, item)?;
    obj.id = ObjectId(1);
    let mut s = Scene { atmosphere: Atmosphere { density: 0.0, ..Default::default() }, next_id: 2, ..Default::default() };
    if let ObjectKind::Fixture(f) = &mut obj.kind {
        obj.transform = Transform { position: Vec3::Y * PREVIEW_HANG, rotation_deg: Vec3::new(180.0, 0.0, 0.0) };
        if let Some(t) = fixtures::find(&f.type_id) {
            if t.is_moving() {
                f.state.tilt_deg = 30.0;
            }
            let cells = t.mode_cell_count(f.mode);
            if cells > 0 {
                f.state.cell_colors = (0..cells)
                    .map(|i| {
                        let a = i as f32 / cells as f32 * std::f32::consts::TAU;
                        [0.5 + 0.5 * a.sin(), 0.5 + 0.5 * (a + 2.094).sin(), 0.5 + 0.5 * (a + 4.189).sin()]
                    })
                    .collect();
            }
        }
        s.atmosphere.density = 0.08;
    }
    if let ObjectKind::LedScreen { pixels_x, pixels_y, pixels, .. } = &mut obj.kind {
        // Preview-only colour grid so the library card clearly reads as a lit LED screen.
        let (w, h) = (*pixels_x as usize, *pixels_y as usize);
        pixels.resize(w * h * 4, 255);
        for y in 0..h {
            for x in 0..w {
                let u = x as f32 / w.max(1) as f32;
                let v = y as f32 / h.max(1) as f32;
                let i = (y * w + x) * 4;
                pixels[i] = ((1.0 - u) * 230.0 + 25.0) as u8;
                pixels[i + 1] = ((1.0 - v) * 200.0 + 30.0) as u8;
                pixels[i + 2] = (u * 230.0 + 25.0) as u8;
                pixels[i + 3] = 255;
            }
        }
    }
    if let ObjectKind::Model { asset, .. } = &obj.kind {
        s.assets.insert(asset.clone(), scene.assets[asset].clone());
    }
    s.objects.push(obj);
    Some(s)
}

/// World bounds of everything drawn (fixtures also include the floor under them, for the beam).
pub fn bounds(scene: &Scene) -> (Vec3, Vec3) {
    let worlds = scene.world_transforms();
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut parts = Vec::new();
    for o in &scene.objects {
        let w = worlds.get(&o.id).copied().unwrap_or(o.transform);
        parts.clear();
        geometry::parts_at(scene, o, w.matrix(), &mut parts);
        for p in &parts {
            for i in 0..8 {
                let c = Vec3::new(
                    if i & 1 == 0 { -0.5 } else { 0.5 },
                    if i & 2 == 0 { -0.5 } else { 0.5 },
                    if i & 4 == 0 { -0.5 } else { 0.5 },
                );
                let pt = p.matrix.transform_point3(c);
                (lo, hi) = (lo.min(pt), hi.max(pt));
            }
        }
        if o.fixture().is_some() {
            lo = lo.min(Vec3::new(w.position.x, 0.0, w.position.z));
        }
    }
    if lo.x > hi.x { (Vec3::splat(-0.5), Vec3::splat(0.5)) } else { (lo, hi) }
}

/// Camera that frames `bounds` from azimuth/elevation (degrees); `zoom` > 1 moves closer.
pub fn frame(bounds: (Vec3, Vec3), azimuth_deg: f32, elevation_deg: f32, zoom: f32) -> Camera {
    let (lo, hi) = bounds;
    let center = (lo + hi) / 2.0;
    let radius = ((hi - lo).length() / 2.0).max(0.05);
    let fov: f32 = 30.0;
    let dist = radius / (fov.to_radians() / 2.0).sin() * 1.05 / zoom.max(0.1);
    let (az, el) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
    let dir = Vec3::new(el.cos() * az.sin(), el.sin(), el.cos() * az.cos());
    Camera { eye: center + dir * dist, target: center, fov_y_deg: fov, ortho_height: None }
}

/// Where the next fixture hangs on `truss` (in world space): 18 cm under it, at the first 60 cm
/// slot (from stage left) with no fixture already within 30 cm. `None` when the truss is full.
pub fn truss_slot(scene: &Scene, truss: ObjectId) -> Option<Transform> {
    let t = scene.get(truss)?;
    let ObjectKind::Truss { length, arc_radius, .. } = t.kind else { return None };
    let worlds = scene.world_transforms();
    let tw = worlds.get(&truss).copied().unwrap_or(t.transform);
    let length = geometry::truss_length(length, arc_radius);
    // Along the truss's own line (an arc follows its circle), 18 cm under it.
    let on_truss = |x: f32| tw.position + tw.rotation() * geometry::truss_point(arc_radius, Vec3::X * x) - Vec3::Y * 0.18;
    let slots = ((length / 0.6).floor() as usize).max(1);
    let taken = |p: Vec3| scene.fixtures().any(|(o, _)| worlds.get(&o.id).copied().unwrap_or(o.transform).position.distance(p) < 0.3);
    (0..slots)
        .map(|k| on_truss((k as f32 + 0.5) * length / slots as f32 - length / 2.0))
        .find(|&p| !taken(p))
        .map(|position| Transform { position, rotation_deg: Vec3::new(180.0, tw.rotation_deg.y, 0.0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_has_a_framed_preview() {
        let scene = gnom3d_core::templates::empty();
        let all = items(&scene, Filter::All, "", "");
        assert_eq!(all.len(), fixtures::library().len() + STRUCTURES.len());
        for item in &all {
            let s = preview_scene(&scene, item).unwrap();
            let (lo, hi) = bounds(&s);
            assert!(hi.x > lo.x && hi.y > lo.y, "{item:?} has no geometry");
            let cam = frame((lo, hi), 30.0, 20.0, 1.0);
            assert!(cam.eye.distance((lo + hi) / 2.0) > (hi - lo).length() / 2.0, "{item:?}: camera inside the object");
        }
        assert!(
            items(&scene, Filter::Moving, "", "").iter().all(|i| matches!(i, Item::Fixture(id) if fixtures::find(id).unwrap().is_moving()))
        );
        let bleachers = STRUCTURES.iter().position(|s| (s.name)() == "Bleachers").unwrap();
        assert_eq!(items(&scene, Filter::Structures, "bleacher", ""), vec![Item::Structure(bleachers)]);
        // Imported models appear under Models and preview alone, with their mesh.
        let mut doc = gnom3d_core::Document::default();
        let glb = gnom3d_core::model::sample_triangle_glb();
        let cmds = gnom3d_core::model::import_commands(&doc.scene, "tri", &glb, Transform::default(), [1.0; 3]).unwrap();
        doc.execute(gnom3d_core::Command::Batch { commands: cmds }).unwrap();
        let models = items(&doc.scene, Filter::Models, "", "");
        assert_eq!(models.len(), 1);
        let s = preview_scene(&doc.scene, &models[0]).unwrap();
        assert_eq!((s.objects.len(), s.assets.len()), (1, 1));
    }

    #[test]
    fn fixtures_fill_truss_slots_in_order() {
        let mut doc = gnom3d_core::Document::default();
        let truss = SceneObject::new("t", Transform::at(Vec3::new(0.0, 6.0, 0.0)), ObjectKind::truss(1.2));
        let id = doc.execute(gnom3d_core::Command::Insert { object: truss, index: None }).unwrap().affected[0];
        let mut xs = Vec::new();
        while let Some(at) = truss_slot(&doc.scene, id) {
            xs.push(at.position.x);
            let mut o = object(&doc.scene, &Item::Fixture(&fixtures::library()[0].id)).unwrap();
            o.transform = at;
            doc.execute(gnom3d_core::Command::Insert { object: o, index: None }).unwrap();
        }
        assert_eq!(xs, vec![-0.3, 0.3], "two 60 cm slots, then full");
    }

    #[test]
    fn slots_on_a_truss_circle_follow_the_ring() {
        let mut doc = gnom3d_core::Document::default();
        let kind = ObjectKind::Truss { length: 100.0, profile: TrussProfile::Box, arc_radius: 2.0 };
        let truss = SceneObject::new("ring", Transform::at(Vec3::new(1.0, 6.0, -1.0)), kind);
        let id = doc.execute(gnom3d_core::Command::Insert { object: truss, index: None }).unwrap().affected[0];
        let mut n = 0;
        while let Some(at) = truss_slot(&doc.scene, id) {
            let r = (at.position - Vec3::new(1.0, 5.82, -1.0)).length();
            assert!((r - 2.0).abs() < 1e-4, "slot {n} off the ring: r = {r}");
            let mut o = object(&doc.scene, &Item::Fixture(&fixtures::library()[0].id)).unwrap();
            o.transform = at;
            doc.execute(gnom3d_core::Command::Insert { object: o, index: None }).unwrap();
            n += 1;
        }
        assert_eq!(n, 20, "one turn (12.57 m) holds 20 slots of 60 cm, not the 100 m asked");
    }
}
