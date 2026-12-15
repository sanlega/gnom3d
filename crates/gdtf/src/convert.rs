//! GDTF fixture → GNOM3D fixture type.
//!
//! Attributes simulated from GDTF: pan, tilt, dimmer, RGB(W) additive colour, CMY subtractive
//! colour (`ColorSub_C`/`M`/`Y`), `CTO`, discrete `Color1` colour wheel slots (using the wheel's
//! CIE xyY `Slot Color` and `ChannelSet DMXFrom`), zoom and frost. Shutter, gobo, prism, iris and
//! any unmapped attribute keep their DMX slots as `Attribute::Other` (so addresses stay right)
//! and are listed in the warnings. Values the file does not give (body size, missing flux, power
//! or weight) come from the matching generic type and make the type `DataSource::Estimated`.

use gnom3d_core::fixtures::{self, Attribute, Category, ChannelDef, ColorSlot, ColorSystem, DataSource, DmxMode, FixtureType};

use crate::{Channel, GdtfFixture, Mode, Wheel};

/// Builds a GNOM3D type from a parsed GDTF file. Returns the type and what was not simulated.
pub fn to_fixture_type(g: &GdtfFixture) -> Result<(FixtureType, Vec<String>), String> {
    let mut warnings = Vec::new();
    let attrs: Vec<&str> = g.modes.iter().flat_map(|m| m.channels.iter()).map(|c| c.attribute.as_str()).collect();
    let has = |a: &str| attrs.contains(&a);
    let beam_deg = g.beam.as_ref().map(|b| b.beam_angle_deg);
    let category = match (has("Pan") || has("Tilt"), attrs.iter().any(|a| a.starts_with("Gobo"))) {
        (true, true) => Category::MovingSpot,
        (true, false) if beam_deg.is_some_and(|b| b < 6.0) => Category::MovingBeam,
        (true, false) => Category::MovingWash,
        (false, _) if g.name.to_lowercase().contains("bar") || g.name.to_lowercase().contains("batten") => Category::LedBar,
        (false, _) => Category::Par,
    };
    let base_id = match category {
        Category::MovingSpot => "generic.spot",
        Category::MovingBeam => "generic.beam",
        Category::MovingWash => "generic.wash",
        Category::LedBar => "generic.ledbar",
        Category::Par => "generic.ledpar",
    };
    let base = fixtures::find(base_id).ok_or("generic base type missing")?;
    let mut estimated = vec!["dimensiones del cuerpo"];

    let range = |attr: &str| {
        let f = g.modes.iter().flat_map(|m| &m.channels).flat_map(|c| &c.functions).filter(|f| f.attribute == attr);
        f.fold(None, |acc: Option<(f32, f32)>, f| {
            let (lo, hi) = (f.physical_from.min(f.physical_to), f.physical_from.max(f.physical_to));
            Some(acc.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))))
        })
        .filter(|(lo, hi)| hi > lo)
    };
    let moving = matches!(category, Category::MovingSpot | Category::MovingBeam | Category::MovingWash);
    let pan_range_deg = if moving { range("Pan").map_or(base.pan_range_deg, |(lo, hi)| hi - lo) } else { 0.0 };
    let tilt_range_deg = if moving { range("Tilt").map_or(base.tilt_range_deg, |(lo, hi)| hi - lo) } else { 0.0 };
    let beam_angle_deg = match (range("Zoom"), beam_deg) {
        (Some((lo, hi)), _) if lo >= 0.1 && hi <= 180.0 => (lo, hi),
        (_, Some(b)) => (b, b),
        _ => {
            estimated.push("ángulo de haz");
            base.beam_angle_deg
        }
    };
    let mut pick = |v: Option<f32>, fallback: f32, what: &'static str| {
        v.filter(|v| v.is_finite() && *v > 0.0).unwrap_or_else(|| {
            estimated.push(what);
            fallback
        })
    };
    let luminous_flux_lm = pick(g.beam.as_ref().and_then(|b| b.luminous_flux_lm), base.luminous_flux_lm, "flujo luminoso");
    let power_w = pick(g.power_w, base.power_w, "potencia");
    let weight_kg = pick(g.weight_kg, base.weight_kg, "peso");

    let mut ignored = std::collections::BTreeSet::new();
    let modes: Vec<DmxMode> = g.modes.iter().map(|m| mode(m, &g.wheels, &mut ignored)).filter(|m| !m.channels.is_empty()).collect();

    let has_attr = |wanted: &Attribute| {
        let d = std::mem::discriminant(wanted);
        modes.iter().any(|m| m.channels.iter().any(|c| std::mem::discriminant(&c.attribute) == d))
    };
    let color = if has_attr(&Attribute::White) {
        ColorSystem::Rgbw
    } else if has_attr(&Attribute::Red) || has_attr(&Attribute::Green) || has_attr(&Attribute::Blue) {
        ColorSystem::Rgb
    } else if has_attr(&Attribute::Cyan) || has_attr(&Attribute::Magenta) || has_attr(&Attribute::Yellow) || has_attr(&Attribute::Cto) {
        ColorSystem::Cmy
    } else if has_attr(&Attribute::ColorWheel { slots: Vec::new() }) {
        ColorSystem::ColorWheel
    } else {
        ColorSystem::FixedCct {
            kelvin: g.beam.as_ref().and_then(|b| b.color_temperature_k).filter(|k| (1000.0..=20000.0).contains(k)).unwrap_or(3200.0),
        }
    };

    if !ignored.is_empty() {
        warnings.push(format!(
            "Atributos con canal pero sin simular (sus tablas de funciones dependen de cada foco): {}",
            ignored.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if !estimated.is_empty() {
        warnings.push(format!("Estimado a partir del tipo genérico: {}", estimated.join(", ")));
    }
    let data_source = if estimated.len() > 1 { DataSource::Estimated } else { DataSource::Manufacturer };
    let t = FixtureType {
        id: format!("gdtf.{}.{}", slug(&g.manufacturer), slug(&g.name)),
        manufacturer: g.manufacturer.clone(),
        model: g.name.clone(),
        category,
        data_source,
        notes: format!("Importado de GDTF. {}", warnings.join(". ")),
        body: base.body,
        weight_kg,
        power_w,
        luminous_flux_lm,
        beam_angle_deg,
        pan_range_deg,
        tilt_range_deg,
        pan_speed_deg_s: base.pan_speed_deg_s,
        tilt_speed_deg_s: base.tilt_speed_deg_s,
        color,
        modes,
        beam_profile: None,
    };
    t.validate()?;
    Ok((t, warnings))
}

fn attribute(c: &Channel, wheels: &[Wheel]) -> Option<Attribute> {
    Some(match c.attribute.as_str() {
        "Pan" => Attribute::Pan,
        "Tilt" => Attribute::Tilt,
        "Dimmer" => Attribute::Dimmer,
        "ColorAdd_R" | "ColorRGB_Red" => Attribute::Red,
        "ColorAdd_G" | "ColorRGB_Green" => Attribute::Green,
        "ColorAdd_B" | "ColorRGB_Blue" => Attribute::Blue,
        "ColorAdd_W" => Attribute::White,
        "ColorSub_C" => Attribute::Cyan,
        "ColorSub_M" => Attribute::Magenta,
        "ColorSub_Y" => Attribute::Yellow,
        "CTO" => Attribute::Cto,
        "Color1" => return color_wheel_attribute(c, wheels),
        "Zoom" => Attribute::Zoom,
        "Frost1" => Attribute::Frost,
        _ => return None,
    })
}

/// Converts CIE 1931 `(x, y, Y)` (with `Y` in `0..=100`, GDTF `ColorCIE`) to linear sRGB in `0..=1`.
fn xyy_to_linear_srgb([x, y, cap_y]: [f32; 3]) -> Option<[f32; 3]> {
    if !x.is_finite() || !y.is_finite() || !cap_y.is_finite() || x < 0.0 || y <= 1e-6 || cap_y < 0.0 {
        return None;
    }
    let y_lin = (cap_y / 100.0).clamp(0.0, 1.0);
    if y_lin == 0.0 {
        return Some([0.0, 0.0, 0.0]);
    }
    let big_x = y_lin * (x / y);
    let big_y = y_lin;
    let big_z = y_lin * ((1.0 - x - y).max(0.0) / y);
    // IEC 61966-2-1 (sRGB / Rec. 709, D65 white point) XYZ → linear sRGB.
    let mut r = (3.240_454_2 * big_x - 1.537_138_5 * big_y - 0.498_531_4 * big_z).max(0.0);
    let mut g = (-0.969_266 * big_x + 1.876_010_8 * big_y + 0.041_556 * big_z).max(0.0);
    let mut b = (0.055_643_4 * big_x - 0.204_025_9 * big_y + 1.057_225_2 * big_z).max(0.0);
    let peak = r.max(g).max(b);
    if peak > 1.0 {
        r /= peak;
        g /= peak;
        b /= peak;
    }
    Some([r, g, b])
}

/// Builds a discrete `Attribute::ColorWheel` from a `Color1` channel's functions and wheel slots.
fn color_wheel_attribute(c: &Channel, wheels: &[Wheel]) -> Option<Attribute> {
    let bytes = c.offsets.len().clamp(1, 4);
    let shift = (bytes - 1) * 8;
    let mut slots: Vec<ColorSlot> = Vec::new();
    for f in &c.functions {
        if f.attribute != "Color1" {
            continue;
        }
        let Some(wheel_name) = f.wheel.as_deref() else { continue };
        let Some(wheel) = wheels.iter().find(|w| w.name == wheel_name) else { continue };
        for cs in &f.channel_sets {
            let wheel_slot = match cs.wheel_slot_index {
                Some(idx) => wheel.slots.get(idx - 1),
                None if !cs.name.is_empty() => wheel.slots.iter().find(|s| s.name == cs.name),
                None => None,
            };
            let Some(slot) = wheel_slot else { continue };
            let start_dmx = ((cs.dmx_from >> shift) & 0xFF) as u8;
            let color = match slot.color_xyy {
                Some(xyy) => xyy_to_linear_srgb(xyy)?,
                None => [1.0, 1.0, 1.0],
            };
            slots.push(ColorSlot { start_dmx, color });
        }
    }
    slots.sort_by_key(|s| s.start_dmx);
    slots.dedup_by_key(|s| s.start_dmx);
    if slots.is_empty() || slots.len() > fixtures::MAX_COLOR_WHEEL_SLOTS {
        return None;
    }
    Some(Attribute::ColorWheel { slots })
}

/// Lays the channels out by DMX offset. A mapped channel whose first two bytes are adjacent
/// becomes 16 bit; any other byte, and every gap, is `Other`.
fn mode(m: &Mode, wheels: &[Wheel], ignored: &mut std::collections::BTreeSet<String>) -> DmxMode {
    let footprint = m.channels.iter().flat_map(|c| c.offsets.iter()).copied().max().unwrap_or(0) as usize;
    // (attribute, is the coarse byte of a 16-bit pair)
    let mut slots: Vec<(Attribute, bool)> = vec![(Attribute::Other, false); footprint.min(512)];
    for c in &m.channels {
        let Some(&first) = c.offsets.first().filter(|&&o| o > 0) else { continue };
        let Some(attr) = attribute(c, wheels) else {
            ignored.insert(c.attribute.clone());
            continue;
        };
        let i = first as usize - 1;
        if i < slots.len() {
            slots[i] = (attr, c.offsets.get(1) == Some(&(first + 1)));
        }
    }
    let mut channels = Vec::new();
    let mut i = 0;
    while i < slots.len() {
        let (attribute, fine) = std::mem::replace(&mut slots[i], (Attribute::Other, false));
        let fine = fine && i + 1 < slots.len();
        channels.push(ChannelDef { attribute, fine });
        i += if fine { 2 } else { 1 };
    }
    DmxMode { name: m.name.clone(), channels }
}

fn slug(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let out = out.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if out.is_empty() { "unnamed".into() } else { out.chars().take(60).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Beam, Channel, ChannelFunction};

    fn chan(attr: &str, offsets: &[u16], phys: (f32, f32)) -> Channel {
        let f = ChannelFunction {
            name: attr.into(),
            attribute: attr.into(),
            dmx_from: 0,
            physical_from: phys.0,
            physical_to: phys.1,
            wheel: None,
            channel_sets: vec![],
        };
        Channel { attribute: attr.into(), offsets: offsets.to_vec(), default: 0, functions: vec![f] }
    }

    #[test]
    fn moving_head_maps_linear_attributes_and_keeps_footprint() {
        let g = GdtfFixture {
            manufacturer: "Acme Lights".into(),
            name: "Spot 300".into(),
            short_name: String::new(),
            description: String::new(),
            fixture_type_id: String::new(),
            weight_kg: Some(20.0),
            power_w: Some(500.0),
            beam: Some(Beam {
                beam_angle_deg: 15.0,
                field_angle_deg: None,
                luminous_flux_lm: Some(12000.0),
                power_w: None,
                color_temperature_k: None,
                beam_type: "Spot".into(),
            }),
            modes: vec![Mode {
                name: "Std".into(),
                channels: vec![
                    chan("Pan", &[1, 2], (-270.0, 270.0)),
                    chan("Tilt", &[3, 4], (-135.0, 135.0)),
                    chan("Shutter1", &[5], (0.0, 1.0)),
                    chan("Dimmer", &[6, 7], (0.0, 1.0)),
                    chan("ColorAdd_R", &[8], (0.0, 1.0)),
                    chan("ColorAdd_G", &[9], (0.0, 1.0)),
                    chan("ColorAdd_B", &[10], (0.0, 1.0)),
                    chan("Gobo1", &[12], (0.0, 1.0)),
                    chan("Zoom", &[13], (8.0, 40.0)),
                    chan("ColorMacro1", &[], (0.0, 1.0)), // virtual: no slot
                ],
            }],
            wheels: vec![],
        };
        let (t, warnings) = to_fixture_type(&g).unwrap();
        assert_eq!(t.id, "gdtf.acme-lights.spot-300");
        assert_eq!(t.category, Category::MovingSpot);
        assert_eq!((t.pan_range_deg, t.tilt_range_deg), (540.0, 270.0));
        assert_eq!(t.beam_angle_deg, (8.0, 40.0));
        assert!(matches!(t.color, ColorSystem::Rgb));
        let m = &t.modes[0];
        assert_eq!(m.footprint(), 13, "gap at 11 and unsimulated channels keep their slots");
        assert_eq!(m.channels[2].attribute, Attribute::Other);
        assert!(m.channels[3].fine && m.channels[3].attribute == Attribute::Dimmer);
        assert!(warnings[0].contains("Shutter1") && warnings[0].contains("Gobo1"));
        assert_eq!(t.data_source, DataSource::Manufacturer);
        // Registered, it decodes like any built-in type.
        fixtures::register(t.clone()).unwrap();
        assert!(fixtures::find(&t.id).is_some());
    }

    #[test]
    fn missing_data_is_estimated_and_flagged() {
        let g = GdtfFixture {
            manufacturer: "".into(),
            name: "LED Bar".into(),
            short_name: String::new(),
            description: String::new(),
            fixture_type_id: String::new(),
            weight_kg: None,
            power_w: None,
            beam: None,
            modes: vec![Mode { name: "1ch".into(), channels: vec![chan("Dimmer", &[1], (0.0, 1.0))] }],
            wheels: vec![],
        };
        let (t, warnings) = to_fixture_type(&g).unwrap();
        assert_eq!(t.category, Category::LedBar);
        assert_eq!(t.data_source, DataSource::Estimated);
        assert!(warnings.iter().any(|w| w.contains("peso")));
        assert!(t.id.starts_with("gdtf.unnamed."));
    }

    #[test]
    fn xyy_to_linear_srgb_matches_srgb_primaries_and_white() {
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 0.01);
        assert!(near(xyy_to_linear_srgb([0.3127, 0.3290, 100.0]).unwrap(), [1.0, 1.0, 1.0]));
        assert!(near(xyy_to_linear_srgb([0.6400, 0.3300, 21.26]).unwrap(), [1.0, 0.0, 0.0]));
        assert!(near(xyy_to_linear_srgb([0.3000, 0.6000, 71.52]).unwrap(), [0.0, 1.0, 0.0]));
        assert!(near(xyy_to_linear_srgb([0.1500, 0.0600, 7.22]).unwrap(), [0.0, 0.0, 1.0]));
        assert_eq!(xyy_to_linear_srgb([0.3127, 0.3290, 0.0]).unwrap(), [0.0, 0.0, 0.0]);
        // Over-bright chromaticity normalises cleanly within 0..=1.
        let deep = xyy_to_linear_srgb([0.6400, 0.3300, 100.0]).unwrap();
        assert!(near(deep, [1.0, 0.0, 0.0]), "got {deep:?}");
        assert!(xyy_to_linear_srgb([0.3, 0.0, 50.0]).is_none());
    }

    #[test]
    fn synthetic_gdtf_maps_cmy_cto_and_color_wheel_and_decodes_dmx() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<GDTF DataVersion="1.2">
  <FixtureType Name="Synthetic CMY Spot" Manufacturer="GnomLabs">
    <Wheels>
      <Wheel Name="ColorWheel1">
        <Slot Name="Open" Color="0.3127,0.3290,100.0"/>
        <Slot Name="Red" Color="0.6400,0.3300,21.26"/>
        <Slot Name="Green" Color="0.3000,0.6000,71.52"/>
        <Slot Name="Blue" Color="0.1500,0.0600,7.22"/>
      </Wheel>
    </Wheels>
    <PhysicalDescriptions>
      <Properties>
        <Weight Value="22.0"/>
        <PowerConsumption Value="550.0"/>
      </Properties>
    </PhysicalDescriptions>
    <Geometries>
      <Beam BeamAngle="16.0" LuminousFlux="14000.0" ColorTemperature="6500.0" BeamType="Spot"/>
    </Geometries>
    <DMXModes>
      <DMXMode Name="Standard">
        <DMXChannels>
          <DMXChannel Offset="1,2">
            <LogicalChannel Attribute="Pan">
              <ChannelFunction Attribute="Pan" DMXFrom="0/2" PhysicalFrom="-270.0" PhysicalTo="270.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="3,4">
            <LogicalChannel Attribute="Tilt">
              <ChannelFunction Attribute="Tilt" DMXFrom="0/2" PhysicalFrom="-135.0" PhysicalTo="135.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="5">
            <LogicalChannel Attribute="Dimmer">
              <ChannelFunction Attribute="Dimmer" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="6">
            <LogicalChannel Attribute="ColorSub_C">
              <ChannelFunction Attribute="ColorSub_C" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="7">
            <LogicalChannel Attribute="ColorSub_M">
              <ChannelFunction Attribute="ColorSub_M" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="8">
            <LogicalChannel Attribute="ColorSub_Y">
              <ChannelFunction Attribute="ColorSub_Y" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="9">
            <LogicalChannel Attribute="CTO">
              <ChannelFunction Attribute="CTO" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="10">
            <LogicalChannel Attribute="Color1">
              <ChannelFunction Attribute="Color1" DMXFrom="0/1" Wheel="ColorWheel1">
                <ChannelSet Name="Open" DMXFrom="0/1" WheelSlotIndex="1"/>
                <ChannelSet Name="Red" DMXFrom="20/1" WheelSlotIndex="2"/>
                <ChannelSet Name="Green" DMXFrom="40/1" WheelSlotIndex="3"/>
                <ChannelSet Name="Blue" DMXFrom="60/1" WheelSlotIndex="4"/>
              </ChannelFunction>
              <ChannelFunction Attribute="Color1WheelSpin" DMXFrom="128/1" Wheel="ColorWheel1"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="11">
            <LogicalChannel Attribute="Prism1">
              <ChannelFunction Attribute="Prism1" DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
        </DMXChannels>
      </DMXMode>
    </DMXModes>
  </FixtureType>
</GDTF>"#;

        let zip = crate::tests::zip_description(xml.as_bytes());
        let parsed = crate::read_gdtf(&zip).unwrap();
        let (t, warnings) = to_fixture_type(&parsed).unwrap();
        assert!(matches!(t.color, ColorSystem::Cmy));
        let chs = &t.modes[0].channels;
        assert_eq!(t.modes[0].footprint(), 11);
        assert_eq!(chs[3].attribute, Attribute::Cyan);
        assert_eq!(chs[4].attribute, Attribute::Magenta);
        assert_eq!(chs[5].attribute, Attribute::Yellow);
        assert_eq!(chs[6].attribute, Attribute::Cto);
        let Attribute::ColorWheel { slots } = &chs[7].attribute else {
            panic!("expected ColorWheel at index 7, got {:?}", chs[7].attribute);
        };
        assert_eq!(slots.len(), 4);
        assert_eq!(slots.iter().map(|s| s.start_dmx).collect::<Vec<_>>(), vec![0, 20, 40, 60]);
        assert!((slots[1].color[0] - 1.0).abs() < 0.01 && slots[1].color[1] < 0.01 && slots[1].color[2] < 0.01);
        assert!(slots[2].color[0] < 0.01 && (slots[2].color[1] - 1.0).abs() < 0.01 && slots[2].color[2] < 0.01);
        assert!(slots[3].color[0] < 0.01 && slots[3].color[1] < 0.01 && (slots[3].color[2] - 1.0).abs() < 0.01);
        assert_eq!(chs[8].attribute, Attribute::Other);
        assert!(warnings.iter().any(|w| w.contains("Prism1")));
        assert!(!warnings.iter().any(|w| w.contains("Color1") || w.contains("ColorSub") || w.contains("CTO")));

        // Register and decode DMX values through core.
        fixtures::register(t.clone()).unwrap();
        let mut scene = gnom3d_core::Scene::default();
        let mut obj = gnom3d_core::SceneObject::new(
            "F1",
            gnom3d_core::Transform::default(),
            gnom3d_core::ObjectKind::Fixture(gnom3d_core::Fixture {
                type_id: t.id.clone(),
                mode: 0,
                patch: Some(gnom3d_core::dmx::DmxAddress { universe: 1, address: 1 }),
                state: gnom3d_core::FixtureState::default(),
            }),
        );
        obj.id = scene.alloc_id();
        scene.objects.push(obj);

        let mut u = [0u8; 512];
        u[4] = 255; // dimmer
        u[9] = 45; // Color1 -> Green slot (starts at 40)
        let mut unis = gnom3d_core::dmx::Universes::new();
        unis.insert(1, u);
        gnom3d_core::dmx::decode_into(&mut scene, &unis);
        let c = scene.objects[0].fixture().unwrap().state.color;
        assert!(c[0] < 0.01 && (c[1] - 1.0).abs() < 0.01 && c[2] < 0.01, "expected green from wheel, got {c:?}");

        // Now open wheel + full CTO -> warm tint.
        u[9] = 0;
        u[8] = 255;
        unis.insert(1, u);
        gnom3d_core::dmx::decode_into(&mut scene, &unis);
        let warm = scene.objects[0].fixture().unwrap().state.color;
        assert!((warm[0] - 1.0).abs() < 0.01 && warm[1] < 0.7 && warm[2] < warm[1], "expected CTO warm tint, got {warm:?}");
    }

    #[test]
    fn color1_only_fixture_and_unmapped_color1_fallback() {
        let wheel_only_xml = r#"<GDTF DataVersion="1.2">
  <FixtureType Name="Wheel Spot" Manufacturer="GnomLabs">
    <Wheels>
      <Wheel Name="CW">
        <Slot Name="Open" Color="0.3127,0.3290,100.0"/>
        <Slot Name="Red" Color="0.6400,0.3300,21.26"/>
      </Wheel>
    </Wheels>
    <DMXModes>
      <DMXMode Name="2ch">
        <DMXChannels>
          <DMXChannel Offset="1">
            <LogicalChannel Attribute="Dimmer">
              <ChannelFunction Attribute="Dimmer" DMXFrom="0/1"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="2">
            <LogicalChannel Attribute="Color1">
              <ChannelFunction Attribute="Color1" DMXFrom="0/1" Wheel="CW">
                <ChannelSet Name="Open" DMXFrom="0/1" WheelSlotIndex="1"/>
                <ChannelSet Name="Red" DMXFrom="128/1" WheelSlotIndex="2"/>
              </ChannelFunction>
            </LogicalChannel>
          </DMXChannel>
        </DMXChannels>
      </DMXMode>
    </DMXModes>
  </FixtureType>
</GDTF>"#;
        let (t, warnings) = to_fixture_type(&crate::parse_description(wheel_only_xml).unwrap()).unwrap();
        assert!(matches!(t.color, ColorSystem::ColorWheel));
        assert!(matches!(t.modes[0].channels[1].attribute, Attribute::ColorWheel { ref slots } if slots.len() == 2));
        assert!(!warnings.iter().any(|w| w.contains("Color1")));

        // Color1 without a matching wheel falls back to Other with a warning.
        let broken_wheel_xml = r#"<GDTF DataVersion="1.2">
  <FixtureType Name="Broken Wheel Spot" Manufacturer="GnomLabs">
    <DMXModes>
      <DMXMode Name="2ch">
        <DMXChannels>
          <DMXChannel Offset="1">
            <LogicalChannel Attribute="Dimmer">
              <ChannelFunction Attribute="Dimmer" DMXFrom="0/1"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="2">
            <LogicalChannel Attribute="Color1">
              <ChannelFunction Attribute="Color1" DMXFrom="0/1" Wheel="MissingWheel"/>
            </LogicalChannel>
          </DMXChannel>
        </DMXChannels>
      </DMXMode>
    </DMXModes>
  </FixtureType>
</GDTF>"#;
        let (t2, warnings2) = to_fixture_type(&crate::parse_description(broken_wheel_xml).unwrap()).unwrap();
        assert!(matches!(t2.color, ColorSystem::FixedCct { .. }));
        assert_eq!(t2.modes[0].channels[1].attribute, Attribute::Other);
        assert!(warnings2.iter().any(|w| w.contains("Color1")));
    }
}
