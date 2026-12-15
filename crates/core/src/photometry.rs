//! Photometric model shared by the CPU analysis tools and the GPU shaders.
//!
//! Intensity distribution: rotationally symmetric, `I(θ) = I0 · exp(-ln2 · (θ/θb)²)` where θb is
//! half the beam angle. So I = 50 % at the beam edge and 10 % at θ = 1.82·θb (the field edge),
//! with a hard cut at 1.25 × the field angle. I0 is derived from the output flux by integrating
//! the distribution over the sphere, so total lumens are conserved when zooming.
//! This is an analytic approximation, not measured IES/LDT data.

use glam::Vec3;
use serde::Serialize;

use crate::fixtures::{self, Body, ColorSystem};
use crate::geometry;
use crate::scene::{ObjectId, Scene};

/// θ_field / θ_beam for the model above: sqrt(ln 10 / ln 2).
pub const FIELD_TO_BEAM: f32 = 1.822_615;
pub const CUTOFF_TO_BEAM: f32 = FIELD_TO_BEAM * 1.25;
const LN2: f32 = std::f32::consts::LN_2;

pub fn relative_intensity(angle_rad: f32, beam_half_rad: f32) -> f32 {
    let x = angle_rad / beam_half_rad;
    if x > CUTOFF_TO_BEAM { 0.0 } else { (-LN2 * x * x).exp() }
}

/// Peak intensity in candela for `flux_lm` output lumens and a full beam angle in degrees.
pub fn peak_candela(flux_lm: f32, beam_angle_deg: f32) -> f32 {
    peak_candela_shaped(flux_lm, beam_angle_deg, None)
}

/// Relative intensity at `angle_rad` off axis: the measured profile when there is one
/// (see `FixtureType::beam_profile`), otherwise the analytic beam.
pub fn shaped_intensity(angle_rad: f32, beam_half_rad: f32, profile: Option<&[f32]>) -> f32 {
    let Some(p) = profile else { return relative_intensity(angle_rad, beam_half_rad) };
    let x = angle_rad / beam_half_rad / CUTOFF_TO_BEAM * (p.len() - 1) as f32;
    if !(0.0..=(p.len() - 1) as f32).contains(&x) {
        return 0.0;
    }
    let i = (x as usize).min(p.len() - 2);
    p[i] + (p[i + 1] - p[i]) * (x - i as f32)
}

/// `peak_candela` for a beam of the given shape: the same lumens spread by the measured profile.
pub fn peak_candela_shaped(flux_lm: f32, beam_angle_deg: f32, profile: Option<&[f32]>) -> f32 {
    let integral = match profile {
        // Every fixture asks every frame, mostly with a handful of zooms: remember the analytic integral.
        None => INTEGRALS.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() > 4096 {
                c.clear();
            }
            *c.entry(beam_angle_deg.to_bits()).or_insert_with(|| beam_integral(beam_angle_deg, None))
        }),
        Some(_) => beam_integral(beam_angle_deg, profile),
    };
    if integral <= 0.0 { 0.0 } else { flux_lm / (std::f32::consts::TAU * integral) }
}

thread_local! {
    static INTEGRALS: std::cell::RefCell<std::collections::HashMap<u32, f32>> = Default::default();
}

/// ∫ I(θ)/I0 · sin θ dθ over the beam, so that lumens = 2π · I0 · this.
fn beam_integral(beam_angle_deg: f32, profile: Option<&[f32]>) -> f32 {
    let b = (beam_angle_deg / 2.0).to_radians();
    let max = (b * CUTOFF_TO_BEAM).min(std::f32::consts::PI);
    let n = 512;
    let d = max / n as f32;
    (0..n)
        .map(|i| {
            let t = (i as f32 + 0.5) * d;
            shaped_intensity(t, b, profile) * t.sin() * d
        })
        .sum()
}

/// Approximate linear-sRGB colour of a black body, normalised to unit luminance.
pub fn cct_to_rgb(kelvin: f32) -> [f32; 3] {
    // Tanner Helland's fit (gamma-encoded 0..255), then linearised.
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698_73 * (t - 60.0).powf(-0.133_204_76) };
    let g = if t <= 66.0 { 99.470_8 * t.ln() - 161.119_57 } else { 288.122_16 * (t - 60.0).powf(-0.075_514_85) };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    let lin = |c: f32| (c.clamp(0.0, 255.0) / 255.0).powf(2.2);
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [r / y, g / y, b / y]
}

pub fn luminance(c: Vec3) -> f32 {
    0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z
}

/// A light source ready for rendering or analysis. `intensity` is linear RGB × candela.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Emitter {
    pub id: ObjectId,
    pub position: Vec3,
    pub direction: Vec3,
    pub intensity: Vec3,
    /// Half beam angle after zoom, frost and iris.
    pub beam_half_rad: f32,
    pub optics: Optics,
    /// Measured beam shape of the fixture type, if any.
    #[serde(skip)]
    pub profile: Option<&'static [f32]>,
    /// Gobo images of the fixture type (see `FixtureType::gobo_images`).
    #[serde(skip)]
    pub gobo_images: &'static [Vec<u8>],
}

/// What shapes the beam beyond its cone; the renderer draws these, the lux maths ignores them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Optics {
    pub strobe_hz: f32,
    pub gobo: u8,
    pub gobo_rpm: f32,
    pub prism: bool,
    pub prism_rpm: f32,
    /// 0..1, softens beam and gobo edges.
    pub frost: f32,
}

/// Frost widens the beam up to this factor at full (estimate for a light frost filter).
pub const FROST_WIDEN: f32 = 1.6;
/// Smallest iris aperture as a fraction of the open beam (estimate).
pub const IRIS_MIN: f32 = 0.15;

impl Emitter {
    /// Candela (RGB) toward `dir` (unit vector from the source).
    pub fn intensity_toward(&self, dir: Vec3) -> Vec3 {
        let a = self.direction.dot(dir).clamp(-1.0, 1.0).acos();
        self.intensity * shaped_intensity(a, self.beam_half_rad, self.profile)
    }
}

/// Maximum light emitters created for a single multi-cell pixel fixture.
// shortcut: bars with up to 16 cells emit one real light per lit cell (flux divided equally);
// imported bars with >16 cells are binned into 16 flux-conserving clusters so one dense bar
// cannot blow the renderer's O(pixels × lights) shading/haze cost or its 48-light shadow budget.
// Every individual cell still renders its own exact emissive segment on the fixture body.
const MAX_CELL_EMITTERS: usize = 16;

/// All fixtures that currently emit light (per-cell for pixel bars in pixel mode).
pub fn emitters(scene: &Scene) -> Vec<Emitter> {
    let worlds = scene.world_transforms();
    let mut out = Vec::new();
    for o in &scene.objects {
        let Some(f) = o.fixture() else { continue };
        if !o.visible || !f.state.shutter_open || f.state.dimmer <= 0.0 {
            continue;
        }
        let world = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
        let (Some(t), Some(beam)) = (fixtures::find(&f.type_id), geometry::fixture_beam_at(o, world)) else { continue };
        let s = &f.state;
        // Frost spreads the same lumens over a wider beam; the iris then cuts the beam down,
        // which narrows it without raising the centre.
        let spread = s.zoom_deg * (1.0 + (FROST_WIDEN - 1.0) * s.frost);
        let profile = t.beam_profile.as_deref();
        let iris = 1.0 - (1.0 - IRIS_MIN) * s.iris;
        let optics =
            Optics { strobe_hz: s.strobe_hz, gobo: s.gobo, gobo_rpm: s.gobo_rpm, prism: s.prism, prism_rpm: s.prism_rpm, frost: s.frost };
        let beam_half_rad = (spread * iris / 2.0).to_radians();

        if let Body::Bar { length, height, cells, .. } = t.body
            && !s.cell_colors.is_empty()
        {
            let total_cells = (cells as usize).max(1);
            let cell_w = length / total_cells as f32;
            let cell_cd = peak_candela_shaped(t.luminous_flux_lm / total_cells as f32, spread, profile) * s.dimmer;
            let bins = total_cells.min(MAX_CELL_EMITTERS);
            for b in 0..bins {
                let start = b * total_cells / bins;
                let end = (b + 1) * total_cells / bins;
                let mut sum_color = Vec3::ZERO;
                let mut sum_x = 0.0f32;
                let mut count = 0usize;
                for i in start..end {
                    let c = s.cell_colors.get(i).copied().unwrap_or([0.0; 3]);
                    sum_color += Vec3::from(c);
                    sum_x += -length / 2.0 + (i as f32 + 0.5) * cell_w;
                    count += 1;
                }
                if count == 0 || sum_color.max_element() <= 1e-5 {
                    continue;
                }
                let local_pos = Vec3::new(sum_x / count as f32, height + 0.005, 0.0);
                out.push(Emitter {
                    id: o.id,
                    position: world.transform_point3(local_pos),
                    direction: beam.direction,
                    intensity: sum_color * cell_cd,
                    beam_half_rad,
                    optics,
                    profile,
                    gobo_images: &t.gobo_images,
                });
            }
            continue;
        }

        let color = match t.color {
            ColorSystem::FixedCct { kelvin } => cct_to_rgb(kelvin),
            _ => s.color,
        };
        let cd = peak_candela_shaped(t.luminous_flux_lm, spread, profile) * s.dimmer;
        out.push(Emitter {
            id: o.id,
            position: beam.origin,
            direction: beam.direction,
            intensity: Vec3::from(color) * cd,
            beam_half_rad,
            optics,
            profile,
            gobo_images: &t.gobo_images,
        });
    }
    out
}

/// Illuminance in lux on a surface at `point` facing `normal` (direct light only, no
/// occlusion: geometry does not cast shadows in this calculation).
pub fn illuminance(emitters: &[Emitter], point: Vec3, normal: Vec3) -> f32 {
    let n = normal.normalize_or(Vec3::Y);
    emitters
        .iter()
        .map(|e| {
            let to = point - e.position;
            let d2 = to.length_squared().max(1e-6);
            let dir = to / d2.sqrt();
            let cos_i = (-dir).dot(n).max(0.0);
            luminance(e.intensity_toward(dir)) * cos_i / d2
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Fixture, FixtureState, ObjectKind, SceneObject, Transform};

    fn one_spot_pointing_down(height: f32) -> Scene {
        let mut s = Scene::default();
        let mut o = SceneObject::new(
            "spot",
            Transform { position: Vec3::new(0.0, height, 0.0), rotation_deg: Vec3::new(180.0, 0.0, 0.0) },
            ObjectKind::Fixture(Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: None,
                state: FixtureState { dimmer: 1.0, zoom_deg: 20.0, ..Default::default() },
            }),
        );
        o.id = s.alloc_id();
        s.objects.push(o);
        s
    }

    #[test]
    fn frost_widens_and_iris_narrows_without_brightening() {
        let mut scene = one_spot_pointing_down(5.0);
        let base = emitters(&scene)[0];
        let set = |scene: &mut Scene, f: &dyn Fn(&mut FixtureState)| {
            if let ObjectKind::Fixture(x) = &mut scene.objects[0].kind {
                x.state = FixtureState { dimmer: 1.0, zoom_deg: 20.0, ..Default::default() };
                f(&mut x.state);
            }
        };
        set(&mut scene, &|s| s.frost = 1.0);
        let frosted = emitters(&scene)[0];
        assert!(frosted.beam_half_rad > base.beam_half_rad * 1.5);
        assert!(frosted.intensity.x < base.intensity.x, "same lumens over a wider beam: dimmer centre");
        set(&mut scene, &|s| s.iris = 1.0);
        let irised = emitters(&scene)[0];
        assert!((irised.beam_half_rad / base.beam_half_rad - IRIS_MIN).abs() < 1e-4);
        assert_eq!(irised.intensity, base.intensity, "an iris cuts the beam, it does not brighten the centre");
        assert_eq!(irised.optics, Optics::default());
    }

    #[test]
    fn beam_and_field_edges() {
        let b = 10f32.to_radians();
        assert!((relative_intensity(b, b) - 0.5).abs() < 1e-5);
        assert!((relative_intensity(b * FIELD_TO_BEAM, b) - 0.1).abs() < 1e-4);
        assert_eq!(relative_intensity(b * 3.0, b), 0.0);
    }

    #[test]
    fn inverse_square_law() {
        let e = emitters(&one_spot_pointing_down(10.0));
        let beam = e[0].position;
        let at = |d: f32| illuminance(&e, beam - Vec3::Y * d, Vec3::Y);
        let ratio = at(4.0) / at(8.0);
        assert!((ratio - 4.0).abs() < 1e-3, "ratio {ratio}");
    }

    #[test]
    fn cached_peak_matches_a_fresh_integral() {
        for beam in [4.0, 25.0, 25.0, 60.0] {
            let fresh = 1000.0 / (std::f32::consts::TAU * beam_integral(beam, None));
            assert_eq!(peak_candela(1000.0, beam), fresh);
        }
    }

    #[test]
    fn flux_is_conserved_on_a_plane_and_across_zoom() {
        for zoom in [8.0, 20.0, 40.0] {
            let mut s = one_spot_pointing_down(6.0);
            if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
                f.state.zoom_deg = zoom;
            }
            let e = emitters(&s);
            let y = e[0].position.y;
            // Integrate E over a floor patch big enough to contain the whole beam.
            let (half, n) = (y * 1.5, 400);
            let cell = 2.0 * half / n as f32;
            let mut flux = 0.0;
            for i in 0..n {
                for j in 0..n {
                    let p = Vec3::new(-half + (i as f32 + 0.5) * cell, 0.0, -half + (j as f32 + 0.5) * cell);
                    flux += illuminance(&e, p, Vec3::Y) * cell * cell;
                }
            }
            let lm = fixtures::find("generic.spot").unwrap().luminous_flux_lm;
            assert!((flux / lm - 1.0).abs() < 0.03, "zoom {zoom}: integrated {flux} lm vs {lm} lm");
        }
    }

    #[test]
    fn cct_is_unit_luminance_and_warm_is_red_heavy() {
        let c = cct_to_rgb(3200.0);
        assert!((luminance(Vec3::from(c)) - 1.0).abs() < 1e-4);
        assert!(c[0] > c[2]);
    }

    #[test]
    fn pixel_bar_emits_per_cell_lights_conserving_flux() {
        let mut s = Scene::default();
        let mut o = SceneObject::new(
            "Bar",
            Transform::default(),
            ObjectKind::Fixture(Fixture {
                type_id: "generic.pixelbar".into(),
                mode: 0,
                patch: None,
                state: FixtureState {
                    dimmer: 1.0,
                    zoom_deg: 25.0,
                    cell_colors: vec![
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0],
                        [0.0, 0.0, 0.0],
                        [1.0, 1.0, 1.0],
                        [0.0, 0.0, 0.0],
                    ],
                    ..Default::default()
                },
            }),
        );
        o.id = s.alloc_id();
        s.objects.push(o);
        let em = emitters(&s);
        assert_eq!(em.len(), 4, "dark cells are skipped, lit cells each get a light");
        assert!(em[0].position.x < em[1].position.x && em[1].position.x < em[2].position.x);
        assert!(em[0].intensity.x > 0.0 && em[0].intensity.y == 0.0);
        assert!(em[1].intensity.y > 0.0 && em[1].intensity.x == 0.0);
        // Full white across all 8 cells matches single-cell total candela.
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.cell_colors = vec![[1.0, 1.0, 1.0]; 8];
        }
        let all_cells: Vec3 = emitters(&s).iter().map(|e| e.intensity).sum();
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.cell_colors.clear();
        }
        let single = emitters(&s)[0].intensity;
        assert!((all_cells - single).length() / single.length() < 1e-4, "{all_cells:?} vs {single:?}");
    }
}
