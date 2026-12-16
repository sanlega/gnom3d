//! Screen-tile light culling: each light goes into the tiles its cone can cover, so a pixel only
//! shades (and scatters) the lights of its tile instead of every light in the show.

use glam::{Mat4, Vec3, Vec4};

use crate::GpuLight;

/// Tile side in pixels of the internal render resolution. Keep in sync with `TILE_PX` users in
/// common.wgsl (passed through `Globals::misc`).
pub const TILE_PX: u32 = 32;

/// Lights binned to screen tiles.
pub struct Binned {
    /// Per tile `(first index into `list`, light count)`.
    pub ranges: Vec<[u32; 2]>,
    /// The first `global` entries are lights every pixel shades; then each tile's own lights.
    pub list: Vec<u32>,
    pub global: u32,
}

/// Bins `lights` into tiles. Lights that cover the whole screen are listed once as global rather
/// than in every tile; if the list would still pass `max_entries`, every light becomes global.
pub fn bin(lights: &[GpuLight], view_proj: Mat4, width: u32, height: u32, max_entries: usize) -> Binned {
    let (tx, ty) = (width.div_ceil(TILE_PX), height.div_ceil(TILE_PX));
    let full = [0, 0, tx - 1, ty - 1];
    let mut rects: Vec<Option<[u32; 4]>> = lights.iter().map(|l| tile_rect(l, view_proj, width, height, tx, ty)).collect();
    let mut list: Vec<u32> = (0..lights.len() as u32).filter(|&i| rects[i as usize] == Some(full)).collect();
    let total: u64 = rects.iter().flatten().filter(|r| **r != full).map(|r| (r[2] - r[0] + 1) as u64 * (r[3] - r[1] + 1) as u64).sum();
    if list.len() as u64 + total > max_entries as u64 {
        let global = lights.len() as u32;
        return Binned { ranges: vec![[global, 0]; (tx * ty) as usize], list: (0..global).collect(), global };
    }
    for r in &mut rects {
        if *r == Some(full) {
            *r = None;
        }
    }
    let global = list.len() as u32;
    // Count, prefix-sum, then fill: two passes, no per-tile allocations.
    let mut ranges = vec![[0u32; 2]; (tx * ty) as usize];
    for r in rects.iter().flatten() {
        for y in r[1]..=r[3] {
            for x in r[0]..=r[2] {
                ranges[(y * tx + x) as usize][1] += 1;
            }
        }
    }
    let mut next = global;
    for r in &mut ranges {
        r[0] = next;
        next += r[1];
        r[1] = 0;
    }
    list.resize(next as usize, 0);
    for (i, r) in rects.iter().enumerate() {
        let Some(r) = r else { continue };
        for y in r[1]..=r[3] {
            for x in r[0]..=r[2] {
                let t = &mut ranges[(y * tx + x) as usize];
                list[(t[0] + t[1]) as usize] = i as u32;
                t[1] += 1;
            }
        }
    }
    Binned { ranges, list, global }
}

/// Number of screen tiles the light's cone covers (0 if off screen).
pub fn covered_tiles(l: &GpuLight, view_proj: Mat4, width: u32, height: u32) -> u32 {
    let (tx, ty) = (width.div_ceil(TILE_PX), height.div_ceil(TILE_PX));
    tile_rect(l, view_proj, width, height, tx, ty).map_or(0, |r| (r[2] - r[0] + 1) * (r[3] - r[1] + 1))
}

/// Inclusive tile rectangle `[x0, y0, x1, y1]` covered by the light's cone, `None` if off screen.
fn tile_rect(l: &GpuLight, view_proj: Mat4, width: u32, height: u32, tx: u32, ty: u32) -> Option<[u32; 4]> {
    let full = Some([0, 0, tx - 1, ty - 1]);
    let apex = Vec3::from_slice(&l.pos[..3]);
    let axis = Vec3::from_slice(&l.dir[..3]).normalize_or_zero();
    let cos_cut = l.dir[3];
    if axis == Vec3::ZERO || cos_cut < 0.1 {
        return full; // near-hemispherical light: no useful bound
    }
    // shortcut: surfaces are lit out to twice the haze range (`pos.w`, where the beam falls to about
    // 1 cd/m² per m²); past it they get under a quarter lux and are culled. Raise if dim far throws matter.
    let mut reach = l.pos[3] * 2.0;
    // Nothing is drawn below the floor (y = 0): cut the cone where its shallowest edge ray meets
    // it. That ray is `half` off the axis, and the axis is `down` off straight down.
    let half = cos_cut.acos();
    let down = (-axis.y).clamp(-1.0, 1.0).acos();
    if apex.y > 0.0 && down + half < 1.5 {
        reach = reach.min(apex.y * half.cos() / (down + half).cos());
    }
    let base = apex + axis * reach;
    // Circumscribed octagon (1 / cos 22.5°) so the hull of the 9 points contains the whole cone.
    let radius = reach * (1.0 - cos_cut * cos_cut).sqrt() / cos_cut * 1.0824;
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    // The cone's hull is a pyramid: apex + 8 base corners, edges apex→corner and corner→corner.
    // Clip it against the near plane (clip w = NEAR_W) so a beam that reaches behind the eye only
    // widens its rectangle as far as it really covers, instead of giving up to the whole screen.
    const NEAR_W: f32 = 0.05;
    let clip = |p: Vec3| -> Vec4 { view_proj * p.extend(1.0) };
    let a = clip(apex);
    let ring: [Vec4; 8] = std::array::from_fn(|k| {
        let t = k as f32 * std::f32::consts::FRAC_PI_4;
        clip(base + (u * t.cos() + v * t.sin()) * radius)
    });
    let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
    let mut add = |c: Vec4| {
        let ndc = c.truncate().truncate() / c.w;
        let px = glam::Vec2::new((ndc.x + 1.0) / 2.0 * width as f32, (1.0 - ndc.y) / 2.0 * height as f32);
        lo = lo.min(px);
        hi = hi.max(px);
    };
    let mut edge = |p: Vec4, q: Vec4| {
        if (p.w < NEAR_W) != (q.w < NEAR_W) {
            add(p + (q - p) * ((NEAR_W - p.w) / (q.w - p.w)));
        }
    };
    for k in 0..8 {
        edge(a, ring[k]);
        edge(ring[k], ring[(k + 1) % 8]);
    }
    for c in std::iter::once(a).chain(ring) {
        if c.w >= NEAR_W {
            add(c);
        }
    }
    if lo.x > hi.x {
        return None; // wholly behind the eye
    }
    if hi.x < 0.0 || hi.y < 0.0 || lo.x >= width as f32 || lo.y >= height as f32 {
        return None;
    }
    let tile = |v: f32, n: u32| ((v.max(0.0) as u32) / TILE_PX).min(n - 1);
    Some([tile(lo.x, tx), tile(lo.y, ty), tile(hi.x, tx), tile(hi.y, ty)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(pos: Vec3, dir: Vec3, half_deg: f32) -> GpuLight {
        GpuLight {
            pos: pos.extend(10.0).to_array(),
            dir: dir.extend(half_deg.to_radians().cos()).to_array(),
            color: [1.0; 4],
            cone: [0.0; 4],
        }
    }

    #[test]
    fn narrow_beams_land_only_in_the_tiles_they_cover() {
        let cam = gnom3d_core::camera::Camera {
            eye: Vec3::new(0.0, 2.0, 20.0),
            target: Vec3::new(0.0, 2.0, 0.0),
            fov_y_deg: 45.0,
            ortho_height: None,
        };
        let (w, h) = (640, 360);
        let vp = cam.view_proj(w as f32 / h as f32);
        let lights = [
            spot(Vec3::new(-6.0, 6.0, 0.0), Vec3::NEG_Y, 3.0),  // left of the screen, pointing down
            spot(Vec3::new(0.0, 2.0, 30.0), Vec3::NEG_Z, 10.0), // behind the camera, through it
            spot(Vec3::new(500.0, 6.0, 0.0), Vec3::NEG_Y, 3.0), // far off to the right
            spot(Vec3::new(0.0, 6.0, 0.0), Vec3::NEG_Y, 89.0),  // floodlight
        ];
        let b = bin(&lights, vp, w, h, usize::MAX);
        let (ranges, list) = (&b.ranges, &b.list);
        let tx = w.div_ceil(TILE_PX) as usize;
        let tiles_of = |i: u32| {
            ranges
                .iter()
                .enumerate()
                .filter(|(_, r)| list[..b.global as usize].contains(&i) || list[r[0] as usize..(r[0] + r[1]) as usize].contains(&i))
                .map(|(k, _)| k)
                .collect::<Vec<_>>()
        };
        assert_eq!(&list[..b.global as usize], [1, 3], "whole-screen lights are listed once, not per tile");
        assert!(list.len() < ranges.len(), "{} entries", list.len());
        let capped = bin(&lights, vp, w, h, 3);
        assert_eq!((capped.global, capped.list.len()), (4, 4), "over the cap every light is global");
        let left = tiles_of(0);
        assert!(!left.is_empty() && left.iter().all(|k| k % tx < tx / 2), "the left beam stays on the left half");
        assert_eq!(tiles_of(1).len(), ranges.len(), "a cone through the eye covers every tile");
        assert!(tiles_of(2).is_empty(), "an off-screen beam is culled");
        assert_eq!(tiles_of(3).len(), ranges.len(), "a floodlight is never culled");
    }
}
