//! MVR (My Virtual Rig, DIN SPEC 15801, version 1.6) scene archive import and export.
//!
//! An `.mvr` file is a ZIP archive containing a root `GeneralSceneDescription.xml`
//! document alongside optional `.gdtf` fixture profiles and 3D assets.
//!
//! # Coordinate system mapping
//!
//! - **GNOM3D** uses a right-handed, Y-up coordinate system in **metres** (`+X` right,
//!   `+Y` up, `+Z` downstage towards the audience) with intrinsic `YXZ` Euler angles.
//! - **MVR** (DIN SPEC 15801) uses a right-handed, Z-up coordinate system in
//!   **millimetres** (`+X` right, `+Y` upstage away from the audience, `+Z` up).
//!
//! The conversion between them is the proper +90° rotation `B` about `+X` (`det = +1`):
//!
//! - GNOM3D → MVR: `(x_m, y_m, z_m) = (x_g, -z_g, y_g) × 1000`, `R_m = B · R_g · Bᵀ`.
//! - MVR → GNOM3D: `(x_g, y_g, z_g) = (x_m, z_m, -y_m) / 1000`, `R_g = Bᵀ · R_m · B`.
//!
//! Identity transforms map to identity, vertical-axis yaw preserves angle and sign,
//! and hung (180° inverted) fixtures remain inverted in MVR.
//!
//! # Scope and spec notes
//!
//! - **Export ([`export_mvr`])**: writes `GeneralSceneDescription.xml` (`verMajor="1"`,
//!   `verMinor="6"`) with a single `<Layer>` containing `<Fixture>`, `<Truss>`, and
//!   `<SceneObject>` (stage, block, steps, and model objects) entries. Every element
//!   receives a deterministic RFC 4122 v4-shaped UUID derived from its `ObjectId`.
//! - **Built-in generic fixtures**: `<GDTFSpec>` is emitted as `<type_id>.gdtf`.
//!   This crate intentionally **does not embed `.gdtf` files for GNOM3D's built-in
//!   generic types** (`generic.*`) so no synthetic manufacturer fixture archive is
//!   fabricated.
//! - **Import ([`import_mvr`])**: parses `<Scene><Layers><Layer>` and recursively
//!   composes parent-child `<Matrix>` transforms through `<GroupObject>` and nested
//!   `<ChildList>` containers, decodes both absolute (`(universe - 1) * 512 + addr`)
//!   and dotted (`"u.addr"`) DMX addresses, and returns embedded `.gdtf` files.
//! - **Command conversion ([`to_commands`])**: maps fixtures through a caller-supplied
//!   `GDTFSpec -> type_id` resolver (skipping unknown types with a warning) and inserts
//!   trusses and scene objects as parametric placeholders (`DEFAULT_TRUSS_LENGTH_M` and
//!   a 1 m³ block) because MVR stores their shapes as external 3D meshes.
//! - **Not covered in this subset**: `ObjectKind::Camera` export, `<AuxData>`/`<Symdef>`
//!   and 3DS/glTF `<Geometries>` mesh import/export, `<FocusPoint>`, `<Support>`,
//!   `<VideoScreen>`, `<Projector>`, `<Position>`, `<Class>`, `<UserData>`, multi-break
//!   DMX patches beyond the primary address (break `0` or first `<Address>`), and live
//!   fixture state (pan/tilt/dimmer/colour).
//!
//! # Untrusted input safety
//!
//! [`import_mvr`] and [`parse_general_scene_description`] treat all input as untrusted:
//! - ZIP archive entry count is capped at [`MAX_ZIP_ENTRIES`].
//! - Every archive entry path is checked for path traversal (`..`, absolute paths,
//!   backslashes, drive prefixes, NUL bytes) and symlinks before any entry is read.
//! - `GeneralSceneDescription.xml` is capped at [`MAX_XML_BYTES`] (16 MiB), enforced
//!   on the actual decompressed stream via [`std::io::Read::take`].
//! - Each embedded `.gdtf` entry is capped at [`MAX_GDTF_ENTRY_BYTES`] (32 MiB) and
//!   all embedded `.gdtf` entries combined at [`MAX_TOTAL_EMBEDDED_BYTES`] (128 MiB).
//! - Layers, parsed elements, and container nesting depth are capped at [`MAX_LAYERS`],
//!   [`MAX_ELEMENTS`], and [`MAX_NESTING_DEPTH`].
//! - XML DTD processing is disabled (preventing entity-expansion attacks) and all
//!   floating-point values are verified to be finite.

mod address;
mod coords;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::{Cursor, Read, Write as _};

use glam::{Mat4, Vec3};
use gnom3d_core::dmx::DmxAddress;
use gnom3d_core::fixtures;
use gnom3d_core::{Command, Fixture, FixtureState, ObjectKind, Scene, SceneObject, Transform};
use gnom3d_i18n::tf;

/// Box (in the object's own frame) around everything drawn for `obj`.
fn local_bounds(scene: &Scene, obj: &SceneObject) -> Option<(Vec3, Vec3)> {
    let mut parts = Vec::new();
    gnom3d_core::geometry::parts_at(scene, obj, Mat4::IDENTITY, &mut parts);
    let corners = parts.iter().flat_map(|p| {
        (0..8).map(move |k| {
            p.matrix.transform_point3(Vec3::new((k & 1) as f32 - 0.5, ((k >> 1) & 1) as f32 - 0.5, ((k >> 2) & 1) as f32 - 0.5))
        })
    });
    corners.fold(None, |acc: Option<(Vec3, Vec3)>, c| Some(acc.map_or((c, c), |(lo, hi)| (lo.min(c), hi.max(c)))))
}
use roxmltree::{Document, Node};
use serde::Serialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::address::{encode_absolute, parse_mvr_address};
use crate::coords::{format_mvr_matrix, gnom3d_to_mvr_matrix, mvr_matrix_to_gnom3d, parse_mvr_matrix};

/// Maximum permitted decompressed size of `GeneralSceneDescription.xml` (16 MiB).
pub const MAX_XML_BYTES: usize = 16 * 1024 * 1024;

/// Maximum permitted decompressed size of a single embedded `.gdtf` entry (32 MiB).
pub const MAX_GDTF_ENTRY_BYTES: usize = 32 * 1024 * 1024;

/// Maximum permitted combined decompressed size of all embedded `.gdtf` entries (128 MiB).
pub const MAX_TOTAL_EMBEDDED_BYTES: usize = 128 * 1024 * 1024;

/// Maximum permitted number of ZIP entries in an `.mvr` archive.
pub const MAX_ZIP_ENTRIES: usize = 1024;

/// Maximum permitted number of `<Layer>` elements in a scene.
pub const MAX_LAYERS: usize = 256;

/// Maximum permitted total number of parsed scene elements (fixtures + trusses + scene objects).
pub const MAX_ELEMENTS: usize = 16_384;

/// Maximum permitted recursion depth for nested `<ChildList>` / `<GroupObject>` containers.
pub const MAX_NESTING_DEPTH: usize = 64;

/// Default truss length (metres) used by [`to_commands`] for imported MVR `<Truss>` nodes.
pub const DEFAULT_TRUSS_LENGTH_M: f32 = 4.0;
/// Embedded GDTF files whose gobo pictures are read; the rest get the generic gobos.
pub const MAX_GDTF_WITH_GOBO_IMAGES: usize = 32;

const DEFAULT_SCENE_OBJECT_COLOR: [f32; 3] = [0.22, 0.22, 0.25];
const MAX_ZIP_PREALLOC_BYTES: usize = 1024 * 1024;
const MVR_VER_MAJOR: u16 = 1;
const MVR_VER_MINOR: u16 = 6;
const ROOT_XML_NAME: &str = "GeneralSceneDescription.xml";

/// Parsed MVR scene description together with any embedded `.gdtf` files from the archive.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MvrScene {
    pub version_major: u16,
    pub version_minor: u16,
    pub fixtures: Vec<MvrFixture>,
    pub trusses: Vec<MvrTruss>,
    pub scene_objects: Vec<MvrSceneObject>,
    pub gdtf_files: Vec<EmbeddedGdtf>,
    /// Embedded `.glb` models referenced by `<Geometry3D fileName>` (only their bounds are used).
    pub models: Vec<EmbeddedGdtf>,
}

/// An embedded `.gdtf` archive found inside an `.mvr` ZIP container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmbeddedGdtf {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A `<Fixture>` parsed from MVR, with transform already converted to GNOM3D coordinates.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MvrFixture {
    pub uuid: String,
    pub name: String,
    pub fixture_id: Option<String>,
    pub gdtf_spec: String,
    pub gdtf_mode: String,
    pub address: Option<DmxAddress>,
    pub transform: Transform,
    /// Name of the `<Layer>` it was in.
    pub layer: String,
}

/// A `<Truss>` parsed from MVR, with transform already converted to GNOM3D coordinates.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MvrTruss {
    pub uuid: String,
    pub name: String,
    pub transform: Transform,
    /// First `<Geometries><Geometry3D fileName>`, if any.
    pub geometry: Option<String>,
    /// Name of the `<Layer>` it was in.
    pub layer: String,
}

/// A `<SceneObject>` parsed from MVR, with transform already converted to GNOM3D coordinates.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MvrSceneObject {
    pub uuid: String,
    pub name: String,
    pub transform: Transform,
    /// First `<Geometries><Geometry3D fileName>`, if any.
    pub geometry: Option<String>,
    /// Name of the `<Layer>` it was in.
    pub layer: String,
}

/// Exports a GNOM3D [`Scene`] to an `.mvr` ZIP archive containing `GeneralSceneDescription.xml`
/// (MVR 1.6, single `<Layer>`).
///
/// Built-in generic fixture types are referenced as `<type_id>.gdtf` without embedding
/// synthetic `.gdtf` archives. `ObjectKind::Camera` objects are not exported because MVR
/// has no equivalent scene-object type.
pub fn export_mvr(scene: &Scene, name: &str) -> Result<Vec<u8>, String> {
    // One <Layer> per GNOM3D layer, in order of first use; objects without one go to `name`.
    let default_layer = if name.trim().is_empty() { "Layer 1" } else { name };
    let layer_of = |o: &gnom3d_core::SceneObject| if o.layer.is_empty() { default_layer.to_owned() } else { o.layer.clone() };
    let mut layers: Vec<String> = Vec::new();
    for o in &scene.objects {
        let l = layer_of(o);
        if !layers.contains(&l) {
            layers.push(l);
        }
    }
    if layers.is_empty() {
        layers.push(default_layer.to_owned());
    }
    let identity = format_mvr_matrix(&Mat4::IDENTITY);

    let mut xml = String::with_capacity(4096);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(xml, "<GeneralSceneDescription verMajor=\"{MVR_VER_MAJOR}\" verMinor=\"{MVR_VER_MINOR}\">");
    xml.push_str("  <Scene>\n");
    xml.push_str("    <Layers>\n");

    let worlds = scene.world_transforms();
    // `(file name, GLB)` boxes carrying the real size of trusses and scene objects.
    let mut models: Vec<(String, Vec<u8>)> = Vec::new();
    // Same-sized objects share one file (millimetre names), keeping the archive small.
    let mut geometry = |_uuid: &str, bounds: Option<(Vec3, Vec3)>| match bounds {
        Some((min, max)) => {
            let mm = |v: Vec3| format!("{}_{}_{}", (v.x * 1000.0).round(), (v.y * 1000.0).round(), (v.z * 1000.0).round());
            let file = format!("gnom3d_box_{}__{}.glb", mm(min), mm(max)).replace('-', "m");
            if !models.iter().any(|(f, _)| *f == file) {
                models.push((file.clone(), gnom3d_core::model::box_glb(min, max)));
            }
            format!("            <Geometries><Geometry3D fileName=\"{file}\"/></Geometries>\n")
        }
        None => String::new(),
    };
    for layer_name in &layers {
        let layer_uuid = deterministic_uuid("gnom3d-mvr:layer", layer_name.as_bytes());
        let _ = writeln!(xml, "      <Layer name=\"{}\" uuid=\"{layer_uuid}\">", escape_xml_attr(layer_name));
        let _ = writeln!(xml, "        <Matrix>{identity}</Matrix>");
        xml.push_str("        <ChildList>\n");
        for (idx, obj) in scene.objects.iter().enumerate() {
            if layer_of(obj) != *layer_name {
                continue;
            }
            let world = worlds.get(&obj.id).copied().unwrap_or(obj.transform);
            match &obj.kind {
                ObjectKind::Fixture(fixture) => {
                    let uuid = object_uuid(obj.id.0, idx);
                    let mat = gnom3d_to_mvr_matrix(&world).map_err(|e| format!("fixture '{}': {e}", obj.name))?;
                    let mat_str = format_mvr_matrix(&mat);
                    let gdtf_spec = format!("{}.gdtf", fixture.type_id);
                    let gdtf_mode = resolve_mode_name(scene, fixture);
                    let fixture_id = if obj.id.0 != 0 { obj.id.0 } else { (idx + 1) as u64 };

                    let _ = writeln!(xml, "          <Fixture name=\"{}\" uuid=\"{uuid}\">", escape_xml_attr(&obj.name));
                    let _ = writeln!(xml, "            <Matrix>{mat_str}</Matrix>");
                    let _ = writeln!(xml, "            <GDTFSpec>{}</GDTFSpec>", escape_xml_text(&gdtf_spec));
                    let _ = writeln!(xml, "            <GDTFMode>{}</GDTFMode>", escape_xml_text(&gdtf_mode));
                    match fixture.patch {
                        Some(patch) => {
                            let abs = encode_absolute(patch).map_err(|e| format!("fixture '{}': {e}", obj.name))?;
                            xml.push_str("            <Addresses>\n");
                            let _ = writeln!(xml, "              <Address break=\"0\">{abs}</Address>");
                            xml.push_str("            </Addresses>\n");
                        }
                        None => {
                            xml.push_str("            <Addresses/>\n");
                        }
                    }
                    let _ = writeln!(xml, "            <FixtureID>{fixture_id}</FixtureID>");
                    xml.push_str("          </Fixture>\n");
                }
                ObjectKind::Truss { .. } | ObjectKind::TrussCorner => {
                    // A corner box goes out as a truss as long as it is wide (MVR has no junction pieces).
                    let box_ = match obj.kind {
                        // A curved or non-box truss goes out as the box around what is drawn.
                        ObjectKind::Truss { arc_radius, profile, .. } if arc_radius > 0.0 || profile != gnom3d_core::TrussProfile::Box => {
                            local_bounds(scene, obj)
                        }
                        ObjectKind::Truss { length, .. } => {
                            Some((Vec3::new(-length / 2.0, -0.145, -0.145), Vec3::new(length / 2.0, 0.145, 0.145)))
                        }
                        _ => {
                            let half = gnom3d_core::scene::TRUSS_CORNER_SIZE / 2.0;
                            Some((Vec3::splat(-half), Vec3::splat(half)))
                        }
                    };
                    let uuid = object_uuid(obj.id.0, idx);
                    let mat = gnom3d_to_mvr_matrix(&world).map_err(|e| format!("truss '{}': {e}", obj.name))?;
                    let mat_str = format_mvr_matrix(&mat);
                    let _ = writeln!(xml, "          <Truss name=\"{}\" uuid=\"{uuid}\">", escape_xml_attr(&obj.name));
                    let _ = writeln!(xml, "            <Matrix>{mat_str}</Matrix>");
                    xml.push_str(&geometry(&uuid, box_));
                    xml.push_str("          </Truss>\n");
                }
                ObjectKind::Stage { .. }
                | ObjectKind::Block { .. }
                | ObjectKind::Steps { .. }
                | ObjectKind::Model { .. }
                | ObjectKind::LedScreen { .. }
                | ObjectKind::Tower { .. }
                | ObjectKind::Hoist { .. }
                | ObjectKind::Stand { .. }
                | ObjectKind::Platform { .. }
                | ObjectKind::Ramp { .. }
                | ObjectKind::Railing { .. }
                | ObjectKind::Barrier { .. }
                | ObjectKind::Lectern
                | ObjectKind::Table { .. }
                | ObjectKind::Tent { .. }
                | ObjectKind::Drape { .. }
                | ObjectKind::LineArray { .. }
                | ObjectKind::Speaker { .. }
                | ObjectKind::Column { .. } => {
                    let uuid = object_uuid(obj.id.0, idx);
                    let mat = gnom3d_to_mvr_matrix(&world).map_err(|e| format!("scene object '{}': {e}", obj.name))?;
                    let mat_str = format_mvr_matrix(&mat);
                    let _ = writeln!(xml, "          <SceneObject name=\"{}\" uuid=\"{uuid}\">", escape_xml_attr(&obj.name));
                    let _ = writeln!(xml, "            <Matrix>{mat_str}</Matrix>");
                    let bounds = match &obj.kind {
                        ObjectKind::Stage { width, depth, height } => {
                            Some((Vec3::new(-width / 2.0, 0.0, -depth / 2.0), Vec3::new(width / 2.0, *height, depth / 2.0)))
                        }
                        ObjectKind::Block { size, .. } => Some((-*size / 2.0, *size / 2.0)),
                        ObjectKind::Steps { width, count, step_depth, step_height } => {
                            let n = *count as f32;
                            Some((Vec3::new(-width / 2.0, 0.0, -n * step_depth), Vec3::new(width / 2.0, n * step_height, 0.0)))
                        }
                        ObjectKind::LedScreen { width, height, .. } => {
                            Some((Vec3::new(-width / 2.0, -height / 2.0, -0.1), Vec3::new(width / 2.0, height / 2.0, 0.0)))
                        }
                        ObjectKind::Model { .. } => None,
                        _ => local_bounds(scene, obj),
                    };
                    xml.push_str(&geometry(&uuid, bounds));
                    xml.push_str("          </SceneObject>\n");
                }
                // MVR has no camera or audience objects, nor a place for splat captures.
                ObjectKind::Camera { .. }
                | ObjectKind::Audience { .. }
                | ObjectKind::HazeVolume { .. }
                | ObjectKind::HazeMachine { .. }
                | ObjectKind::Splat { .. } => {}
            }
        }
        xml.push_str("        </ChildList>\n");
        xml.push_str("      </Layer>\n");
    }
    xml.push_str("    </Layers>\n");
    xml.push_str("  </Scene>\n");
    xml.push_str("</GeneralSceneDescription>\n");

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file(ROOT_XML_NAME, options).map_err(|e| format!("failed to start {ROOT_XML_NAME} in MVR archive: {e}"))?;
        writer.write_all(xml.as_bytes()).map_err(|e| format!("failed to write {ROOT_XML_NAME} to MVR archive: {e}"))?;
        for (file, bytes) in &models {
            writer.start_file(file.as_str(), options).map_err(|e| format!("failed to start {file} in MVR archive: {e}"))?;
            writer.write_all(bytes).map_err(|e| format!("failed to write {file} to MVR archive: {e}"))?;
        }
        writer.finish().map_err(|e| format!("failed to finalize MVR zip archive: {e}"))?;
    }
    Ok(cursor.into_inner())
}

/// Imports an `.mvr` ZIP archive from memory, parsing `GeneralSceneDescription.xml`
/// and extracting embedded `.gdtf` files with strict untrusted-input limits.
pub fn import_mvr(bytes: &[u8]) -> Result<MvrScene, String> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| format!("failed to open MVR zip archive: {e}"))?;

    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!("MVR archive has {} entries, exceeding maximum of {MAX_ZIP_ENTRIES}", archive.len()));
    }

    let mut xml_bytes: Option<Vec<u8>> = None;
    let mut gdtf_files: Vec<EmbeddedGdtf> = Vec::new();
    let mut models: Vec<EmbeddedGdtf> = Vec::new();
    let mut seen_gdtf_names: HashSet<String> = HashSet::new();
    let mut total_embedded_bytes: usize = 0;
    let mut total_model_bytes: usize = 0;

    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| format!("failed to read MVR zip entry #{i}: {e}"))?;
        let entry_name = validate_zip_entry(&entry)?;
        if entry.is_dir() {
            continue;
        }

        if entry_name == ROOT_XML_NAME {
            if xml_bytes.is_some() {
                return Err(format!("duplicate {ROOT_XML_NAME} entry in MVR archive"));
            }
            let data = read_bounded(entry, MAX_XML_BYTES, ROOT_XML_NAME)?;
            xml_bytes = Some(data);
        } else if entry_name.to_ascii_lowercase().ends_with(".gdtf") {
            if !seen_gdtf_names.insert(entry_name.clone()) {
                return Err(format!("duplicate embedded GDTF entry `{entry_name}` in MVR archive"));
            }
            let remaining = MAX_TOTAL_EMBEDDED_BYTES.saturating_sub(total_embedded_bytes);
            let cap = MAX_GDTF_ENTRY_BYTES.min(remaining);
            let data = read_bounded(entry, cap, &entry_name)?;
            total_embedded_bytes =
                total_embedded_bytes.checked_add(data.len()).ok_or_else(|| "embedded GDTF total size overflow".to_string())?;
            gdtf_files.push(EmbeddedGdtf { name: entry_name, bytes: data });
        } else if entry_name.to_ascii_lowercase().ends_with(".glb") {
            // Models only give sizes: one too big is skipped (the object keeps its default size)
            // instead of failing the import, and they have their own budget, apart from GDTF.
            let remaining = MAX_TOTAL_EMBEDDED_BYTES.saturating_sub(total_model_bytes);
            if let Ok(data) = read_bounded(entry, MAX_GDTF_ENTRY_BYTES.min(remaining), &entry_name) {
                total_model_bytes += data.len();
                models.push(EmbeddedGdtf { name: entry_name, bytes: data });
            }
        }
    }

    let xml_buf = xml_bytes.ok_or_else(|| format!("missing {ROOT_XML_NAME} at root of MVR archive"))?;
    let xml = std::str::from_utf8(&xml_buf).map_err(|e| format!("{ROOT_XML_NAME} is not valid UTF-8: {e}"))?;

    let mut scene = parse_general_scene_description(xml)?;
    scene.gdtf_files = gdtf_files;
    scene.models = models;
    Ok(scene)
}

/// Parses the XML text of an MVR `GeneralSceneDescription.xml` document.
pub fn parse_general_scene_description(xml: &str) -> Result<MvrScene, String> {
    if xml.len() > MAX_XML_BYTES {
        return Err(format!("{ROOT_XML_NAME} exceeds maximum allowed size of {MAX_XML_BYTES} bytes"));
    }

    let doc = Document::parse(xml).map_err(|e| format!("malformed MVR XML: {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("GeneralSceneDescription") {
        return Err(format!("expected root <GeneralSceneDescription> element, found <{}>", root.tag_name().name()));
    }

    let version_major = parse_required_u16_attr(root, "verMajor")?;
    let version_minor = parse_required_u16_attr(root, "verMinor")?;

    let scene_node = find_child(root, "Scene").ok_or_else(|| "missing <Scene> element under <GeneralSceneDescription>".to_string())?;

    let mut out = MvrScene {
        version_major,
        version_minor,
        fixtures: Vec::new(),
        trusses: Vec::new(),
        scene_objects: Vec::new(),
        gdtf_files: Vec::new(),
        models: Vec::new(),
    };

    let Some(layers_node) = find_child(scene_node, "Layers") else {
        return Ok(out);
    };

    let mut layer_count = 0usize;
    let mut element_count = 0usize;

    for layer_node in layers_node.children().filter(|n| n.is_element() && n.has_tag_name("Layer")) {
        layer_count += 1;
        if layer_count > MAX_LAYERS {
            return Err(format!("MVR scene exceeds maximum of {MAX_LAYERS} layers"));
        }
        let layer_matrix = parse_child_matrix(layer_node)?;
        let (f0, t0, s0) = (out.fixtures.len(), out.trusses.len(), out.scene_objects.len());
        if let Some(child_list) = find_child(layer_node, "ChildList") {
            parse_child_list(child_list, layer_matrix, 0, &mut element_count, &mut out)?;
        }
        // Everything parsed under this layer belongs to it.
        let name: String =
            attr_str(layer_node, "name").trim().chars().filter(|c| !c.is_control()).take(gnom3d_core::command::MAX_LAYER_NAME).collect();
        out.fixtures[f0..].iter_mut().for_each(|x| x.layer = name.clone());
        out.trusses[t0..].iter_mut().for_each(|x| x.layer = name.clone());
        out.scene_objects[s0..].iter_mut().for_each(|x| x.layer = name.clone());
    }

    Ok(out)
}

/// Reads an `.mvr` and returns the commands that add it to a show: first the fixture types of its
/// embedded `.gdtf` files, then the objects. A `GDTFSpec` that is neither embedded nor a type
/// GNOM3D knows (`<type id>.gdtf`, as `export_mvr` writes) is skipped with a warning.
pub fn import_commands(bytes: &[u8]) -> Result<(Vec<Command>, Vec<String>), String> {
    let mvr = import_mvr(bytes)?;
    let mut commands = Vec::new();
    let mut warnings = Vec::new();
    let mut embedded = std::collections::BTreeMap::new();
    for (i, g) in mvr.gdtf_files.iter().enumerate() {
        // Gobo pictures only for the first types: decoding is the slow part of a hostile file.
        let images = i < MAX_GDTF_WITH_GOBO_IMAGES;
        if i == MAX_GDTF_WITH_GOBO_IMAGES {
            warnings.push(tf!("More than {n} GDTF: the rest use the generic gobos", n = MAX_GDTF_WITH_GOBO_IMAGES));
        }
        match gnom3d_gdtf::import_command_with(&g.bytes, images) {
            Ok((cmd, id, w)) => {
                // Registered now so `to_commands` can resolve modes; the command embeds it in the show.
                if let Command::SetFixtureType { fixture_type: Some(t), .. } = &cmd {
                    gnom3d_core::fixtures::register((**t).clone())?;
                }
                warnings.extend(w.into_iter().map(|w| format!("{}: {w}", g.name)));
                embedded.insert(g.name.clone(), id);
                commands.push(cmd);
            }
            Err(e) => warnings.push(tf!("{name}: invalid GDTF: {e}", name = g.name, e = e)),
        }
    }
    let type_for = |spec: &str| {
        embedded.get(spec).cloned().or_else(|| {
            let id = spec.strip_suffix(".gdtf").unwrap_or(spec);
            gnom3d_core::fixtures::find(id).map(|t| t.id.clone())
        })
    };
    let (objects, w) = to_commands(&mvr, type_for);
    commands.extend(objects);
    warnings.extend(w);
    Ok((commands, warnings))
}

/// Converts an [`MvrScene`] into [`Command::Insert`] commands for a GNOM3D `Document`.
///
/// `type_for` maps an MVR `GDTFSpec` string (e.g. `"generic.spot.gdtf"`) to a GNOM3D
/// fixture `type_id` (e.g. `Some("generic.spot".into())`). Fixtures whose `GDTFSpec`
/// returns `None` are skipped with a warning. DMX patch addresses are set inline on
/// [`Fixture::patch`].
pub fn to_commands(mvr: &MvrScene, type_for: impl Fn(&str) -> Option<String>) -> (Vec<Command>, Vec<String>) {
    let mut commands = Vec::new();
    let mut warnings = Vec::new();
    // Bounds of a referenced embedded GLB; `.3ds` and missing files fall back to the defaults.
    // shortcut: bounds are read in GNOM3D's local axes (Y up), as GNOM3D writes them; a third-party
    // model authored Z-up would swap a block's height and depth (truss length on X is unaffected).
    // Each model is parsed once, however many objects use it.
    let model_bounds: Vec<(&str, Option<(Vec3, Vec3)>)> = mvr
        .models
        .iter()
        .map(|m| {
            let b = gnom3d_core::model::load_glb(&m.bytes).ok().map(|mesh| (mesh.min, mesh.max)).filter(|(min, max)| {
                let size = *max - *min;
                size.is_finite() && size.min_element() >= 0.0 && size.max_element() > 0.01 && size.max_element() < 10_000.0
            });
            (m.name.as_str(), b)
        })
        .collect();
    let bounds = |file: &Option<String>| {
        let file = file.as_deref()?;
        model_bounds.iter().find(|(name, _)| *name == file || name.rsplit('/').next() == Some(file)).and_then(|(_, b)| *b)
    };

    for (idx, obj) in mvr.scene_objects.iter().enumerate() {
        let name = fallback_name(&obj.name, "SceneObject", idx);
        if !obj.transform.is_finite() {
            warnings.push(format!("skipped scene object '{name}': non-finite transform"));
            continue;
        }
        // A block is centred on its origin: move it to the centre of the model's bounds.
        let (transform, size) = match bounds(&obj.geometry) {
            Some((min, max)) => {
                let mut t = obj.transform;
                t.position += t.rotation() * ((min + max) / 2.0);
                (t, max - min)
            }
            None => (obj.transform, Vec3::ONE),
        };
        commands.push(Command::Insert {
            object: in_layer(SceneObject::new(name, transform, ObjectKind::Block { size, color: DEFAULT_SCENE_OBJECT_COLOR }), &obj.layer),
            index: None,
        });
    }

    for (idx, truss) in mvr.trusses.iter().enumerate() {
        let name = fallback_name(&truss.name, "Truss", idx);
        if !truss.transform.is_finite() {
            warnings.push(format!("skipped truss '{name}': non-finite transform"));
            continue;
        }
        // A truss runs along local X, centred on its origin: its model's X extent is its length,
        // and a model drawn from one end (or off-axis) moves the truss to the model's centre.
        let (transform, length) = match bounds(&truss.geometry).filter(|(min, max)| max.x - min.x > 0.01) {
            Some((min, max)) => {
                let mut t = truss.transform;
                t.position += t.rotation() * ((min + max) / 2.0);
                (t, max.x - min.x)
            }
            None => (truss.transform, DEFAULT_TRUSS_LENGTH_M),
        };
        commands.push(Command::Insert {
            object: in_layer(SceneObject::new(name, transform, ObjectKind::truss(length)), &truss.layer),
            index: None,
        });
    }

    for (idx, fix) in mvr.fixtures.iter().enumerate() {
        let name = fallback_name(&fix.name, "Fixture", idx);
        if !fix.transform.is_finite() {
            warnings.push(format!("skipped fixture '{name}': non-finite transform"));
            continue;
        }
        let Some(type_id) = type_for(&fix.gdtf_spec) else {
            warnings.push(format!("skipped fixture '{name}': unknown GDTF spec '{}'", fix.gdtf_spec));
            continue;
        };

        let mode = match fixtures::find(&type_id) {
            Some(ft) => {
                if let Some(pos) = ft
                    .modes
                    .iter()
                    .position(|m| m.name == fix.gdtf_mode)
                    .or_else(|| ft.modes.iter().position(|m| m.name.eq_ignore_ascii_case(&fix.gdtf_mode)))
                {
                    pos
                } else {
                    if !fix.gdtf_mode.trim().is_empty() {
                        warnings.push(format!("fixture '{name}': mode '{}' not found on '{type_id}', using mode 0", fix.gdtf_mode));
                    }
                    0
                }
            }
            None => 0,
        };

        let patch = match fix.address {
            Some(addr) => match addr.validate() {
                Ok(()) => Some(addr),
                Err(e) => {
                    warnings.push(format!("fixture '{name}': ignoring invalid DMX address {addr}: {e}"));
                    None
                }
            },
            None => None,
        };

        commands.push(Command::Insert {
            object: in_layer(
                SceneObject::new(
                    name,
                    fix.transform,
                    ObjectKind::Fixture(Fixture { type_id, mode, patch, state: FixtureState::default() }),
                ),
                &fix.layer,
            ),
            index: None,
        });
    }

    (commands, warnings)
}

fn in_layer(mut o: SceneObject, layer: &str) -> SceneObject {
    o.layer = layer.to_owned();
    o
}

fn parse_child_list(
    child_list: Node<'_, '_>,
    parent_matrix: Mat4,
    depth: usize,
    element_count: &mut usize,
    out: &mut MvrScene,
) -> Result<(), String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!("MVR scene exceeds maximum nesting depth of {MAX_NESTING_DEPTH}"));
    }

    for node in child_list.children().filter(Node::is_element) {
        let tag = node.tag_name().name();
        match tag {
            "Fixture" => {
                bump_element_count(element_count)?;
                let local = parse_child_matrix(node)?;
                let world = compose_matrix(parent_matrix, local)?;
                let transform = mvr_matrix_to_gnom3d(world)?;

                let uuid = attr_str(node, "uuid").to_string();
                let name = attr_str(node, "name").to_string();
                let gdtf_spec = child_text(node, "GDTFSpec").unwrap_or_default();
                let gdtf_mode = child_text(node, "GDTFMode").unwrap_or_default();
                let fixture_id = child_text(node, "FixtureID").filter(|s| !s.is_empty());
                let address = parse_fixture_address(node)?;

                out.fixtures.push(MvrFixture { uuid, name, fixture_id, gdtf_spec, gdtf_mode, address, transform, layer: String::new() });

                if let Some(nested) = find_child(node, "ChildList") {
                    parse_child_list(nested, world, depth + 1, element_count, out)?;
                }
            }
            "Truss" => {
                bump_element_count(element_count)?;
                let local = parse_child_matrix(node)?;
                let world = compose_matrix(parent_matrix, local)?;
                let transform = mvr_matrix_to_gnom3d(world)?;

                let uuid = attr_str(node, "uuid").to_string();
                let name = attr_str(node, "name").to_string();
                out.trusses.push(MvrTruss { uuid, name, transform, geometry: geometry_file(node), layer: String::new() });

                if let Some(nested) = find_child(node, "ChildList") {
                    parse_child_list(nested, world, depth + 1, element_count, out)?;
                }
            }
            "SceneObject" => {
                bump_element_count(element_count)?;
                let local = parse_child_matrix(node)?;
                let world = compose_matrix(parent_matrix, local)?;
                let transform = mvr_matrix_to_gnom3d(world)?;

                let uuid = attr_str(node, "uuid").to_string();
                let name = attr_str(node, "name").to_string();
                out.scene_objects.push(MvrSceneObject { uuid, name, transform, geometry: geometry_file(node), layer: String::new() });

                if let Some(nested) = find_child(node, "ChildList") {
                    parse_child_list(nested, world, depth + 1, element_count, out)?;
                }
            }
            "GroupObject" | "Support" | "FocusPoint" | "VideoScreen" | "Projector" => {
                let local = parse_child_matrix(node)?;
                let world = compose_matrix(parent_matrix, local)?;
                if let Some(nested) = find_child(node, "ChildList") {
                    parse_child_list(nested, world, depth + 1, element_count, out)?;
                }
            }
            _ => {}
        }
    }

    Ok(())
}

fn bump_element_count(count: &mut usize) -> Result<(), String> {
    *count += 1;
    if *count > MAX_ELEMENTS {
        return Err(format!("MVR scene exceeds maximum of {MAX_ELEMENTS} elements"));
    }
    Ok(())
}

fn compose_matrix(parent: Mat4, local: Mat4) -> Result<Mat4, String> {
    let composed = parent * local;
    if !composed.is_finite() {
        return Err("composed MVR transformation matrix overflowed to non-finite values".to_string());
    }
    Ok(composed)
}

fn parse_child_matrix(node: Node<'_, '_>) -> Result<Mat4, String> {
    match find_child(node, "Matrix") {
        Some(mat_node) => parse_mvr_matrix(mat_node.text().unwrap_or("")),
        None => Ok(Mat4::IDENTITY),
    }
}

fn parse_fixture_address(fixture_node: Node<'_, '_>) -> Result<Option<DmxAddress>, String> {
    let Some(addresses_node) = find_child(fixture_node, "Addresses") else {
        return Ok(None);
    };

    let mut addr_nodes = addresses_node.children().filter(|n| n.is_element() && n.has_tag_name("Address"));
    let first = match addr_nodes.next() {
        Some(n) => n,
        None => return Ok(None),
    };

    // Prefer break="0" (MVR default primary break) if present; otherwise take the first <Address>.
    let mut chosen = first;
    if !is_break_zero(first) {
        for cand in addr_nodes {
            if is_break_zero(cand) {
                chosen = cand;
                break;
            }
        }
    }

    parse_mvr_address(chosen.text().unwrap_or(""))
}

fn is_break_zero(addr_node: Node<'_, '_>) -> bool {
    match addr_node.attribute("break") {
        None => true,
        Some(b) => b.trim() == "0",
    }
}

fn validate_zip_entry<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> Result<String, String> {
    let name = entry.name().map_err(|e| format!("invalid MVR archive entry name: {e}"))?;
    if entry.is_symlink() {
        return Err(format!("MVR archive entry `{name}` must not be a symlink"));
    }
    if name.is_empty()
        || name.contains('\0')
        || name.contains('\\')
        || name.contains(':')
        || name.starts_with('/')
        || name.split('/').any(|seg| seg == "..")
        || entry.enclosed_name().is_none()
    {
        return Err(format!("unsafe path in MVR archive: `{name}`"));
    }
    Ok(name.into_owned())
}

fn read_bounded<R: Read>(entry: zip::read::ZipFile<'_, R>, max_bytes: usize, label: &str) -> Result<Vec<u8>, String> {
    if entry.size() > max_bytes as u64 {
        return Err(format!("MVR entry `{label}` exceeds maximum allowed size of {max_bytes} bytes"));
    }
    let prealloc = (entry.size() as usize).min(MAX_ZIP_PREALLOC_BYTES);
    let mut buf = Vec::with_capacity(prealloc);
    entry
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to decompress MVR entry `{label}`: {e}"))?;
    if buf.len() > max_bytes {
        return Err(format!("MVR entry `{label}` decompressed size exceeds maximum of {max_bytes} bytes"));
    }
    Ok(buf)
}

fn resolve_mode_name(scene: &Scene, fixture: &Fixture) -> String {
    scene
        .fixture_types
        .iter()
        .find(|t| t.id == fixture.type_id)
        .or_else(|| fixtures::find(&fixture.type_id))
        .and_then(|t| t.mode(fixture.mode))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| format!("Mode {}", fixture.mode))
}

fn fallback_name(raw: &str, prefix: &str, idx: usize) -> String {
    if raw.trim().is_empty() { format!("{prefix} {}", idx + 1) } else { raw.to_string() }
}

fn geometry_file(node: Node<'_, '_>) -> Option<String> {
    let g = find_child(node, "Geometries")?.children().find(|n| n.is_element() && n.has_tag_name("Geometry3D"))?;
    g.attribute("fileName").filter(|f| !f.is_empty()).map(str::to_string)
}

fn find_child<'a, 'input>(parent: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    parent.children().find(|n| n.is_element() && n.has_tag_name(tag))
}

fn attr_str<'a>(node: Node<'a, '_>, name: &str) -> &'a str {
    node.attribute(name).unwrap_or("")
}

fn child_text(parent: Node<'_, '_>, tag: &str) -> Option<String> {
    find_child(parent, tag).map(|n| n.text().unwrap_or("").trim().to_string())
}

fn parse_required_u16_attr(node: Node<'_, '_>, attr: &str) -> Result<u16, String> {
    let raw = node.attribute(attr).ok_or_else(|| format!("missing required attribute `{attr}` on <{}>", node.tag_name().name()))?;
    raw.trim().parse::<u16>().map_err(|_| format!("invalid integer for attribute `{attr}`: `{raw}`"))
}

fn object_uuid(object_id: u64, fallback_index: usize) -> String {
    if object_id != 0 {
        deterministic_uuid("gnom3d-mvr:object", &object_id.to_be_bytes())
    } else {
        let mut key = [0u8; 16];
        key[8..16].copy_from_slice(&(fallback_index as u64).to_be_bytes());
        deterministic_uuid("gnom3d-mvr:unassigned", &key)
    }
}

/// Generates a deterministic RFC 4122 version-4-shaped UUID from a domain and key
/// using 128-bit FNV-1a followed by SplitMix64 finalisation (zero external crates).
fn deterministic_uuid(domain: &str, key: &[u8]) -> String {
    const FNV_OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const FNV_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    let mut hash = FNV_OFFSET_BASIS;
    for &b in domain.as_bytes().iter().chain(b":").chain(key) {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }

    let hi = splitmix64((hash >> 64) as u64 ^ 0x9e37_79b9_7f4a_7c15);
    let lo = splitmix64((hash as u64).wrapping_add(hi));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_be_bytes());
    bytes[8..].copy_from_slice(&lo.to_be_bytes());

    // RFC 4122 version 4 (0100xxxx) and variant 1 (10xxxxxx).
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn splitmix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if is_valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_valid_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

#[cfg(test)]
mod tests {
    use gnom3d_core::{Document, templates};

    use super::*;

    fn zip_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn is_v4_uuid(s: &str) -> bool {
        let bytes = s.as_bytes();
        if bytes.len() != 36 {
            return false;
        }
        for &dash in &[8, 13, 18, 23] {
            if bytes[dash] != b'-' {
                return false;
            }
        }
        let hex_ok = bytes.iter().enumerate().all(|(i, &b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit());
        hex_ok && bytes[14] == b'4' && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
    }

    #[test]
    fn layers_survive_the_round_trip() {
        let mut scene = gnom3d_core::templates::concert(2);
        for (i, o) in scene.objects.iter_mut().enumerate() {
            o.layer = if i % 2 == 0 { "Rig".into() } else { String::new() };
        }
        let bytes = export_mvr(&scene, "Show").unwrap();
        let mvr = import_mvr(&bytes).unwrap();
        let mut names: Vec<&str> =
            mvr.trusses.iter().map(|t| t.layer.as_str()).chain(mvr.fixtures.iter().map(|f| f.layer.as_str())).collect();
        names.sort();
        names.dedup();
        assert_eq!(names, ["Rig", "Show"], "objects without a layer go to the show's layer");
        let (cmds, _) = to_commands(&mvr, |s| Some(s.strip_suffix(".gdtf").unwrap_or(s).to_owned()));
        assert!(cmds.iter().any(|c| matches!(c, Command::Insert { object, .. } if object.layer == "Rig")));
    }

    #[test]
    fn truss_models_drawn_from_one_end_are_centred() {
        let glb = |name: &str, min: Vec3, max: Vec3| EmbeddedGdtf { name: name.into(), bytes: gnom3d_core::model::box_glb(min, max) };
        let truss = |geometry: Option<&str>| MvrTruss {
            uuid: String::new(),
            name: "T".into(),
            transform: Transform { position: Vec3::new(1.0, 6.0, 0.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) },
            geometry: geometry.map(String::from),
            layer: String::new(),
        };
        let mvr = MvrScene {
            version_major: 1,
            version_minor: 6,
            fixtures: vec![],
            trusses: vec![truss(Some("end.glb")), truss(Some("flat.glb"))],
            scene_objects: vec![],
            gdtf_files: vec![],
            models: vec![
                glb("end.glb", Vec3::new(0.0, -0.15, -0.15), Vec3::new(6.0, 0.15, 0.15)),
                glb("flat.glb", Vec3::ZERO, Vec3::new(0.0, 0.3, 0.3)),
            ],
        };
        let (cmds, _) = to_commands(&mvr, |_| None);
        let placed: Vec<(Vec3, f32)> = cmds
            .iter()
            .map(|c| match c {
                Command::Insert { object: SceneObject { transform, kind: ObjectKind::Truss { length, .. }, .. }, .. } => {
                    (transform.position, *length)
                }
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        // Turned 90° about Y, the truss's local +X points along world -Z: the 6 m model's centre is 3 m that way.
        assert!(placed[0].0.abs_diff_eq(Vec3::new(1.0, 6.0, -3.0), 1e-4) && placed[0].1 == 6.0, "{placed:?}");
        assert_eq!(placed[1], (Vec3::new(1.0, 6.0, 0.0), DEFAULT_TRUSS_LENGTH_M), "a model with no X extent keeps the default");
    }

    #[test]
    fn truss_and_scene_object_sizes_survive_the_round_trip() {
        let mut scene = Scene::default();
        let mut add = |name: &str, t: Transform, kind: ObjectKind| {
            let mut o = SceneObject::new(name, t, kind);
            o.id = scene.alloc_id();
            scene.objects.push(o);
        };
        let turned = Transform { position: Vec3::new(1.0, 6.0, -2.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) };
        add("Long truss", turned, ObjectKind::truss(10.0));
        add("Deck", Transform::at(Vec3::new(0.0, 0.0, -1.0)), ObjectKind::Stage { width: 8.0, depth: 6.0, height: 1.2 });
        add("Riser", Transform::at(Vec3::new(3.0, 0.5, 0.0)), ObjectKind::Block { size: Vec3::new(2.0, 1.0, 1.5), color: [0.5; 3] });
        add("Short truss", Transform::at(Vec3::new(0.0, 4.0, 0.0)), ObjectKind::truss(3.0));
        add("Same size", Transform::at(Vec3::new(0.0, 5.0, 0.0)), ObjectKind::truss(3.0));

        let bytes = export_mvr(&scene, "Sizes").unwrap();
        let parsed = import_mvr(&bytes).unwrap();
        assert_eq!(parsed.models.len(), 4, "same-sized objects share one model file");
        let (commands, warnings) = import_commands(&bytes).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let objects: Vec<SceneObject> =
            commands.into_iter().filter_map(|c| if let Command::Insert { object, .. } = c { Some(object) } else { None }).collect();
        let get = |n: &str| objects.iter().find(|o| o.name == n).unwrap();
        assert!(matches!(get("Long truss").kind, ObjectKind::Truss { length, .. } if (length - 10.0).abs() < 1e-3));
        assert!(matches!(get("Short truss").kind, ObjectKind::Truss { length, .. } if (length - 3.0).abs() < 1e-3));
        assert!((get("Long truss").transform.position - turned.position).length() < 1e-3);
        // The deck comes back as a block of its size, centred half its height above the floor.
        let deck = get("Deck");
        assert!(
            matches!(deck.kind, ObjectKind::Block { size, .. } if (size - Vec3::new(8.0, 1.2, 6.0)).length() < 1e-3),
            "{:?}",
            deck.kind
        );
        assert!((deck.transform.position - Vec3::new(0.0, 0.6, -1.0)).length() < 1e-3, "{:?}", deck.transform);
        let riser = get("Riser");
        assert!(matches!(riser.kind, ObjectKind::Block { size, .. } if (size - Vec3::new(2.0, 1.0, 1.5)).length() < 1e-3));
        assert!((riser.transform.position - Vec3::new(3.0, 0.5, 0.0)).length() < 1e-3);
    }

    #[test]
    fn arena_template_roundtrips_within_1mm_with_addresses_and_names() {
        let arena = templates::arena();
        let bytes = export_mvr(&arena, "Arena Show").unwrap();

        // Deterministic output: exporting twice yields identical archives.
        let bytes2 = export_mvr(&arena, "Arena Show").unwrap();
        assert_eq!(bytes, bytes2);

        let imported = import_mvr(&bytes).unwrap();
        assert_eq!(imported.version_major, 1);
        assert_eq!(imported.version_minor, 6);
        assert!(imported.gdtf_files.is_empty(), "generic built-in fixtures must not embed synthetic GDTF files");

        let expected_fixtures: Vec<_> = arena.fixtures().collect();
        let expected_trusses: Vec<_> = arena.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Truss { .. })).collect();
        let expected_scene_objs: Vec<_> = arena
            .objects
            .iter()
            .filter(|o| {
                !matches!(
                    o.kind,
                    ObjectKind::Fixture(_)
                        | ObjectKind::Truss { .. }
                        | ObjectKind::TrussCorner
                        | ObjectKind::Camera { .. }
                        | ObjectKind::Audience { .. }
                        | ObjectKind::HazeVolume { .. }
                        | ObjectKind::HazeMachine { .. }
                )
            })
            .collect();

        assert_eq!(imported.fixtures.len(), expected_fixtures.len());
        assert_eq!(imported.trusses.len(), expected_trusses.len());
        assert_eq!(imported.scene_objects.len(), expected_scene_objs.len());

        let orig_worlds = arena.world_transforms();
        let mut uuids = HashSet::new();
        for ((orig_obj, orig_fix), got) in expected_fixtures.iter().zip(&imported.fixtures) {
            assert!(is_v4_uuid(&got.uuid), "invalid UUID {}", got.uuid);
            assert!(uuids.insert(got.uuid.clone()), "duplicate UUID {}", got.uuid);
            assert_eq!(got.name, orig_obj.name);
            assert_eq!(got.gdtf_spec, format!("{}.gdtf", orig_fix.type_id));
            assert_eq!(got.address, orig_fix.patch);
            assert_eq!(got.fixture_id.as_deref(), Some(orig_obj.id.to_string().as_str()));

            let orig_w = orig_worlds[&orig_obj.id];
            let pos_err_m = (got.transform.position - orig_w.position).length();
            assert!(pos_err_m < 0.001, "fixture '{}': position error {pos_err_m} m >= 1 mm", orig_obj.name);
            let rot_dot = got.transform.rotation().dot(orig_w.rotation()).abs();
            assert!(rot_dot > 0.9999, "fixture '{}': rotation mismatch (dot={rot_dot})", orig_obj.name);
        }

        for (orig_obj, got) in expected_trusses.iter().zip(&imported.trusses) {
            assert!(is_v4_uuid(&got.uuid));
            assert!(uuids.insert(got.uuid.clone()));
            assert_eq!(got.name, orig_obj.name);
            let orig_w = orig_worlds[&orig_obj.id];
            assert!((got.transform.position - orig_w.position).length() < 0.001);
            assert!(got.transform.rotation().dot(orig_w.rotation()).abs() > 0.9999);
        }

        for (orig_obj, got) in expected_scene_objs.iter().zip(&imported.scene_objects) {
            assert!(is_v4_uuid(&got.uuid));
            assert!(uuids.insert(got.uuid.clone()));
            assert_eq!(got.name, orig_obj.name);
            let orig_w = orig_worlds[&orig_obj.id];
            assert!((got.transform.position - orig_w.position).length() < 0.001);
            assert!(got.transform.rotation().dot(orig_w.rotation()).abs() > 0.9999);
        }

        // Apply to_commands to a fresh Document and confirm every fixture & object inserts cleanly.
        let (cmds, warnings) = to_commands(&imported, |spec| spec.strip_suffix(".gdtf").map(str::to_string));
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let mut doc = Document::default();
        doc.execute(Command::Batch { commands: cmds }).unwrap();
        assert_eq!(doc.scene.fixtures().count(), expected_fixtures.len());
        for ((orig_obj, orig_fix), (new_obj, new_fix)) in expected_fixtures.iter().zip(doc.scene.fixtures()) {
            assert_eq!(new_obj.name, orig_obj.name);
            assert_eq!(new_fix.type_id, orig_fix.type_id);
            assert_eq!(new_fix.mode, orig_fix.mode);
            assert_eq!(new_fix.patch, orig_fix.patch);
            assert!((new_obj.transform.position - orig_worlds[&orig_obj.id].position).length() < 0.001);
        }
    }

    #[test]
    fn parses_handwritten_spec_minimal_xml_hierarchy_and_embedded_gdtf() {
        // Based on DIN SPEC 15801 (MVR 1.6) GeneralSceneDescription structure:
        // layer elevation matrix, GroupObject relative transform, absolute and dotted DMX addresses,
        // Truss, SceneObject, and an embedded .gdtf archive entry.
        const MINIMAL_MVR_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<GeneralSceneDescription verMajor="1" verMinor="6">
  <Scene>
    <Layers>
      <Layer name="Rig 1" uuid="11111111-1111-4111-8111-111111111111">
        <Matrix>{1,0,0}{0,1,0}{0,0,1}{0,0,5000}</Matrix>
        <ChildList>
          <Truss name="Main Truss" uuid="22222222-2222-4222-8222-222222222222">
            <Matrix>{1,0,0}{0,1,0}{0,0,1}{0,2000,1000}</Matrix>
          </Truss>
          <GroupObject name="FOH Cluster" uuid="33333333-3333-4333-8333-333333333333">
            <Matrix>{1,0,0}{0,1,0}{0,0,1}{1000,-3000,0}</Matrix>
            <ChildList>
              <Fixture name="Spot 1" uuid="44444444-4444-4444-8444-444444444444">
                <Matrix>{1,0,0}{0,1,0}{0,0,1}{500,0,250}</Matrix>
                <GDTFSpec>Acme@Spot500.gdtf</GDTFSpec>
                <GDTFMode>Standard 11ch</GDTFMode>
                <Addresses>
                  <Address break="0">513</Address>
                </Addresses>
                <FixtureID>101</FixtureID>
              </Fixture>
              <Fixture name="Wash 2" uuid="55555555-5555-4555-8555-555555555555">
                <Matrix>{1,0,0}{0,1,0}{0,0,1}{-500,0,250}</Matrix>
                <GDTFSpec>Unknown@Wash.gdtf</GDTFSpec>
                <GDTFMode>Extended</GDTFMode>
                <Addresses>
                  <Address break="0">3.042</Address>
                </Addresses>
                <FixtureID>102</FixtureID>
              </Fixture>
            </ChildList>
          </GroupObject>
          <SceneObject name="Deck" uuid="66666666-6666-4666-8666-666666666666">
            <Matrix>{1,0,0}{0,1,0}{0,0,1}{0,0,-5000}</Matrix>
          </SceneObject>
        </ChildList>
      </Layer>
    </Layers>
  </Scene>
</GeneralSceneDescription>"#;

        let fake_gdtf = b"PK\x03\x04synthetic-gdtf-bytes";
        let archive = zip_entries(&[(ROOT_XML_NAME, MINIMAL_MVR_XML.as_bytes()), ("Acme@Spot500.gdtf", fake_gdtf)]);

        let mvr = import_mvr(&archive).unwrap();
        assert_eq!(mvr.version_major, 1);
        assert_eq!(mvr.version_minor, 6);
        assert_eq!(mvr.trusses.len(), 1);
        assert_eq!(mvr.scene_objects.len(), 1);
        assert_eq!(mvr.fixtures.len(), 2);
        assert_eq!(mvr.gdtf_files.len(), 1);
        assert_eq!(mvr.gdtf_files[0].name, "Acme@Spot500.gdtf");
        assert_eq!(mvr.gdtf_files[0].bytes, fake_gdtf);

        // Truss: MVR world (0, 2000, 6000) mm -> GNOM3D (0, 6.0, -2.0) m
        assert_eq!(mvr.trusses[0].name, "Main Truss");
        assert!((mvr.trusses[0].transform.position - Vec3::new(0.0, 6.0, -2.0)).length() < 1e-4);

        // SceneObject "Deck": Layer +5000 mm + local -5000 mm = (0, 0, 0)
        assert_eq!(mvr.scene_objects[0].name, "Deck");
        assert!(mvr.scene_objects[0].transform.position.length() < 1e-4);

        // Spot 1: Layer (0,0,5000) + Group (1000,-3000,0) + Local (500,0,250) = (1500,-3000,5250) mm
        // -> GNOM3D (1.5, 5.25, 3.0) m; absolute 513 -> Universe 2, Address 1.
        let spot = &mvr.fixtures[0];
        assert_eq!(spot.name, "Spot 1");
        assert_eq!(spot.fixture_id.as_deref(), Some("101"));
        assert_eq!(spot.gdtf_spec, "Acme@Spot500.gdtf");
        assert_eq!(spot.gdtf_mode, "Standard 11ch");
        assert_eq!(spot.address, Some(DmxAddress { universe: 2, address: 1 }));
        assert!((spot.transform.position - Vec3::new(1.5, 5.25, 3.0)).length() < 1e-4);

        // Wash 2: dotted "3.042" -> Universe 3, Address 42.
        let wash = &mvr.fixtures[1];
        assert_eq!(wash.name, "Wash 2");
        assert_eq!(wash.address, Some(DmxAddress { universe: 3, address: 42 }));
        assert!((wash.transform.position - Vec3::new(0.5, 5.25, 3.0)).length() < 1e-4);

        // to_commands resolves known spec and skips unknown spec with a warning.
        let (cmds, warnings) = to_commands(&mvr, |spec| (spec == "Acme@Spot500.gdtf").then(|| "generic.spot".to_string()));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Wash 2") && warnings[0].contains("Unknown@Wash.gdtf"));

        let mut doc = Document::default();
        doc.execute(Command::Batch { commands: cmds }).unwrap();
        assert_eq!(doc.scene.fixtures().count(), 1);
        let (f_obj, f_data) = doc.scene.fixtures().next().unwrap();
        assert_eq!(f_obj.name, "Spot 1");
        assert_eq!(f_data.type_id, "generic.spot");
        assert_eq!(f_data.patch, Some(DmxAddress { universe: 2, address: 1 }));
    }

    #[test]
    fn rejects_malformed_zip_xml_traversal_and_resource_abuse() {
        // Corrupt / non-ZIP bytes.
        assert!(import_mvr(b"not a zip archive").is_err());

        // Missing GeneralSceneDescription.xml.
        let no_xml = zip_entries(&[("other.txt", b"hello")]);
        assert!(import_mvr(&no_xml).is_err());

        // Path traversal entries (even when GeneralSceneDescription.xml is valid).
        let valid_xml = br#"<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers/></Scene></GeneralSceneDescription>"#;
        for bad_entry in ["../evil.gdtf", "sub/../../escape.gdtf", "/abs/path.gdtf", r"dir\windows.gdtf", "C:drive.gdtf"] {
            let archive = zip_entries(&[(ROOT_XML_NAME, valid_xml), (bad_entry, b"x")]);
            assert!(import_mvr(&archive).is_err(), "archive with unsafe path `{bad_entry}` must be rejected");
        }

        // Malformed XML syntax, wrong root, missing Scene, missing version attributes, DTD entity attack.
        assert!(parse_general_scene_description("<GeneralSceneDescription").is_err());
        assert!(parse_general_scene_description("<NotMVR verMajor=\"1\" verMinor=\"6\"/>").is_err());
        assert!(parse_general_scene_description("<GeneralSceneDescription verMajor=\"1\" verMinor=\"6\"/>").is_err());
        assert!(parse_general_scene_description("<GeneralSceneDescription><Scene/></GeneralSceneDescription>").is_err());
        let dtd = r#"<?xml version="1.0"?>
<!DOCTYPE foo [<!ENTITY x "boom">]>
<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers><Layer name="&x;"/></Layers></Scene></GeneralSceneDescription>"#;
        assert!(parse_general_scene_description(dtd).is_err());

        // Non-finite Matrix numbers rejected.
        let nan_matrix = r#"<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers><Layer name="L"><ChildList>
            <Fixture name="Bad"><Matrix>{NaN,0,0}{0,1,0}{0,0,1}{0,0,0}</Matrix></Fixture>
        </ChildList></Layer></Layers></Scene></GeneralSceneDescription>"#;
        assert!(parse_general_scene_description(nan_matrix).is_err());

        // Invalid DMX address rejected.
        let bad_addr = r#"<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers><Layer name="L"><ChildList>
            <Fixture name="Bad"><Addresses><Address break="0">1.999</Address></Addresses></Fixture>
        </ChildList></Layer></Layers></Scene></GeneralSceneDescription>"#;
        assert!(parse_general_scene_description(bad_addr).is_err());

        // Decompressed XML zip bomb (> MAX_XML_BYTES) rejected without panicking.
        let oversized_xml = vec![b' '; MAX_XML_BYTES + 256];
        let bomb_zip = zip_entries(&[(ROOT_XML_NAME, &oversized_xml)]);
        assert!(import_mvr(&bomb_zip).is_err());

        // Entry count cap enforced.
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.start_file(ROOT_XML_NAME, opts).unwrap();
            writer.write_all(valid_xml).unwrap();
            for i in 0..=MAX_ZIP_ENTRIES {
                writer.start_file(format!("e{i}.txt"), opts).unwrap();
            }
            writer.finish().unwrap();
        }
        assert!(import_mvr(&cursor.into_inner()).is_err());

        // Deep nesting cap enforced.
        let mut deep = String::from(r#"<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers><Layer name="L">"#);
        for _ in 0..=MAX_NESTING_DEPTH {
            deep.push_str("<ChildList><GroupObject>");
        }
        for _ in 0..=MAX_NESTING_DEPTH {
            deep.push_str("</GroupObject></ChildList>");
        }
        deep.push_str("</Layer></Layers></Scene></GeneralSceneDescription>");
        assert!(parse_general_scene_description(&deep).is_err());
    }

    #[test]
    fn enforces_element_count_cap() {
        let mut xml = String::from(r#"<GeneralSceneDescription verMajor="1" verMinor="6"><Scene><Layers><Layer name="L"><ChildList>"#);
        for i in 0..=MAX_ELEMENTS {
            let _ = write!(xml, "<Truss name=\"T{i}\"/>");
        }
        xml.push_str("</ChildList></Layer></Layers></Scene></GeneralSceneDescription>");
        assert!(parse_general_scene_description(&xml).is_err());
    }

    #[test]
    fn multi_universe_escaping_unpatched_and_camera_omission_roundtrip() {
        let mut doc = Document::default();
        doc.execute(Command::Batch {
            commands: vec![
                Command::Insert {
                    object: SceneObject::new(
                        "Stage & \"Main\" <Deck>",
                        Transform::default(),
                        ObjectKind::Stage { width: 10.0, depth: 8.0, height: 1.0 },
                    ),
                    index: None,
                },
                Command::Insert {
                    object: SceneObject::new(
                        "Stairs",
                        Transform::at(Vec3::new(0.0, 0.0, 4.0)),
                        ObjectKind::Steps { width: 2.0, count: 4, step_depth: 0.3, step_height: 0.25 },
                    ),
                    index: None,
                },
                Command::Insert {
                    object: SceneObject::new(
                        "Spot 'U2' & <1>",
                        Transform { position: Vec3::new(2.0, 6.0, -1.0), rotation_deg: Vec3::new(180.0, 45.0, 0.0) },
                        ObjectKind::Fixture(Fixture {
                            type_id: "generic.spot".into(),
                            mode: 1,
                            patch: Some(DmxAddress { universe: 2, address: 512 }),
                            state: FixtureState::default(),
                        }),
                    ),
                    index: None,
                },
                Command::Insert {
                    object: SceneObject::new(
                        "Unpatched PAR",
                        Transform::at(Vec3::new(-1.0, 3.0, 2.0)),
                        ObjectKind::Fixture(Fixture {
                            type_id: "generic.par64".into(),
                            mode: 0,
                            patch: None,
                            state: FixtureState::default(),
                        }),
                    ),
                    index: None,
                },
                Command::Insert {
                    object: SceneObject::new("FOH Cam", Transform::at(Vec3::new(0.0, 2.0, 15.0)), ObjectKind::Camera { fov_y_deg: 50.0 }),
                    index: None,
                },
            ],
        })
        .unwrap();

        let bytes = export_mvr(&doc.scene, "Show <A> & \"B\"").unwrap();
        let mvr = import_mvr(&bytes).unwrap();

        // Camera is omitted; Stage + Steps -> 2 SceneObjects; 2 Fixtures.
        assert_eq!(mvr.scene_objects.len(), 2);
        assert_eq!(mvr.scene_objects[0].name, "Stage & \"Main\" <Deck>");
        assert_eq!(mvr.scene_objects[1].name, "Stairs");
        assert_eq!(mvr.fixtures.len(), 2);
        assert_eq!(mvr.fixtures[0].name, "Spot 'U2' & <1>");
        assert_eq!(mvr.fixtures[0].gdtf_mode, "Extended 16ch");
        assert_eq!(mvr.fixtures[0].address, Some(DmxAddress { universe: 2, address: 512 }));
        assert_eq!(mvr.fixtures[1].name, "Unpatched PAR");
        assert_eq!(mvr.fixtures[1].address, None);
    }

    #[test]
    fn rotated_group_composes_child_transform_and_prefers_break_zero() {
        // Group rotated +90° about MVR +Z (u=(0,1,0), v=(-1,0,0), w=(0,0,1)) at (1000, 0, 2000) mm.
        // Child at local (500, 0, 0) mm -> world (1000, 500, 2000) mm -> GNOM3D (1.0, 2.0, -0.5) m.
        let xml = r#"<GeneralSceneDescription verMajor="1" verMinor="6">
  <Scene><Layers><Layer name="L"><ChildList>
    <GroupObject name="G">
      <Matrix>{0,1,0}{-1,0,0}{0,0,1}{1000,0,2000}</Matrix>
      <ChildList>
        <Fixture name="F">
          <Matrix>{1,0,0}{0,1,0}{0,0,1}{500,0,0}</Matrix>
          <GDTFSpec>generic.spot.gdtf</GDTFSpec>
          <Addresses>
            <Address break="1">513</Address>
            <Address break="0">10</Address>
          </Addresses>
        </Fixture>
      </ChildList>
    </GroupObject>
  </ChildList></Layer></Layers></Scene>
</GeneralSceneDescription>"#;

        let mvr = parse_general_scene_description(xml).unwrap();
        assert_eq!(mvr.fixtures.len(), 1);
        let f = &mvr.fixtures[0];
        assert!((f.transform.position - Vec3::new(1.0, 2.0, -0.5)).length() < 1e-4);
        assert_eq!(f.address, Some(DmxAddress { universe: 1, address: 10 }));
    }
}
