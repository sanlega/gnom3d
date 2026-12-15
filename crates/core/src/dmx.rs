//! DMX512 patch: addressing, conflict detection, auto-patch and the mapping between DMX
//! channel values and fixture attributes (both directions).
//!
//! Universes are numbered from 1 in the UI and the project file (sACN convention). Art-Net
//! port-addresses are 0-based: Art-Net universe `n` is GNOM3D universe `n + 1`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::command::CommandError;
use crate::fixtures::{self, Attribute, ColorSystem, FixtureType};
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

/// Shutter channel convention for the generic types: 0..=31 closed, 32..=255 open.
const SHUTTER_OPEN: f32 = 32.0 / 255.0;

fn attr_to_normalized(t: &FixtureType, s: &FixtureState, attr: Attribute, white: f32) -> f32 {
    let lerp_inv = |v: f32, (lo, hi): (f32, f32)| if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    match attr {
        Attribute::Pan => lerp_inv(s.pan_deg, (-t.pan_range_deg / 2.0, t.pan_range_deg / 2.0)),
        Attribute::Tilt => lerp_inv(s.tilt_deg, (-t.tilt_range_deg / 2.0, t.tilt_range_deg / 2.0)),
        Attribute::Dimmer => s.dimmer,
        Attribute::Shutter => {
            if s.shutter_open {
                1.0
            } else {
                0.0
            }
        }
        Attribute::Red => s.color[0] - white,
        Attribute::Green => s.color[1] - white,
        Attribute::Blue => s.color[2] - white,
        Attribute::White => white,
        Attribute::Zoom => lerp_inv(s.zoom_deg, t.beam_angle_deg),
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
            let v = quantize(attr_to_normalized(t, &f.state, c.attribute, white), c.fine);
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
        let mut white = 0.0;
        let s = &mut f.state;
        for c in &mode.channels {
            let hi = uni.get(ch).copied().unwrap_or(0) as u16;
            let lo = if c.fine { uni.get(ch + 1).copied().unwrap_or(0) as u16 } else { 0 };
            let n = normalized(hi << 8 | lo, c.fine);
            let lerp = |(a, b): (f32, f32)| a + (b - a) * n;
            match c.attribute {
                Attribute::Pan => s.pan_deg = lerp((-t.pan_range_deg / 2.0, t.pan_range_deg / 2.0)),
                Attribute::Tilt => s.tilt_deg = lerp((-t.tilt_range_deg / 2.0, t.tilt_range_deg / 2.0)),
                Attribute::Dimmer => s.dimmer = n,
                Attribute::Shutter => s.shutter_open = n >= SHUTTER_OPEN,
                Attribute::Red => s.color[0] = n,
                Attribute::Green => s.color[1] = n,
                Attribute::Blue => s.color[2] = n,
                Attribute::White => white = n,
                Attribute::Zoom => s.zoom_deg = lerp(t.beam_angle_deg),
            }
            ch += if c.fine { 2 } else { 1 };
        }
        for c in &mut s.color {
            *c = (*c + white).min(1.0);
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
        let state =
            FixtureState { pan_deg: 123.4, tilt_deg: -56.7, dimmer: 0.5, color: [1.0, 0.25, 0.5], zoom_deg: 30.0, shutter_open: true };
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
}
