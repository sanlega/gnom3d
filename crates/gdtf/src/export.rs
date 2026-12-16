//! GNOM3D fixture type → minimal GDTF 1.2 file (`description.xml` in a zip).
//!
//! Written: name, manufacturer, weight, power, one beam (angle, flux, colour temperature), the
//! attribute definitions used, the colour wheel and gobo wheel slots, and every DMX mode with its
//! channel offsets (16 bit as two adjacent offsets) and channel functions with their physical
//! ranges and channel sets. Not written: 3D models, body geometry beyond the beam, gobo images,
//! the measured beam profile, and DMX modes of pixel cells beyond one geometry per cell.

use gnom3d_core::fixtures::{
    Attribute, ColorSystem, DmxRange, FixtureType, GOBO_COUNT, MAX_GOBO_RPM, MAX_PRISM_RPM, MAX_STROBE_HZ, RangeEffect,
};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Encodes `t` as a `.gdtf` archive.
pub fn to_gdtf(t: &FixtureType) -> Result<Vec<u8>, String> {
    t.validate()?;
    let xml = description_xml(t);
    let mut cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("description.xml", options).map_err(|e| e.to_string())?;
    zip.write_all(xml.as_bytes()).map_err(|e| e.to_string())?;
    zip.finish().map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

/// One GDTF channel function: `(name, attribute, dmx_from, physical_from, physical_to, wheel, sets)`.
struct Function {
    name: String,
    attribute: &'static str,
    from: u8,
    physical: (f32, f32),
    wheel: Option<&'static str>,
    sets: Vec<(String, u8, Option<usize>)>,
}

fn f(name: &str, attribute: &'static str, from: u8, physical: (f32, f32)) -> Function {
    Function { name: name.into(), attribute, from, physical, wheel: None, sets: Vec::new() }
}

/// The GDTF functions of one GNOM3D channel; built-in channels follow the ranges `dmx.rs` decodes.
fn functions(t: &FixtureType, a: &Attribute) -> Vec<Function> {
    let wheel = |mut fun: Function, w: &'static str, sets: Vec<(String, u8, Option<usize>)>| {
        fun.wheel = Some(w);
        fun.sets = sets;
        fun
    };
    let deg_s = |rpm: f32| rpm * 6.0;
    let table = |ranges: &[DmxRange]| -> Vec<Function> {
        ranges
            .iter()
            .map(|r| match r.effect {
                RangeEffect::Closed => f("Closed", "Shutter1", r.start_dmx, (0.0, 0.0)),
                RangeEffect::Open => f("Open", "Shutter1", r.start_dmx, (1.0, 1.0)),
                RangeEffect::Strobe { from_hz, to_hz } => f("Strobe", "Shutter1Strobe", r.start_dmx, (from_hz, to_hz)),
                RangeEffect::Gobo { index, from_rpm, to_rpm } => {
                    let spin = from_rpm != 0.0 || to_rpm != 0.0;
                    let (attr, phys) = if spin { ("Gobo1SelectSpin", (deg_s(from_rpm), deg_s(to_rpm))) } else { ("Gobo1", (0.0, 1.0)) };
                    let name = if index == 0 { "Open".to_string() } else { format!("Gobo {index}") };
                    wheel(f(&name, attr, r.start_dmx, phys), "Gobo1", vec![(name.clone(), r.start_dmx, Some(index as usize + 1))])
                }
                RangeEffect::PrismOut => f("Open", "NoFeature", r.start_dmx, (0.0, 1.0)),
                RangeEffect::PrismIn { from_rpm, to_rpm } if from_rpm != 0.0 || to_rpm != 0.0 => {
                    f("Rotate", "Prism1Rotate", r.start_dmx, (deg_s(from_rpm), deg_s(to_rpm)))
                }
                RangeEffect::PrismIn { .. } => f("Prism", "Prism1", r.start_dmx, (0.0, 1.0)),
            })
            .collect()
    };
    let (half_pan, half_tilt) = (t.pan_range_deg / 2.0, t.tilt_range_deg / 2.0);
    match a {
        Attribute::Pan => vec![f("Pan", "Pan", 0, (-half_pan, half_pan))],
        Attribute::Tilt => vec![f("Tilt", "Tilt", 0, (-half_tilt, half_tilt))],
        Attribute::Dimmer => vec![f("Dimmer", "Dimmer", 0, (0.0, 1.0))],
        Attribute::Red => vec![f("Red", "ColorAdd_R", 0, (0.0, 1.0))],
        Attribute::Green => vec![f("Green", "ColorAdd_G", 0, (0.0, 1.0))],
        Attribute::Blue => vec![f("Blue", "ColorAdd_B", 0, (0.0, 1.0))],
        Attribute::White => vec![f("White", "ColorAdd_W", 0, (0.0, 1.0))],
        Attribute::Cyan => vec![f("Cyan", "ColorSub_C", 0, (0.0, 1.0))],
        Attribute::Magenta => vec![f("Magenta", "ColorSub_M", 0, (0.0, 1.0))],
        Attribute::Yellow => vec![f("Yellow", "ColorSub_Y", 0, (0.0, 1.0))],
        Attribute::Amber => vec![f("Amber", "ColorAdd_RY", 0, (0.0, 1.0))],
        Attribute::Lime => vec![f("Lime", "ColorAdd_GY", 0, (0.0, 1.0))],
        Attribute::Uv => vec![f("UV", "ColorAdd_UV", 0, (0.0, 1.0))],
        Attribute::Cto => vec![f("CTO", "CTO", 0, (0.0, 1.0))],
        Attribute::Zoom => vec![f("Zoom", "Zoom", 0, t.beam_angle_deg)],
        Attribute::Iris => vec![f("Iris", "Iris", 0, (0.0, 1.0))],
        Attribute::Frost => vec![f("Frost", "Frost1", 0, (0.0, 1.0))],
        Attribute::ColorWheel { slots } => {
            let sets = slots.iter().enumerate().map(|(i, s)| (format!("Slot {}", i + 1), s.start_dmx, Some(i + 1))).collect();
            vec![wheel(f("Color", "Color1", 0, (0.0, 1.0)), "Color1", sets)]
        }
        // Built-in optics: the fixed ranges `dmx::decode_into` uses.
        Attribute::Shutter => vec![
            f("Closed", "Shutter1", 0, (0.0, 0.0)),
            f("Open", "Shutter1", 32, (1.0, 1.0)),
            f("Strobe", "Shutter1Strobe", 64, (1.0, MAX_STROBE_HZ)),
            f("Open", "Shutter1", 224, (1.0, 1.0)),
        ],
        Attribute::Gobo => {
            let sets = (0..=GOBO_COUNT)
                .map(|i| (if i == 0 { "Open".to_string() } else { format!("Gobo {i}") }, i * 10, Some(i as usize + 1)))
                .collect();
            vec![wheel(f("Gobo", "Gobo1", 0, (0.0, 1.0)), "Gobo1", sets)]
        }
        // One linear function over the whole channel: stop in the middle, as `dmx.rs` decodes it.
        Attribute::GoboRotation => vec![f("Rotate", "Gobo1Rotate", 0, (-deg_s(MAX_GOBO_RPM), deg_s(MAX_GOBO_RPM)))],
        Attribute::Prism => vec![
            f("Open", "NoFeature", 0, (0.0, 1.0)),
            f("Prism", "Prism1", 64, (0.0, 1.0)),
            f("Rotate", "Prism1Rotate", 128, (0.0, deg_s(MAX_PRISM_RPM))),
        ],
        Attribute::ShutterTable { ranges } | Attribute::GoboTable { ranges } | Attribute::PrismTable { ranges } => table(ranges),
        Attribute::CellRed { .. } => vec![f("Red", "ColorAdd_R", 0, (0.0, 1.0))],
        Attribute::CellGreen { .. } => vec![f("Green", "ColorAdd_G", 0, (0.0, 1.0))],
        Attribute::CellBlue { .. } => vec![f("Blue", "ColorAdd_B", 0, (0.0, 1.0))],
        Attribute::CellWhite { .. } => vec![f("White", "ColorAdd_W", 0, (0.0, 1.0))],
        Attribute::Other => vec![f("NoFeature", "NoFeature", 0, (0.0, 1.0))],
    }
}

/// `(feature group, feature, physical unit)` of a GDTF attribute written by [`functions`].
fn definition(attribute: &str) -> (&'static str, &'static str, &'static str) {
    match attribute {
        "Pan" | "Tilt" => ("Position", "PanTilt", "Angle"),
        "Dimmer" => ("Dimmer", "Dimmer", "None"),
        "Shutter1" => ("Beam", "Beam", "None"),
        "Shutter1Strobe" => ("Beam", "Beam", "Frequency"),
        "Zoom" => ("Focus", "Focus", "Angle"),
        "Iris" | "Frost1" | "Prism1" | "Gobo1" => ("Gobo", "Gobo", "None"),
        "Gobo1SelectSpin" | "Gobo1Rotate" | "Prism1Rotate" => ("Gobo", "Gobo", "AngularSpeed"),
        "NoFeature" => ("Control", "Control", "None"),
        _ => ("Color", "Color", "None"),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Deterministic GUID-shaped id from the type id (FNV-1a), so re-exports keep the same `FixtureTypeID`.
fn type_guid(id: &str) -> String {
    let hash = |seed: u64| id.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let h = format!("{:016X}{:016X}", hash(0xcbf29ce484222325), hash(0x84222325cbf29ce4));
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Linear sRGB → CIE 1931 xyY (`Y` in 0..=100), the inverse of the importer's conversion.
fn xyy([r, g, b]: [f32; 3]) -> [f32; 3] {
    let x = 0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
    let z = 0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b;
    let sum = x + y + z;
    if sum <= 1e-6 { [0.3127, 0.3290, 0.0] } else { [x / sum, y / sum, y * 100.0] }
}

fn description_xml(t: &FixtureType) -> String {
    let all: Vec<&Attribute> = t.modes.iter().flat_map(|m| m.channels.iter().map(|c| &c.attribute)).collect();
    let fns: Vec<Function> = all.iter().flat_map(|a| functions(t, a)).collect();
    let attributes: BTreeSet<&str> = fns.iter().map(|f| f.attribute).collect();
    let cells = all.iter().filter_map(|a| a.cell_index()).max().map_or(0, |c| c + 1);
    let mut x = String::new();
    let _ = writeln!(x, r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>"#);
    let _ = writeln!(x, r#"<GDTF DataVersion="1.2">"#);
    let _ = writeln!(
        x,
        r#"  <FixtureType Name="{}" ShortName="{}" LongName="{}" Manufacturer="{}" Description="{}" FixtureTypeID="{}" RefFT="" Thumbnail="">"#,
        esc(&t.model),
        esc(&t.model),
        esc(&t.model),
        esc(&t.manufacturer),
        esc(&format!("Exported by GNOM3D from type {}", t.id)),
        type_guid(&t.id)
    );

    x.push_str("    <AttributeDefinitions>\n      <FeatureGroups>\n");
    let groups: BTreeSet<(&str, &str)> = attributes.iter().map(|a| definition(a)).map(|(g, f, _)| (g, f)).collect();
    for (group, feature) in &groups {
        let _ = writeln!(x, r#"        <FeatureGroup Name="{group}" Pretty="{group}"><Feature Name="{feature}"/></FeatureGroup>"#);
    }
    x.push_str("      </FeatureGroups>\n      <Attributes>\n");
    for a in &attributes {
        let (group, feature, unit) = definition(a);
        let _ = writeln!(x, r#"        <Attribute Name="{a}" Pretty="{a}" Feature="{group}.{feature}" PhysicalUnit="{unit}"/>"#);
    }
    x.push_str("      </Attributes>\n    </AttributeDefinitions>\n");

    x.push_str("    <Wheels>\n");
    for a in &all {
        if let Attribute::ColorWheel { slots } = a {
            x.push_str("      <Wheel Name=\"Color1\">\n");
            for (i, s) in slots.iter().enumerate() {
                let [cx, cy, cl] = xyy(s.color);
                let _ = writeln!(x, r#"        <Slot Name="Slot {}" Color="{cx:.4},{cy:.4},{cl:.2}"/>"#, i + 1);
            }
            x.push_str("      </Wheel>\n");
            break;
        }
    }
    let gobo_slots = all
        .iter()
        .filter_map(|a| match a {
            Attribute::Gobo => Some(GOBO_COUNT),
            Attribute::GoboTable { ranges } => {
                ranges.iter().filter_map(|r| if let RangeEffect::Gobo { index, .. } = r.effect { Some(index) } else { None }).max()
            }
            _ => None,
        })
        .max();
    if let Some(max) = gobo_slots {
        x.push_str("      <Wheel Name=\"Gobo1\">\n        <Slot Name=\"Open\"/>\n");
        for i in 1..=max {
            let _ = writeln!(x, r#"        <Slot Name="Gobo {i}"/>"#);
        }
        x.push_str("      </Wheel>\n");
    }
    x.push_str("    </Wheels>\n");

    let _ = writeln!(
        x,
        r#"    <PhysicalDescriptions>
      <Properties>
        <Weight Value="{}"/>
        <PowerConsumption Connector="PowerIn" Value="{}"/>
      </Properties>
    </PhysicalDescriptions>"#,
        t.weight_kg, t.power_w
    );

    let kelvin = match t.color {
        ColorSystem::FixedCct { kelvin } => kelvin,
        _ => 6500.0,
    };
    let beam_type = if t.beam_angle_deg.0 < 15.0 { "Spot" } else { "Wash" };
    let _ = writeln!(
        x,
        r#"    <Geometries>
      <Geometry Name="Base">
        <Axis Name="Yoke">
          <Axis Name="Head">
            <Beam Name="Beam" BeamAngle="{}" FieldAngle="{}" LuminousFlux="{}" PowerConsumption="{}" ColorTemperature="{kelvin}" BeamType="{beam_type}"/>"#,
        t.beam_angle_deg.0,
        t.beam_angle_deg.0 * 1.5,
        t.luminous_flux_lm,
        t.power_w
    );
    for c in 0..cells {
        let _ = writeln!(x, r#"            <Geometry Name="Pixel{}"/>"#, c + 1);
    }
    x.push_str("          </Axis>\n        </Axis>\n      </Geometry>\n    </Geometries>\n");

    x.push_str("    <DMXModes>\n");
    for m in &t.modes {
        let _ = writeln!(x, r#"      <DMXMode Name="{}" Geometry="Base">"#, esc(&m.name));
        x.push_str("        <DMXChannels>\n");
        let mut offset = 1u16;
        for c in &m.channels {
            let (offsets, bytes) = if c.fine { (format!("{},{}", offset, offset + 1), 2) } else { (offset.to_string(), 1) };
            let geometry = c.attribute.cell_index().map_or("Head".to_string(), |i| format!("Pixel{}", i + 1));
            let fns = functions(t, &c.attribute);
            let _ = writeln!(x, r#"          <DMXChannel Offset="{offsets}" Geometry="{geometry}">"#);
            // The logical channel is named after its main function (a prism channel starts with «Open»).
            let main = fns.iter().find(|f| f.attribute != "NoFeature").unwrap_or(&fns[0]).attribute;
            let main = if main.starts_with("Prism1") {
                "Prism1"
            } else if main.starts_with("Shutter1") {
                "Shutter1"
            } else {
                main
            };
            let main = if main.starts_with("Gobo1") && main != "Gobo1Rotate" { "Gobo1" } else { main };
            let _ = writeln!(x, r#"            <LogicalChannel Attribute="{main}">"#);
            for fun in &fns {
                let from = if bytes == 2 { u32::from(fun.from) << 8 } else { u32::from(fun.from) };
                let wheel = fun.wheel.map_or(String::new(), |w| format!(r#" Wheel="{w}""#));
                let _ = write!(
                    x,
                    r#"              <ChannelFunction Name="{}" Attribute="{}" DMXFrom="{from}/{bytes}" PhysicalFrom="{}" PhysicalTo="{}"{wheel}"#,
                    esc(&fun.name),
                    fun.attribute,
                    fun.physical.0,
                    fun.physical.1
                );
                if fun.sets.is_empty() {
                    x.push_str("/>\n");
                } else {
                    x.push_str(">\n");
                    for (name, from, slot) in &fun.sets {
                        let slot = slot.map_or(String::new(), |s| format!(r#" WheelSlotIndex="{s}""#));
                        let _ = writeln!(x, r#"                <ChannelSet Name="{}" DMXFrom="{from}/1"{slot}/>"#, esc(name));
                    }
                    x.push_str("              </ChannelFunction>\n");
                }
            }
            x.push_str("            </LogicalChannel>\n          </DMXChannel>\n");
            offset += bytes;
        }
        x.push_str("        </DMXChannels>\n      </DMXMode>\n");
    }
    x.push_str("    </DMXModes>\n  </FixtureType>\n</GDTF>\n");
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnom3d_core::fixtures;

    /// Channel layout (attribute kind + 16-bit flag) of every mode, for round-trip comparison.
    fn layout(t: &FixtureType) -> Vec<Vec<(String, bool)>> {
        let kind = |a: &Attribute| match a {
            // Re-import reads built-in optics back as their function tables.
            Attribute::Shutter | Attribute::ShutterTable { .. } => "shutter".to_string(),
            Attribute::Gobo | Attribute::GoboTable { .. } => "gobo".to_string(),
            Attribute::Prism | Attribute::PrismTable { .. } => "prism".to_string(),
            other => format!("{:?}", std::mem::discriminant(other)),
        };
        t.modes.iter().map(|m| m.channels.iter().map(|c| (kind(&c.attribute), c.fine)).collect()).collect()
    }

    #[test]
    fn built_in_types_round_trip_through_gdtf() {
        for id in ["generic.spot", "generic.cmy_spot", "generic.wheel_spot", "generic.wash", "generic.ledpar"] {
            let t = fixtures::find(id).unwrap_or_else(|| panic!("{id} missing"));
            let bytes = to_gdtf(t).unwrap();
            let parsed = crate::read_gdtf(&bytes).unwrap_or_else(|e| panic!("{id}: {e}"));
            let (back, _) = crate::to_fixture_type(&parsed).unwrap();
            assert_eq!(layout(&back), layout(t), "{id}: channel layout");
            assert_eq!(back.model, t.model);
            assert_eq!(back.beam_angle_deg, t.beam_angle_deg, "{id}: zoom range");
            if t.pan_range_deg > 0.0 {
                assert_eq!((back.pan_range_deg, back.tilt_range_deg), (t.pan_range_deg, t.tilt_range_deg), "{id}");
            }
            if let Some(Attribute::ColorWheel { slots }) =
                t.modes[0].channels.iter().map(|c| &c.attribute).find(|a| matches!(a, Attribute::ColorWheel { .. }))
            {
                let back_slots = back.modes[0]
                    .channels
                    .iter()
                    .find_map(|c| if let Attribute::ColorWheel { slots } = &c.attribute { Some(slots) } else { None })
                    .unwrap();
                for (a, b) in slots.iter().zip(back_slots) {
                    assert_eq!(a.start_dmx, b.start_dmx);
                    assert!(a.color.iter().zip(b.color).all(|(x, y)| (x - y).abs() < 0.02), "{id}: {a:?} vs {b:?}");
                }
            }
        }
    }

    #[test]
    fn exported_built_in_optics_decode_like_the_original() {
        let t = fixtures::find("generic.spot").unwrap();
        let (back, _) = crate::to_fixture_type(&crate::read_gdtf(&to_gdtf(t).unwrap()).unwrap()).unwrap();
        let mode = t.modes.iter().position(|m| m.channels.iter().any(|c| c.attribute == Attribute::Prism)).unwrap();
        let chs = &back.modes[mode].channels;
        assert!(chs.iter().any(|c| matches!(c.attribute, Attribute::ShutterTable { .. })));
        assert!(chs.iter().any(|c| matches!(c.attribute, Attribute::GoboTable { .. })));
        assert!(chs.iter().any(|c| matches!(c.attribute, Attribute::PrismTable { .. })));
        assert!(back.validate().is_ok());
    }

    #[test]
    fn names_are_escaped() {
        let mut t = fixtures::find("generic.ledpar").unwrap().clone();
        t.model = r#"Par "64" <&>"#.into();
        let parsed = crate::read_gdtf(&to_gdtf(&t).unwrap()).unwrap();
        assert_eq!(parsed.name, t.model);
    }
}
