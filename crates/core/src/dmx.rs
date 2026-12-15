//! DMX512 patch: addressing, conflict detection, auto-patch and the mapping between DMX
//! channel values and fixture attributes (both directions).
//!
//! Universes are numbered from 1 in the UI and the project file (sACN convention). Art-Net
//! port-addresses are 0-based: Art-Net universe `n` is GNOM3D universe `n + 1`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::command::CommandError;
use crate::fixtures::{self, Attribute, ColorSlot, ColorSystem, FixtureType};
use crate::photometry;
use crate::scene::{Fixture, FixtureState, ObjectId, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DmxAddress {
    /// 1..=63999 (sACN range).
    pub universe: u16,
    /// 1..=512.
    pub address: u16,
}

impl DmxAddress {
    pub fn validate(&self) -> Result<(), CommandError> {
        if !(1..=63999).contains(&self.universe) {
            return Err(CommandError(format!("universe {} out of range 1..=63999", self.universe)));
        }
        if !(1..=512).contains(&self.address) {
            return Err(CommandError(format!("address {} out of range 1..=512", self.address)));
        }
        Ok(())
    }
}

impl std::fmt::Display for DmxAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:03}", self.universe, self.address)
    }
}

pub type Universe = [u8; 512];
pub type Universes = BTreeMap<u16, Universe>;

pub fn footprint(f: &Fixture) -> Option<u16> {
    fixtures::find(&f.type_id)?.mode(f.mode).map(|m| m.footprint())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PatchIssue {
    /// Two fixtures share at least one channel.
    Overlap { a: ObjectId, b: ObjectId, universe: u16, first_channel: u16 },
    /// Footprint runs past channel 512.
    OutOfUniverse { id: ObjectId, universe: u16, last_channel: u16 },
}

pub fn find_conflicts(scene: &Scene) -> Vec<PatchIssue> {
    let mut spans: Vec<(u16, u16, u16, ObjectId)> = Vec::new(); // universe, start, end, id
    let mut issues = Vec::new();
    for (o, f) in scene.fixtures() {
        let (Some(p), Some(n)) = (f.patch, footprint(f)) else { continue };
        let end = p.address + n - 1;
        if end > 512 {
            issues.push(PatchIssue::OutOfUniverse { id: o.id, universe: p.universe, last_channel: end });
        }
        spans.push((p.universe, p.address, end.min(512), o.id));
    }
    spans.sort();
    for i in 0..spans.len() {
        for j in i + 1..spans.len() {
            let (ua, _, ea, a) = spans[i];
            let (ub, sb, _, b) = spans[j];
            if ub != ua || sb > ea {
                break;
            }
            issues.push(PatchIssue::Overlap { a, b, universe: ua, first_channel: sb });
        }
    }
    issues
}

/// Plan addresses for every unpatched fixture (or all, if `repatch_all`), packing them
/// sequentially from `start` and never splitting a fixture across universes.
pub fn auto_patch(scene: &Scene, start: DmxAddress, repatch_all: bool) -> Vec<(ObjectId, DmxAddress)> {
    let mut used: BTreeMap<u16, Vec<(u16, u16)>> = BTreeMap::new();
    if !repatch_all {
        for (_, f) in scene.fixtures() {
            if let (Some(p), Some(n)) = (f.patch, footprint(f)) {
                used.entry(p.universe).or_default().push((p.address, p.address + n - 1));
            }
        }
    }
    let free = |used: &BTreeMap<u16, Vec<(u16, u16)>>, u: u16, a: u16, n: u16| {
        a + n - 1 <= 512 && used.get(&u).is_none_or(|v| v.iter().all(|&(s, e)| a + n - 1 < s || a > e))
    };
    let (mut u, mut a) = (start.universe, start.address);
    let mut plan = Vec::new();
    for (o, f) in scene.fixtures() {
        if f.patch.is_some() && !repatch_all {
            continue;
        }
        let Some(n) = footprint(f) else { continue };
        while !free(&used, u, a, n) {
            a += 1;
            if a + n - 1 > 512 {
                u += 1;
                a = 1;
            }
        }
        used.entry(u).or_default().push((a, a + n - 1));
        plan.push((o.id, DmxAddress { universe: u, address: a }));
        a += n;
    }
    plan
}

fn quantize(n: f32, fine: bool) -> u16 {
    let n = n.clamp(0.0, 1.0);
    if fine { (n * 65535.0).round() as u16 } else { ((n * 255.0).round() as u16) << 8 }
}

fn normalized(raw: u16, fine: bool) -> f32 {
    if fine { raw as f32 / 65535.0 } else { (raw >> 8) as f32 / 255.0 }
}

// Channel conventions of the generic types (GNOM3D's own; real fixtures will come from GDTF):
// Shutter 0–31 closed, 32–63 open, 64–223 strobe slow→fast (1..20 Hz), 224–255 open.
// Iris 0 open → 255 closed. Frost 0 → 255 full. Gobo: slots of 10 (0–9 open, 10–19 gobo 1, …).
// Gobo rotation: 128 stop (±3), below CCW, above CW, up to 60 rpm at the ends.
// Prism: 0–63 out, 64–127 in, 128–255 in and rotating 0..30 rpm.
fn shutter_raw(s: &FixtureState) -> f32 {
    match (s.shutter_open, s.strobe_hz > 0.0) {
        (false, _) => 0.0,
        (true, true) => 64.0 + ((s.strobe_hz - 1.0) / (fixtures::MAX_STROBE_HZ - 1.0)).clamp(0.0, 1.0) * 159.0,
        (true, false) => 255.0,
    }
}

fn prism_raw(s: &FixtureState) -> f32 {
    match (s.prism, s.prism_rpm > 0.0) {
        (false, _) => 0.0,
        (true, false) => 96.0,
        (true, true) => 128.0 + (s.prism_rpm / fixtures::MAX_PRISM_RPM).clamp(0.0, 1.0) * 127.0,
    }
}

/// Passive linear-sRGB filter tint for full CTO (~3200 K warm white from open white),
/// preserving the 3200 K chromaticity of `photometry::cct_to_rgb` inside `0..=1`.
fn cto_warm_tint() -> [f32; 3] {
    let c = photometry::cct_to_rgb(3200.0);
    let peak = c[0].max(c[1]).max(c[2]).max(1e-6);
    [c[0] / peak, c[1] / peak, c[2] / peak]
}

// shortcut: discrete slot lookup only (no split-colour half-steps or continuous wheel rotation).
fn wheel_color(slots: &[ColorSlot], dmx: u8) -> [f32; 3] {
    slots.iter().rfind(|s| s.start_dmx <= dmx).map_or([1.0; 3], |s| s.color)
}

fn wheel_dmx_for_color(slots: &[ColorSlot], rgb: [f32; 3]) -> f32 {
    let Some((idx, slot)) = slots.iter().enumerate().min_by(|(_, a), (_, b)| {
        let dist = |c: [f32; 3]| (0..3).map(|k| (c[k] - rgb[k]).powi(2)).sum::<f32>();
        dist(a.color).total_cmp(&dist(b.color))
    }) else {
        return 0.0;
    };
    let end = slots.get(idx + 1).map_or(255u8, |next| next.start_dmx.saturating_sub(1));
    let mid = (slot.start_dmx as u16 + end.max(slot.start_dmx) as u16) / 2;
    mid as f32 / 255.0
}

fn attr_to_normalized(t: &FixtureType, s: &FixtureState, attr: &Attribute, white: f32) -> f32 {
    let lerp_inv = |v: f32, (lo, hi): (f32, f32)| if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    match attr {
        Attribute::Pan => lerp_inv(s.pan_deg, (-t.pan_range_deg / 2.0, t.pan_range_deg / 2.0)),
        Attribute::Tilt => lerp_inv(s.tilt_deg, (-t.tilt_range_deg / 2.0, t.tilt_range_deg / 2.0)),
        Attribute::Dimmer => s.dimmer,
        Attribute::Shutter => shutter_raw(s) / 255.0,
        Attribute::Iris => s.iris,
        Attribute::Frost => s.frost,
        Attribute::Gobo => (s.gobo as f32 * 10.0 + 5.0).min(255.0) / 255.0,
        Attribute::GoboRotation => 0.5 + s.gobo_rpm / (2.0 * fixtures::MAX_GOBO_RPM),
        Attribute::Prism => prism_raw(s) / 255.0,
        Attribute::Red => s.color[0] - white,
        Attribute::Green => s.color[1] - white,
        Attribute::Blue => s.color[2] - white,
        Attribute::White => white,
        Attribute::Cyan => 1.0 - s.color[0],
        Attribute::Magenta => 1.0 - s.color[1],
        Attribute::Yellow => 1.0 - s.color[2],
        Attribute::Cto => 0.0,
        Attribute::ColorWheel { slots } => wheel_dmx_for_color(slots, s.color),
        Attribute::Zoom => lerp_inv(s.zoom_deg, t.beam_angle_deg),
        Attribute::Other => 0.0,
    }
}

/// Fixture state → DMX values, for the DMX monitor and future output.
pub fn encode(scene: &Scene) -> Universes {
    let mut out = Universes::new();
    for (_, f) in scene.fixtures() {
        let (Some(p), Some(t)) = (f.patch, fixtures::find(&f.type_id)) else { continue };
        let Some(mode) = t.mode(f.mode) else { continue };
        let white = match t.color {
            ColorSystem::Rgbw => f.state.color.iter().copied().fold(1.0, f32::min),
            _ => 0.0,
        };
        let uni = out.entry(p.universe).or_insert([0; 512]);
        let mut ch = (p.address - 1) as usize;
        for c in &mode.channels {
            let v = quantize(attr_to_normalized(t, &f.state, &c.attribute, white), c.fine);
            if ch < 512 {
                uni[ch] = (v >> 8) as u8;
            }
            if c.fine && ch + 1 < 512 {
                uni[ch + 1] = (v & 0xff) as u8;
            }
            ch += if c.fine { 2 } else { 1 };
        }
    }
    out
}

/// DMX values → fixture state (digital twin). Only fixtures whose universe is present change.
pub fn decode_into(scene: &mut Scene, universes: &Universes) {
    for o in &mut scene.objects {
        let crate::ObjectKind::Fixture(f) = &mut o.kind else { continue };
        let (Some(p), Some(t)) = (f.patch, fixtures::find(&f.type_id)) else { continue };
        let (Some(uni), Some(mode)) = (universes.get(&p.universe), t.mode(f.mode)) else { continue };
        let mut ch = (p.address - 1) as usize;
        let mut has_rgb = false;
        let mut rgb = [0.0f32; 3];
        let mut white = 0.0f32;
        let mut has_sub = false;
        let mut cmy = [0.0f32; 3];
        let mut cto = 0.0f32;
        let mut wheel_tint = [1.0f32; 3];
        let s = &mut f.state;
        for c in &mode.channels {
            let hi = uni.get(ch).copied().unwrap_or(0) as u16;
            let lo = if c.fine { uni.get(ch + 1).copied().unwrap_or(0) as u16 } else { 0 };
            let n = normalized(hi << 8 | lo, c.fine);
            let lerp = |(a, b): (f32, f32)| a + (b - a) * n;
            match &c.attribute {
                Attribute::Pan => s.pan_deg = lerp((-t.pan_range_deg / 2.0, t.pan_range_deg / 2.0)),
                Attribute::Tilt => s.tilt_deg = lerp((-t.tilt_range_deg / 2.0, t.tilt_range_deg / 2.0)),
                Attribute::Dimmer => s.dimmer = n,
                Attribute::Shutter => {
                    let v = (n * 255.0).round();
                    s.shutter_open = v >= 32.0;
                    s.strobe_hz = if (64.0..224.0).contains(&v) { 1.0 + (v - 64.0) / 159.0 * (fixtures::MAX_STROBE_HZ - 1.0) } else { 0.0 };
                }
                Attribute::Iris => s.iris = n,
                Attribute::Frost => s.frost = n,
                Attribute::Gobo => s.gobo = (((n * 255.0).round() as u16 / 10) as u8).min(fixtures::GOBO_COUNT),
                Attribute::GoboRotation => {
                    let v = (n * 255.0).round();
                    s.gobo_rpm = if (v - 128.0).abs() <= 3.0 { 0.0 } else { (n - 0.5) * 2.0 * fixtures::MAX_GOBO_RPM };
                }
                Attribute::Prism => {
                    let v = (n * 255.0).round();
                    s.prism = v >= 64.0;
                    s.prism_rpm = if v >= 128.0 { (v - 128.0) / 127.0 * fixtures::MAX_PRISM_RPM } else { 0.0 };
                }
                Attribute::Red => {
                    has_rgb = true;
                    rgb[0] = n;
                }
                Attribute::Green => {
                    has_rgb = true;
                    rgb[1] = n;
                }
                Attribute::Blue => {
                    has_rgb = true;
                    rgb[2] = n;
                }
                Attribute::White => {
                    has_rgb = true;
                    white = n;
                }
                Attribute::Cyan => {
                    has_sub = true;
                    cmy[0] = n;
                }
                Attribute::Magenta => {
                    has_sub = true;
                    cmy[1] = n;
                }
                Attribute::Yellow => {
                    has_sub = true;
                    cmy[2] = n;
                }
                Attribute::Cto => {
                    has_sub = true;
                    cto = n;
                }
                Attribute::ColorWheel { slots } => {
                    has_sub = true;
                    let slot = wheel_color(slots, hi as u8);
                    for k in 0..3 {
                        wheel_tint[k] *= slot[k];
                    }
                }
                Attribute::Zoom => s.zoom_deg = lerp(t.beam_angle_deg),
                Attribute::Other => {}
            }
            ch += if c.fine { 2 } else { 1 };
        }
        if has_rgb || has_sub {
            let mut color =
                if has_rgb { [(rgb[0] + white).min(1.0), (rgb[1] + white).min(1.0), (rgb[2] + white).min(1.0)] } else { [1.0; 3] };
            if has_sub {
                for k in 0..3 {
                    color[k] *= 1.0 - cmy[k];
                }
                if cto > 0.0 {
                    let warm = cto_warm_tint();
                    for k in 0..3 {
                        color[k] *= 1.0 + (warm[k] - 1.0) * cto;
                    }
                }
                for k in 0..3 {
                    color[k] *= wheel_tint[k];
                }
            }
            s.color = color;
        }
        t.clamp_state(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{ObjectKind, SceneObject, Transform};

    fn scene_with(n: usize, ty: &str) -> Scene {
        let mut s = Scene::default();
        for i in 0..n {
            let mut o = SceneObject::new(
                format!("F{i}"),
                Transform::default(),
                ObjectKind::Fixture(Fixture { type_id: ty.into(), mode: 0, patch: None, state: FixtureState::default() }),
            );
            o.id = s.alloc_id();
            s.objects.push(o);
        }
        s
    }

    fn set_patch(s: &mut Scene, plan: &[(ObjectId, DmxAddress)]) {
        for (id, p) in plan {
            if let ObjectKind::Fixture(f) = &mut s.get_mut(*id).unwrap().kind {
                f.patch = Some(*p);
            }
        }
    }

    #[test]
    fn auto_patch_packs_without_conflicts_or_universe_splits() {
        let mut s = scene_with(50, "generic.spot"); // 11 ch → 46 per universe
        let plan = auto_patch(&s, DmxAddress { universe: 1, address: 1 }, false);
        assert_eq!(plan.len(), 50);
        assert_eq!(plan[1].1, DmxAddress { universe: 1, address: 12 });
        assert_eq!(plan[45].1, DmxAddress { universe: 1, address: 496 });
        assert_eq!(plan[46].1, DmxAddress { universe: 2, address: 1 });
        set_patch(&mut s, &plan);
        assert!(find_conflicts(&s).is_empty());
    }

    #[test]
    fn overlaps_and_overflows_are_detected() {
        let mut s = scene_with(3, "generic.spot");
        let ids: Vec<_> = s.objects.iter().map(|o| o.id).collect();
        set_patch(
            &mut s,
            &[
                (ids[0], DmxAddress { universe: 1, address: 1 }),
                (ids[1], DmxAddress { universe: 1, address: 11 }), // overlaps last channel of #0
                (ids[2], DmxAddress { universe: 1, address: 505 }),
            ],
        );
        let issues = find_conflicts(&s);
        assert!(issues.contains(&PatchIssue::Overlap { a: ids[0], b: ids[1], universe: 1, first_channel: 11 }));
        assert!(issues.contains(&PatchIssue::OutOfUniverse { id: ids[2], universe: 1, last_channel: 515 }));
    }

    #[test]
    fn dmx_roundtrip_preserves_state_within_quantisation() {
        let mut s = scene_with(1, "generic.spot");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 3, address: 100 })]);
        let state = FixtureState {
            pan_deg: 123.4,
            tilt_deg: -56.7,
            dimmer: 0.5,
            color: [1.0, 0.25, 0.5],
            zoom_deg: 30.0,
            shutter_open: true,
            ..Default::default()
        };
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state = state;
        }
        let dmx = encode(&s);
        // channel layout: pan(2) tilt(2) dimmer shutter R G B W zoom
        let u = &dmx[&3];
        assert_eq!(u[99 + 4], 128); // dimmer 0.5
        assert_eq!(u[99 + 9], 64); // white = min(rgb) = 0.25
        let mut t = scene_with(1, "generic.spot");
        t.objects[0] = s.objects[0].clone();
        if let ObjectKind::Fixture(f) = &mut t.objects[0].kind {
            f.state = FixtureState::default();
        }
        decode_into(&mut t, &dmx);
        let got = t.objects[0].fixture().unwrap().state;
        assert!((got.pan_deg - state.pan_deg).abs() < 0.01, "16-bit pan: {}", got.pan_deg);
        assert!((got.tilt_deg - state.tilt_deg).abs() < 0.01);
        assert!((got.dimmer - 0.5).abs() < 0.003);
        for k in 0..3 {
            assert!((got.color[k] - state.color[k]).abs() < 0.005, "{:?}", got.color);
        }
        assert!((got.zoom_deg - 30.0).abs() < 0.2);
        assert!(got.shutter_open);
    }

    #[test]
    fn extended_mode_roundtrips_optics() {
        let mut s = scene_with(1, "generic.spot");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        let state = FixtureState {
            dimmer: 1.0,
            zoom_deg: 20.0,
            strobe_hz: 10.0,
            iris: 0.4,
            frost: 0.75,
            gobo: 3,
            gobo_rpm: -30.0,
            prism: true,
            prism_rpm: 15.0,
            ..Default::default()
        };
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.mode = 1;
            f.state = state;
        }
        let dmx = encode(&s);
        // pan(2) tilt(2) dimmer shutter R G B W zoom iris frost gobo gobo-rot prism
        assert_eq!(dmx[&1][13], 35, "gobo 3 sits in the middle of its slot");
        assert_eq!(dmx[&1][14], 64, "30 rpm counter-clockwise");
        let mut t = s.clone();
        if let ObjectKind::Fixture(f) = &mut t.objects[0].kind {
            f.state = FixtureState::default();
        }
        decode_into(&mut t, &dmx);
        let got = t.objects[0].fixture().unwrap().state;
        assert!((got.strobe_hz - 10.0).abs() < 0.1, "{}", got.strobe_hz);
        assert!((got.iris - 0.4).abs() < 0.003 && (got.frost - 0.75).abs() < 0.003);
        assert_eq!((got.gobo, got.prism), (3, true));
        assert!((got.gobo_rpm + 30.0).abs() < 0.5, "{}", got.gobo_rpm);
        assert!((got.prism_rpm - 15.0).abs() < 0.2, "{}", got.prism_rpm);
        // Rest positions decode to rest.
        let mut rest = s.clone();
        if let ObjectKind::Fixture(f) = &mut rest.objects[0].kind {
            f.state = FixtureState { dimmer: 1.0, ..Default::default() };
        }
        let mut back = rest.clone();
        decode_into(&mut back, &encode(&rest));
        let r = back.objects[0].fixture().unwrap().state;
        assert_eq!((r.strobe_hz, r.gobo, r.gobo_rpm, r.prism), (0.0, 0, 0.0, false));
        assert!(r.shutter_open);
    }

    #[test]
    fn cmy_subtractive_decoding_and_roundtrip() {
        let mut s = scene_with(1, "generic.cmy_spot");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        // Standard 11ch: pan(2) tilt(2) dimmer(5) shutter(6) C(7) M(8) Y(9) CTO(10) zoom(11)
        let mut u = [0u8; 512];
        u[4] = 255; // dimmer
        u[5] = 255; // shutter open
        let decode_cmy = |s: &mut Scene, u: &mut [u8; 512], c: u8, m: u8, y: u8| {
            u[6] = c;
            u[7] = m;
            u[8] = y;
            u[9] = 0; // CTO off
            let mut unis = Universes::new();
            unis.insert(1, *u);
            decode_into(s, &unis);
            s.objects[0].fixture().unwrap().state.color
        };
        assert_eq!(decode_cmy(&mut s, &mut u, 0, 0, 0), [1.0, 1.0, 1.0], "CMY at 0 is white");
        assert_eq!(decode_cmy(&mut s, &mut u, 255, 0, 0), [0.0, 1.0, 1.0], "full cyan removes red");
        assert_eq!(decode_cmy(&mut s, &mut u, 0, 255, 0), [1.0, 0.0, 1.0], "full magenta removes green");
        assert_eq!(decode_cmy(&mut s, &mut u, 0, 0, 255), [1.0, 1.0, 0.0], "full yellow removes blue");
        assert_eq!(decode_cmy(&mut s, &mut u, 0, 255, 255), [1.0, 0.0, 0.0], "magenta + yellow = red");
        // Repeated decoding of the same frame must be idempotent.
        let half_cyan = decode_cmy(&mut s, &mut u, 128, 0, 0);
        let half_cyan_again = decode_cmy(&mut s, &mut u, 128, 0, 0);
        assert_eq!(half_cyan, half_cyan_again);
        assert!((half_cyan[0] - (1.0 - 128.0 / 255.0)).abs() < 1e-4);

        // Encode -> decode roundtrip preserves state colour.
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.color = [0.2, 0.7, 0.4];
        }
        let dmx = encode(&s);
        let mut back = s.clone();
        if let ObjectKind::Fixture(f) = &mut back.objects[0].kind {
            f.state = FixtureState::default();
        }
        decode_into(&mut back, &dmx);
        let got = back.objects[0].fixture().unwrap().state.color;
        for k in 0..3 {
            assert!((got[k] - [0.2, 0.7, 0.4][k]).abs() < 0.005, "got {got:?}");
        }
    }

    #[test]
    fn cto_warms_white_and_composes_with_cmy() {
        let mut s = scene_with(1, "generic.cmy_spot");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        let mut u = [0u8; 512];
        u[4] = 255;
        u[5] = 255;
        let run = |s: &mut Scene, u: &mut [u8; 512], c: u8, cto: u8| {
            u[6] = c;
            u[7] = 0;
            u[8] = 0;
            u[9] = cto;
            let mut unis = Universes::new();
            unis.insert(1, *u);
            decode_into(s, &unis);
            s.objects[0].fixture().unwrap().state.color
        };
        let open = run(&mut s, &mut u, 0, 0);
        let half = run(&mut s, &mut u, 0, 128);
        let full = run(&mut s, &mut u, 0, 255);
        assert_eq!(open, [1.0, 1.0, 1.0]);
        assert!((full[0] - 1.0).abs() < 1e-4, "full CTO keeps red at 1: {full:?}");
        assert!(full[1] < 0.7 && full[2] < full[1] && full[2] > 0.0, "full CTO is ~3200 K warm tint: {full:?}");
        // Half CTO sits linearly halfway between open white and full CTO.
        let t = 128.0 / 255.0;
        for k in 0..3 {
            let expected = 1.0 + (full[k] - 1.0) * t;
            assert!((half[k] - expected).abs() < 1e-4, "channel {k}: {} vs {expected}", half[k]);
        }
        // CMY + CTO multiply together.
        let both = run(&mut s, &mut u, 128, 255);
        assert!((both[0] - (1.0 - t) * full[0]).abs() < 1e-4);
        assert!((both[1] - full[1]).abs() < 1e-4);
        assert!((both[2] - full[2]).abs() < 1e-4);
    }

    #[test]
    fn color_wheel_selects_slot_and_roundtrips() {
        let mut s = scene_with(1, "generic.wheel_spot");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        // Standard 8ch: pan(2) tilt(2) dimmer(5) shutter(6) color_wheel(7) zoom(8)
        let mut u = [0u8; 512];
        u[4] = 255;
        u[5] = 255;
        let run = |s: &mut Scene, u: &mut [u8; 512], v: u8| {
            u[6] = v;
            let mut unis = Universes::new();
            unis.insert(1, *u);
            decode_into(s, &unis);
            s.objects[0].fixture().unwrap().state.color
        };
        assert_eq!(run(&mut s, &mut u, 0), [1.0, 1.0, 1.0], "slot 0: open");
        assert_eq!(run(&mut s, &mut u, 31), [1.0, 1.0, 1.0], "top of slot 0");
        assert_eq!(run(&mut s, &mut u, 32), [1.0, 0.04, 0.02], "slot 1: red");
        assert_eq!(run(&mut s, &mut u, 63), [1.0, 0.04, 0.02], "top of slot 1");
        assert_eq!(run(&mut s, &mut u, 64), [0.04, 1.0, 0.08], "slot 2: green");
        assert_eq!(run(&mut s, &mut u, 96), [0.03, 0.12, 1.0], "slot 3: blue");
        assert_eq!(run(&mut s, &mut u, 128), [1.0, 0.45, 0.02], "slot 4: amber");
        assert_eq!(run(&mut s, &mut u, 255), [1.0, 0.90, 0.02], "last slot: yellow");
        // Repeated decoding stays identical.
        assert_eq!(run(&mut s, &mut u, 32), [1.0, 0.04, 0.02]);

        // Encode -> decode picks the matching slot.
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.color = [1.0, 0.0, 0.0];
        }
        let dmx = encode(&s);
        assert!((32..=63).contains(&dmx[&1][6]), "red encodes into red slot: {}", dmx[&1][6]);
        let mut back = s.clone();
        decode_into(&mut back, &dmx);
        assert_eq!(back.objects[0].fixture().unwrap().state.color, [1.0, 0.04, 0.02]);
    }
}
