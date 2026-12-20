//! Fixture family models: `assets/families/<family>.glb`, built by `tools/fixture_models` (node
//! conventions in its README). One detailed reference model per family; every fixture type of the
//! family stretches its parts to its own size, and its LED cells are laid out procedurally on the
//! family's `emitter` face.

use std::collections::HashMap;
use std::sync::OnceLock;

use glam::{Mat4, Vec2, Vec3};

use crate::fixtures::EmitterLayout;
use crate::model::{ModelMesh, meshes_by_material};

include!(concat!(env!("OUT_DIR"), "/families.rs"));

/// One material of one part: an index for `mesh`, its colour and whether it is metal.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    pub mesh: u32,
    pub color: Vec3,
    pub metal: bool,
}

#[derive(Clone, Debug)]
pub struct Moving {
    /// Reference pan pivot (top of the base) and tilt pivot (above the pan pivot).
    pub yoke_at: Vec3,
    pub head_at: Vec3,
    pub yoke: Vec<Piece>,
    pub head: Vec<Piece>,
    /// Reference head size (bounding box in the head frame).
    pub head_size: Vec3,
}

#[derive(Clone, Debug)]
pub struct Family {
    pub base: Vec<Piece>,
    /// Reference size of the base (moving heads) or of the whole fixture (static ones).
    pub base_size: Vec3,
    pub moving: Option<Moving>,
    /// Emitter face (min, max) in the head frame (moving heads) or the fixture frame, at
    /// reference size, and whether it is round.
    pub emitter: (Vec3, Vec3),
    pub round: bool,
}

struct Registry {
    meshes: Vec<ModelMesh>,
    families: HashMap<&'static str, Family>,
}

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = Registry { meshes: Vec::new(), families: HashMap::new() };
        for (id, bytes) in BUNDLED {
            match parse(bytes, &mut r.meshes) {
                Ok(f) => {
                    r.families.insert(id, f);
                }
                // A bundled model that breaks the conventions is a build bug (tested); the types of
                // that family fall back to their procedural body.
                Err(e) => debug_assert!(false, "family {id}: {e}"),
            }
        }
        r
    })
}

/// The bundled family model `name`, if there is one.
pub fn get(name: &str) -> Option<&'static Family> {
    registry().families.get(name)
}

/// A mesh referenced by a `Piece`.
pub fn mesh(index: u32) -> &'static ModelMesh {
    &registry().meshes[index as usize]
}

fn bounds(pieces: &[Piece], meshes: &[ModelMesh]) -> Vec3 {
    let (lo, hi) = pieces
        .iter()
        .map(|p| &meshes[p.mesh as usize])
        .fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), m| (lo.min(m.min), hi.max(m.max)));
    (hi - lo).max(Vec3::splat(1e-3))
}

fn parse(bytes: &[u8], meshes: &mut Vec<ModelMesh>) -> Result<Family, String> {
    let g = gltf::Gltf::from_slice(bytes).map_err(|e| format!("invalid glTF: {e}"))?;
    let named = |name: &str| g.nodes().find(|n| n.name() == Some(name));
    let local = |n: &gltf::Node| Mat4::from_cols_array_2d(&n.transform().matrix());
    let base = named("base").ok_or("no 'base' node")?;
    let emitter = named("emitter").ok_or("no 'emitter' node")?;
    let mut pieces = |roots: Vec<(gltf::Node, Mat4)>, skip: &[&str]| -> Result<Vec<Piece>, String> {
        Ok(meshes_by_material(&g, roots, skip)?
            .into_iter()
            .map(|(m, c, metal)| {
                meshes.push(m);
                Piece { mesh: meshes.len() as u32 - 1, color: Vec3::from(c), metal: metal > 0.5 }
            })
            .collect())
    };
    let base_pieces = pieces(vec![(base.clone(), local(&base))], &["emitter"])?;
    let moving = match (named("yoke"), named("head")) {
        (Some(y), Some(h)) => {
            let yoke = pieces(vec![(y.clone(), Mat4::IDENTITY)], &["head"])?;
            let head = pieces(vec![(h.clone(), Mat4::IDENTITY)], &["emitter"])?;
            Some((local(&y).w_axis.truncate(), local(&h).w_axis.truncate(), yoke, head))
        }
        _ => None,
    };
    // The emitter in its parent's frame: the head for moving heads, the fixture otherwise.
    let parent = g.nodes().find(|n| n.children().any(|c| c.index() == emitter.index()));
    let frame = match (&moving, parent) {
        (Some(_), _) => local(&emitter),
        (None, Some(p)) => local(&p) * local(&emitter),
        (None, None) => local(&emitter),
    };
    let faces = meshes_by_material(&g, vec![(emitter, frame)], &[])?;
    let (lo, hi) = faces.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), (m, _, _)| (lo.min(m.min), hi.max(m.max)));
    let round = faces.iter().map(|(m, _, _)| m.positions.len()).sum::<usize>() > 8;
    let meshes_ref: &[ModelMesh] = meshes;
    let base_size = bounds(&base_pieces, meshes_ref);
    let moving = moving.map(|(yoke_at, head_at, yoke, head)| {
        let head_size = bounds(&head, meshes_ref);
        Moving { yoke_at, head_at, yoke, head, head_size }
    });
    Ok(Family { base: base_pieces, base_size, moving, emitter: (lo, hi), round })
}

/// Centres and diameters (x, z on the face) of `count` cells laid out on a `w` × `d` face.
pub fn cell_layout(layout: Option<EmitterLayout>, count: u16, w: f32, d: f32) -> Vec<(Vec2, f32)> {
    let n = count.max(1) as usize;
    match layout {
        None => vec![(Vec2::ZERO, w.min(d))],
        Some(EmitterLayout::Line) => {
            let pitch = w / n as f32;
            let size = (pitch * 0.8).min(d * 0.8);
            (0..n).map(|i| (Vec2::new(-w / 2.0 + (i as f32 + 0.5) * pitch, 0.0), size)).collect()
        }
        Some(EmitterLayout::Grid { cols, rows }) => {
            let (c, r) = (cols.max(1) as usize, rows.max(1) as usize);
            let (px, pz) = (w / c as f32, d / r as f32);
            let size = px.min(pz) * 0.8;
            (0..n.min(c * r))
                .map(|i| (Vec2::new(-w / 2.0 + ((i % c) as f32 + 0.5) * px, -d / 2.0 + ((i / c) as f32 + 0.5) * pz), size))
                .collect()
        }
        Some(EmitterLayout::Rings) => {
            // Hexagonal rings: 1, 6, 12, 18… cells; the outer ring takes what is left, evenly spaced.
            let mut rings = 0;
            while 1 + 3 * rings * (rings + 1) < n {
                rings += 1;
            }
            let pitch = w.min(d) / (2 * rings + 1) as f32;
            let mut out = vec![(Vec2::ZERO, pitch * 0.85)];
            for k in 1..=rings {
                let left = n - out.len();
                let here = left.min(6 * k);
                let phase = if k % 2 == 0 { 0.5 } else { 0.0 };
                for j in 0..here {
                    let a = std::f32::consts::TAU * (j as f32 + phase) / here as f32;
                    out.push((Vec2::new(a.cos(), a.sin()) * pitch * k as f32, pitch * 0.85));
                }
            }
            out.truncate(n);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_families_follow_the_conventions() {
        for (id, bytes) in BUNDLED {
            let mut meshes = Vec::new();
            let f = parse(bytes, &mut meshes).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert!(!f.base.is_empty(), "{id}: empty base");
            assert!(f.emitter.1.y - f.emitter.0.y < 0.02, "{id}: the emitter is a flat face towards +Y");
            let used = crate::fixtures::library().iter().any(|t| t.family.as_deref() == Some(id));
            assert!(used || id.starts_with("person_"), "{id}: no fixture type uses it");
        }
    }

    #[test]
    fn layouts_place_every_cell_inside_the_face() {
        for (layout, n) in [
            (Some(EmitterLayout::Rings), 19),
            (Some(EmitterLayout::Rings), 7),
            (Some(EmitterLayout::Rings), 54),
            (Some(EmitterLayout::Grid { cols: 5, rows: 5 }), 25),
            (Some(EmitterLayout::Line), 12),
            (None, 1),
        ] {
            let cells = cell_layout(layout, n, 0.3, 0.3);
            assert_eq!(cells.len(), n as usize, "{layout:?}");
            for (c, size) in &cells {
                assert!(c.x.abs() + size / 2.0 <= 0.151 && c.y.abs() + size / 2.0 <= 0.151, "{layout:?} {n}: {c} {size}");
            }
        }
        let hex = cell_layout(Some(EmitterLayout::Rings), 7, 0.3, 0.3);
        assert!(hex.iter().skip(1).all(|(c, _)| (c.length() - 0.1).abs() < 1e-4), "6 around the centre");
    }
}
