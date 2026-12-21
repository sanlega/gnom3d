//! Gaussian splat captures of real venues (`ObjectKind::Splat`).
//!
//! Importing a capture (`.ply`, `.splat`, `.spz`) levels it (floor at y = 0, walls along the axes)
//! and builds a *proxy*: a closed triangle mesh around the solid parts of the capture. The splats
//! are what the camera sees; the proxy is what casts shadows, stops beams and feeds the analysis
//! modes and the path tracer, because splats have no surfaces of their own.
//!
//! The cloud is far too big for the JSON project: it is saved next to it, once per distinct
//! content, as `splats/<id>.g3dsplat`.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Quat, Vec2, Vec3};
use gnom3d_i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::command::Command;
use crate::scene::{ObjectId, ObjectKind, Scene, SceneObject, Transform};

/// Hard limits for untrusted files.
pub const MAX_SPLATS: usize = 12_000_000;
const MAX_FILE_BYTES: u64 = 4 << 30;
/// Boxes of `ObjectKind::Splat::cuts` (they live in a fixed-size uniform).
pub const MAX_CUTS: usize = 8;
/// House light of a new capture: shows it about as photographed at the default exposure.
pub const DEFAULT_LIGHT_LUX: f32 = 150.0;
/// Extension and folder (next to the project) of saved clouds.
pub const EXTENSION: &str = "g3dsplat";
const FOLDER: &str = "splats";
const MAGIC: &[u8; 8] = b"G3DSPLT1";
/// Cells along the longest side of the proxy's voxel grid, and the most triangles it may have.
const GRID: f32 = 256.0;
const MAX_PROXY_TRIANGLES: usize = 500_000;
/// Coverage that makes a voxel solid (about 1 = its section is fully covered by opaque splats).
const SOLID: f32 = 0.35;

/// One gaussian, as stored on disk and read by the GPU (see `Splat` in splat.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Splat {
    pub pos: [f32; 3],
    /// sRGB colour and opacity.
    pub color: [u8; 4],
    /// Unit quaternion xyzw, snorm.
    pub rot: [i16; 4],
    /// Standard deviation along each axis, `encode_scale`.
    pub scale: [u16; 3],
    /// Unit surface normal, octahedral snorm; its sign is arbitrary (shaders face it to the viewer).
    pub normal: [i8; 2],
}

/// Eigenvector of the smallest eigenvalue of a symmetric, positive matrix, that eigenvalue and the
/// next one, by inverse iteration from `start`.
fn least_axis(m: Mat3, start: Vec3) -> (Vec3, f32, f32) {
    let trace = m.x_axis.x + m.y_axis.y + m.z_axis.z;
    let inv = (m + Mat3::from_diagonal(Vec3::splat(trace * 1e-4 + 1e-12))).inverse();
    let axis = (0..12).fold(start.normalize(), |v, _| (inv * v).normalize_or(v));
    let (u, v) = axis.any_orthonormal_pair();
    let (a, b, c) = (u.dot(m * u), u.dot(m * v), v.dot(m * v));
    (axis, axis.dot(m * axis), (a + c) / 2.0 - ((a - c) / 2.0).hypot(b))
}

fn encode_scale(s: f32) -> u16 {
    (((s.max(1e-6).log2() + 20.0) / 32.0).clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn decode_scale(s: u16) -> f32 {
    (s as f32 / 65535.0 * 32.0 - 20.0).exp2()
}

impl Splat {
    pub fn pos(&self) -> Vec3 {
        self.pos.into()
    }
    pub fn opacity(&self) -> f32 {
        self.color[3] as f32 / 255.0
    }
    pub fn rotation(&self) -> Quat {
        let [x, y, z, w] = self.rot.map(|c| c as f32 / 32767.0);
        Quat::from_xyzw(x, y, z, w).normalize()
    }
    pub fn scale(&self) -> Vec3 {
        self.scale.map(decode_scale).into()
    }
    pub fn normal(&self) -> Vec3 {
        let (x, y) = (self.normal[0] as f32 / 127.0, self.normal[1] as f32 / 127.0);
        let z = 1.0 - x.abs() - y.abs();
        let t = (-z).max(0.0);
        Vec3::new(x - t.copysign(x), y - t.copysign(y), z).normalize_or(Vec3::Y)
    }
    fn set_rotation(&mut self, q: Quat) {
        self.rot = q.normalize().to_array().map(|c| (c.clamp(-1.0, 1.0) * 32767.0).round() as i16);
    }
    fn set_normal(&mut self, n: Vec3) {
        let p = n / (n.x.abs() + n.y.abs() + n.z.abs()).max(1e-12);
        let (x, y) = if p.z >= 0.0 { (p.x, p.y) } else { ((1.0 - p.y.abs()) * 1f32.copysign(p.x), (1.0 - p.x.abs()) * 1f32.copysign(p.y)) };
        self.normal = [x, y].map(|c| (c.clamp(-1.0, 1.0) * 127.0).round() as i8);
    }
    /// Axes from the longest to the shortest: `(direction, standard deviation)`.
    fn axes(&self) -> [(Vec3, f32); 3] {
        let (r, s) = (Mat3::from_quat(self.rotation()), self.scale());
        let mut a = [(r.x_axis, s.x), (r.y_axis, s.y), (r.z_axis, s.z)];
        a.sort_by(|a, b| b.1.total_cmp(&a.1));
        a
    }
}

/// The closed mesh around the solid parts of a capture, in the capture's units.
#[derive(Clone, Debug, Default)]
pub struct Proxy {
    pub positions: Vec<[f32; 3]>,
    /// Derived from the triangles.
    pub normals: Vec<[f32; 3]>,
    /// sRGB colour of the capture around each vertex.
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
}

/// A capture in its own units (metres once multiplied by the object's `scale`): Y up, floor at
/// y = 0, centred on the origin.
#[derive(Clone, Debug, Default)]
pub struct SplatCloud {
    pub splats: Vec<Splat>,
    pub proxy: Proxy,
    /// Edge of the voxels the proxy was made from: how far it can be from the real surface.
    pub voxel: f32,
    /// Box around the proxy.
    pub min: Vec3,
    pub max: Vec3,
    /// Content hash.
    pub hash: u64,
}

impl PartialEq for SplatCloud {
    fn eq(&self, o: &Self) -> bool {
        self.hash == o.hash && self.splats.len() == o.splats.len()
    }
}

/// Box in the object's axes, in metres from its origin, that hides part of a capture: what is
/// inside it (an old stage, the seats) or, with `keep_inside`, everything outside it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplatCut {
    pub min: Vec3,
    pub max: Vec3,
    #[serde(default)]
    pub keep_inside: bool,
}

/// Whether `cuts` leave the point `p` (object axes, metres).
pub fn kept(cuts: &[SplatCut], p: Vec3) -> bool {
    cuts.iter().all(|c| (p.cmpge(c.min).all() && p.cmple(c.max).all()) == c.keep_inside)
}

// ---------------------------------------------------------------------------- file formats

/// Reads a capture by its content (`ext` decides only for the headerless `.splat`), levels it and
/// builds its proxy.
pub fn load(bytes: &[u8], ext: &str) -> Result<SplatCloud, String> {
    // Photogrammetry files (.ply, .splat) keep the cameras' axes: Y points down. SPZ is Y up.
    // Undone with a turn about X, not a mirror: text in the capture must stay readable.
    let flip = Quat::from_rotation_x(std::f32::consts::PI);
    let (splats, turn) = if bytes.starts_with(b"ply") {
        (parse_ply(bytes)?, flip)
    } else if bytes.starts_with(b"NGSP") || bytes.starts_with(&[0x1f, 0x8b]) {
        (parse_spz(bytes)?, Quat::IDENTITY)
    } else if ext.eq_ignore_ascii_case("splat") {
        (parse_splat(bytes)?, flip)
    } else {
        return Err(t!("unknown format: use .ply, .splat or .spz").into());
    };
    SplatCloud::build(splats, turn)
}

/// Reads and imports the capture at `path`.
pub fn load_file(path: &Path) -> Result<SplatCloud, String> {
    let fail = |e: std::io::Error| tf!("cannot read {path}: {e}", path = path.display(), e = e);
    if std::fs::metadata(path).map_err(fail)?.len() > MAX_FILE_BYTES {
        return Err(tf!("{path} is larger than 4 GB", path = path.display()));
    }
    load(&std::fs::read(path).map_err(fail)?, path.extension().and_then(|e| e.to_str()).unwrap_or_default())
}

/// `scale` holds standard deviations; `None` for a splat nobody could see or that is corrupt.
fn splat(pos: [f32; 3], rgb: [f32; 3], opacity: f32, scale: [f32; 3], rot: Quat) -> Option<Splat> {
    // Past 1e9 a position would overflow when the capture is centred and levelled.
    let finite = rgb.iter().chain(&scale).chain([&opacity]).all(|v| v.is_finite()) && pos.iter().all(|p| p.abs() < 1e9);
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if !finite || !rot.is_finite() || rot.length_squared() < 1e-12 || a == 0 {
        return None;
    }
    let c = rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut s = Splat { pos, color: [c[0], c[1], c[2], a], scale: scale.map(encode_scale), ..Default::default() };
    s.set_rotation(rot);
    Some(s)
}

/// Zeroth spherical harmonic to colour.
const SH0: f32 = 0.282_094_8;

fn check_count(n: usize) -> Result<(), String> {
    match n {
        0 => Err(t!("the capture is empty").into()),
        n if n > MAX_SPLATS => Err(tf!("the capture has {n} splats; the maximum is {max}", n = n, max = MAX_SPLATS)),
        _ => Ok(()),
    }
}

/// Binary little-endian PLY as written by 3D gaussian splatting trainers.
// shortcut: view-dependent colour (higher spherical harmonics) is dropped, the base colour is what
// the show lights shade; keep it if captures must show their own reflections.
fn parse_ply(bytes: &[u8]) -> Result<Vec<Splat>, String> {
    const END: &[u8] = b"end_header";
    let head = &bytes[..bytes.len().min(64 << 10)];
    let end = head.windows(END.len()).position(|w| w == END).ok_or(t!("PLY without a header"))?;
    let data = &bytes[end + bytes[end..].iter().position(|&b| b == b'\n').ok_or(t!("PLY without data"))? + 1..];
    let header = std::str::from_utf8(&bytes[..end]).map_err(|_| "cabecera PLY corrupta")?;
    if !header.contains("format binary_little_endian") {
        return Err(t!("only binary PLY files are supported (binary_little_endian)").into());
    }
    if header.contains("element chunk") {
        return Err(t!("compressed SuperSplat PLY: export it as a plain PLY or as .spz").into());
    }
    let (mut count, mut stride, mut in_vertex) = (None, 0usize, false);
    let mut at: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for line in header.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.as_slice() {
            ["element", name, n] => {
                let n: usize = n.parse().map_err(|_| "cabecera PLY corrupta")?;
                in_vertex = *name == "vertex";
                if in_vertex {
                    count = Some(n);
                } else if count.is_none() && n > 0 {
                    return Err(t!("PLY with other elements before the vertices").into());
                }
            }
            ["property", "list", ..] if in_vertex => return Err(t!("PLY with lists in the vertices").into()),
            ["property", ty, name] if in_vertex => {
                at.insert(name, (stride, ty));
                stride += match *ty {
                    "char" | "uchar" | "int8" | "uint8" => 1,
                    "short" | "ushort" | "int16" | "uint16" => 2,
                    "int" | "uint" | "float" | "int32" | "uint32" | "float32" => 4,
                    "double" | "float64" => 8,
                    t => return Err(tf!("unknown PLY type: {t}", t = t)),
                };
            }
            _ => {}
        }
    }
    let col = |name: &str| match at.get(name) {
        Some(&(o, "float" | "float32")) => Ok(o),
        Some(_) => Err(tf!("the PLY property {name} must be float", name = name)),
        None => Err(tf!("the PLY is not a gaussian splat: {name} is missing (is it a point cloud?)", name = name)),
    };
    let cols = |names: [&str; 3]| -> Result<[usize; 3], String> { Ok([col(names[0])?, col(names[1])?, col(names[2])?]) };
    let (pos, dc, scale) = (cols(["x", "y", "z"])?, cols(["f_dc_0", "f_dc_1", "f_dc_2"])?, cols(["scale_0", "scale_1", "scale_2"])?);
    let (opacity, rot) = (col("opacity")?, [col("rot_1")?, col("rot_2")?, col("rot_3")?, col("rot_0")?]);
    let count = count.unwrap_or(0);
    check_count(count)?;
    if data.len() < count * stride {
        return Err(t!("truncated PLY").into());
    }
    Ok(data
        .chunks_exact(stride)
        .take(count)
        .filter_map(|r| {
            let f = |o: usize| f32::from_le_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]]);
            let alpha = 1.0 / (1.0 + (-f(opacity)).exp());
            splat(pos.map(f), dc.map(|o| 0.5 + SH0 * f(o)), alpha, scale.map(|o| f(o).exp()), Quat::from_array(rot.map(f)))
        })
        .collect())
}

/// The 32-byte records of antimatter15's `.splat`: position, scale, RGBA8, quaternion wxyz.
fn parse_splat(bytes: &[u8]) -> Result<Vec<Splat>, String> {
    let (rows, rest) = bytes.as_chunks::<32>();
    if !rest.is_empty() {
        return Err(t!("corrupt .splat: the size is not a multiple of 32").into());
    }
    check_count(rows.len())?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let f = |i: usize| f32::from_le_bytes([r[i * 4], r[i * 4 + 1], r[i * 4 + 2], r[i * 4 + 3]]);
            let c = |i: usize| r[24 + i] as f32 / 255.0;
            let q = |i: usize| (r[28 + i] as f32 - 128.0) / 128.0;
            splat([f(0), f(1), f(2)], [c(0), c(1), c(2)], c(3), [f(3), f(4), f(5)], Quat::from_xyzw(q(1), q(2), q(3), q(0)))
        })
        .collect())
}

/// Niantic SPZ: one gzip stream up to version 3, one zstd stream per attribute in version 4.
fn parse_spz(bytes: &[u8]) -> Result<Vec<Splat>, String> {
    let short = || t!("truncated SPZ").to_string();
    let bad = |e: &dyn std::fmt::Display| tf!("corrupt SPZ: {e}", e = e);
    let u32_at =
        |b: &[u8], o: usize| b.get(o..o.saturating_add(4)).map(|s| u32::from_le_bytes(s.try_into().expect("4 bytes"))).ok_or_else(short);
    // Bytes per splat of its position, opacity, colour, scale and rotation, in file order.
    let sizes = |v: u32| [9, 1, 3, 3, if v >= 3 { 4 } else { 3 }];
    let mut data = Vec::new();
    let (version, n, fraction);
    if bytes.starts_with(b"NGSP") {
        let head = bytes.get(..32).ok_or_else(short)?;
        (version, n, fraction) = (u32_at(head, 4)?, u32_at(head, 8)? as usize, head[13]);
        let streams = head[15] as usize;
        if version != 4 || streams < 5 {
            return Err(tf!("SPZ version {version} is not supported", version = version));
        }
        check_count(n)?;
        let toc = u32_at(head, 16)? as usize;
        let mut at = toc + streams * 16;
        for (k, size) in sizes(version).into_iter().enumerate() {
            let entry = toc + k * 16;
            if u32_at(bytes, entry + 4)? != 0 {
                return Err(short());
            }
            let end = at + u32_at(bytes, entry)? as usize;
            let packed = bytes.get(at..end).ok_or_else(short)?;
            let before = data.len();
            let stream = ruzstd::decoding::StreamingDecoder::new(packed).map_err(|e| bad(&e))?;
            stream.take((n * size) as u64).read_to_end(&mut data).map_err(|e| bad(&e))?;
            if data.len() - before != n * size {
                return Err(short());
            }
            at = end;
        }
    } else {
        let mut gz = flate2::read::GzDecoder::new(bytes);
        let mut head = [0u8; 16];
        gz.read_exact(&mut head).map_err(|e| bad(&e))?;
        (version, n, fraction) = (u32_at(&head, 4)?, u32_at(&head, 8)? as usize, head[13]);
        // Version 1 was never released.
        if &head[..4] != b"NGSP" || !(2..=3).contains(&version) {
            return Err(t!("the compressed file is not a supported SPZ").into());
        }
        check_count(n)?;
        let want = n * sizes(version).iter().sum::<usize>();
        gz.take(want as u64).read_to_end(&mut data).map_err(|e| bad(&e))?;
        if data.len() != want {
            return Err(short());
        }
    }
    if fraction > 23 {
        return Err(bad(&t!("position scale")));
    }
    let [sp, sa, sc, ss, sr] = sizes(version);
    let (pos, rest) = data.split_at(n * sp);
    let (alpha, rest) = rest.split_at(n * sa);
    let (color, rest) = rest.split_at(n * sc);
    let (scale, rot) = rest.split_at(n * ss);
    let unit = 1.0 / (1u32 << fraction) as f32;
    Ok((0..n)
        .filter_map(|i| {
            // 24-bit signed fixed point: read shifted up and shifted back to extend the sign.
            let p = |k: usize| {
                let b = &pos[i * 9 + k * 3..][..3];
                (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 * unit
            };
            let c = |k: usize| 0.5 + SH0 * (color[i * 3 + k] as f32 / 255.0 - 0.5) / 0.15;
            let s = |k: usize| (scale[i * 3 + k] as f32 / 16.0 - 10.0).exp();
            let r = &rot[i * sr..][..sr];
            let q = if sr == 3 {
                let v = Vec3::new(r[0] as f32, r[1] as f32, r[2] as f32) / 127.5 - 1.0;
                Quat::from_xyzw(v.x, v.y, v.z, (1.0 - v.length_squared()).max(0.0).sqrt())
            } else {
                smallest_three(u32::from_le_bytes([r[0], r[1], r[2], r[3]]))
            };
            splat([p(0), p(1), p(2)], [c(0), c(1), c(2)], alpha[i] as f32 / 255.0, [s(0), s(1), s(2)], q)
        })
        .collect())
}

/// Quaternion xyzw without its largest component (index in the top 2 bits), 9 bits + sign each.
fn smallest_three(mut v: u32) -> Quat {
    let largest = (v >> 30) as usize;
    let mut q = [0.0f32; 4];
    let mut sum = 0.0;
    for k in (0..4).rev().filter(|&k| k != largest) {
        let mag = (v & 511) as f32 / 511.0 * std::f32::consts::FRAC_1_SQRT_2;
        q[k] = if v & 512 != 0 { -mag } else { mag };
        sum += q[k] * q[k];
        v >>= 10;
    }
    q[largest] = (1.0f32 - sum).max(0.0).sqrt();
    Quat::from_array(q)
}

// ---------------------------------------------------------------------------- voxels

/// Dense grid over the part of the capture worth a proxy.
struct Grid {
    lo: Vec3,
    cell: f32,
    dim: [usize; 3],
}

impl Grid {
    fn at(&self, x: usize, y: usize, z: usize) -> usize {
        (z * self.dim[1] + y) * self.dim[0] + x
    }
    fn index(&self, p: Vec3) -> Option<usize> {
        let g = ((p - self.lo) / self.cell).floor();
        let inside = g.cmpge(Vec3::ZERO).all() && (0..3).all(|k| g[k] < self.dim[k] as f32);
        inside.then(|| self.at(g.x as usize, g.y as usize, g.z as usize))
    }
    fn coords(&self, i: usize) -> [usize; 3] {
        [i % self.dim[0], i / self.dim[0] % self.dim[1], i / self.dim[0] / self.dim[1]]
    }
    /// Calls `f` for the cells within `r` of cell `i`, itself included.
    fn around(&self, i: usize, r: usize, mut f: impl FnMut(usize)) {
        let c = self.coords(i);
        let span = |k: usize| c[k].saturating_sub(r)..=(c[k] + r).min(self.dim[k] - 1);
        for z in span(2) {
            for y in span(1) {
                for x in span(0) {
                    f(self.at(x, y, z));
                }
            }
        }
    }
    /// Calls `f(cell, coverage, point)` for points spread over the disc of a splat's two long axes.
    fn footprint(&self, s: &Splat, mut f: impl FnMut(usize, f32, Vec3)) {
        let [(u, su), (v, sv), _] = s.axes();
        // A splat a quarter of the venue wide is sky or haze in the capture, not a surface.
        if su > self.cell * GRID / 4.0 {
            return;
        }
        let steps = |sd: f32| (2.5 * sd / self.cell).ceil().max(1.0) as usize;
        let (nu, nv) = (steps(su), steps(sv));
        let (du, dv) = (2.5 * su / nu as f32, 2.5 * sv / nv as f32);
        let cover = s.opacity() * (du * dv / (self.cell * self.cell)).min(1.0);
        for j in 0..nv {
            for i in 0..nu {
                let (a, b) = ((i as f32 + 0.5) * du - 1.25 * su, (j as f32 + 0.5) * dv - 1.25 * sv);
                let p = s.pos() + u * a + v * b;
                if let Some(c) = self.index(p) {
                    f(c, cover * (-0.5 * ((a / su).powi(2) + (b / sv).powi(2))).exp(), p);
                }
            }
        }
    }
}

/// What a solid voxel holds: weight, mean position and colour of its splats, and the surface normal.
struct Solid {
    sum: f32,
    pos: Vec3,
    color: Vec3,
    normal: Option<Vec3>,
}

/// Direction of least spread of a symmetric matrix, if the spread is clearly flat (Jacobi rotations).
fn flat_normal(mut m: [[f32; 3]; 3]) -> Option<Vec3> {
    let mut v = Mat3::IDENTITY.to_cols_array_2d();
    for _ in 0..6 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if m[p][q].abs() < 1e-9 {
                continue;
            }
            let (s, c) = (0.5 * (2.0 * m[p][q]).atan2(m[q][q] - m[p][p])).sin_cos();
            for row in &mut m {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            }
            for k in 0..3 {
                (m[p][k], m[q][k]) = (c * m[p][k] - s * m[q][k], s * m[p][k] + c * m[q][k]);
                (v[p][k], v[q][k]) = (c * v[p][k] - s * v[q][k], s * v[p][k] + c * v[q][k]);
            }
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| m[a][a].total_cmp(&m[b][b]));
    let [least, middle, _] = order;
    (m[least][least] < 0.35 * m[middle][middle]).then(|| Vec3::from(v[least]).normalize_or(Vec3::Y))
}

/// Value below which a fraction `q` of `v` lies.
fn percentile(v: &mut [f32], q: f32) -> f32 {
    let k = ((v.len() - 1) as f32 * q) as usize;
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

impl SplatCloud {
    /// Turns `splats` (`turn` puts their up axis roughly up), levels them and builds the proxy.
    fn build(splats: Vec<Splat>, turn: Quat) -> Result<Self, String> {
        check_count(splats.len())?;
        let mut c = Self { splats, ..Default::default() };
        c.turn(turn);
        // Survey coordinates (hundreds of km) would eat the precision of everything after this.
        let mid = c.bounds(0.5, 0.5).0;
        c.shift(-mid);
        c.analyse()?;
        let (q, shift) = c.level();
        c.turn(q);
        c.shift(shift);
        // Again on the levelled capture: voxels along the walls make a flatter proxy.
        c.analyse()?;
        Ok(c.finish())
    }

    /// The same capture turned and levelled again, for one whose up axis was guessed wrong.
    pub fn turned(&self, turn: Quat) -> Result<Self, String> {
        Self::build(self.splats.clone(), turn)
    }

    /// Fills in what is derived from the splats and the proxy.
    fn finish(mut self) -> Self {
        // FNV-1a over 8-byte words.
        let step = |h: u64, b: &[u8; 8]| (h ^ u64::from_le_bytes(*b)).wrapping_mul(0x100_0000_01b3).rotate_left(23);
        self.hash = bytemuck::cast_slice::<_, u8>(&self.splats).as_chunks::<8>().0.iter().fold(0xcbf2_9ce4_8422_2325, step);
        self.proxy.normals = crate::model::face_normals(&self.proxy.positions, &self.proxy.indices);
        (self.min, self.max) = self.proxy_box(Quat::IDENTITY);
        self
    }

    fn turn(&mut self, q: Quat) {
        for s in &mut self.splats {
            s.pos = (q * s.pos()).into();
            s.set_rotation(q * s.rotation());
        }
    }

    fn shift(&mut self, d: Vec3) {
        for s in &mut self.splats {
            s.pos = (s.pos() + d).into();
        }
    }

    /// Box around the proxy turned by `q`.
    fn proxy_box(&self, q: Quat) -> (Vec3, Vec3) {
        self.proxy.positions.iter().map(|&p| q * Vec3::from(p)).fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)))
    }

    /// Box holding the solid splats between two percentiles of each axis: captures trail stray
    /// splats far outside the venue.
    fn bounds(&self, lo: f32, hi: f32) -> (Vec3, Vec3) {
        let step = (self.splats.len() / 400_000).max(1);
        let mut v: Vec<&Splat> = self.splats.iter().step_by(step).filter(|s| s.opacity() > 0.3).collect();
        if v.is_empty() {
            v = self.splats.iter().step_by(step).collect();
        }
        let (mut a, mut b) = (Vec3::ZERO, Vec3::ZERO);
        for k in 0..3 {
            let mut axis: Vec<f32> = v.iter().map(|s| s.pos[k]).collect();
            (a[k], b[k]) = (percentile(&mut axis, lo), percentile(&mut axis, hi));
        }
        (a, b)
    }

    /// Voxelises the capture: per-splat surface normals and the proxy mesh.
    fn analyse(&mut self) -> Result<(), String> {
        let (lo, hi) = self.bounds(0.02, 0.98);
        let pad = (hi - lo) * 0.15 + (hi - lo).max_element() * 0.02;
        let (lo, hi) = (lo - pad, hi + pad);
        let side = (hi - lo).max_element();
        if !(side.is_finite() && side > 1e-4) {
            return Err(t!("the capture has no size").into());
        }
        let mut cell = side / GRID;
        loop {
            let d = ((hi - lo) / cell).ceil();
            let grid = Grid { lo, cell, dim: [d.x, d.y, d.z].map(|n| (n as usize).max(1)) };
            let (index, solids) = self.solids(&grid);
            let proxy = surface_nets(&grid, &index, &solids);
            if proxy.indices.is_empty() {
                return Err(t!("no solid surfaces found in the capture").into());
            }
            if proxy.indices.len() / 3 > MAX_PROXY_TRIANGLES {
                cell *= 1.3;
                continue;
            }
            for s in &mut self.splats {
                let n = grid.index(s.pos()).and_then(|i| solids.get(index[i] as usize)).and_then(|v| v.normal);
                s.set_normal(n.unwrap_or_else(|| s.axes()[2].0));
            }
            (self.proxy, self.voxel) = (proxy, cell);
            return Ok(());
        }
    }

    /// The solid voxels: per cell an index into them (`u32::MAX` = empty).
    fn solids(&self, grid: &Grid) -> (Vec<u32>, Vec<Solid>) {
        let mut cover = vec![0f32; grid.dim.iter().product()];
        for s in &self.splats {
            grid.footprint(s, |i, w, _| cover[i] += w);
        }
        let mut index: Vec<u32> = cover.iter().map(|&c| if c >= SOLID { 0 } else { u32::MAX }).collect();
        drop(cover);
        // Drop floaters: clumps of voxels too small to be part of the venue.
        let least = (index.iter().filter(|&&i| i == 0).count() / 2000).clamp(1, 60);
        let mut seen = vec![false; index.len()];
        let mut clump = Vec::new();
        for start in 0..index.len() {
            if index[start] != 0 || seen[start] {
                continue;
            }
            clump.clear();
            clump.push(start);
            seen[start] = true;
            let mut k = 0;
            while k < clump.len() {
                grid.around(clump[k], 1, |j| {
                    if index[j] == 0 && !seen[j] {
                        seen[j] = true;
                        clump.push(j);
                    }
                });
                k += 1;
            }
            if clump.len() < least {
                clump.iter().for_each(|&j| index[j] = u32::MAX);
            }
        }
        let mut solids = Vec::new();
        for i in index.iter_mut().filter(|i| **i == 0) {
            *i = solids.len() as u32;
            solids.push(Solid { sum: 0.0, pos: Vec3::ZERO, color: Vec3::ZERO, normal: None });
        }
        for s in &self.splats {
            let c = Vec3::new(s.color[0] as f32, s.color[1] as f32, s.color[2] as f32);
            grid.footprint(s, |i, w, p| {
                if let Some(v) = solids.get_mut(index[i] as usize) {
                    v.sum += w;
                    v.pos += p * w;
                    v.color += c * w;
                }
            });
        }
        for v in &mut solids {
            (v.pos, v.color) = (v.pos / v.sum, v.color / v.sum);
        }
        let normals = voxel_normals(grid, &index, &solids);
        for (v, n) in solids.iter_mut().zip(normals) {
            v.normal = n;
        }
        (index, solids)
    }

    /// Turn, then shift, that put the floor at y = 0, the walls along X and Z and the venue over
    /// the origin. Expects the up axis within ~30° of Y.
    fn level(&self) -> (Quat, Vec3) {
        let (lo, hi) = self.proxy_box(Quat::IDENTITY);
        let step = (self.splats.len() / 500_000).max(1);
        // Solid splats inside the venue: position, normal and area.
        let flat: Vec<(Vec3, Vec3, f32)> = self
            .splats
            .iter()
            .step_by(step)
            .filter(|s| s.opacity() > 0.3 && s.pos().cmpge(lo).all() && s.pos().cmple(hi).all())
            .map(|s| {
                let a = s.axes();
                (s.pos(), s.normal(), (a[0].1 * a[1].1).min(self.voxel * self.voxel) * s.opacity())
            })
            .collect();
        // Up = mean of the near-vertical normals, narrowing in on the biggest level surfaces.
        let mut up = Vec3::Y;
        for limit in [30f32, 20.0, 10.0, 5.0, 3.0] {
            let cos = limit.to_radians().cos();
            let level = flat.iter().filter(|(_, n, _)| n.dot(up).abs() > cos);
            up = level.map(|(_, n, w)| *n * n.dot(up).signum() * *w).sum::<Vec3>().try_normalize().unwrap_or(up);
        }
        // A street or a square may slope, walls do not: where there are enough, they say what is up.
        let slope = up;
        let up = self.plumb(lo, hi, up).unwrap_or(up);
        let tilt = Quat::from_rotation_arc(up, Vec3::Y);
        // Walls repeat every 90°: average their headings at four times the angle.
        let walls = flat.iter().filter(|(_, n, _)| n.dot(up).abs() < 0.1).fold(glam::Vec2::ZERO, |sum, (_, n, w)| {
            let n = tilt * *n;
            sum + glam::Vec2::from_angle(4.0 * n.z.atan2(n.x)) * *w
        });
        let turn = Quat::from_rotation_y(walls.y.atan2(walls.x) / 4.0) * tilt;
        // Floor: the lowest height, square to its own slope, where a good part of the level surface sits.
        let bin = self.voxel * 0.5;
        let mut heights: BTreeMap<i32, f32> = BTreeMap::new();
        for (p, _, w) in flat.iter().filter(|(_, n, _)| n.dot(slope).abs() > 0.97) {
            *heights.entry((p.dot(slope) / bin).floor() as i32).or_default() += *w;
        }
        let near = |b: i32| [b - 1, b, b + 1].map(|b| (b, heights.get(&b).copied().unwrap_or(0.0)));
        let weight = |b: i32| near(b).iter().map(|(_, w)| w).sum::<f32>();
        let peak = heights.keys().map(|&b| weight(b)).fold(0.0, f32::max);
        let floor = heights
            .keys()
            .find(|&&b| weight(b) > 0.3 * peak && weight(b) >= weight(b + 1))
            .map(|&b| near(b).iter().map(|(b, w)| (*b as f32 + 0.5) * bin * w).sum::<f32>() / weight(b));
        let (a, b) = self.proxy_box(turn);
        let mid = (a + b) / 2.0;
        // Its height in the middle of the venue.
        let g = turn * slope;
        let y = floor.map_or(a.y, |f| (f - g.x * mid.x - g.z * mid.z) / g.y);
        (turn, -Vec3::new(mid.x, y, mid.z))
    }

    /// The vertical the walls inside `lo..hi` agree on, near `up`; `None` without enough of them in
    /// two directions. Planes fitted to patches of wall are far more exact than single splats.
    fn plumb(&self, lo: Vec3, hi: Vec3, up: Vec3) -> Option<Vec3> {
        let cell = (hi - lo).max_element() / 64.0;
        // The walls of a room are the very edge of the box.
        let (lo, hi) = (lo - cell, hi + cell);
        let mut patches: HashMap<[i32; 3], (u32, f32, Vec3, Mat3)> = HashMap::new();
        for s in self.splats.iter().filter(|s| s.opacity() > 0.1 && s.pos().cmpge(lo).all() && s.pos().cmple(hi).all()) {
            let at = ((s.pos() - lo) / cell).floor();
            let d = (s.pos() - lo) / cell - at - 0.5;
            let p = patches.entry(at.as_ivec3().to_array()).or_insert((0, 0.0, Vec3::ZERO, Mat3::ZERO));
            let w = s.opacity();
            *p = (p.0 + 1, p.1 + w, p.2 + d * w, p.3 + Mat3::from_cols(d * d.x, d * d.y, d * d.z) * w);
        }
        let planes: Vec<Vec3> = patches
            .values()
            .filter(|p| p.0 > 40)
            .filter_map(|(_, n, sum, sq)| {
                let m = *sum / *n;
                let (normal, thin, wide) =
                    least_axis(*sq * (1.0 / n) - Mat3::from_cols(m * m.x, m * m.y, m * m.z), Vec3::new(0.6, 0.5, 0.62));
                (thin < 0.08 * wide && wide > 0.0225).then_some(normal)
            })
            .collect();
        let mut best = up;
        let mut fit = None;
        for limit in [15f32, 10.0, 6.0, 4.0, 3.0, 3.0] {
            let walls: Vec<Vec3> = planes.iter().copied().filter(|n| n.dot(best).abs() < limit.to_radians().sin()).collect();
            if walls.len() < 40 {
                return None;
            }
            let sum = walls.iter().fold(Mat3::ZERO, |a, &n| a + Mat3::from_cols(n * n.x, n * n.y, n * n.z));
            let (axis, _, second) = least_axis(sum * (1.0 / walls.len() as f32), best);
            best = axis * axis.dot(up).signum();
            fit = (second > 0.1 && best.dot(up) > 15f32.to_radians().cos()).then_some(best);
        }
        fit
    }

    /// Splats crossed by parallel lines through `origins` (capture units, `dir` unit): for each
    /// line, unsorted `(distance along it, opacity)`, behind the origin too.
    pub(crate) fn hits(&self, origins: &[Vec3], dir: Vec3, cuts: &[SplatCut], scale: f32) -> Vec<Vec<(f32, f32)>> {
        let mut out = vec![Vec::new(); origins.len()];
        // The lines seen end on, binned in a grid, so each splat only looks at the ones near it.
        let (u, v) = dir.any_orthonormal_pair();
        let flat = |p: Vec3| Vec2::new(p.dot(u), p.dot(v));
        let at: Vec<Vec2> = origins.iter().map(|&o| flat(o)).collect();
        let (lo, hi) = at.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        let n = (origins.len() as f32).sqrt().ceil().clamp(1.0, 64.0);
        let cell = ((hi - lo) / n).max(Vec2::splat(1e-6));
        let bin = |p: Vec2| ((p - lo) / cell).clamp(Vec2::ZERO, Vec2::splat(n - 1.0)).as_uvec2();
        let n = n as u32;
        let mut bins: Vec<Vec<usize>> = vec![Vec::new(); (n * n) as usize];
        for (i, &p) in at.iter().enumerate() {
            let b = bin(p);
            bins[(b.y * n + b.x) as usize].push(i);
        }
        for s in &self.splats {
            let p = flat(s.pos());
            let reach = 3.0 * decode_scale(s.scale[0].max(s.scale[1]).max(s.scale[2]));
            if p.cmplt(lo - reach).any() || p.cmpgt(hi + reach).any() || !kept(cuts, s.pos() * scale) {
                continue;
            }
            // In the splat's own space it is a unit ball.
            let (inv, sd) = (s.rotation().conjugate(), s.scale());
            let d = inv * dir / sd;
            let (a, b) = (bin(p - reach), bin(p + reach));
            for i in (a.y..=b.y).flat_map(|y| (a.x..=b.x).map(move |x| (y * n + x) as usize)).flat_map(|b| &bins[b]) {
                if at[*i].distance_squared(p) > reach * reach {
                    continue;
                }
                let o = inv * (origins[*i] - s.pos()) / sd;
                let t = -o.dot(d) / d.length_squared();
                let r2 = (o + d * t).length_squared();
                if r2 < 8.0 {
                    out[*i].push((t, s.opacity() * (-0.5 * r2).exp()));
                }
            }
        }
        out
    }

    /// Distance along the ray (capture units; `dir` unit) to what the camera would see: where the
    /// splats in front add up to half opaque. `cuts` are in metres, `scale` metres per unit.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, cuts: &[SplatCut], scale: f32) -> Option<f32> {
        let mut hits = self.hits(&[origin], dir, cuts, scale).remove(0);
        hits.retain(|h| h.0 > 0.0);
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut clear = 1.0;
        hits.into_iter()
            .find(|(_, a)| {
                clear *= 1.0 - a;
                clear < 0.5
            })
            .map(|(t, _)| t)
    }
}

/// Normal of each solid voxel: the thin direction of the surface through its neighbourhood.
fn voxel_normals(grid: &Grid, index: &[u32], solids: &[Solid]) -> Vec<Option<Vec3>> {
    let normal = |&i: &usize| {
        let mut near = [Vec3::ZERO; 125];
        let mut n = 0;
        grid.around(i, 2, |j| {
            if let Some(v) = solids.get(index[j] as usize) {
                near[n] = v.pos;
                n += 1;
            }
        });
        let near = &near[..n];
        let mean = near.iter().sum::<Vec3>() / n as f32;
        let mut m = [[0.0; 3]; 3];
        for p in near {
            let d = (*p - mean) / grid.cell;
            for a in 0..3 {
                for b in 0..3 {
                    m[a][b] += d[a] * d[b];
                }
            }
        }
        if n < 4 { None } else { flat_normal(m) }
    };
    let cells: Vec<usize> = (0..index.len()).filter(|&i| index[i] != u32::MAX).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        let normal = &normal;
        let jobs: Vec<_> =
            cells.chunks(cells.len().div_ceil(threads).max(1)).map(|c| s.spawn(move || c.iter().map(normal).collect::<Vec<_>>())).collect();
        jobs.into_iter().flat_map(|j| j.join().expect("voxel normals")).collect()
    })
}

/// The boundary of the solid voxels as a closed mesh: one vertex per group of 2×2×2 voxels with
/// both kinds, one quad per pair of solid and empty neighbours, then a light smoothing.
fn surface_nets(grid: &Grid, index: &[u32], solids: &[Solid]) -> Proxy {
    let voxel = |p: [isize; 3]| {
        let inside = (0..3).all(|k| p[k] >= 0 && p[k] < grid.dim[k] as isize);
        if inside { index[grid.at(p[0] as usize, p[1] as usize, p[2] as usize)] } else { u32::MAX }
    };
    let mut p = Proxy::default();
    let mut corner: std::collections::HashMap<[isize; 3], u32> = Default::default();
    // Vertex of the group whose far corner is voxel `c`: the mean of its solid-empty edge middles.
    let mut vertex = |p: &mut Proxy, c: [isize; 3]| {
        *corner.entry(c).or_insert_with(|| {
            let at = |k: usize| Vec3::new((k & 1) as f32, (k >> 1 & 1) as f32, (k >> 2) as f32);
            let v: [u32; 8] = std::array::from_fn(|k| {
                voxel([c[0] - 1 + (k & 1) as isize, c[1] - 1 + (k >> 1 & 1) as isize, c[2] - 1 + (k >> 2) as isize])
            });
            let (mut sum, mut n) = (Vec3::ZERO, 0.0);
            for a in 0..8usize {
                for b in [a | 1, a | 2, a | 4] {
                    if b != a && (v[a] == u32::MAX) != (v[b] == u32::MAX) {
                        sum += (at(a) + at(b)) / 2.0;
                        n += 1.0;
                    }
                }
            }
            let base = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) - 0.5;
            p.positions.push((grid.lo + (base + sum / n) * grid.cell).into());
            let near: Vec<Vec3> = v.iter().filter_map(|&i| solids.get(i as usize)).map(|s| s.color).collect();
            let color = near.iter().sum::<Vec3>() / near.len() as f32;
            p.colors.push([color.x as u8, color.y as u8, color.z as u8, 255]);
            p.positions.len() as u32 - 1
        })
    };
    for i in (0..index.len()).filter(|&i| index[i] != u32::MAX) {
        let c = grid.coords(i).map(|n| n as isize);
        for axis in 0..3 {
            for side in [0isize, 1] {
                let mut n = c;
                n[axis] += 2 * side - 1;
                if voxel(n) != u32::MAX {
                    continue;
                }
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let q = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(a, b)| {
                    let mut k = c;
                    k[axis] += side;
                    k[u] += a;
                    k[v] += b;
                    vertex(&mut p, k)
                });
                // (u, v, axis) is right-handed: this order faces +axis.
                let [a, b, c, d] = if side == 1 { q } else { [q[0], q[3], q[2], q[1]] };
                p.indices.extend([a, b, c, a, c, d]);
            }
        }
    }
    for _ in 0..2 {
        let mut sum = vec![(Vec3::ZERO, 0.0f32); p.positions.len()];
        for t in p.indices.chunks(3) {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let s = &mut sum[a as usize];
                *s = (s.0 + Vec3::from(p.positions[b as usize]), s.1 + 1.0);
            }
        }
        for (v, (s, n)) in p.positions.iter_mut().zip(sum) {
            *v = ((Vec3::from(*v) + s / n.max(1.0)) / 2.0).into();
        }
    }
    p
}

// ---------------------------------------------------------------------------- scene

/// Ids name a file: letters, digits, `-` and `_` only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 120 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The scene's copy of `cloud` if it has one, else a new id and the command that adds it.
fn asset_for(scene: &Scene, name: &str, cloud: SplatCloud, cmds: &mut Vec<Command>) -> String {
    let suffix = format!("-{:016x}", cloud.hash);
    if let Some(k) = scene.splats.keys().find(|k| k.ends_with(&suffix)) {
        return k.clone();
    }
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(60).collect();
    let id = name + &suffix;
    cmds.push(Command::AddSplat { id: id.clone(), cloud: Arc::new(cloud) });
    id
}

/// Commands that add the capture to the show and insert an object showing it.
pub fn import_commands(scene: &Scene, name: &str, cloud: SplatCloud, transform: Transform, scale: f32) -> Vec<Command> {
    let mut cmds = Vec::new();
    let asset = asset_for(scene, name, cloud, &mut cmds);
    let kind = ObjectKind::Splat { asset, scale, light_lux: DEFAULT_LIGHT_LUX, gain: 1.0, show_proxy: false, cuts: Vec::new() };
    let mut object = SceneObject::new(name, transform, kind);
    // The venue fills the view: locked, it is not picked or dragged by accident.
    object.locked = true;
    cmds.push(Command::Insert { object, index: None });
    cmds
}

/// Commands that show `cloud`, the capture `was` turned and levelled again (`SplatCloud::turned`),
/// in its place. Its cuts go: they were placed on the old axes.
pub fn turn_commands(scene: &Scene, id: ObjectId, was: &str, cloud: SplatCloud) -> Result<Vec<Command>, String> {
    let mut kind = scene.get(id).ok_or(t!("object not found"))?.kind.clone();
    let ObjectKind::Splat { asset, cuts, .. } = &mut kind else { return Err(t!("it is not a captured environment").into()) };
    if asset != was {
        return Err(t!("the capture changed while it was being rotated").into());
    }
    let mut cmds = Vec::new();
    *asset = asset_for(scene, asset.rsplit_once('-').map_or(asset, |(n, _)| n), cloud, &mut cmds);
    cuts.clear();
    cmds.push(Command::SetKind { id, kind });
    Ok(cmds)
}

/// Commands that rescale a capture so that the world points `a` and `b`, marked on it, are
/// `metres` apart. The floor under them stays put.
pub fn calibrate_commands(scene: &Scene, id: ObjectId, a: Vec3, b: Vec3, metres: f32) -> Result<Vec<Command>, String> {
    let o = scene.get(id).ok_or(t!("object not found"))?;
    let mut kind = o.kind.clone();
    let ObjectKind::Splat { scale, cuts, .. } = &mut kind else { return Err(t!("it is not a captured environment").into()) };
    let now = a.distance(b);
    if !(metres.is_finite() && metres > 0.0 && now.is_finite() && now > 1e-4) {
        return Err(t!("mark two separate points and give a distance greater than zero").into());
    }
    let k = metres / now;
    *scale *= k;
    for c in cuts {
        (c.min, c.max) = (c.min * k, c.max * k);
    }
    let parent = o.parent.and_then(|p| scene.world_transform(p)).unwrap_or_default();
    let mut world = scene.world_transform(id).unwrap_or(o.transform);
    let mid = (a + b) / 2.0;
    let pivot = Vec3::new(mid.x, world.position.y, mid.z);
    world.position = pivot + (world.position - pivot) * k;
    Ok(vec![Command::SetKind { id, kind }, Command::SetTransform { id, transform: world.relative_to(parent) }])
}

/// Nearest visible capture surface along a world ray and its distance; `locked` includes locked
/// captures (to measure or place things on them, not to select them).
pub fn pick(scene: &Scene, origin: Vec3, dir: Vec3, locked: bool) -> Option<(ObjectId, f32)> {
    scene
        .objects
        .iter()
        .filter(|o| o.visible && (locked || !o.locked))
        .filter_map(|o| {
            let ObjectKind::Splat { asset, scale, cuts, .. } = &o.kind else { return None };
            let w = scene.world_transform(o.id)?;
            let inv = w.rotation().conjugate();
            let t = scene.splats.get(asset)?.raycast(inv * (origin - w.position) / *scale, inv * dir, cuts, *scale)?;
            Some((o.id, t * scale))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

// ---------------------------------------------------------------------------- files

fn file(project: &Path, id: &str) -> PathBuf {
    project.parent().unwrap_or(Path::new("")).join(FOLDER).join(format!("{id}.{EXTENSION}"))
}

fn used(scene: &Scene) -> std::collections::BTreeSet<&str> {
    scene
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Splat { asset, .. } => Some(asset.as_str()),
            _ => None,
        })
        .collect()
}

/// Writes the captures the scene uses next to `project`; one already there is left alone (its id
/// carries the content hash).
pub fn save_all(project: &Path, scene: &Scene) -> Result<(), String> {
    for (id, cloud) in used(scene).into_iter().filter_map(|id| Some((id, scene.splats.get(id)?))) {
        let path = file(project, id);
        let len = encoded_len(cloud) as u64;
        // A truncated copy is written again.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == len) {
            continue;
        }
        let fail = |e: std::io::Error| tf!("cannot write {path}: {e}", path = path.display(), e = e);
        std::fs::create_dir_all(path.parent().expect("inside the splats folder")).map_err(fail)?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, encode(cloud)).map_err(fail)?;
        std::fs::rename(&tmp, &path).map_err(fail)?;
    }
    Ok(())
}

/// Reads the captures the scene uses from next to `project`. A missing or damaged one does not
/// stop the show from opening: see `missing`.
pub fn load_all(project: &Path, scene: &mut Scene) {
    let ids: Vec<String> = used(scene).into_iter().filter(|id| valid_id(id)).map(str::to_owned).collect();
    for id in ids {
        let path = file(project, &id);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        if let Ok(cloud) = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| decode(&b)) {
            scene.splats.insert(id, Arc::new(cloud));
        }
    }
}

/// Deletes the captures saved next to `project` (a throwaway copy of a show, such as an autosave).
pub fn discard_all(project: &Path) {
    let folder = project.parent().unwrap_or(Path::new("")).join(FOLDER);
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()) {
        if f.extension().is_some_and(|e| e == EXTENSION) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Files of the captures the scene refers to but could not be read.
pub fn missing(scene: &Scene) -> Vec<String> {
    used(scene).into_iter().filter(|id| !scene.splats.contains_key(*id)).map(|id| format!("{FOLDER}/{id}.{EXTENSION}")).collect()
}

fn encoded_len(c: &SplatCloud) -> usize {
    24 + c.splats.len() * 32 + c.proxy.positions.len() * 16 + c.proxy.indices.len() * 4
}

fn encode(c: &SplatCloud) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded_len(c));
    out.extend(MAGIC);
    for n in [c.splats.len(), c.proxy.positions.len(), c.proxy.indices.len()] {
        out.extend((n as u32).to_le_bytes());
    }
    out.extend(c.voxel.to_le_bytes());
    out.extend(bytemuck::cast_slice::<_, u8>(&c.splats));
    out.extend(bytemuck::cast_slice::<_, u8>(&c.proxy.positions));
    out.extend(bytemuck::cast_slice::<_, u8>(&c.proxy.colors));
    out.extend(bytemuck::cast_slice::<_, u8>(&c.proxy.indices));
    out
}

fn decode(b: &[u8]) -> Result<SplatCloud, String> {
    let bad = || t!("damaged capture file").to_string();
    if b.len() < 24 || !b.starts_with(MAGIC) {
        return Err(bad());
    }
    let word = |i: usize| <[u8; 4]>::try_from(&b[8 + i * 4..12 + i * 4]).expect("4 bytes");
    let [n, nv, ni] = [word(0), word(1), word(2)].map(|w| u32::from_le_bytes(w) as usize);
    let voxel = f32::from_le_bytes(word(3));
    // Every vertex of the proxy is in some triangle.
    if n > MAX_SPLATS || ni > MAX_PROXY_TRIANGLES * 3 || nv > ni || !ni.is_multiple_of(3) || b.len() != 24 + n * 32 + nv * 16 + ni * 4 {
        return Err(bad());
    }
    let (splats, rest) = b[24..].split_at(n * 32);
    let (pos, rest) = rest.split_at(nv * 12);
    let (colors, indices) = rest.split_at(nv * 4);
    let c = SplatCloud {
        splats: bytemuck::pod_collect_to_vec(splats),
        voxel,
        proxy: Proxy {
            positions: bytemuck::pod_collect_to_vec(pos),
            colors: bytemuck::pod_collect_to_vec(colors),
            indices: bytemuck::pod_collect_to_vec(indices),
            normals: Vec::new(),
        },
        ..Default::default()
    };
    let finite =
        c.splats.iter().all(|s| s.pos().is_finite() && s.rot != [0; 4]) && c.proxy.positions.iter().all(|p| Vec3::from(*p).is_finite());
    if n == 0 || nv == 0 || !finite || !(voxel.is_finite() && voxel > 0.0) || c.proxy.indices.iter().any(|&i| i as usize >= nv) {
        return Err(bad());
    }
    Ok(c.finish())
}

/// A room of `size` metres with its floor at y = 0 and a 1 m red box on it, one splat every
/// `step` metres, as `.splat` records with Y down and every length multiplied by `unit`.
#[doc(hidden)]
pub fn sample_room(size: Vec3, step: f32, unit: f32) -> Vec<u8> {
    let mut out = Vec::new();
    // A sheet of splats between two corners, thin along axis `n`.
    let mut sheet = |lo: Vec3, hi: Vec3, n: usize, c: [u8; 3]| {
        let (u, v) = ((n + 1) % 3, (n + 2) % 3);
        let count = |k: usize| ((hi[k] - lo[k]) / step).round() as usize;
        let mut sd = [step * 0.6; 3];
        sd[n] = 0.002;
        for i in 0..=count(u) {
            for j in 0..=count(v) {
                let mut p = lo;
                p[u] += i as f32 * step;
                p[v] += j as f32 * step;
                for v in [p.x, -p.y, -p.z].into_iter().chain(sd) {
                    out.extend((v * unit).to_le_bytes());
                }
                out.extend([c[0], c[1], c[2], 255, 255, 128, 128, 128]);
            }
        }
    };
    let mut cuboid = |lo: Vec3, hi: Vec3, c: [[u8; 3]; 3]| {
        for n in 0..3 {
            let (mut a, mut b) = (lo, hi);
            b[n] = lo[n];
            sheet(a, b, n, c[n]);
            (a[n], b[n]) = (hi[n], hi[n]);
            sheet(a, b, n, c[n]);
        }
    };
    let half = Vec3::new(size.x / 2.0, 0.0, size.z / 2.0);
    cuboid(-half, half + Vec3::Y * size.y, [[200, 200, 200], [120, 120, 120], [180, 190, 210]]);
    cuboid(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 1.0, 1.0), [[200, 30, 30]; 3]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Vec3 = Vec3::new(12.0, 5.0, 8.0);

    #[test]
    fn import_levels_the_room_and_wraps_it_in_a_closed_proxy() {
        // The capture arrives tilted, turned and far from the origin.
        let mut raw = parse_splat(&sample_room(ROOM, 0.05, 1.0)).unwrap();
        let q = Quat::from_rotation_z(0.2) * Quat::from_rotation_y(0.3);
        for s in &mut raw {
            s.pos = (q * s.pos() + Vec3::new(900.0, 40.0, -300.0)).into();
            s.set_rotation(q * s.rotation());
        }
        let c = SplatCloud::build(raw, Quat::from_rotation_x(std::f32::consts::PI)).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() < 3.0 * c.voxel;
        assert!(near(c.min.y, 0.0) && near(c.max.y, 5.0), "floor at 0, ceiling at 5: {} {}", c.min, c.max);
        assert!(near(c.max.x - c.min.x, 12.0) && near(c.max.z - c.min.z, 8.0), "walls along the axes: {} {}", c.min, c.max);
        assert!(c.proxy.indices.len() / 3 <= MAX_PROXY_TRIANGLES);
        let t = c.raycast(Vec3::new(-3.0, 2.0, 1.0), Vec3::NEG_Y, &[], 1.0).unwrap();
        assert!((t - 2.0).abs() < 0.03, "floor 2 m below the ray: {t}");
        let along_axes = c.splats.iter().filter(|s| s.normal().abs().max_element() > 0.98).count();
        assert!(along_axes as f32 > 0.8 * c.splats.len() as f32, "{along_axes} of {}", c.splats.len());
        // Closed: every edge is walked as often one way as the other.
        let mut edges = std::collections::HashMap::new();
        for t in c.proxy.indices.chunks(3) {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += if a < b { 1 } else { -1 };
            }
        }
        assert!(edges.values().all(|&n| n == 0));
    }

    #[test]
    fn walls_stay_plumb_over_a_sloping_floor() {
        let mut raw = parse_splat(&sample_room(Vec3::new(4.0, 2.0, 3.0), 0.009, 1.0)).unwrap();
        raw.retain(|s| !(s.pos[1] == -2.0 && s.color[0] == 120)); // open to the sky
        for s in raw.iter_mut().filter(|s| s.pos[1] == 0.0 && s.color[0] == 120) {
            s.pos[1] -= 0.07 * s.pos[0]; // 4° up towards +X (Y points down in the file)
        }
        let c = SplatCloud::build(raw, Quat::from_rotation_x(std::f32::consts::PI)).unwrap();
        let y = |x: f32| 1.5 - c.raycast(Vec3::new(x, 1.5, -1.0), Vec3::NEG_Y, &[], 1.0).unwrap();
        assert!(((y(0.8) - y(-0.8)).abs() - 0.112).abs() < 0.015, "the slope survives: {} {}", y(-0.8), y(0.8));
        assert!((y(0.8) + y(-0.8)).abs() < 0.03, "y = 0 in the middle");
        let (n, lean) = c.splats.iter().map(|s| s.normal().y.abs()).filter(|y| *y < 0.3).fold((0, 0.0), |(n, sum), y| (n + 1, sum + y));
        assert!(n > 10_000 && lean / (n as f32) < 0.012, "the walls are plumb: {}", lean / n as f32);
    }

    #[test]
    fn rays_see_the_room_through_cuts() {
        let c = load(&sample_room(ROOM, 0.05, 1.0), "splat").unwrap();
        let ray = |cuts: &[SplatCut]| c.raycast(Vec3::new(-4.0, 0.5, 0.5), Vec3::X, cuts, 1.0).unwrap();
        assert!((ray(&[]) - 5.0).abs() < 0.1, "the box: {}", ray(&[]));
        let cut = SplatCut { min: Vec3::new(0.8, 0.05, -0.2), max: Vec3::new(2.2, 1.2, 1.2), keep_inside: false };
        assert!((ray(&[cut]) - 10.0).abs() < 0.1, "with the box erased, the far wall: {}", ray(&[cut]));
        let p = Vec3::new(1.5, 0.5, 0.5);
        assert!(kept(&[SplatCut { keep_inside: true, ..cut }], p) && !kept(&[cut], p));
    }

    #[test]
    fn calibration_makes_a_marked_distance_exact_and_keeps_the_floor() {
        // Captured in arbitrary units: 1 unit = 4 m.
        let cloud = load(&sample_room(ROOM, 0.05, 0.25), "splat").unwrap();
        let mut d = crate::Document::default();
        let at = Transform { position: Vec3::new(3.0, 0.0, -2.0), rotation_deg: Vec3::new(0.0, 30.0, 0.0) };
        let cmds = import_commands(&d.scene, "sala", cloud, at, 1.0);
        let id = d.execute(Command::Batch { commands: cmds }).unwrap().affected[0];
        let height = |d: &crate::Document| {
            let from = d.scene.world_transform(id).unwrap().position + Vec3::Y * 0.6;
            pick(&d.scene, from, Vec3::Y, true).unwrap().1 + pick(&d.scene, from, Vec3::NEG_Y, true).unwrap().1
        };
        let before = height(&d);
        assert!(pick(&d.scene, at.position + Vec3::Y * 0.5, Vec3::NEG_Y, false).is_none(), "locked captures are not picked");
        let p = at.position;
        let cmds = calibrate_commands(&d.scene, id, p, p + Vec3::Y * before, 5.0).unwrap();
        d.execute(Command::Batch { commands: cmds }).unwrap();
        assert!((height(&d) - 5.0).abs() < 0.02, "{before} became {}", height(&d));
        assert_eq!(d.scene.world_transform(id).unwrap().position.y, 0.0);
        assert!(calibrate_commands(&d.scene, id, p, p, 5.0).is_err());
        d.undo().unwrap();
        assert!((height(&d) - before).abs() < 1e-4);
        d.undo().unwrap();
        assert!(d.scene.splats.is_empty() && d.scene.objects.is_empty());
    }

    #[test]
    fn projects_keep_captures_in_files_next_to_them() {
        let dir = std::env::temp_dir().join(format!("gnom3d-splat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("show.g3d");
        let mut d = crate::Document::default();
        let cloud = load(&sample_room(ROOM, 0.1, 1.0), "splat").unwrap();
        let cmds = import_commands(&d.scene, "../mi sala", cloud, Transform::default(), 1.0);
        d.execute(Command::Batch { commands: cmds }).unwrap();
        let asset = d.scene.splats.keys().next().unwrap().clone();
        assert!(valid_id(&asset), "{asset}");
        crate::project::save(&path, &crate::project::ProjectFile::new("Show", d.scene.clone())).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() < 5_000, "the cloud stays out of the JSON");
        let p = crate::project::load(&path).unwrap();
        assert_eq!(p.scene, d.scene);
        assert_eq!(p.scene.splats[&asset].proxy.indices, d.scene.splats[&asset].proxy.indices);
        // Damaged: the show still opens, says what is missing, and saving the good copy repairs it.
        let side = file(&path, &asset);
        let bytes = std::fs::read(&side).unwrap();
        std::fs::write(&side, &bytes[..bytes.len() - 5]).unwrap();
        assert_eq!(missing(&crate::project::load(&path).unwrap().scene), vec![format!("splats/{asset}.g3dsplat")]);
        crate::project::save(&path, &p).unwrap();
        assert!(missing(&crate::project::load(&path).unwrap().scene).is_empty());
        // An id that would leave the folder is refused.
        let json = std::fs::read_to_string(&path).unwrap().replace(&asset, "../../x");
        std::fs::write(&path, json).unwrap();
        assert!(crate::project::load(&path).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn ply_and_spz_agree_with_splat() {
        let want = parse_splat(&sample_room(Vec3::new(2.0, 1.0, 2.0), 0.25, 1.0)).unwrap();
        let close = |got: &[Splat], what: &str| {
            assert_eq!(got.len(), want.len(), "{what}");
            for (a, b) in got.iter().zip(&want) {
                assert!(a.pos().abs_diff_eq(b.pos(), 1e-3), "{what}: {a:?} {b:?}");
                assert!((a.scale() / b.scale() - 1.0).abs().max_element() < 0.05, "{what}: {} {}", a.scale(), b.scale());
                assert!(a.rotation().dot(b.rotation()).abs() > 0.999, "{what}");
                assert!(a.color.iter().zip(&b.color).all(|(x, y)| x.abs_diff(*y) <= 3), "{what}: {:?} {:?}", a.color, b.color);
            }
        };
        let names =
            ["x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3"];
        let props: String = names.iter().map(|n| format!("property float {n}\n")).collect();
        let mut ply = format!("ply\nformat binary_little_endian 1.0\nelement vertex {}\n{props}end_header\n", want.len()).into_bytes();
        for s in &want {
            let dc = |k: usize| (s.color[k] as f32 / 255.0 - 0.5) / SH0;
            let (q, sd) = (s.rotation(), s.scale());
            let row = [s.pos[0], s.pos[1], s.pos[2], dc(0), dc(1), dc(2), 20.0, sd.x.ln(), sd.y.ln(), sd.z.ln(), q.w, q.x, q.y, q.z];
            row.iter().for_each(|v| ply.extend(v.to_le_bytes()));
        }
        close(&parse_ply(&ply).unwrap(), "ply");
        assert!(parse_ply(&ply[..ply.len() - 4]).unwrap_err().contains("truncated"));
        let points = b"ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty float x\nend_header\n0000";
        assert!(load(points, "ply").unwrap_err().contains("point cloud"));
        // SPZ version 3: the rotations are the identity, so the largest component is w (index 3).
        let mut body = b"NGSP".to_vec();
        body.extend(3u32.to_le_bytes());
        body.extend((want.len() as u32).to_le_bytes());
        body.extend([0, 12, 0, 0]);
        for s in &want {
            s.pos.iter().for_each(|v| body.extend(&((v * 4096.0).round() as i32).to_le_bytes()[..3]));
        }
        body.extend(want.iter().map(|s| s.color[3]));
        for s in &want {
            let c = |k: usize| ((s.color[k] as f32 / 255.0 - 0.5) / SH0 * 0.15 + 0.5) * 255.0;
            body.extend([c(0), c(1), c(2)].map(|v| v.round().clamp(0.0, 255.0) as u8));
        }
        want.iter().for_each(|s| body.extend(s.scale().to_array().map(|v| ((v.ln() + 10.0) * 16.0).round() as u8)));
        want.iter().for_each(|_| body.extend((3u32 << 30).to_le_bytes()));
        let mut gz = Vec::new();
        flate2::read::GzEncoder::new(&body[..], flate2::Compression::fast()).read_to_end(&mut gz).unwrap();
        close(&parse_spz(&gz).unwrap(), "spz 3");
        assert!(parse_spz(&gz[..gz.len() / 2]).is_err());
        // Version 4: the same attributes, each in a zstd stream of its own.
        let mut v4 = b"NGSP".to_vec();
        v4.extend(4u32.to_le_bytes());
        v4.extend((want.len() as u32).to_le_bytes());
        v4.extend([0, 12, 0, 5]);
        v4.extend(32u32.to_le_bytes());
        v4.extend([0; 12]);
        let (mut streams, mut at) = (Vec::new(), 16);
        for size in [9, 1, 3, 3, 4].map(|s| s * want.len()) {
            let packed = ruzstd::encoding::compress_to_vec(&body[at..at + size], ruzstd::encoding::CompressionLevel::Fastest);
            v4.extend((packed.len() as u64).to_le_bytes());
            v4.extend((size as u64).to_le_bytes());
            streams.extend(packed);
            at += size;
        }
        v4.extend(streams);
        close(&parse_spz(&v4).unwrap(), "spz 4");
        assert!(parse_spz(&v4[..v4.len() - 9]).is_err() && parse_spz(&v4[..20]).is_err());
        assert!(load(b"garbage", "splat").is_err() && load(b"garbage", "xyz").is_err());
    }

    #[test]
    fn packed_values_survive() {
        let mut s = Splat::default();
        for n in [Vec3::X, Vec3::NEG_Z, Vec3::new(-0.5, 0.3, -0.7), Vec3::new(0.1, -0.9, 0.2)] {
            s.set_normal(n);
            assert!(s.normal().dot(n.normalize()) > 0.999, "{n} {}", s.normal());
        }
        for v in [1e-4, 0.02, 3.0] {
            s.scale = [encode_scale(v); 3];
            assert!((s.scale().x / v - 1.0).abs() < 1e-3);
        }
        // Component y stored as -1/√2 and the largest, x, rebuilt from the rest.
        assert!(smallest_three(1023 << 20).abs_diff_eq(Quat::from_xyzw(0.70710677, -0.70710677, 0.0, 0.0), 1e-3));
    }
}
