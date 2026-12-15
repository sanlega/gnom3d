//! Parser for GDTF (General Device Type Format, DIN SPEC 15800 — versions 1.1 and 1.2)
//! fixture description files (`.gdtf` ZIP archives containing `description.xml`).
//!
//! # Scope and spec notes
//!
//! This crate parses the fixture metadata, physical properties, primary beam geometry,
//! wheels, and DMX modes/channels/functions needed for stage lighting simulation:
//!
//! - **Fixture power (`GdtfFixture::power_w`)**: reads the `Value` of the first
//!   `<PowerConsumption>` child under `<PhysicalDescriptions><Properties>` (GDTF 1.2),
//!   falling back to the first `<Beam>` geometry's `PowerConsumption` attribute
//!   (GDTF 1.1) when `<Properties>` does not specify one.
//! - **Beam (`GdtfFixture::beam`)**: taken from the first `<Beam>` element found in
//!   document order anywhere inside `<Geometries>` (including nested `<Geometry>` or
//!   `<Axis>` nodes). Per the GDTF spec, omitted `BeamAngle` defaults to `25.0` and
//!   omitted `BeamType` defaults to `"Wash"`.
//! - **Channel default (`Channel::default`)**: resolves GDTF 1.2 `InitialFunction` to
//!   the matching `<ChannelFunction Default="...">`, falling back to GDTF 1.1
//!   `<DMXChannel Default="...">`, then to the first `<ChannelFunction Default="...">`,
//!   and finally `0` (`"0/1"`).
//! - **Virtual channels**: channels whose `Offset` is `"None"`, empty, or omitted have
//!   `offsets` empty (`Vec::new()`). Because virtual channels have no physical DMX byte
//!   width in the spec, their `DMXValue` fields (`default`, `dmx_from`) are normalised
//!   to 1 byte (8-bit, `0..=255`) so consumers have a consistent scale.
//! - **Not parsed in this subset**: `<SubChannelSet>`, `<Relations>`,
//!   `<FTMacros>`, 3D `<Models>`/geometry transforms, `<Emitter>`/`<Filter>` spectra,
//!   `<Revisions>`, `<Protocols>`, and wheel media assets.
//!
//! # Untrusted input safety
//!
//! Both [`read_gdtf`] and [`parse_description`] treat input as untrusted:
//! - `description.xml` is capped at [`MAX_DESCRIPTION_BYTES`] (16 MiB), enforced on the
//!   actual decompressed stream (defending against zip bombs with spoofed headers).
//! - Modes are capped at [`MAX_MODES`] (64) and channels per mode at
//!   [`MAX_CHANNELS_PER_MODE`] (1024).
//! - ZIP reading operates strictly in memory on the root `"description.xml"` entry;
//!   no filesystem paths are accessed or traversed.
//! - XML DTD processing is disabled (preventing entity-expansion attacks).

mod convert;
mod dmx;
mod export;

pub use convert::to_fixture_type;
pub use export::to_gdtf;

/// Reads a `.gdtf` file and returns the command that embeds its type in a show, the type id and
/// what was not simulated.
pub fn import_command(bytes: &[u8]) -> Result<(gnom3d_core::Command, String, Vec<String>), String> {
    import_command_with(bytes, true)
}

/// [`import_command`], optionally skipping the gobo pictures (an MVR with many GDTF files reads
/// them only for the first few, to bound decoding time).
pub fn import_command_with(bytes: &[u8], gobo_images: bool) -> Result<(gnom3d_core::Command, String, Vec<String>), String> {
    let (t, warnings) = to_fixture_type(&read_gdtf_with(bytes, gobo_images)?)?;
    let id = t.id.clone();
    Ok((gnom3d_core::Command::SetFixtureType { id: id.clone(), fixture_type: Some(Box::new(t)) }, id, warnings))
}

use std::io::{Cursor, Read};

use roxmltree::{Document, Node};
use serde::Serialize;
use zip::ZipArchive;

use crate::dmx::{parse_dmx_value, parse_offsets};

/// Maximum permitted size of `description.xml` in bytes (16 MiB).
pub const MAX_DESCRIPTION_BYTES: usize = 16 * 1024 * 1024;

/// Maximum number of `<DMXMode>` entries accepted in a single fixture file.
pub const MAX_MODES: usize = 64;

/// Maximum number of `<DMXChannel>` entries accepted in a single DMX mode.
pub const MAX_CHANNELS_PER_MODE: usize = 1024;

/// Maximum number of `<Wheel>` entries accepted in a single fixture file.
pub const MAX_WHEELS: usize = 64;

/// Maximum number of `<Slot>` entries accepted in a single `<Wheel>`.
pub const MAX_WHEEL_SLOTS: usize = 256;

/// Maximum number of `<ChannelSet>` entries accepted in a single `<ChannelFunction>`.
pub const MAX_CHANNEL_SETS: usize = 256;

const DEFAULT_BEAM_ANGLE_DEG: f32 = 25.0;
const DEFAULT_BEAM_TYPE: &str = "Wash";
const MAX_ZIP_PREALLOC_BYTES: usize = 1024 * 1024;

/// Parsed GDTF fixture type (`<FixtureType>`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GdtfFixture {
    pub manufacturer: String,
    pub name: String,
    pub short_name: String,
    pub description: String,
    pub fixture_type_id: String,
    pub weight_kg: Option<f32>,
    pub power_w: Option<f32>,
    pub beam: Option<Beam>,
    pub modes: Vec<Mode>,
    pub wheels: Vec<Wheel>,
}

/// Photometric and optical properties from the first `<Beam>` geometry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Beam {
    pub beam_angle_deg: f32,
    pub field_angle_deg: Option<f32>,
    pub luminous_flux_lm: Option<f32>,
    pub power_w: Option<f32>,
    pub color_temperature_k: Option<f32>,
    pub beam_type: String,
}

/// A DMX operating mode (`<DMXMode>`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mode {
    pub name: String,
    pub channels: Vec<Channel>,
}

/// A DMX channel (`<DMXChannel>`) inside a [`Mode`].
///
/// For physical channels, `offsets` holds the 1-based DMX slot offsets from coarse to
/// fine (e.g. `[1, 2]` for 16-bit), and `default` / `ChannelFunction::dmx_from` are
/// normalised to `offsets.len()` bytes. For virtual channels (`Offset="None"` or
/// omitted), `offsets` is empty and DMX values are normalised to 1 byte (`0..=255`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Channel {
    /// GDTF attribute name of the first `<LogicalChannel>` (e.g. `"Pan"`, `"Dimmer"`).
    pub attribute: String,
    /// 1-based DMX slot offsets (coarse to fine); empty for virtual channels.
    pub offsets: Vec<u16>,
    /// Default DMX value normalised to the channel's resolution.
    pub default: u32,
    pub functions: Vec<ChannelFunction>,
}

/// A discrete DMX range (`<ChannelSet>`) inside a [`ChannelFunction`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChannelSet {
    pub name: String,
    /// Start DMX value normalised to the parent channel's full resolution.
    pub dmx_from: u32,
    /// Optional 1-based index into the linked [`Wheel`]'s slots (`WheelSlotIndex`).
    pub wheel_slot_index: Option<usize>,
}

/// A functional DMX sub-range (`<ChannelFunction>`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChannelFunction {
    pub name: String,
    pub attribute: String,
    /// Start DMX value normalised to the parent channel's full resolution.
    pub dmx_from: u32,
    pub physical_from: f32,
    pub physical_to: f32,
    pub wheel: Option<String>,
    pub channel_sets: Vec<ChannelSet>,
}

/// A single `<Slot>` inside a [`Wheel`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WheelSlot {
    pub name: String,
    /// Optional CIE 1931 `Color="x,y,Y"` attribute (`Y` in `0..=100` per DIN SPEC 15800).
    pub color_xyy: Option<[f32; 3]>,
    /// `MediaFileName`: a PNG in the archive's `wheels/` folder (gobo or colour filter picture).
    pub media_file: Option<String>,
    /// That picture as a `GOBO_IMAGE_SIZE`² luminance image (filled by [`read_gdtf`]).
    #[serde(skip)]
    pub image: Option<Vec<u8>>,
}

/// A physical or virtual wheel (`<Wheel>`) and its ordered slots (`<Slot>`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Wheel {
    pub name: String,
    pub slots: Vec<WheelSlot>,
}

/// Reads a `.gdtf` ZIP archive from memory and parses its root `description.xml`, with the
/// pictures of its gobo wheel.
pub fn read_gdtf(bytes: &[u8]) -> Result<GdtfFixture, String> {
    read_gdtf_with(bytes, true)
}

/// Index into `wheels` of the wheel the `Gobo1` channel uses, if any.
pub fn gobo_wheel(g: &GdtfFixture) -> Option<usize> {
    let name = g
        .modes
        .iter()
        .flat_map(|m| &m.channels)
        .filter(|c| c.attribute == "Gobo1")
        .flat_map(|c| &c.functions)
        .find_map(|f| f.wheel.as_deref())?;
    g.wheels.iter().position(|w| w.name == name)
}

/// [`read_gdtf`], optionally without decoding any picture.
pub fn read_gdtf_with(bytes: &[u8], gobo_images: bool) -> Result<GdtfFixture, String> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| format!("failed to open GDTF zip archive: {e}"))?;

    let entry = archive.by_name("description.xml").map_err(|e| format!("missing or unreadable description.xml in GDTF archive: {e}"))?;

    if entry.is_dir() || entry.is_symlink() {
        return Err("description.xml entry must be a regular file".to_string());
    }
    if entry.size() > MAX_DESCRIPTION_BYTES as u64 {
        return Err(format!("description.xml exceeds maximum allowed size of {MAX_DESCRIPTION_BYTES} bytes"));
    }

    let prealloc = (entry.size() as usize).min(MAX_ZIP_PREALLOC_BYTES);
    let mut buf = Vec::with_capacity(prealloc);
    entry
        .take((MAX_DESCRIPTION_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to decompress description.xml: {e}"))?;

    if buf.len() > MAX_DESCRIPTION_BYTES {
        return Err(format!("description.xml decompressed size exceeds maximum of {MAX_DESCRIPTION_BYTES} bytes"));
    }

    let xml = std::str::from_utf8(&buf).map_err(|e| format!("description.xml is not valid UTF-8: {e}"))?;
    let mut fixture = parse_description(xml)?;
    let Some(w) = gobo_wheel(&fixture).filter(|_| gobo_images) else { return Ok(fixture) };
    // Only the gobo wheel's pictures are used: slots 2.. (slot 1 is open), each file decoded once,
    // stopping at the first slot without one (gobo n must stay image n - 1).
    let mut decoded: std::collections::HashMap<String, Option<Vec<u8>>> = Default::default();
    for slot in fixture.wheels[w].slots.iter_mut().skip(1).take(gnom3d_core::fixtures::MAX_GOBO_IMAGES) {
        let Some(media) = slot.media_file.clone() else { break };
        // A missing or unreadable picture only loses the image, not the fixture.
        slot.image = decoded.entry(media).or_insert_with_key(|m| wheel_image(&mut archive, m)).clone();
        if slot.image.is_none() {
            break;
        }
    }
    Ok(fixture)
}

/// Compressed and decoded size limits for one wheel picture.
const MAX_WHEEL_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_WHEEL_IMAGE_SIDE: u32 = 1024;

/// Reads `wheels/<media>.png` and turns it into a gobo mask: luminance × alpha, resized to
/// `GOBO_IMAGE_SIZE`², so black or transparent blocks the light and white lets it through.
fn wheel_image(archive: &mut ZipArchive<Cursor<&[u8]>>, media: &str) -> Option<Vec<u8>> {
    // The name comes from untrusted XML: only a plain file name inside wheels/.
    if media.contains(['/', '\\']) || media.contains("..") {
        return None;
    }
    let name = [format!("wheels/{media}.png"), format!("wheels/{media}")].into_iter().find(|n| archive.index_for_name(n).is_some())?;
    let mut entry = archive.by_name(&name).ok()?;
    if !entry.is_file() || entry.size() > MAX_WHEEL_IMAGE_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(entry.size() as usize);
    (&mut entry).take(MAX_WHEEL_IMAGE_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_WHEEL_IMAGE_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(buf), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_WHEEL_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_WHEEL_IMAGE_SIDE);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.to_rgba8();
    let mask = image::GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let luma = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) * a as f32 / 255.0;
        image::Luma([luma.round().clamp(0.0, 255.0) as u8])
    });
    let n = gnom3d_core::fixtures::GOBO_IMAGE_SIZE as u32;
    Some(image::imageops::resize(&mask, n, n, image::imageops::FilterType::Triangle).into_raw())
}

/// Parses the XML text of a GDTF `description.xml` document.
pub fn parse_description(xml: &str) -> Result<GdtfFixture, String> {
    if xml.len() > MAX_DESCRIPTION_BYTES {
        return Err(format!("description.xml exceeds maximum allowed size of {MAX_DESCRIPTION_BYTES} bytes"));
    }

    let doc = Document::parse(xml).map_err(|e| format!("malformed GDTF XML: {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("GDTF") {
        return Err(format!("expected root <GDTF> element, found <{}>", root.tag_name().name()));
    }

    let fixture_node = find_child(root, "FixtureType").ok_or_else(|| "missing <FixtureType> element under <GDTF>".to_string())?;

    let manufacturer = attr_str(fixture_node, "Manufacturer").to_string();
    let name = attr_str(fixture_node, "Name").to_string();
    let short_name = attr_str(fixture_node, "ShortName").to_string();
    let description = attr_str(fixture_node, "Description").to_string();
    let fixture_type_id = attr_str(fixture_node, "FixtureTypeID").to_string();

    let (weight_kg, props_power_w) = parse_properties(fixture_node)?;
    let beam = parse_first_beam(fixture_node)?;
    let power_w = props_power_w.or_else(|| beam.as_ref().and_then(|b| b.power_w));
    let wheels = parse_wheels(fixture_node)?;
    let modes = parse_modes(fixture_node)?;

    Ok(GdtfFixture { manufacturer, name, short_name, description, fixture_type_id, weight_kg, power_w, beam, modes, wheels })
}

fn find_child<'a, 'input>(parent: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    parent.children().find(|n| n.is_element() && n.has_tag_name(tag))
}

fn attr_str<'a>(node: Node<'a, '_>, name: &str) -> &'a str {
    node.attribute(name).unwrap_or("")
}

fn parse_opt_f32(node: Node<'_, '_>, attr: &str) -> Result<Option<f32>, String> {
    let Some(raw) = node.attribute(attr) else {
        return Ok(None);
    };
    let val: f32 = raw.trim().parse().map_err(|_| format!("invalid float for attribute `{attr}`: `{raw}`"))?;
    if !val.is_finite() {
        return Err(format!("non-finite float for attribute `{attr}`: `{raw}`"));
    }
    Ok(Some(val))
}

fn parse_properties(fixture_node: Node<'_, '_>) -> Result<(Option<f32>, Option<f32>), String> {
    let Some(phys) = find_child(fixture_node, "PhysicalDescriptions") else {
        return Ok((None, None));
    };
    let Some(props) = find_child(phys, "Properties") else {
        return Ok((None, None));
    };

    let mut weight_kg = None;
    let mut power_w = None;

    for child in props.children().filter(Node::is_element) {
        if child.has_tag_name("Weight") && weight_kg.is_none() {
            weight_kg = parse_opt_f32(child, "Value")?;
        } else if child.has_tag_name("PowerConsumption") && power_w.is_none() {
            power_w = parse_opt_f32(child, "Value")?;
        }
    }

    Ok((weight_kg, power_w))
}

fn parse_first_beam(fixture_node: Node<'_, '_>) -> Result<Option<Beam>, String> {
    let Some(geometries) = find_child(fixture_node, "Geometries") else {
        return Ok(None);
    };
    let Some(beam_node) = geometries.descendants().find(|n| n.is_element() && n.has_tag_name("Beam")) else {
        return Ok(None);
    };

    let beam_angle_deg = parse_opt_f32(beam_node, "BeamAngle")?.unwrap_or(DEFAULT_BEAM_ANGLE_DEG);
    let field_angle_deg = parse_opt_f32(beam_node, "FieldAngle")?;
    let luminous_flux_lm = parse_opt_f32(beam_node, "LuminousFlux")?;
    let power_w = parse_opt_f32(beam_node, "PowerConsumption")?;
    let color_temperature_k = parse_opt_f32(beam_node, "ColorTemperature")?;
    let beam_type = beam_node.attribute("BeamType").filter(|s| !s.is_empty()).unwrap_or(DEFAULT_BEAM_TYPE).to_string();

    Ok(Some(Beam { beam_angle_deg, field_angle_deg, luminous_flux_lm, power_w, color_temperature_k, beam_type }))
}

fn parse_color_xyy(raw: &str) -> Result<[f32; 3], String> {
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.len() != 3 {
        return Err(format!("invalid CIE xyY Color `{raw}`: expected `x,y,Y`"));
    }
    let mut vals = [0.0f32; 3];
    for (i, part) in parts.iter().enumerate() {
        let v: f32 = part.trim().parse().map_err(|_| format!("invalid float in Color `{raw}`"))?;
        if !v.is_finite() {
            return Err(format!("non-finite float in Color `{raw}`"));
        }
        vals[i] = v;
    }
    if vals[0] < 0.0 || vals[1] <= 0.0 || vals[2] < 0.0 {
        return Err(format!("out-of-range CIE xyY Color `{raw}`"));
    }
    Ok(vals)
}

fn parse_wheels(fixture_node: Node<'_, '_>) -> Result<Vec<Wheel>, String> {
    let Some(wheels_node) = find_child(fixture_node, "Wheels") else {
        return Ok(Vec::new());
    };

    let mut wheels = Vec::new();
    for wheel_node in wheels_node.children().filter(|n| n.is_element() && n.has_tag_name("Wheel")) {
        if wheels.len() >= MAX_WHEELS {
            return Err(format!("fixture exceeds maximum of {MAX_WHEELS} wheels"));
        }
        let name = attr_str(wheel_node, "Name").to_string();
        let mut slots = Vec::new();
        for slot_node in wheel_node.children().filter(|n| n.is_element() && n.has_tag_name("Slot")) {
            if slots.len() >= MAX_WHEEL_SLOTS {
                return Err(format!("wheel `{name}` exceeds maximum of {MAX_WHEEL_SLOTS} slots"));
            }
            let slot_name = attr_str(slot_node, "Name").to_string();
            let color_xyy = match slot_node.attribute("Color").map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => Some(parse_color_xyy(raw)?),
                None => None,
            };
            let media_file = slot_node.attribute("MediaFileName").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            slots.push(WheelSlot { name: slot_name, color_xyy, media_file, image: None });
        }
        wheels.push(Wheel { name, slots });
    }
    Ok(wheels)
}

fn parse_modes(fixture_node: Node<'_, '_>) -> Result<Vec<Mode>, String> {
    let Some(modes_node) = find_child(fixture_node, "DMXModes") else {
        return Ok(Vec::new());
    };

    let mut modes = Vec::new();
    for mode_node in modes_node.children().filter(|n| n.is_element() && n.has_tag_name("DMXMode")) {
        if modes.len() >= MAX_MODES {
            return Err(format!("fixture exceeds maximum of {MAX_MODES} DMX modes"));
        }
        let name = attr_str(mode_node, "Name").to_string();
        let channels = parse_channels(mode_node)?;
        modes.push(Mode { name, channels });
    }

    Ok(modes)
}

fn parse_channels(mode_node: Node<'_, '_>) -> Result<Vec<Channel>, String> {
    let Some(channels_node) = find_child(mode_node, "DMXChannels") else {
        return Ok(Vec::new());
    };

    let mut channels = Vec::new();
    for ch_node in channels_node.children().filter(|n| n.is_element() && n.has_tag_name("DMXChannel")) {
        if channels.len() >= MAX_CHANNELS_PER_MODE {
            return Err(format!("DMX mode exceeds maximum of {MAX_CHANNELS_PER_MODE} channels"));
        }
        channels.push(parse_channel(ch_node)?);
    }

    Ok(channels)
}

struct ParsedFunction {
    logical_attr: String,
    func: ChannelFunction,
    default: Option<u32>,
}

fn parse_channel(ch_node: Node<'_, '_>) -> Result<Channel, String> {
    let offsets = parse_offsets(ch_node.attribute("Offset"))?;
    let target_bytes = if offsets.is_empty() { 1 } else { offsets.len() as u8 };

    let channel_level_default = match ch_node.attribute("Default") {
        Some(raw) => Some(parse_dmx_value(raw, target_bytes)?),
        None => None,
    };

    let mut first_logical_attr = None;
    let mut parsed_fns = Vec::new();

    for lc_node in ch_node.children().filter(|n| n.is_element() && n.has_tag_name("LogicalChannel")) {
        let logical_attr = attr_str(lc_node, "Attribute");
        if first_logical_attr.is_none() {
            first_logical_attr = Some(logical_attr.to_string());
        }

        for (idx, cf_node) in lc_node.children().filter(|n| n.is_element() && n.has_tag_name("ChannelFunction")).enumerate() {
            let fn_index = idx + 1;
            let attribute = cf_node
                .attribute("Attribute")
                .filter(|s| !s.is_empty())
                .or_else(|| (!logical_attr.is_empty()).then_some(logical_attr))
                .unwrap_or("NoFeature")
                .to_string();

            let name = cf_node
                .attribute("Name")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{attribute} {fn_index}"));

            let dmx_from = match cf_node.attribute("DMXFrom") {
                Some(raw) => parse_dmx_value(raw, target_bytes)?,
                None => 0,
            };
            let fn_default = match cf_node.attribute("Default") {
                Some(raw) => Some(parse_dmx_value(raw, target_bytes)?),
                None => None,
            };
            let physical_from = parse_opt_f32(cf_node, "PhysicalFrom")?.unwrap_or(0.0);
            let physical_to = parse_opt_f32(cf_node, "PhysicalTo")?.unwrap_or(1.0);
            let wheel = cf_node.attribute("Wheel").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let mut channel_sets = Vec::new();
            for cs_node in cf_node.children().filter(|n| n.is_element() && n.has_tag_name("ChannelSet")) {
                if channel_sets.len() >= MAX_CHANNEL_SETS {
                    return Err(format!("channel function exceeds maximum of {MAX_CHANNEL_SETS} channel sets"));
                }
                let cs_name = attr_str(cs_node, "Name").to_string();
                let cs_dmx_from = match cs_node.attribute("DMXFrom").map(str::trim).filter(|s| !s.is_empty()) {
                    Some(raw) => parse_dmx_value(raw, target_bytes)?,
                    None => continue,
                };
                let wheel_slot_index = match cs_node.attribute("WheelSlotIndex").map(str::trim).filter(|s| !s.is_empty()) {
                    Some(raw) => {
                        let idx: usize = raw.parse().map_err(|_| format!("invalid WheelSlotIndex `{raw}`"))?;
                        (idx > 0).then_some(idx)
                    }
                    None => None,
                };
                channel_sets.push(ChannelSet { name: cs_name, dmx_from: cs_dmx_from, wheel_slot_index });
            }

            parsed_fns.push(ParsedFunction {
                logical_attr: logical_attr.to_string(),
                func: ChannelFunction { name, attribute, dmx_from, physical_from, physical_to, wheel, channel_sets },
                default: fn_default,
            });
        }
    }

    let initial_fn_default = ch_node.attribute("InitialFunction").and_then(|link| resolve_initial_function_default(link, &parsed_fns));

    let first_fn_default = parsed_fns.first().and_then(|f| f.default);

    let default = initial_fn_default.or(channel_level_default).or(first_fn_default).unwrap_or(0);

    let functions = parsed_fns.into_iter().map(|p| p.func).collect();

    Ok(Channel { attribute: first_logical_attr.unwrap_or_default(), offsets, default, functions })
}

fn resolve_initial_function_default(link: &str, fns: &[ParsedFunction]) -> Option<u32> {
    let parts: Vec<&str> = link.trim().split('.').collect();
    let fn_name = *parts.last()?;
    if fn_name.is_empty() {
        return None;
    }

    if parts.len() >= 2 {
        let lc_name = parts[parts.len() - 2];
        if let Some(found) = fns.iter().find(|f| f.logical_attr == lc_name && f.func.name == fn_name) {
            return found.default;
        }
    }

    fns.iter().find(|f| f.func.name == fn_name).and_then(|f| f.default)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::*;

    const SAMPLE_MOVING_SPOT_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<GDTF DataVersion="1.2">
  <FixtureType
      Name="GnomSpot 300"
      ShortName="GS300"
      Manufacturer="GnomLabs"
      Description="Original synthetic test moving head"
      FixtureTypeID="11111111-2222-3333-4444-555555555555">
    <Wheels>
      <Wheel Name="ColorWheel1">
        <Slot Name="Open" Color="0.3127,0.3290,100.0"/>
        <Slot Name="Red" Color="0.6400,0.3300,21.26"/>
        <Slot Name="Blue" Color="0.1500,0.0600,7.22"/>
      </Wheel>
      <Wheel Name="GoboWheel1">
        <Slot Name="Open"/>
        <Slot Name="Dots"/>
      </Wheel>
    </Wheels>
    <PhysicalDescriptions>
      <Properties>
        <Weight Value="14.5"/>
        <PowerConsumption Connector="PowerIn" Value="380.0"/>
      </Properties>
    </PhysicalDescriptions>
    <Geometries>
      <Geometry Name="Base">
        <Axis Name="Yoke">
          <Axis Name="Head">
            <Beam
                Name="MainBeam"
                BeamAngle="18.0"
                FieldAngle="24.5"
                LuminousFlux="12500.0"
                PowerConsumption="300.0"
                ColorTemperature="6500.0"
                BeamType="Spot"/>
          </Axis>
        </Axis>
      </Geometry>
    </Geometries>
    <DMXModes>
      <DMXMode Name="Standard" Geometry="Base">
        <DMXChannels>
          <DMXChannel Offset="1,2" InitialFunction="Head_Pan.Pan.Pan" Geometry="Head">
            <LogicalChannel Attribute="Pan">
              <ChannelFunction
                  Name="Pan"
                  Attribute="Pan"
                  DMXFrom="0/2"
                  Default="32768/2"
                  PhysicalFrom="-270.0"
                  PhysicalTo="270.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="3,4" Geometry="Head">
            <LogicalChannel Attribute="Tilt">
              <ChannelFunction
                  Name="Tilt"
                  Attribute="Tilt"
                  DMXFrom="32/1"
                  Default="128/2"
                  PhysicalFrom="-135.0"
                  PhysicalTo="135.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="5" InitialFunction="Head_Shutter1.Shutter1.Open" Geometry="Head">
            <LogicalChannel Attribute="Shutter1">
              <ChannelFunction
                  Name="Closed"
                  Attribute="Shutter1"
                  DMXFrom="0/1"
                  Default="0/1"
                  PhysicalFrom="0.0"
                  PhysicalTo="0.0"/>
              <ChannelFunction
                  Name="Open"
                  Attribute="Shutter1"
                  DMXFrom="32/1"
                  Default="40/1"
                  PhysicalFrom="1.0"
                  PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="6" Geometry="Head">
            <LogicalChannel Attribute="Gobo1">
              <ChannelFunction
                  Name="Gobo1"
                  Attribute="Gobo1"
                  DMXFrom="0/1"
                  Default="0/1"
                  PhysicalFrom="0.0"
                  PhysicalTo="1.0"
                  Wheel="GoboWheel1"/>
            </LogicalChannel>
          </DMXChannel>
          <DMXChannel Offset="None" Geometry="Head">
            <LogicalChannel Attribute="Dimmer">
              <ChannelFunction
                  Name="VirtualDimmer"
                  Attribute="Dimmer"
                  DMXFrom="0/1"
                  Default="255/1"
                  PhysicalFrom="0.0"
                  PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
        </DMXChannels>
      </DMXMode>
    </DMXModes>
  </FixtureType>
</GDTF>"#;

    pub(crate) fn zip_description(xml: &[u8]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("description.xml", options).unwrap();
            writer.write_all(xml).unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn gobo_wheel_pictures_become_gobo_images() {
        let xml = SAMPLE_MOVING_SPOT_XML
            .replace(r#"<Slot Name="Dots"/>"#, r#"<Slot Name="Dots" MediaFileName="dots"/><Slot Name="Escape" MediaFileName="../dots"/>"#);
        // 32 × 16 picture: opaque white on the left half, transparent on the right.
        let pic = image::RgbaImage::from_fn(32, 16, |x, _| if x < 16 { image::Rgba([255; 4]) } else { image::Rgba([255, 255, 255, 0]) });
        let mut png = Vec::new();
        pic.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("description.xml", options).unwrap();
            writer.write_all(xml.as_bytes()).unwrap();
            writer.start_file("wheels/dots.png", options).unwrap();
            writer.write_all(&png).unwrap();
            writer.finish().unwrap();
        }
        let fixture = read_gdtf(&cursor.into_inner()).unwrap();
        let slots = &fixture.wheels.iter().find(|w| w.name == "GoboWheel1").unwrap().slots;
        let n = gnom3d_core::fixtures::GOBO_IMAGE_SIZE;
        let img = slots[1].image.as_ref().expect("dots.png is read");
        assert_eq!(img.len(), n * n);
        assert!(img[n * 10 + 2] > 240 && img[n * 10 + n - 3] < 15, "white passes, transparent blocks");
        assert!(slots[2].image.is_none(), "a path outside wheels/ is never opened");
        let (t, _) = to_fixture_type(&fixture).unwrap();
        assert_eq!(t.gobo_images, vec![img.clone()], "slot 2 is gobo 1; the image list stops at the first slot without a picture");
    }

    #[test]
    fn parse_complete_fixture_with_16bit_wheels_and_virtual_channel() {
        let fixture = parse_description(SAMPLE_MOVING_SPOT_XML).unwrap();

        assert_eq!(fixture.manufacturer, "GnomLabs");
        assert_eq!(fixture.name, "GnomSpot 300");
        assert_eq!(fixture.short_name, "GS300");
        assert_eq!(fixture.description, "Original synthetic test moving head");
        assert_eq!(fixture.fixture_type_id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(fixture.weight_kg, Some(14.5));
        assert_eq!(fixture.power_w, Some(380.0));

        let beam = fixture.beam.as_ref().expect("beam present");
        assert_eq!(beam.beam_angle_deg, 18.0);
        assert_eq!(beam.field_angle_deg, Some(24.5));
        assert_eq!(beam.luminous_flux_lm, Some(12500.0));
        assert_eq!(beam.power_w, Some(300.0));
        assert_eq!(beam.color_temperature_k, Some(6500.0));
        assert_eq!(beam.beam_type, "Spot");

        assert_eq!(fixture.wheels.len(), 2);
        assert_eq!(fixture.wheels[0].name, "ColorWheel1");
        assert_eq!(
            fixture.wheels[0].slots,
            vec![
                WheelSlot { name: "Open".into(), color_xyy: Some([0.3127, 0.3290, 100.0]), media_file: None, image: None },
                WheelSlot { name: "Red".into(), color_xyy: Some([0.6400, 0.3300, 21.26]), media_file: None, image: None },
                WheelSlot { name: "Blue".into(), color_xyy: Some([0.1500, 0.0600, 7.22]), media_file: None, image: None },
            ]
        );
        assert_eq!(fixture.wheels[1].name, "GoboWheel1");
        assert_eq!(
            fixture.wheels[1].slots,
            vec![
                WheelSlot { name: "Open".into(), color_xyy: None, media_file: None, image: None },
                WheelSlot { name: "Dots".into(), color_xyy: None, media_file: None, image: None }
            ]
        );

        assert_eq!(fixture.modes.len(), 1);
        let mode = &fixture.modes[0];
        assert_eq!(mode.name, "Standard");
        assert_eq!(mode.channels.len(), 5);

        // 16-bit Pan channel with 16-bit DMX values.
        let pan = &mode.channels[0];
        assert_eq!(pan.attribute, "Pan");
        assert_eq!(pan.offsets, vec![1, 2]);
        assert_eq!(pan.default, 32768);
        assert_eq!(pan.functions.len(), 1);
        assert_eq!(pan.functions[0].dmx_from, 0);
        assert_eq!(pan.functions[0].physical_from, -270.0);
        assert_eq!(pan.functions[0].physical_to, 270.0);
        assert_eq!(pan.functions[0].wheel, None);

        // 16-bit Tilt channel: DMXFrom="32/1" mirrored to 16-bit = 0x2020 (8224), Default="128/2" = 128.
        let tilt = &mode.channels[1];
        assert_eq!(tilt.attribute, "Tilt");
        assert_eq!(tilt.offsets, vec![3, 4]);
        assert_eq!(tilt.default, 128);
        assert_eq!(tilt.functions[0].dmx_from, 0x2020);

        // Shutter with InitialFunction selecting second ChannelFunction ("Open", Default="40/1").
        let shutter = &mode.channels[2];
        assert_eq!(shutter.attribute, "Shutter1");
        assert_eq!(shutter.offsets, vec![5]);
        assert_eq!(shutter.default, 40);
        assert_eq!(shutter.functions.len(), 2);
        assert_eq!(shutter.functions[1].name, "Open");
        assert_eq!(shutter.functions[1].dmx_from, 32);

        // Gobo channel linked to wheel.
        let gobo = &mode.channels[3];
        assert_eq!(gobo.attribute, "Gobo1");
        assert_eq!(gobo.functions[0].wheel.as_deref(), Some("GoboWheel1"));

        // Virtual channel (Offset="None").
        let vdim = &mode.channels[4];
        assert_eq!(vdim.attribute, "Dimmer");
        assert!(vdim.offsets.is_empty());
        assert_eq!(vdim.default, 255);
        assert_eq!(vdim.functions[0].name, "VirtualDimmer");
        assert_eq!(vdim.functions[0].dmx_from, 0);
    }

    #[test]
    fn roundtrip_in_memory_zip_archive() {
        let zipped = zip_description(SAMPLE_MOVING_SPOT_XML.as_bytes());
        let from_zip = read_gdtf(&zipped).unwrap();
        let from_xml = parse_description(SAMPLE_MOVING_SPOT_XML).unwrap();
        assert_eq!(from_zip, from_xml);
    }

    #[test]
    fn missing_beam_and_gdtf11_channel_default_and_beam_power_fallback() {
        let no_beam_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<GDTF DataVersion="1.1">
  <FixtureType Name="Relay Pack" Manufacturer="GnomLabs">
    <DMXModes>
      <DMXMode Name="1ch">
        <DMXChannels>
          <DMXChannel Offset="1" Default="255/1">
            <LogicalChannel Attribute="Dimmer">
              <ChannelFunction DMXFrom="0/1" PhysicalFrom="0.0" PhysicalTo="1.0"/>
            </LogicalChannel>
          </DMXChannel>
        </DMXChannels>
      </DMXMode>
    </DMXModes>
  </FixtureType>
</GDTF>"#;

        let fixture = parse_description(no_beam_xml).unwrap();
        assert!(fixture.beam.is_none());
        assert_eq!(fixture.weight_kg, None);
        assert_eq!(fixture.power_w, None);
        assert!(fixture.wheels.is_empty());
        assert_eq!(fixture.modes[0].channels[0].default, 255);
        assert_eq!(fixture.modes[0].channels[0].functions[0].name, "Dimmer 1");
        assert_eq!(fixture.modes[0].channels[0].functions[0].attribute, "Dimmer");

        // Beam PowerConsumption acts as fallback for fixture.power_w when Properties has none.
        let beam_power_xml = r#"<GDTF DataVersion="1.1">
  <FixtureType Name="Par" Manufacturer="GnomLabs">
    <Geometries>
      <Beam PowerConsumption="120.0"/>
    </Geometries>
  </FixtureType>
</GDTF>"#;
        let par = parse_description(beam_power_xml).unwrap();
        assert_eq!(par.power_w, Some(120.0));
        let beam = par.beam.unwrap();
        assert_eq!(beam.beam_angle_deg, 25.0);
        assert_eq!(beam.beam_type, "Wash");
        assert_eq!(beam.power_w, Some(120.0));
    }

    #[test]
    fn malformed_xml_and_zip_errors_return_err() {
        // Broken XML syntax.
        assert!(parse_description("<GDTF><FixtureType").is_err());
        // Wrong root element.
        assert!(parse_description("<NotGDTF/>").is_err());
        // Missing FixtureType.
        assert!(parse_description("<GDTF/>").is_err());
        // DTD / entity expansion rejected.
        let dtd = r#"<?xml version="1.0"?>
<!DOCTYPE foo [<!ENTITY x "boom">]>
<GDTF><FixtureType Name="&x;"/></GDTF>"#;
        assert!(parse_description(dtd).is_err());
        // Non-finite float rejected.
        let nan_beam = r#"<GDTF><FixtureType Name="X"><Geometries><Beam BeamAngle="NaN"/></Geometries></FixtureType></GDTF>"#;
        assert!(parse_description(nan_beam).is_err());
        // Malformed wheel slot Color / WheelSlotIndex rejected.
        let bad_color = r#"<GDTF><FixtureType Name="X"><Wheels><Wheel Name="W"><Slot Name="R" Color="0.6,0.0,20"/></Wheel></Wheels></FixtureType></GDTF>"#;
        assert!(parse_description(bad_color).is_err());
        let bad_color_parts =
            r#"<GDTF><FixtureType Name="X"><Wheels><Wheel Name="W"><Slot Name="R" Color="0.6,0.3"/></Wheel></Wheels></FixtureType></GDTF>"#;
        assert!(parse_description(bad_color_parts).is_err());
        let bad_slot_idx = r#"<GDTF><FixtureType Name="X"><DMXModes><DMXMode Name="M"><DMXChannels><DMXChannel Offset="1"><LogicalChannel Attribute="Color1"><ChannelFunction Attribute="Color1" DMXFrom="0/1"><ChannelSet DMXFrom="0/1" WheelSlotIndex="nope"/></ChannelFunction></LogicalChannel></DMXChannel></DMXChannels></DMXMode></DMXModes></FixtureType></GDTF>"#;
        assert!(parse_description(bad_slot_idx).is_err());
        // Corrupt zip bytes.
        assert!(read_gdtf(b"not a zip file").is_err());
        // Zip without root description.xml (including nested or traversal entry names).
        for bad_name in ["other.txt", "sub/description.xml", "../description.xml"] {
            let mut cursor = Cursor::new(Vec::new());
            {
                let mut writer = ZipWriter::new(&mut cursor);
                writer.start_file(bad_name, SimpleFileOptions::default()).unwrap();
                writer.write_all(SAMPLE_MOVING_SPOT_XML.as_bytes()).unwrap();
                writer.finish().unwrap();
            }
            assert!(read_gdtf(&cursor.into_inner()).is_err(), "archive with `{bad_name}` must be rejected");
        }
    }

    #[test]
    fn enforces_mode_channel_and_size_caps() {
        // Direct parse_description > 16 MiB rejected.
        let oversized_str = " ".repeat(MAX_DESCRIPTION_BYTES + 1);
        assert!(parse_description(&oversized_str).is_err());

        // > 64 modes rejected.
        let mut many_modes = String::from(r#"<GDTF><FixtureType Name="M"><DMXModes>"#);
        for i in 0..=MAX_MODES {
            many_modes.push_str(&format!(r#"<DMXMode Name="Mode{i}"/>"#));
        }
        many_modes.push_str("</DMXModes></FixtureType></GDTF>");
        assert!(parse_description(&many_modes).is_err());

        // > 1024 channels per mode rejected.
        let mut many_channels = String::from(r#"<GDTF><FixtureType Name="C"><DMXModes><DMXMode Name="Big"><DMXChannels>"#);
        for i in 1..=(MAX_CHANNELS_PER_MODE + 1) {
            many_channels.push_str(&format!(r#"<DMXChannel Offset="{i}"/>"#));
        }
        many_channels.push_str("</DMXChannels></DMXMode></DMXModes></FixtureType></GDTF>");
        assert!(parse_description(&many_channels).is_err());

        // Compressed zip bomb (> 16 MiB decompressed) rejected without panicking.
        let oversized = vec![b' '; MAX_DESCRIPTION_BYTES + 128];
        let bomb_zip = zip_description(&oversized);
        assert!(read_gdtf(&bomb_zip).is_err());
    }
}
