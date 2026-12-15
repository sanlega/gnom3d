//! GDTF fixture → GNOM3D fixture type.
//!
//! Only attributes whose DMX value maps linearly onto GNOM3D's state are simulated: pan, tilt,
//! dimmer, RGB(W) additive colour, zoom and frost. Shutter, gobo, prism, iris, CMY and every
//! other attribute keep their DMX slots as `Attribute::Other` (so addresses stay right) and are
//! listed in the warnings: their function tables differ per fixture and are not simulated yet.
//! Values the file does not give (body size, missing flux, power or weight) come from the
//! matching generic type and make the type `DataSource::Estimated`.

use gnom3d_core::fixtures::{self, Attribute, Category, ChannelDef, ColorSystem, DataSource, DmxMode, FixtureType};

use crate::{GdtfFixture, Mode};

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

    let color = if has("ColorAdd_W") {
        ColorSystem::Rgbw
    } else if has("ColorAdd_R") || has("ColorRGB_Red") {
        ColorSystem::Rgb
    } else {
        ColorSystem::FixedCct {
            kelvin: g.beam.as_ref().and_then(|b| b.color_temperature_k).filter(|k| (1000.0..=20000.0).contains(k)).unwrap_or(3200.0),
        }
    };

    let mut ignored = std::collections::BTreeSet::new();
    let modes: Vec<DmxMode> = g.modes.iter().map(|m| mode(m, &mut ignored)).filter(|m| !m.channels.is_empty()).collect();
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

fn attribute(gdtf: &str) -> Option<Attribute> {
    Some(match gdtf {
        "Pan" => Attribute::Pan,
        "Tilt" => Attribute::Tilt,
        "Dimmer" => Attribute::Dimmer,
        "ColorAdd_R" | "ColorRGB_Red" => Attribute::Red,
        "ColorAdd_G" | "ColorRGB_Green" => Attribute::Green,
        "ColorAdd_B" | "ColorRGB_Blue" => Attribute::Blue,
        "ColorAdd_W" => Attribute::White,
        "Zoom" => Attribute::Zoom,
        "Frost1" => Attribute::Frost,
        _ => return None,
    })
}

/// Lays the channels out by DMX offset. A mapped channel whose first two bytes are adjacent
/// becomes 16 bit; any other byte, and every gap, is `Other`.
fn mode(m: &Mode, ignored: &mut std::collections::BTreeSet<String>) -> DmxMode {
    let footprint = m.channels.iter().flat_map(|c| c.offsets.iter()).copied().max().unwrap_or(0) as usize;
    // (attribute, is the coarse byte of a 16-bit pair)
    let mut slots: Vec<(Attribute, bool)> = vec![(Attribute::Other, false); footprint.min(512)];
    for c in &m.channels {
        let Some(&first) = c.offsets.first().filter(|&&o| o > 0) else { continue };
        let Some(attr) = attribute(&c.attribute) else {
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
        let (attribute, fine) = slots[i];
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
}
