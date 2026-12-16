//! DMX512 patch: addressing, conflict detection, auto-patch and the mapping between DMX
//! channel values and fixture attributes (both directions).
//!
//! Universes are numbered from 1 in the UI and the project file (sACN convention). Art-Net
//! port-addresses are 0-based: Art-Net universe `n` is GNOM3D universe `n + 1`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::command::CommandError;
use crate::fixtures::{self, Attribute, ColorSlot, ColorSystem, DmxMode, DmxRange, FixtureType, RangeEffect};
use crate::photometry;
use crate::scene::{
    Fixture, FixtureState, LED_SCREEN_PIXELS_PER_UNIVERSE, MAX_LED_SCREEN_HEIGHT, MAX_LED_SCREEN_WIDTH, ObjectId, ObjectKind, Scene,
};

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

/// Validates that an LED screen's DMX patch fits at least one pixel in its starting universe
/// (`address <= 510`) and that its universe span stays within `1..=63999`.
pub fn validate_led_screen_patch(patch: DmxAddress, pixels_x: u16, pixels_y: u16) -> Result<(), CommandError> {
    patch.validate()?;
    if patch.address > 510 {
        return Err(CommandError(format!(
            "LED screen start address {} leaves fewer than 3 channels in universe {}",
            patch.address, patch.universe
        )));
    }
    let total = pixels_x as usize * pixels_y as usize;
    if total == 0 {
        return Ok(());
    }
    let first_cap = (513 - patch.address as usize) / 3;
    let extra_universes = total.saturating_sub(first_cap).div_ceil(LED_SCREEN_PIXELS_PER_UNIVERSE);
    let last_u = patch.universe as usize + extra_universes;
    if last_u > 63999 {
        return Err(CommandError(format!("LED screen spans past universe 63999 (ends at universe {last_u})")));
    }
    Ok(())
}

/// Per-universe channel spans `(universe, first_1based, last_1based)` occupied by an LED screen
/// of `pixels_x × pixels_y` starting at `patch`.
///
/// Layout: pixels run row-major (top-left to bottom-right), 3 consecutive channels `(R, G, B)`
/// per pixel. Pixels are never split across universe boundaries: the first universe holds
/// `(513 - patch.address) / 3` pixels starting at `patch.address`, and each following consecutive
/// universe holds up to `512 / 3 = 170` pixels starting at channel 1 (channels 511–512 unused).
pub fn led_screen_spans(patch: DmxAddress, pixels_x: u16, pixels_y: u16) -> Vec<(u16, u16, u16)> {
    let mut rem = pixels_x as usize * pixels_y as usize;
    if rem == 0 || patch.address == 0 || patch.address > 510 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let first_cap = (513 - patch.address as usize) / 3;
    let take = rem.min(first_cap);
    if take > 0 {
        out.push((patch.universe, patch.address, patch.address + (take * 3) as u16 - 1));
        rem -= take;
    }
    let mut u = patch.universe as usize + 1;
    while rem > 0 && u <= 63999 {
        let take = rem.min(LED_SCREEN_PIXELS_PER_UNIVERSE);
        out.push((u as u16, 1, (take * 3) as u16));
        rem -= take;
        u += 1;
    }
    out
}

/// Maps 0-based pixel `(x, y)` (top-left origin) of an LED screen to `(universe, 0-based R index)`.
pub fn led_screen_pixel_slot(patch: DmxAddress, pixels_x: u16, x: u16, y: u16) -> Option<(u16, usize)> {
    if patch.address == 0 || patch.address > 510 || x >= pixels_x {
        return None;
    }
    let idx = y as usize * pixels_x as usize + x as usize;
    let first_cap = (513 - patch.address as usize) / 3;
    if idx < first_cap {
        Some((patch.universe, (patch.address as usize - 1) + idx * 3))
    } else {
        let rem = idx - first_cap;
        let u = patch.universe as usize + 1 + rem / LED_SCREEN_PIXELS_PER_UNIVERSE;
        (u <= 63999).then_some((u as u16, (rem % LED_SCREEN_PIXELS_PER_UNIVERSE) * 3))
    }
}

/// All 1-based DMX universes referenced by patched fixtures and LED screens in `scene`.
pub fn scene_universes(scene: &Scene) -> std::collections::BTreeSet<u16> {
    let mut out = std::collections::BTreeSet::new();
    for o in &scene.objects {
        match &o.kind {
            ObjectKind::Fixture(f) => {
                if let Some(p) = f.patch {
                    out.insert(p.universe);
                }
            }
            ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), .. } => {
                for (u, _, _) in led_screen_spans(*p, *pixels_x, *pixels_y) {
                    out.insert(u);
                }
            }
            ObjectKind::HazeMachine { patch: Some(p), .. } => {
                out.insert(p.universe);
            }
            _ => {}
        }
    }
    out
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
    for o in &scene.objects {
        match &o.kind {
            ObjectKind::Fixture(f) => {
                let (Some(p), Some(n)) = (f.patch, footprint(f)) else { continue };
                let end = p.address + n - 1;
                if end > 512 {
                    issues.push(PatchIssue::OutOfUniverse { id: o.id, universe: p.universe, last_channel: end });
                }
                spans.push((p.universe, p.address, end.min(512), o.id));
            }
            ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), .. } => {
                if p.address > 510 {
                    issues.push(PatchIssue::OutOfUniverse { id: o.id, universe: p.universe, last_channel: p.address + 2 });
                } else {
                    for (u, start, end) in led_screen_spans(*p, *pixels_x, *pixels_y) {
                        spans.push((u, start, end, o.id));
                    }
                }
            }
            ObjectKind::HazeMachine { patch: Some(p), .. } => spans.push((p.universe, p.address, p.address, o.id)),
            _ => {}
        }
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
    for o in &scene.objects {
        if let ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), .. } = &o.kind {
            for (u, s, e) in led_screen_spans(*p, *pixels_x, *pixels_y) {
                used.entry(u).or_default().push((s, e));
            }
        }
        if let ObjectKind::HazeMachine { patch: Some(p), .. } = &o.kind {
            used.entry(p.universe).or_default().push((p.address, p.address));
        }
    }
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

/// The range of an imported function table that `v` falls in, and the position (0..=1) inside it.
fn table_pick(ranges: &[DmxRange], v: u8) -> Option<(RangeEffect, f32)> {
    let i = ranges.iter().rposition(|r| r.start_dmx <= v)?;
    let start = ranges[i].start_dmx as f32;
    let end = ranges.get(i + 1).map_or(255.0, |n| n.start_dmx as f32 - 1.0);
    let t = if end > start { (v as f32 - start) / (end - start) } else { 0.0 };
    Some((ranges[i].effect, t.clamp(0.0, 1.0)))
}

fn apply_range(s: &mut FixtureState, effect: RangeEffect, t: f32) {
    let [a, b] = effect.speeds();
    let speed = a + (b - a) * t;
    match effect {
        RangeEffect::Closed => (s.shutter_open, s.strobe_hz) = (false, 0.0),
        RangeEffect::Open => (s.shutter_open, s.strobe_hz) = (true, 0.0),
        RangeEffect::Strobe { .. } => (s.shutter_open, s.strobe_hz) = (true, speed),
        RangeEffect::Gobo { index, .. } => (s.gobo, s.gobo_rpm) = (index, speed),
        RangeEffect::PrismOut => (s.prism, s.prism_rpm) = (false, 0.0),
        RangeEffect::PrismIn { .. } => (s.prism, s.prism_rpm) = (true, speed),
    }
}

/// The DMX value (0..=1) that reproduces `s` on a function-table channel; 0 when no range matches.
fn table_value(ranges: &[DmxRange], s: &FixtureState) -> f32 {
    let at = |[a, b]: [f32; 2], v: f32| {
        if (b - a).abs() > 1e-6 {
            Some((v - a) / (b - a)).filter(|t| (-1e-4..=1.0 + 1e-4).contains(t))
        } else {
            ((v - a).abs() < 1e-3).then_some(0.0)
        }
    };
    for (i, r) in ranges.iter().enumerate() {
        let sp = r.effect.speeds();
        let t = match r.effect {
            RangeEffect::Closed => (!s.shutter_open).then_some(0.0),
            RangeEffect::Open => (s.shutter_open && s.strobe_hz == 0.0).then_some(0.0),
            RangeEffect::Strobe { .. } if s.shutter_open && s.strobe_hz > 0.0 => at(sp, s.strobe_hz),
            RangeEffect::Gobo { index, .. } if index == s.gobo => at(sp, s.gobo_rpm),
            RangeEffect::PrismOut => (!s.prism).then_some(0.0),
            RangeEffect::PrismIn { .. } if s.prism => at(sp, s.prism_rpm),
            _ => None,
        };
        if let Some(t) = t {
            let start = r.start_dmx as f32;
            let end = ranges.get(i + 1).map_or(255.0, |n| n.start_dmx as f32 - 1.0);
            return (start + t.clamp(0.0, 1.0) * (end - start).max(0.0)).round() / 255.0;
        }
    }
    0.0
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

fn attr_to_normalized(t: &FixtureType, mode: &DmxMode, s: &FixtureState, attr: &Attribute, white: f32, has_dimmer: bool) -> f32 {
    let lerp_inv = |v: f32, (lo, hi): (f32, f32)| if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    let cell_rgba = |cell: u16| {
        let mut c = s.cell_colors.get(cell as usize).copied().unwrap_or(s.color);
        if !has_dimmer {
            for v in &mut c {
                *v *= s.dimmer;
            }
        }
        let has_w = mode.channels.iter().any(|ch| ch.attribute == Attribute::CellWhite { cell });
        let w = if has_w { c[0].min(c[1]).min(c[2]) } else { 0.0 };
        (c, w)
    };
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
        Attribute::ShutterTable { ranges } | Attribute::GoboTable { ranges } | Attribute::PrismTable { ranges } => table_value(ranges, s),
        Attribute::Red => s.color[0] - white,
        Attribute::Green => s.color[1] - white,
        Attribute::Blue => s.color[2] - white,
        Attribute::White => white,
        Attribute::Cyan => 1.0 - s.color[0],
        Attribute::Magenta => 1.0 - s.color[1],
        Attribute::Yellow => 1.0 - s.color[2],
        // Mixed colours are sent from RGB(W); the extra emitters stay at 0.
        Attribute::Cto | Attribute::Amber | Attribute::Lime | Attribute::Uv => 0.0,
        // With CMY in the same mode the CMY makes the whole colour: leave the wheel open (whitest
        // slot) so decoding does not apply the colour twice.
        Attribute::ColorWheel { slots } if mode.channels.iter().any(|c| c.attribute == Attribute::Cyan) => {
            wheel_dmx_for_color(slots, [1.0; 3])
        }
        Attribute::ColorWheel { slots } => wheel_dmx_for_color(slots, s.color),
        Attribute::Zoom => lerp_inv(s.zoom_deg, t.beam_angle_deg),
        Attribute::CellRed { cell } => {
            let (c, w) = cell_rgba(*cell);
            c[0] - w
        }
        Attribute::CellGreen { cell } => {
            let (c, w) = cell_rgba(*cell);
            c[1] - w
        }
        Attribute::CellBlue { cell } => {
            let (c, w) = cell_rgba(*cell);
            c[2] - w
        }
        Attribute::CellWhite { cell } => cell_rgba(*cell).1,
        Attribute::Other => 0.0,
    }
}

/// Linear-RGB tint each extra LED colour adds at full: amber (~590 nm), lime (~565 nm) and UV,
/// which only shows as a faint violet. Approximations for the look, not measured spectra.
pub const ADDITIVE_TINTS: [[f32; 3]; 3] = [[1.0, 0.42, 0.0], [0.55, 1.0, 0.05], [0.12, 0.0, 0.3]];

/// Fixture & LED screen state → DMX values, for the DMX monitor and test output.
pub fn encode(scene: &Scene) -> Universes {
    let mut out = Universes::new();
    for o in &scene.objects {
        match &o.kind {
            ObjectKind::Fixture(f) => {
                let (Some(p), Some(t)) = (f.patch, fixtures::find(&f.type_id)) else { continue };
                let Some(mode) = t.mode(f.mode) else { continue };
                let has_white = mode.channels.iter().any(|c| c.attribute == Attribute::White);
                let has_dimmer = mode.channels.iter().any(|c| c.attribute == Attribute::Dimmer);
                let white = match t.color {
                    ColorSystem::Rgbw if has_white => f.state.color.iter().copied().fold(1.0, f32::min),
                    _ => 0.0,
                };
                let uni = out.entry(p.universe).or_insert([0; 512]);
                let mut ch = (p.address - 1) as usize;
                for c in &mode.channels {
                    let v = quantize(attr_to_normalized(t, mode, &f.state, &c.attribute, white, has_dimmer), c.fine);
                    if ch < 512 {
                        uni[ch] = (v >> 8) as u8;
                    }
                    if c.fine && ch + 1 < 512 {
                        uni[ch + 1] = (v & 0xff) as u8;
                    }
                    ch += if c.fine { 2 } else { 1 };
                }
            }
            // Safety: GNOM3D never drives a real haze machine, so its channel always goes out as 0
            // (`gnom3d-cli artnet-test` sends this over the network).
            ObjectKind::HazeMachine { patch: Some(p), .. } if (1..=512).contains(&p.address) => {
                out.entry(p.universe).or_insert([0; 512]);
            }
            ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), pixels, .. } => {
                let total = *pixels_x as usize * *pixels_y as usize;
                if total == 0 || *pixels_x > MAX_LED_SCREEN_WIDTH || *pixels_y > MAX_LED_SCREEN_HEIGHT || p.address > 510 {
                    continue;
                }
                for (u, _, _) in led_screen_spans(*p, *pixels_x, *pixels_y) {
                    out.entry(u).or_insert([0; 512]);
                }
                if pixels.len() != total * 4 {
                    continue;
                }
                for y in 0..*pixels_y {
                    for x in 0..*pixels_x {
                        let Some((u, slot)) = led_screen_pixel_slot(*p, *pixels_x, x, y) else { continue };
                        let i = (y as usize * *pixels_x as usize + x as usize) * 4;
                        let uni = out.entry(u).or_insert([0; 512]);
                        uni[slot] = pixels[i];
                        uni[slot + 1] = pixels[i + 1];
                        uni[slot + 2] = pixels[i + 2];
                    }
                }
            }
            _ => {}
        }
    }
    // Safety: even a fixture patched over a haze machine must not reach it (see the arm above).
    for o in &scene.objects {
        if let ObjectKind::HazeMachine { patch: Some(p), .. } = o.kind
            && let Some(u) = out.get_mut(&p.universe)
            && (1..=512).contains(&p.address)
        {
            u[p.address as usize - 1] = 0;
        }
    }
    out
}

/// DMX values → fixture & LED screen state (digital twin). Only objects whose universe is present change.
pub fn decode_into(scene: &mut Scene, universes: &Universes) {
    for o in &mut scene.objects {
        match &mut o.kind {
            ObjectKind::Fixture(f) => {
                let (Some(p), Some(t)) = (f.patch, fixtures::find(&f.type_id)) else { continue };
                let (Some(uni), Some(mode)) = (universes.get(&p.universe), t.mode(f.mode)) else { continue };
                let mut ch = (p.address - 1) as usize;
                let mut has_dimmer = false;
                let mut has_rgb = false;
                let mut rgb = [0.0f32; 3];
                let mut white = 0.0f32;
                let mut has_sub = false;
                let mut cmy = [0.0f32; 3];
                let mut cto = 0.0f32;
                let mut wheel_tint = [1.0f32; 3];
                let mut cell_rgb: Vec<[f32; 3]> = Vec::new();
                let mut cell_w: Vec<f32> = Vec::new();
                let s = &mut f.state;
                for c in &mode.channels {
                    let hi = uni.get(ch).copied().unwrap_or(0) as u16;
                    let lo = if c.fine { uni.get(ch + 1).copied().unwrap_or(0) as u16 } else { 0 };
                    let n = normalized(hi << 8 | lo, c.fine);
                    let lerp = |(a, b): (f32, f32)| a + (b - a) * n;
                    match &c.attribute {
                        Attribute::Pan => s.pan_deg = lerp((-t.pan_range_deg / 2.0, t.pan_range_deg / 2.0)),
                        Attribute::Tilt => s.tilt_deg = lerp((-t.tilt_range_deg / 2.0, t.tilt_range_deg / 2.0)),
                        Attribute::Dimmer => {
                            has_dimmer = true;
                            s.dimmer = n;
                        }
                        Attribute::Shutter => {
                            let v = (n * 255.0).round();
                            s.shutter_open = v >= 32.0;
                            s.strobe_hz =
                                if (64.0..224.0).contains(&v) { 1.0 + (v - 64.0) / 159.0 * (fixtures::MAX_STROBE_HZ - 1.0) } else { 0.0 };
                        }
                        Attribute::Iris => s.iris = n,
                        Attribute::Frost => s.frost = n,
                        Attribute::Gobo => s.gobo = (((n * 255.0).round() as u16 / 10) as u8).min(t.max_gobo()),
                        Attribute::GoboRotation => {
                            let v = (n * 255.0).round();
                            s.gobo_rpm = if (v - 128.0).abs() <= 3.0 { 0.0 } else { (n - 0.5) * 2.0 * fixtures::MAX_GOBO_RPM };
                        }
                        Attribute::Prism => {
                            let v = (n * 255.0).round();
                            s.prism = v >= 64.0;
                            s.prism_rpm = if v >= 128.0 { (v - 128.0) / 127.0 * fixtures::MAX_PRISM_RPM } else { 0.0 };
                        }
                        Attribute::ShutterTable { ranges } | Attribute::GoboTable { ranges } | Attribute::PrismTable { ranges } => {
                            if let Some((effect, t)) = table_pick(ranges, hi as u8) {
                                apply_range(s, effect, t);
                            }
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
                        Attribute::Amber | Attribute::Lime | Attribute::Uv => {
                            has_rgb = true;
                            let tint = match c.attribute {
                                Attribute::Amber => ADDITIVE_TINTS[0],
                                Attribute::Lime => ADDITIVE_TINTS[1],
                                _ => ADDITIVE_TINTS[2],
                            };
                            for k in 0..3 {
                                rgb[k] += n * tint[k];
                            }
                        }
                        Attribute::ColorWheel { slots } => {
                            has_sub = true;
                            let slot = wheel_color(slots, hi as u8);
                            for k in 0..3 {
                                wheel_tint[k] *= slot[k];
                            }
                        }
                        Attribute::Zoom => s.zoom_deg = lerp(t.beam_angle_deg),
                        Attribute::CellRed { cell }
                        | Attribute::CellGreen { cell }
                        | Attribute::CellBlue { cell }
                        | Attribute::CellWhite { cell } => {
                            let idx = *cell as usize;
                            if idx < fixtures::MAX_PIXEL_CELLS {
                                if cell_rgb.len() <= idx {
                                    cell_rgb.resize(idx + 1, [0.0; 3]);
                                    cell_w.resize(idx + 1, 0.0);
                                }
                                match c.attribute {
                                    Attribute::CellRed { .. } => cell_rgb[idx][0] = n,
                                    Attribute::CellGreen { .. } => cell_rgb[idx][1] = n,
                                    Attribute::CellBlue { .. } => cell_rgb[idx][2] = n,
                                    Attribute::CellWhite { .. } => cell_w[idx] = n,
                                    _ => {}
                                }
                            }
                        }
                        Attribute::Other => {}
                    }
                    ch += if c.fine { 2 } else { 1 };
                }
                if !cell_rgb.is_empty() {
                    let cells: Vec<[f32; 3]> = cell_rgb
                        .iter()
                        .zip(&cell_w)
                        .map(|(c, &w)| [(c[0] + w).min(1.0), (c[1] + w).min(1.0), (c[2] + w).min(1.0)])
                        .collect();
                    if !has_dimmer {
                        // Raw pixel modes carry brightness inside each cell's RGB(W) channels.
                        s.dimmer = 1.0;
                    }
                    if !has_rgb && !has_sub {
                        let inv = 1.0 / cells.len() as f32;
                        let mut avg = [0.0f32; 3];
                        for c in &cells {
                            avg[0] += c[0] * inv;
                            avg[1] += c[1] * inv;
                            avg[2] += c[2] * inv;
                        }
                        s.color = avg;
                    }
                    s.cell_colors = cells;
                } else {
                    s.cell_colors.clear();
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
            ObjectKind::HazeMachine { output, patch: Some(p), .. } if (1..=512).contains(&p.address) => {
                if let Some(u) = universes.get(&p.universe) {
                    *output = u[p.address as usize - 1] as f32 / 255.0;
                }
            }
            ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), pixels, .. } => {
                let total = *pixels_x as usize * *pixels_y as usize;
                if total == 0 || *pixels_x > MAX_LED_SCREEN_WIDTH || *pixels_y > MAX_LED_SCREEN_HEIGHT || p.address > 510 {
                    continue;
                }
                let spans = led_screen_spans(*p, *pixels_x, *pixels_y);
                if !spans.iter().any(|(u, _, _)| universes.contains_key(u)) {
                    continue;
                }
                if pixels.len() != total * 4 {
                    pixels.resize(total * 4, 0);
                    for px in pixels.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                }
                for y in 0..*pixels_y {
                    for x in 0..*pixels_x {
                        let Some((u, slot)) = led_screen_pixel_slot(*p, *pixels_x, x, y) else { continue };
                        let Some(uni) = universes.get(&u) else { continue };
                        let i = (y as usize * *pixels_x as usize + x as usize) * 4;
                        pixels[i] = uni[slot];
                        pixels[i + 1] = uni[slot + 1];
                        pixels[i + 2] = uni[slot + 2];
                        pixels[i + 3] = 255;
                    }
                }
            }
            _ => {}
        }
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
    fn amber_channel_tints_the_beam() {
        // ADJ 12P HEX IP, mode 2: R G B W A UV Dimmer.
        let mut s = scene_with(1, "ofl.american-dj.12p-hex-ip");
        let id = s.objects[0].id;
        if let ObjectKind::Fixture(f) = &mut s.get_mut(id).unwrap().kind {
            f.mode = 1;
            f.patch = Some(DmxAddress { universe: 1, address: 1 });
        }
        let mut u = [0u8; 512];
        u[4] = 255; // amber
        u[6] = 255; // dimmer
        decode_into(&mut s, &Universes::from([(1, u)]));
        let ObjectKind::Fixture(f) = &s.objects[0].kind else { unreachable!() };
        let c = f.state.color;
        assert!(c[0] > c[1] && c[1] > c[2] && c[1] > 0.2, "amber light: {c:?}");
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
            f.state = state.clone();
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
        let got = &t.objects[0].fixture().unwrap().state;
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
        let got = &t.objects[0].fixture().unwrap().state;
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
        let r = &back.objects[0].fixture().unwrap().state;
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

    #[test]
    fn pixel_bar_rgbw_and_rgb_decode_and_roundtrip() {
        // 8-cell RGBW pixel bar (mode 0 = Pixel 8xRGBW 32ch, no master dimmer channel).
        let mut s = scene_with(1, "generic.pixelbar");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        let mut u = [0u8; 512];
        // Cell 0: pure red (255, 0, 0, 0)
        u[0] = 255;
        // Cell 1: pure white via W channel (0, 0, 0, 255)
        u[7] = 255;
        // Cell 2: half green + half white -> [0.5, 1.0, 0.5]
        u[9] = 128;
        u[11] = 128;
        // Cell 7 (last): pure blue (0, 0, 255, 0)
        u[7 * 4 + 2] = 255;
        let mut unis = Universes::new();
        unis.insert(1, u);
        decode_into(&mut s, &unis);
        let st = &s.objects[0].fixture().unwrap().state;
        assert_eq!(st.dimmer, 1.0, "raw pixel mode without dimmer channel keeps dimmer at 1");
        assert_eq!(st.cell_colors.len(), 8);
        assert_eq!(st.cell_colors[0], [1.0, 0.0, 0.0]);
        assert_eq!(st.cell_colors[1], [1.0, 1.0, 1.0]);
        assert!((st.cell_colors[2][0] - 128.0 / 255.0).abs() < 1e-4);
        assert!((st.cell_colors[2][1] - 1.0).abs() < 1e-4);
        assert!((st.cell_colors[2][2] - 128.0 / 255.0).abs() < 1e-4);
        assert_eq!(st.cell_colors[3], [0.0, 0.0, 0.0]);
        assert_eq!(st.cell_colors[7], [0.0, 0.0, 1.0]);

        // Roundtrip encode -> decode preserves all 8 cell colours.
        let encoded = encode(&s);
        let mut back = s.clone();
        if let ObjectKind::Fixture(f) = &mut back.objects[0].kind {
            f.state = FixtureState::default();
        }
        decode_into(&mut back, &encoded);
        let got = &back.objects[0].fixture().unwrap().state;
        assert_eq!(got.cell_colors.len(), 8);
        for i in 0..8 {
            for k in 0..3 {
                assert!((got.cell_colors[i][k] - st.cell_colors[i][k]).abs() < 0.005, "cell {i}[{k}]");
            }
        }

        // 12-cell RGB batten with master dimmer (mode 2 = Pixel 12xRGB+Dim 37ch).
        let mut b = scene_with(1, "generic.ledbar");
        let bid = b.objects[0].id;
        set_patch(&mut b, &[(bid, DmxAddress { universe: 2, address: 10 })]);
        if let ObjectKind::Fixture(f) = &mut b.objects[0].kind {
            f.mode = 2;
        }
        let mut u2 = [0u8; 512];
        u2[9] = 128; // master dimmer ~0.5
        u2[10] = 255; // cell 0 R
        u2[10 + 11 * 3 + 2] = 255; // cell 11 B
        let mut unis2 = Universes::new();
        unis2.insert(2, u2);
        decode_into(&mut b, &unis2);
        let bst = &b.objects[0].fixture().unwrap().state;
        assert!((bst.dimmer - 128.0 / 255.0).abs() < 1e-4);
        assert_eq!(bst.cell_colors.len(), 12);
        assert_eq!(bst.cell_colors[0], [1.0, 0.0, 0.0]);
        assert_eq!(bst.cell_colors[11], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn led_screen_universe_spanning_layout_decode_and_conflicts() {
        // 16 x 16 = 256 pixels starting at 1.001 -> 170 px in U1 (ch 1..=510), 86 px in U2 (ch 1..=258).
        let p = DmxAddress { universe: 1, address: 1 };
        assert_eq!(led_screen_spans(p, 16, 16), vec![(1, 1, 510), (2, 1, 258)]);
        assert_eq!(led_screen_pixel_slot(p, 16, 0, 0), Some((1, 0)));
        // Pixel index 169 = (9, 10) is the last pixel in U1: channels 508, 509, 510 (0-based 507..510).
        assert_eq!(led_screen_pixel_slot(p, 16, 9, 10), Some((1, 507)));
        // Pixel index 170 = (10, 10) starts U2 at channel 1 (0-based 0); U1 ch 511–512 are skipped.
        assert_eq!(led_screen_pixel_slot(p, 16, 10, 10), Some((2, 0)));
        // Last pixel 255 = (15, 15) is pixel 85 in U2: 0-based 255..258.
        assert_eq!(led_screen_pixel_slot(p, 16, 15, 15), Some((2, 255)));

        // Non-1 start address: 100 pixels at 2.301 -> (513-301)/3 = 70 px in U2 (301..=510), 30 px in U3 (1..=90).
        let p2 = DmxAddress { universe: 2, address: 301 };
        assert_eq!(led_screen_spans(p2, 10, 10), vec![(2, 301, 510), (3, 1, 90)]);
        assert_eq!(led_screen_pixel_slot(p2, 10, 0, 7), Some((3, 0)));

        // Validation rejects start address > 510 and universe overflow past 63999.
        assert!(validate_led_screen_patch(DmxAddress { universe: 1, address: 511 }, 2, 2).is_err());
        assert!(validate_led_screen_patch(DmxAddress { universe: 63999, address: 1 }, 16, 16).is_err());
        assert!(validate_led_screen_patch(DmxAddress { universe: 1, address: 1 }, 64, 36).is_ok());

        // Decode + roundtrip across U1 and U2.
        let mut s = Scene::default();
        let mut screen = SceneObject::new(
            "Wall",
            Transform::default(),
            ObjectKind::LedScreen { width: 4.0, height: 4.0, pixels_x: 16, pixels_y: 16, patch: Some(p), pixels: Vec::new(), media: None },
        );
        screen.id = s.alloc_id();
        let screen_id = screen.id;
        s.objects.push(screen);

        let mut u1 = [0u8; 512];
        let mut u2 = [0u8; 512];
        u1[0] = 200;
        u1[1] = 10;
        u1[2] = 20; // pixel (0, 0)
        u1[507] = 11;
        u1[508] = 222;
        u1[509] = 33; // pixel 169 = (9, 10)
        u1[510] = 99;
        u1[511] = 99; // unused tail of U1, must be ignored
        u2[0] = 44;
        u2[1] = 55;
        u2[2] = 240; // pixel 170 = (10, 10)
        u2[255] = 255;
        u2[256] = 255;
        u2[257] = 255; // pixel 255 = (15, 15)
        let mut unis = Universes::new();
        unis.insert(1, u1);
        unis.insert(2, u2);
        decode_into(&mut s, &unis);

        let ObjectKind::LedScreen { pixels, .. } = &s.get(screen_id).unwrap().kind else { unreachable!() };
        assert_eq!(pixels.len(), 256 * 4);
        assert_eq!(&pixels[0..4], &[200, 10, 20, 255]);
        assert_eq!(&pixels[169 * 4..170 * 4], &[11, 222, 33, 255]);
        assert_eq!(&pixels[170 * 4..171 * 4], &[44, 55, 240, 255]);
        assert_eq!(&pixels[255 * 4..256 * 4], &[255, 255, 255, 255]);

        // Encode back produces the same RGB channels (and leaves tail 510..512 zero).
        let back = encode(&s);
        assert_eq!(&back[&1][0..3], &[200, 10, 20]);
        assert_eq!(&back[&1][507..510], &[11, 222, 33]);
        assert_eq!(&back[&1][510..512], &[0, 0]);
        assert_eq!(&back[&2][0..3], &[44, 55, 240]);
        assert_eq!(&back[&2][255..258], &[255, 255, 255]);

        // Overlap with a fixture patched inside U2's used range is detected.
        let mut fx = SceneObject::new(
            "Spot",
            Transform::default(),
            ObjectKind::Fixture(Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: Some(DmxAddress { universe: 2, address: 200 }),
                state: FixtureState::default(),
            }),
        );
        fx.id = s.alloc_id();
        let fx_id = fx.id;
        s.objects.push(fx);
        let conflicts = find_conflicts(&s);
        assert!(conflicts.contains(&PatchIssue::Overlap { a: screen_id, b: fx_id, universe: 2, first_channel: 200 }), "{conflicts:?}");
    }

    #[test]
    fn cmy_with_a_colour_wheel_does_not_apply_the_colour_twice() {
        let mut t = fixtures::find("generic.cmy_spot").unwrap().clone();
        let wheel = fixtures::find("generic.wheel_spot").unwrap().modes[0]
            .channels
            .iter()
            .find(|c| matches!(c.attribute, Attribute::ColorWheel { .. }))
            .unwrap()
            .clone();
        t.id = "test.cmy_and_wheel".into();
        t.modes[0].channels.push(wheel);
        fixtures::register(t).unwrap();
        let mut s = scene_with(1, "test.cmy_and_wheel");
        let id = s.objects[0].id;
        set_patch(&mut s, &[(id, DmxAddress { universe: 1, address: 1 })]);
        if let ObjectKind::Fixture(f) = &mut s.objects[0].kind {
            f.state.color = [1.0, 0.5, 0.0];
        }
        let mut back = s.clone();
        decode_into(&mut back, &encode(&s));
        let c = back.objects[0].fixture().unwrap().state.color;
        assert!(c.iter().zip([1.0, 0.5, 0.0]).all(|(a, b)| (a - b).abs() < 0.01), "{c:?}");
    }

    #[test]
    fn single_cell_mode_drops_per_cell_colours() {
        let mut d = crate::Document::default();
        let mut s = scene_with(1, "generic.ledbar");
        let mut o = s.objects.remove(0);
        o.id = ObjectId(0);
        let id = d.execute(crate::Command::Insert { object: o, index: None }).unwrap().affected[0];
        let state = crate::FixtureState { color: [0.0, 0.0, 1.0], cell_colors: vec![[1.0, 0.0, 0.0]; 12], ..Default::default() };
        d.execute(crate::Command::SetFixtureState { id, state }).unwrap();
        assert!(d.scene.get(id).unwrap().fixture().unwrap().state.cell_colors.is_empty(), "mode 0 has one colour for the whole bar");
    }

    #[test]
    fn haze_machine_output_follows_its_dmx_channel() {
        let mut s = Scene::default();
        let p = DmxAddress { universe: 2, address: 512 };
        let mut o = crate::SceneObject::new(
            "Hazer",
            crate::Transform::default(),
            ObjectKind::HazeMachine { output: 0.0, patch: Some(p), low_fog: false, fill: 0.0 },
        );
        o.id = ObjectId(1);
        s.objects.push(o);
        let mut u = [0u8; 512];
        u[511] = 128;
        decode_into(&mut s, &Universes::from([(2, u)]));
        let ObjectKind::HazeMachine { output, .. } = s.objects[0].kind else { unreachable!() };
        assert!((output - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(encode(&s)[&2][511], 0, "a haze machine is never driven, even while it is on");
        assert_eq!(scene_universes(&s), [2].into());
        // A fixture patched over it still leaves its channel at 0.
        let mut spot = crate::SceneObject::new(
            "Spot",
            crate::Transform::default(),
            ObjectKind::Fixture(crate::scene::Fixture {
                type_id: "generic.spot".into(),
                mode: 0,
                patch: Some(p),
                state: Default::default(),
            }),
        );
        spot.id = ObjectId(2);
        if let ObjectKind::Fixture(f) = &mut spot.kind {
            f.state.dimmer = 1.0;
            f.state.shutter_open = true;
        }
        s.objects.push(spot);
        assert_eq!(encode(&s)[&2][511], 0);
    }
}
