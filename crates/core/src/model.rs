//! Imported 3D models. A `.glb` is flattened (all nodes of its default scene, transforms baked)
//! into one triangle mesh that is embedded in the project, so projects stay portable and can never
//! point at a missing file.

use glam::{Mat3, Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::command::Command;
use crate::scene::{ObjectKind, Scene, SceneObject, Transform};

/// Hard limit for untrusted files.
pub const MAX_TRIANGLES: usize = 2_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub min: Vec3,
    pub max: Vec3,
}

impl ModelMesh {
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Parse a self-contained binary glTF (.glb). glTF is metres and Y-up, like GNOM3D.
pub fn load_glb(bytes: &[u8]) -> Result<ModelMesh, String> {
    let g = gltf::Gltf::from_slice(bytes).map_err(|e| format!("invalid glTF: {e}"))?;
    let blob = g.blob.as_deref();
    let scene = g.default_scene().or_else(|| g.scenes().next()).ok_or("the file has no scene")?;
    let mut m = ModelMesh { positions: vec![], normals: vec![], indices: vec![], min: Vec3::splat(f32::MAX), max: Vec3::splat(f32::MIN) };
    let mut stack: Vec<(gltf::Node, Mat4)> = scene.nodes().map(|n| (n, Mat4::IDENTITY)).collect();
    let mut visited = 0usize;
    while let Some((node, parent)) = stack.pop() {
        visited += 1;
        if visited > 100_000 {
            return Err("node hierarchy too large or cyclic".into());
        }
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        stack.extend(node.children().map(|c| (c, world)));
        let Some(mesh) = node.mesh() else { continue };
        let normal_m = Mat3::from_mat4(world).inverse().transpose();
        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = prim.reader(|b| match b.source() {
                gltf::buffer::Source::Bin => blob,
                gltf::buffer::Source::Uri(_) => None,
            });
            let Some(pos) = reader.read_positions() else {
                return Err("only self-contained .glb files are supported (external buffers found)".into());
            };
            let base = m.positions.len();
            for p in pos {
                let w = world.transform_point3(Vec3::from(p));
                m.min = m.min.min(w);
                m.max = m.max.max(w);
                m.positions.push(w.to_array());
            }
            let count = m.positions.len() - base;
            let idx: Vec<u32> = match reader.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..count as u32).collect(),
            };
            if !idx.len().is_multiple_of(3) || idx.iter().any(|&i| i as usize >= count) {
                return Err("corrupt mesh: index out of range".into());
            }
            let flip = world.determinant() < 0.0; // mirrored nodes flip winding
            for t in idx.chunks(3) {
                let (a, b, c) = (base as u32 + t[0], base as u32 + t[1], base as u32 + t[2]);
                m.indices.extend(if flip { [a, c, b] } else { [a, b, c] });
            }
            match reader.read_normals() {
                Some(n) => m.normals.extend(n.map(|n| (normal_m * Vec3::from(n)).normalize_or(Vec3::Y).to_array())),
                None => m.normals.extend(face_normals(&m.positions[base..], &idx)),
            }
            if m.triangles() > MAX_TRIANGLES {
                return Err(format!("model exceeds {MAX_TRIANGLES} triangles"));
            }
        }
    }
    if m.indices.is_empty() || m.normals.len() != m.positions.len() {
        return Err("the file contains no triangle geometry".into());
    }
    Ok(m)
}

/// Area-weighted vertex normals for meshes that ship without them.
fn face_normals(pos: &[[f32; 3]], idx: &[u32]) -> Vec<[f32; 3]> {
    let mut n = vec![Vec3::ZERO; pos.len()];
    for t in idx.chunks(3) {
        let p = |i: u32| Vec3::from(pos[i as usize]);
        let f = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        for &i in t {
            n[i as usize] += f;
        }
    }
    n.into_iter().map(|v| v.normalize_or(Vec3::Y).to_array()).collect()
}

/// Commands that embed `bytes` as an asset (once per distinct content) and insert an object.
pub fn import_commands(scene: &Scene, name: &str, bytes: &[u8], transform: Transform, color: [f32; 3]) -> Result<Vec<Command>, String> {
    // FNV-1a content hash: re-importing the same file reuses the embedded mesh.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let suffix = format!("-{hash:016x}");
    let mesh = load_glb(bytes)?;
    let mut cmds = Vec::new();
    // Reuse an embedded mesh with the same content, whatever name it was first imported under.
    let asset = match scene.assets.iter().find(|(k, m)| k.ends_with(&suffix) && ***m == mesh) {
        Some((k, _)) => k.clone(),
        None => {
            let id = format!("{name}{suffix}");
            cmds.push(Command::AddAsset { id: id.clone(), mesh: Arc::new(mesh) });
            id
        }
    };
    cmds.push(Command::Insert { object: SceneObject::new(name, transform, ObjectKind::Model { asset, color }), index: None });
    Ok(cmds)
}

/// A GLB holding one axis-aligned box from `min` to `max` (metres, Y up): how MVR export carries
/// the real size of stages, blocks and trusses.
pub fn box_glb(min: Vec3, max: Vec3) -> Vec<u8> {
    let mut bin = Vec::new();
    for i in 0..8u32 {
        let p = [if i & 1 == 0 { min.x } else { max.x }, if i & 2 == 0 { min.y } else { max.y }, if i & 4 == 0 { min.z } else { max.z }];
        for v in p {
            bin.extend(v.to_le_bytes());
        }
    }
    // Two triangles per face; corner index bits are x=1, y=2, z=4.
    let faces = [[0u16, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    for [a, b, c, d] in faces {
        for i in [a, b, c, a, c, d] {
            bin.extend(i.to_le_bytes());
        }
    }
    let json = format!(
        r#"{{"asset":{{"version":"2.0","generator":"GNOM3D"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[{},{},{}],"max":[{},{},{}]}},{{"bufferView":1,"componentType":5123,"count":36,"type":"SCALAR"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":96}},{{"buffer":0,"byteOffset":96,"byteLength":72}}],"buffers":[{{"byteLength":168}}]}}"#,
        min.x, min.y, min.z, max.x, max.y, max.z
    );
    let mut j = json.into_bytes();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let total = 12 + 8 + j.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((j.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(j);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    out
}

/// Minimal valid GLB: one triangle, node translated by +2 on X.
#[doc(hidden)]
pub fn sample_triangle_glb() -> Vec<u8> {
    let mut bin = Vec::new();
    for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend(v.to_le_bytes());
    }
    let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
"nodes":[{"mesh":0,"translation":[2,0,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
"bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"byteLength":36}]}"#;
    let mut j = json.as_bytes().to_vec();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let total = 12 + 8 + j.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((j.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(j);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_glb_with_baked_transform_and_generated_normals() {
        let m = load_glb(&sample_triangle_glb()).unwrap();
        assert_eq!(m.triangles(), 1);
        assert_eq!(m.min, Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(m.max, Vec3::new(3.0, 1.0, 0.0));
        assert!(Vec3::from(m.normals[0]).abs_diff_eq(Vec3::Z, 1e-6));
    }

    #[test]
    fn box_glb_loads_back_with_its_bounds() {
        let m = load_glb(&box_glb(Vec3::new(-4.0, 0.0, -0.15), Vec3::new(4.0, 0.3, 0.15))).unwrap();
        assert_eq!((m.min, m.max), (Vec3::new(-4.0, 0.0, -0.15), Vec3::new(4.0, 0.3, 0.15)));
        assert_eq!(m.triangles(), 12);
    }

    #[test]
    fn rejects_garbage_and_dedupes_assets() {
        assert!(load_glb(b"not a model").is_err());
        let mut d = crate::Document::default();
        let glb = sample_triangle_glb();
        let cmds = import_commands(&d.scene, "tri", &glb, Transform::default(), [1.0; 3]).unwrap();
        d.execute(Command::Batch { commands: cmds }).unwrap();
        let again = import_commands(&d.scene, "other name", &glb, Transform::default(), [1.0; 3]).unwrap();
        assert_eq!(again.len(), 1, "same content must reuse the embedded asset");
        d.execute(Command::Batch { commands: again }).unwrap();
        assert_eq!((d.scene.assets.len(), d.scene.objects.len()), (1, 2));
        d.undo().unwrap();
        d.undo().unwrap();
        assert!(d.scene.assets.is_empty(), "undo removes the asset with the first import");
    }
}
