//! Unit primitives used for instancing (see `gnom3d_core::geometry::Primitive`).

use wgpu::util::DeviceExt;

#[derive(Default)]
pub struct MeshData {
    /// Interleaved position (xyz) + normal (xyz).
    pub vertices: Vec<[f32; 6]>,
    pub indices: Vec<u32>,
    /// Per triangle, a factor on the colour of the instance (path tracer only); empty for none.
    pub colors: Vec<[f32; 3]>,
}

pub struct GpuMesh {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub index_count: u32,
    /// Bounding sphere in mesh space: centre xyz, radius w.
    pub bounds: glam::Vec4,
}

impl GpuMesh {
    pub fn new(device: &wgpu::Device, m: &MeshData) -> Self {
        let init =
            |label, contents, usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage });
        Self {
            vertices: init("mesh vertices", bytemuck::cast_slice(&m.vertices), wgpu::BufferUsages::VERTEX),
            indices: init("mesh indices", bytemuck::cast_slice(&m.indices), wgpu::BufferUsages::INDEX),
            index_count: m.indices.len() as u32,
            bounds: bounds(m),
        }
    }
}

/// Bounding sphere around the vertices' box: centre and radius.
fn bounds(m: &MeshData) -> glam::Vec4 {
    let (mut lo, mut hi) = (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN));
    for v in &m.vertices {
        let p = glam::Vec3::new(v[0], v[1], v[2]);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if m.vertices.is_empty() {
        return glam::Vec4::ZERO;
    }
    ((lo + hi) / 2.0).extend((hi - lo).length() / 2.0)
}

pub fn from_model(m: &gnom3d_core::model::ModelMesh) -> MeshData {
    let vertices = m.positions.iter().zip(&m.normals).map(|(p, n)| [p[0], p[1], p[2], n[0], n[1], n[2]]).collect();
    MeshData { vertices, indices: m.indices.clone(), ..Default::default() }
}

/// Cube spanning [-0.5, 0.5]³ with flat per-face normals, counter-clockwise front faces.
pub fn cube() -> MeshData {
    let mut m = MeshData::default();
    for axis in 0..3 {
        for sign in [-1.0f32, 1.0] {
            let mut n = [0.0; 3];
            n[axis] = sign;
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let base = m.vertices.len() as u32;
            for (a, b) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
                let mut p = [0.0; 3];
                p[axis] = 0.5 * sign;
                p[u] = a;
                p[v] = b;
                m.vertices.push([p[0], p[1], p[2], n[0], n[1], n[2]]);
            }
            // (u, v, n) is right-handed, so the quad is CCW seen from +n; flip for -n.
            if sign > 0.0 {
                m.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            } else {
                m.indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
            }
        }
    }
    m
}

/// Capped cylinder, radius 0.5, height 1 along Y, centred on the origin.
pub fn cylinder(segments: u32) -> MeshData {
    let mut m = MeshData::default();
    let ring = |i: u32| {
        let a = i as f32 / segments as f32 * std::f32::consts::TAU;
        (a.cos(), a.sin())
    };
    for i in 0..=segments {
        let (c, s) = ring(i);
        m.vertices.push([0.5 * c, -0.5, 0.5 * s, c, 0.0, s]);
        m.vertices.push([0.5 * c, 0.5, 0.5 * s, c, 0.0, s]);
    }
    for i in 0..segments {
        let b = i * 2;
        m.indices.extend([b, b + 1, b + 3, b, b + 3, b + 2]);
    }
    for (y, ny) in [(-0.5f32, -1.0f32), (0.5, 1.0)] {
        let center = m.vertices.len() as u32;
        m.vertices.push([0.0, y, 0.0, 0.0, ny, 0.0]);
        for i in 0..=segments {
            let (c, s) = ring(i);
            m.vertices.push([0.5 * c, y, 0.5 * s, 0.0, ny, 0.0]);
        }
        for i in 0..segments {
            let (a, b) = (center + 1 + i, center + 2 + i);
            if ny > 0.0 { m.indices.extend([center, b, a]) } else { m.indices.extend([center, a, b]) }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    /// Every triangle must wind counter-clockwise when seen from outside (back-face culling).
    #[test]
    fn primitives_wind_outward() {
        for m in [cube(), cylinder(24)] {
            for t in m.indices.chunks(3) {
                let p = |i: u32| Vec3::from_slice(&m.vertices[i as usize][..3]);
                let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
                let n = (b - a).cross(c - a);
                let centroid = (a + b + c) / 3.0;
                assert!(n.dot(centroid) > 0.0, "inward triangle {t:?}");
            }
        }
    }
}
