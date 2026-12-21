//! Measured photometric file parsers: IESNA LM-63 (`.ies`) and EULUMDAT (`.ldt`).
//!
//! # Supported formats
//!
//! - **IESNA LM-63**: headerless 1986 files as well as `IESNA91`, `IESNA:LM-63-1995`, and
//!   `IESNA:LM-63-2002`. Only `TILT=NONE` is supported (`TILT=INCLUDE` and external tilt files
//!   return `Err`). Only photometric Type C (`1`) is supported (Type B and Type A return `Err`).
//! - **EULUMDAT (`.ldt`)**: fixed line-based format with symmetry flags `Isym` `0..=4` and one
//!   or more lamp sets; luminous intensities in `cd/klm` are scaled to absolute candela using the
//!   conversion factor and total lamp flux.
//!
//! # Coordinate convention
//!
//! In Type C photometry the vertical angle `0°` is nadir (downward), which is the beam axis for
//! downlights. GNOM3D aims this `0°` axis along the fixture's beam direction.
//!
//! # Untrusted input limits
//!
//! Imported files are treated as untrusted: parsers never panic, reject non-finite numbers,
//! reject negative candela values, cap both vertical and horizontal angle counts to `<= 1000`,
//! and require angles to stay in range (`0..=180°` vertical, `0..=360°` horizontal) and be
//! strictly monotonically increasing.

use gnom3d_i18n::tf;
use serde::Serialize;

/// Largest photometric file accepted (real files are a few KB).
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// Commands that give the fixtures `ids` the measured beam in `bytes` (an `.ies` or `.ldt` named
/// `file_name`). Each fixture type involved gets a derived type, embedded in the show, carrying the
/// measured shape and lumens; the fixtures switch to it. Returns the commands and the new type ids.
pub fn apply_commands(
    scene: &crate::Scene,
    ids: &[crate::ObjectId],
    bytes: &[u8],
    file_name: &str,
) -> Result<(Vec<crate::Command>, Vec<String>), String> {
    use crate::{Command, ObjectKind, fixtures};
    if bytes.len() > MAX_FILE_BYTES {
        return Err("photometric file is too large".into());
    }
    let text = String::from_utf8_lossy(bytes);
    let lower = file_name.to_lowercase();
    let phot = if lower.ends_with(".ldt") { parse_ldt(&text)? } else { parse_ies(&text)? };
    let (beam, samples) = phot.beam_profile().ok_or("the file has no usable beam (no 50 % angle)")?;
    let stem: String = std::path::Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect())
        .unwrap_or_default();
    let stem = if stem.is_empty() { "ies".to_owned() } else { stem.to_lowercase() };
    let lumens = phot.total_lumens();
    let mut commands = Vec::new();
    let mut made: Vec<String> = Vec::new();
    for &id in ids {
        let o = scene.get(id).ok_or_else(|| format!("object {id} not found"))?;
        let Some(f) = o.fixture() else { return Err(format!("object {id} is not a fixture")) };
        let base = fixtures::find(&f.type_id).ok_or_else(|| format!("unknown fixture type '{}'", f.type_id))?;
        let root = base.id.split('+').next().unwrap_or(&base.id);
        let new_id = format!("{root}+{stem}");
        if !made.contains(&new_id) {
            let mut t = base.clone();
            t.id = new_id.clone();
            t.model = format!("{} · {stem}", base.model.split(" · ").next().unwrap_or(&base.model));
            if !t.has_zoom() {
                t.beam_angle_deg = (beam, beam);
            }
            if lumens.is_finite() && lumens > 0.0 {
                t.luminous_flux_lm = lumens;
            }
            t.notes = tf!("{notes} Measured photometry: {file} ({source}).", notes = base.notes, file = file_name, source = phot.source);
            t.beam_profile = Some(samples.clone());
            t.validate()?;
            commands.push(Command::SetFixtureType { id: new_id.clone(), fixture_type: Some(Box::new(t)) });
            made.push(new_id.clone());
        }
        let mut f = f.clone();
        f.type_id = new_id;
        commands.push(Command::SetKind { id, kind: ObjectKind::Fixture(f) });
    }
    Ok((commands, made))
}

/// Maximum number of vertical or horizontal angles accepted from an untrusted file.
pub const MAX_ANGLES: usize = 1000;
/// Maximum number of lamp sets accepted in an EULUMDAT file.
const MAX_LAMP_SETS: usize = 100;

const KNOWN_IES_HEADERS: &[&str] = &["IESNA91", "IESNA:LM-63-1995", "IESNA:LM-63-2002"];

/// Parsed measured luminous intensity distribution in absolute candela (Type C).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Photometry {
    /// Vertical (polar / gamma) angles in degrees, strictly increasing in `0.0..=180.0`.
    pub vertical_deg: Vec<f32>,
    /// Horizontal (azimuth / C-plane) angles in degrees, strictly increasing in `0.0..=360.0`.
    pub horizontal_deg: Vec<f32>,
    /// Luminous intensities in absolute candela (`cd`), indexed as `[horizontal][vertical]`.
    pub candela: Vec<Vec<f32>>,
    /// Declared lamp luminous flux in lumens (`None` for absolute photometry where lamp flux is omitted).
    pub lumens: Option<f32>,
    /// Declared input electrical power in watts, if positive and present.
    pub watts: Option<f32>,
    /// Source file format: `"IES"` or `"LDT"`.
    pub source: &'static str,
}

/// Parse an IESNA LM-63 photometric file (1986 headerless, 1991, 1995, or 2002).
///
/// Rejects `TILT=INCLUDE` and external tilt files (`TILT=<file>`), as well as photometric types
/// other than Type C (`1`).
pub fn parse_ies(text: &str) -> Result<Photometry, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let Some(first_raw) = lines.next() else {
        return Err("empty IES file".into());
    };
    let first = first_raw.trim();

    let mut tilt_spec: Option<&str> = None;
    if first.starts_with("IESNA") {
        if !KNOWN_IES_HEADERS.contains(&first) {
            return Err(format!("unsupported IES header '{first}'"));
        }
    } else if let Some(spec) = extract_tilt(first) {
        tilt_spec = Some(spec);
    }

    // Scan keyword / label lines until TILT=...
    if tilt_spec.is_none() {
        for line in lines.by_ref() {
            let trimmed = line.trim();
            if let Some(spec) = extract_tilt(trimmed) {
                tilt_spec = Some(spec);
                break;
            }
        }
    }

    let Some(spec) = tilt_spec else {
        return Err("missing TILT= line in IES file".into());
    };
    if !spec.eq_ignore_ascii_case("NONE") {
        if spec.eq_ignore_ascii_case("INCLUDE") {
            return Err("TILT=INCLUDE is not supported; only TILT=NONE is supported".into());
        }
        return Err(format!("external TILT='{spec}' is not supported; only TILT=NONE is supported"));
    }

    // Everything after TILT=NONE is a stream of numbers separated by whitespace or commas.
    let mut tokens = lines.flat_map(|line| line.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|s| !s.is_empty()));

    let num_lamps = next_i32(&mut tokens, "number of lamps")?;
    if num_lamps < 1 {
        return Err(format!("invalid number of lamps {num_lamps}: must be >= 1"));
    }

    let lumens_per_lamp = next_f32(&mut tokens, "lumens per lamp")?;
    let lumens = if (lumens_per_lamp - (-1.0)).abs() < 1e-6 {
        None
    } else if lumens_per_lamp < 0.0 {
        return Err(format!("invalid lumens per lamp {lumens_per_lamp}: must be -1 (absolute) or >= 0"));
    } else if lumens_per_lamp == 0.0 {
        None
    } else {
        let total = num_lamps as f32 * lumens_per_lamp;
        if !total.is_finite() {
            return Err("non-finite total lamp lumens".into());
        }
        Some(total)
    };

    let candela_multiplier = next_f32(&mut tokens, "candela multiplier")?;
    if candela_multiplier <= 0.0 {
        return Err(format!("invalid candela multiplier {candela_multiplier}: must be > 0"));
    }

    let num_vertical = next_angle_count(&mut tokens, "vertical")?;
    let num_horizontal = next_angle_count(&mut tokens, "horizontal")?;

    let photometric_type = next_i32(&mut tokens, "photometric type")?;
    match photometric_type {
        1 => {}
        2 => return Err("photometric type B (2) is not supported; only type C (1) is supported".into()),
        3 => return Err("photometric type A (3) is not supported; only type C (1) is supported".into()),
        other => return Err(format!("invalid photometric type {other}; only type C (1) is supported")),
    }

    let units_type = next_i32(&mut tokens, "units type")?;
    if units_type != 1 && units_type != 2 {
        return Err(format!("invalid units type {units_type}: expected 1 (feet) or 2 (meters)"));
    }

    // Luminous opening dimensions (negative values are legal in LM-63 for circular/cylindrical openings).
    let _width = next_f32(&mut tokens, "width")?;
    let _length = next_f32(&mut tokens, "length")?;
    let _height = next_f32(&mut tokens, "height")?;

    let ballast_factor = next_f32(&mut tokens, "ballast factor")?;
    if ballast_factor <= 0.0 {
        return Err(format!("invalid ballast factor {ballast_factor}: must be > 0"));
    }

    let blp_factor = next_f32(&mut tokens, "ballast-lamp photometric factor")?;
    if blp_factor <= 0.0 {
        return Err(format!("invalid ballast-lamp/future factor {blp_factor}: must be > 0"));
    }

    let input_watts = next_f32(&mut tokens, "input watts")?;
    if input_watts < 0.0 {
        return Err(format!("invalid input watts {input_watts}: must be >= 0"));
    }
    let watts = (input_watts > 0.0).then_some(input_watts);

    let scale = (candela_multiplier as f64) * (ballast_factor as f64) * (blp_factor as f64);
    if !scale.is_finite() || scale <= 0.0 {
        return Err("candela scale factor overflow".into());
    }

    let mut vertical_deg = Vec::with_capacity(num_vertical);
    for i in 0..num_vertical {
        vertical_deg.push(next_f32(&mut tokens, &format!("vertical angle #{i}"))?);
    }
    validate_angles(&vertical_deg, 0.0, 180.0, "vertical")?;

    let mut horizontal_deg = Vec::with_capacity(num_horizontal);
    for i in 0..num_horizontal {
        horizontal_deg.push(next_f32(&mut tokens, &format!("horizontal angle #{i}"))?);
    }
    validate_angles(&horizontal_deg, 0.0, 360.0, "horizontal")?;

    let mut candela = Vec::with_capacity(num_horizontal);
    for h in 0..num_horizontal {
        let mut plane = Vec::with_capacity(num_vertical);
        for v in 0..num_vertical {
            let raw = next_f32(&mut tokens, &format!("candela[{h}][{v}]"))?;
            if raw < 0.0 {
                return Err(format!("negative candela value {raw} at [{h}][{v}]"));
            }
            let scaled = (raw as f64 * scale) as f32;
            if !scaled.is_finite() {
                return Err(format!("non-finite scaled candela at [{h}][{v}]"));
            }
            plane.push(scaled);
        }
        candela.push(plane);
    }

    if let Some(extra) = tokens.next() {
        return Err(format!("unexpected trailing data '{extra}' after candela table"));
    }

    Ok(Photometry { vertical_deg, horizontal_deg, candela, lumens, watts, source: "IES" })
}

/// Parse an EULUMDAT (`.ldt`) photometric file.
///
/// Handles all EULUMDAT symmetry indicators (`Isym` `0..=4`) and converts intensities from
/// `cd/klm` to absolute candela using the conversion factor and total lamp luminous flux.
pub fn parse_ldt(text: &str) -> Result<Photometry, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();

    let mut next_line =
        |label: &str| -> Result<&str, String> { lines.next().ok_or_else(|| format!("unexpected end of LDT file reading {label}")) };

    // Line 1: company / format identification.
    let _company = next_line("company identification")?;

    // Line 2: Ityp (1 = symmetric point source, 2 = linear, 3 = other point source).
    let ityp = parse_i32(next_line("Ityp")?, "Ityp")?;
    if !(1..=3).contains(&ityp) {
        return Err(format!("invalid LDT Ityp {ityp}: expected 1, 2, or 3"));
    }

    // Line 3: Isym (0..=4).
    let isym = parse_i32(next_line("Isym")?, "Isym")?;
    if !(0..=4).contains(&isym) {
        return Err(format!("invalid LDT Isym {isym}: expected 0..=4"));
    }

    // Lines 4-7: Mc, Dc, Ng, Dg.
    let mc = parse_angle_count(next_line("Mc")?, "horizontal (Mc)")?;
    let dc = parse_f32(next_line("Dc")?, "Dc")?;
    if dc < 0.0 {
        return Err(format!("invalid LDT Dc {dc}: must be >= 0"));
    }
    let ng = parse_angle_count(next_line("Ng")?, "vertical (Ng)")?;
    let dg = parse_f32(next_line("Dg")?, "Dg")?;
    if dg < 0.0 {
        return Err(format!("invalid LDT Dg {dg}: must be >= 0"));
    }

    let stored_c_planes = match isym {
        0 => mc,
        1 => 1,
        2 => {
            if mc < 2 || mc % 2 != 0 {
                return Err(format!("invalid LDT Mc {mc} for Isym=2: must be even and >= 2"));
            }
            mc / 2 + 1
        }
        3 => {
            if mc < 4 || mc % 4 != 0 {
                return Err(format!("invalid LDT Mc {mc} for Isym=3: must be a multiple of 4 and >= 4"));
            }
            mc / 2 + 1
        }
        4 => {
            if mc < 4 || mc % 4 != 0 {
                return Err(format!("invalid LDT Mc {mc} for Isym=4: must be a multiple of 4 and >= 4"));
            }
            mc / 4 + 1
        }
        _ => unreachable!(),
    };

    // Lines 8-12: report number, luminaire name, luminaire number, file name, date/user.
    for label in ["measurement report number", "luminaire name", "luminaire number", "file name", "date/user"] {
        let _ = next_line(label)?;
    }

    // Lines 13-25: physical dimensions, DFF, LORL, conversion factor, measurement tilt.
    let mut conv_factor = 1.0_f32;
    for (line_no, label) in [
        (13, "luminaire length"),
        (14, "luminaire width"),
        (15, "luminaire height"),
        (16, "luminous area length"),
        (17, "luminous area width"),
        (18, "luminous area height C0"),
        (19, "luminous area height C90"),
        (20, "luminous area height C180"),
        (21, "luminous area height C270"),
        (22, "DFF"),
        (23, "LORL"),
        (24, "conversion factor"),
        (25, "measurement tilt"),
    ] {
        let val = parse_f32(next_line(label)?, label)?;
        if line_no == 24 {
            conv_factor = val;
        }
    }
    if conv_factor <= 0.0 {
        return Err(format!("invalid LDT conversion factor {conv_factor}: must be > 0"));
    }

    // Line 26: number of lamp sets.
    let num_lamp_sets = parse_i32(next_line("number of lamp sets")?, "number of lamp sets")?;
    if num_lamp_sets < 1 || num_lamp_sets as usize > MAX_LAMP_SETS {
        return Err(format!("invalid LDT number of lamp sets {num_lamp_sets}: must be 1..={MAX_LAMP_SETS}"));
    }

    let mut total_lamp_lumens = 0.0_f64;
    let mut total_watts = 0.0_f64;
    for set_idx in 0..num_lamp_sets {
        let _num_lamps = parse_i32(next_line(&format!("lamp set {set_idx} count"))?, "lamp count")?;
        let _lamp_type = next_line(&format!("lamp set {set_idx} type"))?;
        let flux = parse_f32(next_line(&format!("lamp set {set_idx} flux"))?, "lamp luminous flux")?;
        if flux < 0.0 {
            return Err(format!("negative lamp luminous flux {flux} in lamp set {set_idx}"));
        }
        let _color_temp = next_line(&format!("lamp set {set_idx} color appearance"))?;
        let _cri = next_line(&format!("lamp set {set_idx} CRI"))?;
        let watts = parse_f32(next_line(&format!("lamp set {set_idx} wattage"))?, "lamp wattage")?;
        if watts < 0.0 {
            return Err(format!("negative lamp wattage {watts} in lamp set {set_idx}"));
        }
        total_lamp_lumens += flux as f64;
        total_watts += watts as f64;
    }
    if !total_lamp_lumens.is_finite() || total_lamp_lumens <= 0.0 {
        return Err(format!("invalid total lamp luminous flux {total_lamp_lumens}: must be finite and > 0"));
    }
    if !total_watts.is_finite() {
        return Err("non-finite total lamp wattage".into());
    }

    // Direct ratios (10 lines, room indices k = 0.6 .. 5.0).
    for i in 0..10 {
        let _dr = parse_f32(next_line(&format!("direct ratio #{i}"))?, &format!("direct ratio #{i}"))?;
    }

    // C-angles (Mc lines).
    let mut all_c_angles = Vec::with_capacity(mc);
    for i in 0..mc {
        all_c_angles.push(parse_f32(next_line(&format!("C-angle #{i}"))?, &format!("C-angle #{i}"))?);
    }
    validate_angles(&all_c_angles, 0.0, 360.0, "horizontal (C)")?;

    // Gamma-angles (Ng lines).
    let mut vertical_deg = Vec::with_capacity(ng);
    for i in 0..ng {
        vertical_deg.push(parse_f32(next_line(&format!("gamma angle #{i}"))?, &format!("gamma angle #{i}"))?);
    }
    validate_angles(&vertical_deg, 0.0, 180.0, "vertical (gamma)")?;

    // Intensities in cd/klm, converted to absolute candela.
    let scale = (conv_factor as f64) * (total_lamp_lumens / 1000.0);
    if !scale.is_finite() || scale <= 0.0 {
        return Err("LDT candela scale factor overflow".into());
    }

    let mut stored_planes = Vec::with_capacity(stored_c_planes);
    for c in 0..stored_c_planes {
        let mut plane = Vec::with_capacity(ng);
        for g in 0..ng {
            let raw = parse_f32(next_line(&format!("intensity[{c}][{g}]"))?, &format!("intensity[{c}][{g}]"))?;
            if raw < 0.0 {
                return Err(format!("negative luminous intensity {raw} at [{c}][{g}]"));
            }
            let cd = (raw as f64 * scale) as f32;
            if !cd.is_finite() {
                return Err(format!("non-finite scaled candela at [{c}][{g}]"));
            }
            plane.push(cd);
        }
        stored_planes.push(plane);
    }

    for trailing in lines {
        if !trailing.trim().is_empty() {
            return Err(format!("unexpected trailing data '{}' after LDT intensity table", trailing.trim()));
        }
    }

    // Map stored planes to their corresponding C-angles in strictly increasing order.
    let (horizontal_deg, candela) = match isym {
        0 | 1 | 2 | 4 => (all_c_angles[..stored_c_planes].to_vec(), stored_planes),
        3 => {
            // In EULUMDAT, Isym=3 stores planes starting at index 3*(Mc/4) (270°) wrapping through 0° to 90°.
            let start = 3 * (mc / 4);
            let mut paired: Vec<(f32, Vec<f32>)> =
                stored_planes.into_iter().enumerate().map(|(k, plane)| (all_c_angles[(start + k) % mc], plane)).collect();
            paired.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (angles, planes): (Vec<f32>, Vec<Vec<f32>>) = paired.into_iter().unzip();
            (angles, planes)
        }
        _ => unreachable!(),
    };

    let lumens_f32 = total_lamp_lumens as f32;
    if !lumens_f32.is_finite() {
        return Err("non-finite total lamp lumens".into());
    }
    let watts_f32 = total_watts as f32;
    if !watts_f32.is_finite() {
        return Err("non-finite total wattage".into());
    }

    Ok(Photometry {
        vertical_deg,
        horizontal_deg,
        candela,
        lumens: Some(lumens_f32),
        watts: (watts_f32 > 0.0).then_some(watts_f32),
        source: "LDT",
    })
}

impl Photometry {
    /// Parse an IESNA LM-63 photometric file. See [`parse_ies`].
    pub fn parse_ies(text: &str) -> Result<Self, String> {
        parse_ies(text)
    }

    /// Parse an EULUMDAT (`.ldt`) photometric file. See [`parse_ldt`].
    pub fn parse_ldt(text: &str) -> Result<Self, String> {
        parse_ldt(text)
    }

    /// Rotationally averaged candela profile `(vertical_deg, mean_candela)`.
    fn axial_candela(&self) -> Vec<(f32, f32)> {
        if self.vertical_deg.is_empty() || self.candela.is_empty() {
            return Vec::new();
        }
        // In full-360° Type C files, horizontal 360° duplicates 0°; exclude the duplicate plane so 0° isn't double-weighted.
        let planes = if self.horizontal_deg.len() == self.candela.len()
            && self.horizontal_deg.len() > 1
            && self.horizontal_deg.first() == Some(&0.0)
            && (self.horizontal_deg.last().copied().unwrap_or(0.0) - 360.0).abs() < 1e-3
        {
            &self.candela[..self.candela.len() - 1]
        } else {
            &self.candela[..]
        };

        let mut out = Vec::with_capacity(self.vertical_deg.len());
        for (v, &deg) in self.vertical_deg.iter().enumerate() {
            let mut sum = 0.0_f64;
            let mut count = 0_usize;
            for plane in planes {
                if let Some(&cd) = plane.get(v) {
                    sum += cd as f64;
                    count += 1;
                }
            }
            let mean = if count > 0 { (sum / count as f64) as f32 } else { 0.0 };
            out.push((deg, mean));
        }
        out
    }

    /// Axial intensity profile `(angle_deg, relative_intensity)` averaged over horizontal planes
    /// and normalised to `0.0..=1.0` against the peak.
    ///
    /// In Type C photometry the beam axis is vertical angle `0°` (nadir) for downlights;
    /// GNOM3D aims this axis along the fixture beam direction.
    pub fn axial_profile(&self) -> Vec<(f32, f32)> {
        let axial = self.axial_candela();
        let peak = axial.iter().map(|&(_, cd)| cd).fold(0.0_f32, f32::max);
        if peak <= 0.0 || !peak.is_finite() {
            return axial.into_iter().map(|(deg, _)| (deg, 0.0)).collect();
        }
        axial.into_iter().map(|(deg, cd)| (deg, (cd / peak).clamp(0.0, 1.0))).collect()
    }

    /// The beam as GNOM3D stores it on a fixture type: the full beam angle and
    /// `fixtures::PROFILE_SAMPLES` relative intensities (see `FixtureType::beam_profile`).
    pub fn beam_profile(&self) -> Option<(f32, Vec<f32>)> {
        let beam = self.beam_angle_deg().filter(|b| *b > 0.1 && *b < 179.0)?;
        let axial = self.axial_profile();
        let n = crate::fixtures::PROFILE_SAMPLES;
        let at = |deg: f32| {
            let k = axial.partition_point(|&(a, _)| a < deg);
            match (axial.get(k.wrapping_sub(1)), axial.get(k)) {
                (Some(&(a0, v0)), Some(&(a1, v1))) if a1 > a0 => v0 + (v1 - v0) * (deg - a0) / (a1 - a0),
                (_, Some(&(_, v))) | (Some(&(_, v)), None) => v,
                _ => 0.0,
            }
        };
        let samples =
            (0..n).map(|i| at(i as f32 / (n - 1) as f32 * crate::photometry::CUTOFF_TO_BEAM * beam / 2.0).clamp(0.0, 1.0)).collect();
        Some((beam, samples))
    }

    /// Full beam angle in degrees where the axial profile falls to 50 % of peak, linearly interpolated.
    pub fn beam_angle_deg(&self) -> Option<f32> {
        self.full_angle_at(0.5)
    }

    /// Full field angle in degrees where the axial profile falls to 10 % of peak, linearly interpolated.
    pub fn field_angle_deg(&self) -> Option<f32> {
        self.full_angle_at(0.1)
    }

    fn full_angle_at(&self, threshold: f32) -> Option<f32> {
        let profile = self.axial_profile();
        if profile.len() < 2 {
            return None;
        }
        // Start searching from the peak angle so slight off-axis dips/batwings don't trigger falsely.
        let (peak_idx, peak_val) = profile.iter().enumerate().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).map(|(i, &(_, v))| (i, v))?;
        if peak_val < threshold {
            return None;
        }

        for pair in profile[peak_idx..].windows(2) {
            let (a0, i0) = pair[0];
            let (a1, i1) = pair[1];
            if i0 >= threshold && i1 <= threshold {
                let half = if i0 > i1 {
                    let t = (i0 - threshold) / (i0 - i1);
                    a0 + t * (a1 - a0)
                } else {
                    a0
                };
                return Some(2.0 * half);
            }
        }
        None
    }

    /// Total luminous flux in lumens integrated from the rotationally averaged axial profile over
    /// the sphere via the trapezoid rule: `Φ = 2π ∫ I(θ) sin(θ) dθ`.
    pub fn total_lumens(&self) -> f32 {
        let axial = self.axial_candela();
        if axial.len() < 2 {
            return 0.0;
        }
        let mut integral = 0.0_f64;
        for pair in axial.windows(2) {
            let t0 = (pair[0].0 as f64).to_radians();
            let t1 = (pair[1].0 as f64).to_radians();
            let f0 = (pair[0].1 as f64) * t0.sin();
            let f1 = (pair[1].1 as f64) * t1.sin();
            integral += 0.5 * (f0 + f1) * (t1 - t0);
        }
        (std::f64::consts::TAU * integral) as f32
    }
}

fn extract_tilt(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("TILT")?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=')?;
    Some(rest.trim())
}

fn next_f32<'a>(tokens: &mut impl Iterator<Item = &'a str>, label: &str) -> Result<f32, String> {
    let tok = tokens.next().ok_or_else(|| format!("unexpected end of IES numeric block reading {label}"))?;
    parse_f32(tok, label)
}

fn next_i32<'a>(tokens: &mut impl Iterator<Item = &'a str>, label: &str) -> Result<i32, String> {
    let tok = tokens.next().ok_or_else(|| format!("unexpected end of IES numeric block reading {label}"))?;
    parse_i32(tok, label)
}

fn next_angle_count<'a>(tokens: &mut impl Iterator<Item = &'a str>, axis: &str) -> Result<usize, String> {
    let tok = tokens.next().ok_or_else(|| format!("unexpected end of IES numeric block reading {axis} angle count"))?;
    parse_angle_count(tok, axis)
}

fn parse_f32(raw: &str, label: &str) -> Result<f32, String> {
    let trimmed = raw.trim();
    let val: f32 = trimmed.parse().map_err(|_| format!("invalid float '{trimmed}' for {label}"))?;
    if !val.is_finite() {
        return Err(format!("non-finite float '{trimmed}' for {label}"));
    }
    Ok(val)
}

fn parse_i32(raw: &str, label: &str) -> Result<i32, String> {
    let trimmed = raw.trim();
    trimmed.parse().map_err(|_| format!("invalid integer '{trimmed}' for {label}"))
}

fn parse_angle_count(raw: &str, axis: &str) -> Result<usize, String> {
    let n = parse_i32(raw, &format!("{axis} angle count"))?;
    if n < 1 || n as usize > MAX_ANGLES {
        return Err(format!("invalid {axis} angle count {n}: must be 1..={MAX_ANGLES}"));
    }
    Ok(n as usize)
}

fn validate_angles(angles: &[f32], min: f32, max: f32, axis: &str) -> Result<(), String> {
    if angles.is_empty() || angles.len() > MAX_ANGLES {
        return Err(format!("invalid {axis} angle count {}", angles.len()));
    }
    let mut prev: Option<f32> = None;
    for (i, &a) in angles.iter().enumerate() {
        if !a.is_finite() || a < min || a > max {
            return Err(format!("{axis} angle #{i} ({a}) out of range {min}..={max}"));
        }
        if let Some(p) = prev
            && a <= p
        {
            return Err(format!("{axis} angles must be strictly increasing ({a} <= {p} at index {i})"));
        }
        prev = Some(a);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photometry;

    fn build_gaussian_spot_ies(flux_lm: f32, beam_deg: f32, apply_cutoff: bool) -> String {
        let peak = photometry::peak_candela(flux_lm, beam_deg);
        let half_deg = beam_deg / 2.0;
        let half_rad = half_deg.to_radians();
        let ln2 = std::f32::consts::LN_2;

        // 0° to 90° in 1° steps gives fine angular resolution for beam/field & integration.
        let angles: Vec<f32> = (0..=90).map(|i| i as f32).collect();
        let candelas: Vec<f32> = angles
            .iter()
            .map(|&deg| {
                let rel = if apply_cutoff {
                    photometry::relative_intensity(deg.to_radians(), half_rad)
                } else {
                    let x = deg / half_deg;
                    (-ln2 * x * x).exp()
                };
                peak * rel
            })
            .collect();

        let angle_str = angles.iter().map(|a| format!("{a:.1}")).collect::<Vec<_>>().join(" ");
        let cd_str = candelas.iter().map(|c| format!("{c:.3}")).collect::<Vec<_>>().join(" ");

        format!(
            "IESNA:LM-63-2002\n\
             [TEST] Synthetic Gaussian Spot\n\
             [MANUFAC] GNOM3D Test Suite\n\
             TILT=NONE\n\
             1 {flux_lm} 1.0 {} 1 1 2 0.2 0.2 0.0\n\
             1.0 1.0 250.0\n\
             {angle_str}\n\
             0.0\n\
             {cd_str}\n",
            angles.len()
        )
    }

    #[test]
    fn applying_a_file_derives_an_embedded_type_and_switches_the_fixtures() {
        let mut d = crate::Document::new(crate::templates::theatre());
        let ids: Vec<_> = d.scene.fixtures().filter(|(_, f)| f.type_id == "generic.par64").map(|(o, _)| o.id).collect();
        let ies = build_gaussian_spot_ies(9_000.0, 26.0, false);
        let (cmds, made) = apply_commands(&d.scene, &ids, ies.as_bytes(), "CP62 Medium.ies").unwrap();
        assert_eq!(made, vec!["generic.par64+cp62medium".to_owned()]);
        d.execute(crate::Command::Batch { commands: cmds }).unwrap();
        let t = crate::fixtures::find(&made[0]).unwrap();
        assert!((t.beam_angle_deg.0 - 26.0).abs() < 0.2);
        assert!(t.beam_profile.is_some() && t.notes.contains("CP62 Medium.ies"));
        assert!(d.scene.fixtures().filter(|(_, f)| f.type_id == made[0]).count() == ids.len());
        assert_eq!(d.scene.fixture_types.len(), 1, "embedded in the show");
        assert!(apply_commands(&d.scene, &ids, b"garbage", "x.ies").is_err());
    }

    #[test]
    fn measured_profile_matches_the_analytic_beam_it_was_made_from() {
        let phot = parse_ies(&build_gaussian_spot_ies(10_000.0, 20.0, false)).unwrap();
        let (beam, p) = phot.beam_profile().unwrap();
        assert!((beam - 20.0).abs() < 0.1);
        assert_eq!(p.len(), crate::fixtures::PROFILE_SAMPLES);
        let half = (beam / 2.0).to_radians();
        for deg in [0.0f32, 5.0, 10.0, 15.0, 20.0] {
            let (m, a) =
                (photometry::shaped_intensity(deg.to_radians(), half, Some(&p)), photometry::relative_intensity(deg.to_radians(), half));
            assert!((m - a).abs() < 0.02, "{deg}°: measured {m} vs analytic {a}");
        }
        let (cd_m, cd_a) = (photometry::peak_candela_shaped(10_000.0, beam, Some(&p)), photometry::peak_candela(10_000.0, beam));
        assert!((cd_m - cd_a).abs() / cd_a < 0.02, "{cd_m} vs {cd_a}");
    }

    #[test]
    fn ies_synthetic_spot_beam_field_and_lumens() {
        let flux_lm = 10_000.0;
        let ies = build_gaussian_spot_ies(flux_lm, 20.0, false);
        let phot = parse_ies(&ies).expect("valid synthetic IES");

        assert_eq!(phot.source, "IES");
        assert_eq!(phot.lumens, Some(flux_lm));
        assert_eq!(phot.watts, Some(250.0));
        assert_eq!(phot.horizontal_deg, vec![0.0]);
        assert_eq!(phot.vertical_deg.len(), 91);

        let profile = phot.axial_profile();
        assert_eq!(profile.len(), 91);
        assert!((profile[0].0 - 0.0).abs() < 1e-6);
        assert!((profile[0].1 - 1.0).abs() < 1e-5);

        let beam = phot.beam_angle_deg().expect("beam angle");
        assert!((beam - 20.0).abs() < 0.1, "expected beam angle ≈ 20°, got {beam}");

        let expected_field = 20.0 * photometry::FIELD_TO_BEAM;
        let field = phot.field_angle_deg().expect("field angle");
        assert!((field - expected_field).abs() < 0.3, "expected field angle ≈ {expected_field}°, got {field}");

        // Pure Gaussian lacks the hard cutoff at 1.25×field, so its tail adds ~2.7% above peak_candela's truncated integral.
        let integrated = phot.total_lumens();
        let rel_err = (integrated - flux_lm).abs() / flux_lm;
        assert!(rel_err < 0.04, "integrated {integrated} lm vs {flux_lm} lm (err {:.2}%)", rel_err * 100.0);
    }

    #[test]
    fn ies_lumens_integration_matches_peak_candela_with_cutoff() {
        let flux_lm = 15_000.0;
        let ies = build_gaussian_spot_ies(flux_lm, 20.0, true);
        let phot = Photometry::parse_ies(&ies).expect("valid synthetic IES");

        let integrated = phot.total_lumens();
        let rel_err = (integrated - flux_lm).abs() / flux_lm;
        assert!(rel_err < 0.01, "integrated {integrated} lm vs {flux_lm} lm (err {:.2}%)", rel_err * 100.0);
    }

    #[test]
    fn ies_headers_1986_1991_1995_and_absolute_photometry() {
        let body = "\
            1 -1 1.0 3 1 1 2 0 0 0\n\
            1.0 1.0 0.0\n\
            0 45 90\n\
            0\n\
            1000 500 0\n";

        let ies_1986 = format!("Legacy 1986 luminaire label\nAnother free-form line\nTILT=NONE\n{body}");
        let p86 = parse_ies(&ies_1986).expect("1986 headerless");
        assert_eq!(p86.lumens, None);
        assert_eq!(p86.watts, None);
        assert_eq!(p86.beam_angle_deg(), Some(90.0));

        let ies_1991 = format!("IESNA91\n[TEST] 91\nTILT=NONE\n{body}");
        let p91 = parse_ies(&ies_1991).expect("IESNA91");
        assert_eq!(p91.candela, vec![vec![1000.0, 500.0, 0.0]]);

        let ies_1995 = format!("IESNA:LM-63-1995\n[TEST] 95\nTILT=NONE\n{body}");
        let p95 = parse_ies(&ies_1995).expect("IESNA:LM-63-1995");
        assert_eq!(p95.candela, p91.candela);
    }

    #[test]
    fn ies_comma_separated_multiline_and_horizontal_averaging() {
        // Numbers split across multiple lines with mixed commas, spaces, CRLF, multiplier=2, ballast=0.5, blp=1.5 => scale=1.5.
        let ies = "\u{feff}IESNA:LM-63-2002\r\n\
            [TEST] Comma and multiline\r\n\
            TILT=NONE\r\n\
            2, 5000, 2.0,\r\n\
            3, 5, 1, 1,\r\n\
            -0.3, 0.0, 0.0,\r\n\
            0.5, 1.5, 120.5\r\n\
            0, 30,\r\n\
            60\r\n\
            0, 90, 180,\r\n\
            270, 360\r\n\
            100, 60, 0,\r\n\
            200, 80, 0,\r\n\
            100, 60, 0,\r\n\
            200, 80, 0,\r\n\
            100, 60, 0\r\n";

        let phot = parse_ies(ies).expect("comma/multiline IES");
        assert_eq!(phot.lumens, Some(10_000.0));
        assert_eq!(phot.watts, Some(120.5));
        assert_eq!(phot.horizontal_deg, vec![0.0, 90.0, 180.0, 270.0, 360.0]);
        assert_eq!(phot.candela.len(), 5);
        // Scale = 2.0 * 0.5 * 1.5 = 1.5
        assert!((phot.candela[0][0] - 150.0).abs() < 1e-4);
        assert!((phot.candela[1][0] - 300.0).abs() < 1e-4);

        // Averaged over the 4 unique quadrants (0, 90, 180, 270 — excluding duplicate 360°):
        // v=0: mean(150, 300, 150, 300) = 225 -> 1.0
        // v=30: mean(90, 120, 90, 120) = 105 -> 105/225
        // v=60: 0 -> 0.0
        let profile = phot.axial_profile();
        assert!((profile[0].1 - 1.0).abs() < 1e-5);
        assert!((profile[1].1 - (105.0 / 225.0)).abs() < 1e-5);
        assert!((profile[2].1 - 0.0).abs() < 1e-5);
    }

    #[test]
    fn ies_rejects_tilt_include_file_tilt_and_non_type_c() {
        let tilt_include = "IESNA:LM-63-2002\nTILT=INCLUDE\n1\n2\n0 90\n1.0 1.0\n1 1000 1 2 1 1 2 0 0 0 1 1 10 0 90 0 100 0\n";
        let err = parse_ies(tilt_include).unwrap_err();
        assert!(err.contains("TILT=INCLUDE"), "unexpected err: {err}");

        let tilt_file = "IESNA:LM-63-2002\nTILT=custom_tilt.txt\n1 1000 1 2 1 1 2 0 0 0 1 1 10 0 90 0 100 0\n";
        assert!(parse_ies(tilt_file).is_err());

        // Type B (2) and Type A (3).
        let type_b = "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 2 2 0 0 0 1 1 10\n0 90\n0\n100 0\n";
        let err_b = parse_ies(type_b).unwrap_err();
        assert!(err_b.contains("type B"), "unexpected err: {err_b}");

        let type_a = "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 3 2 0 0 0 1 1 10\n0 90\n0\n100 0\n";
        let err_a = parse_ies(type_a).unwrap_err();
        assert!(err_a.contains("type A"), "unexpected err: {err_a}");
    }

    struct LdtFixture<'a> {
        isym: i32,
        mc: usize,
        c_angles: &'a [f32],
        gamma_angles: &'a [f32],
        planes_cd_per_klm: &'a [&'a [f32]],
        lamp_sets: &'a [(i32, f32, f32)], // (num_lamps, total_flux_lm, watts)
        conv_factor: f32,
    }

    fn build_ldt(spec: &LdtFixture<'_>) -> String {
        let mut lines: Vec<String> = vec![
            "GNOM3D Synthetic LDT".into(),
            "1".into(), // Ityp
            spec.isym.to_string(),
            spec.mc.to_string(),
            "0.0".into(), // Dc
            spec.gamma_angles.len().to_string(),
            "0.0".into(), // Dg
            "RPT-001".into(),
            "Synthetic Test Luminaire".into(),
            "LUM-001".into(),
            "synthetic.ldt".into(),
            "2026-12-15".into(),
            "200".into(), // length
            "200".into(), // width
            "100".into(), // height
            "150".into(), // lum length
            "150".into(), // lum width
            "0".into(),   // C0
            "0".into(),   // C90
            "0".into(),   // C180
            "0".into(),   // C270
            "100".into(), // DFF
            "100".into(), // LORL
            format!("{}", spec.conv_factor),
            "0".into(), // tilt
            spec.lamp_sets.len().to_string(),
        ];
        for &(count, flux, watts) in spec.lamp_sets {
            lines.push(count.to_string());
            lines.push("Synthetic LED".into());
            lines.push(format!("{flux}"));
            lines.push("5600K".into());
            lines.push("90".into());
            lines.push(format!("{watts}"));
        }
        // 10 direct ratios
        for _ in 0..10 {
            lines.push("0.5".into());
        }
        for &c in spec.c_angles {
            lines.push(format!("{c}"));
        }
        for &g in spec.gamma_angles {
            lines.push(format!("{g}"));
        }
        for plane in spec.planes_cd_per_klm {
            for &v in *plane {
                lines.push(format!("{v}"));
            }
        }
        lines.join("\n") + "\n"
    }

    #[test]
    fn ldt_minimal_isym1_isotropic_and_multi_lamp_sets() {
        // Isotropic source: 1000 / (4*pi) cd/klm over 0..180 deg, total flux 10,000 lm across 2 lamp sets.
        let gammas: Vec<f32> = (0..=36).map(|i| i as f32 * 5.0).collect();
        let iso_cd_klm = 1000.0 / (4.0 * std::f32::consts::PI);
        let plane = vec![iso_cd_klm; gammas.len()];
        let ldt = build_ldt(&LdtFixture {
            isym: 1,
            mc: 1,
            c_angles: &[0.0],
            gamma_angles: &gammas,
            planes_cd_per_klm: &[&plane],
            lamp_sets: &[(-1, 6_000.0, 70.0), (1, 4_000.0, 50.0)],
            conv_factor: 1.0,
        });

        let phot = Photometry::parse_ldt(&ldt).expect("minimal Isym=1 LDT");
        assert_eq!(phot.source, "LDT");
        assert_eq!(phot.lumens, Some(10_000.0));
        assert_eq!(phot.watts, Some(120.0));
        assert_eq!(phot.horizontal_deg, vec![0.0]);
        assert_eq!(phot.candela.len(), 1);
        assert_eq!(phot.candela[0].len(), gammas.len());
        assert_eq!(phot.beam_angle_deg(), None);

        let integrated = phot.total_lumens();
        let rel_err = (integrated - 10_000.0).abs() / 10_000.0;
        assert!(rel_err < 0.01, "integrated {integrated} lm vs 10000 lm");
    }

    #[test]
    fn ldt_symmetry_modes_0_through_4() {
        let c4 = [0.0, 90.0, 180.0, 270.0];
        let g = [0.0, 45.0, 90.0];
        let p0 = [100.0, 50.0, 0.0];
        let p1 = [200.0, 100.0, 0.0];
        let p2 = [300.0, 150.0, 0.0];
        let p3 = [400.0, 200.0, 0.0];
        let lamps = [(1, 1000.0, 50.0)];

        // Isym=0: all 4 planes stored.
        let l0 = build_ldt(&LdtFixture {
            isym: 0,
            mc: 4,
            c_angles: &c4,
            gamma_angles: &g,
            planes_cd_per_klm: &[&p0, &p1, &p2, &p3],
            lamp_sets: &lamps,
            conv_factor: 1.0,
        });
        let f0 = parse_ldt(&l0).expect("Isym=0");
        assert_eq!(f0.horizontal_deg, vec![0.0, 90.0, 180.0, 270.0]);
        assert_eq!(f0.candela.len(), 4);
        assert_eq!(f0.beam_angle_deg(), Some(90.0));

        // Isym=1 with Mc=4: 4 C-angles in file, 1 intensity plane stored.
        let l1 = build_ldt(&LdtFixture {
            isym: 1,
            mc: 4,
            c_angles: &c4,
            gamma_angles: &g,
            planes_cd_per_klm: &[&p0],
            lamp_sets: &lamps,
            conv_factor: 2.0,
        });
        let f1 = parse_ldt(&l1).expect("Isym=1 Mc=4");
        assert_eq!(f1.horizontal_deg, vec![0.0]);
        assert_eq!(f1.candela, vec![vec![200.0, 100.0, 0.0]]);

        // Isym=2: Mc/2 + 1 = 3 planes (0, 90, 180).
        let l2 = build_ldt(&LdtFixture {
            isym: 2,
            mc: 4,
            c_angles: &c4,
            gamma_angles: &g,
            planes_cd_per_klm: &[&p0, &p1, &p2],
            lamp_sets: &lamps,
            conv_factor: 1.0,
        });
        let f2 = parse_ldt(&l2).expect("Isym=2");
        assert_eq!(f2.horizontal_deg, vec![0.0, 90.0, 180.0]);
        assert_eq!(f2.candela.len(), 3);

        // Isym=3: Mc/2 + 1 = 3 planes stored starting at 270° -> (270, 0, 90), reordered monotonically to (0, 90, 270).
        let l3 = build_ldt(&LdtFixture {
            isym: 3,
            mc: 4,
            c_angles: &c4,
            gamma_angles: &g,
            planes_cd_per_klm: &[&p3, &p0, &p1],
            lamp_sets: &lamps,
            conv_factor: 1.0,
        });
        let f3 = parse_ldt(&l3).expect("Isym=3");
        assert_eq!(f3.horizontal_deg, vec![0.0, 90.0, 270.0]);
        assert_eq!(f3.candela[0], vec![100.0, 50.0, 0.0]); // 0°
        assert_eq!(f3.candela[1], vec![200.0, 100.0, 0.0]); // 90°
        assert_eq!(f3.candela[2], vec![400.0, 200.0, 0.0]); // 270°

        // Isym=4: Mc/4 + 1 = 2 planes (0, 90).
        let l4 = build_ldt(&LdtFixture {
            isym: 4,
            mc: 4,
            c_angles: &c4,
            gamma_angles: &g,
            planes_cd_per_klm: &[&p0, &p1],
            lamp_sets: &lamps,
            conv_factor: 1.0,
        });
        let f4 = parse_ldt(&l4).expect("Isym=4");
        assert_eq!(f4.horizontal_deg, vec![0.0, 90.0]);
        assert_eq!(f4.candela.len(), 2);
    }

    #[test]
    fn zero_candela_returns_clean_profile_without_nan() {
        let ies = "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 3 1 1 2 0 0 0 1 1 10\n0 45 90\n0\n0 0 0\n";
        let phot = parse_ies(ies).expect("all-zero candela");
        assert_eq!(phot.axial_profile(), vec![(0.0, 0.0), (45.0, 0.0), (90.0, 0.0)]);
        assert_eq!(phot.beam_angle_deg(), None);
        assert_eq!(phot.field_angle_deg(), None);
        assert_eq!(phot.total_lumens(), 0.0);
    }

    #[test]
    fn malformed_ies_and_ldt_return_err_without_panicking() {
        let bad_ies_cases = [
            "",
            "IESNA:LM-63-2002\n[TEST] no tilt line\n",
            "IESNA:LM-63-9999\nTILT=NONE\n",
            // Non-finite candela (NaN / inf).
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 90\n0\nNaN 0\n",
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 90\n0\ninf 0\n",
            // Negative candela.
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 90\n0\n-5 0\n",
            // Count exceeds MAX_ANGLES (1001).
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 1001 1 1 2 0 0 0 1 1 10\n",
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1001 1 2 0 0 0 1 1 10\n",
            // Vertical angle out of range (>180 or <0).
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 181\n0\n100 0\n",
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n-1 90\n0\n100 0\n",
            // Non-monotonic angles (duplicate and decreasing).
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n45 45\n0\n100 0\n",
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n90 45\n0\n100 0\n",
            // Horizontal angle out of range (>360).
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 2 1 2 0 0 0 1 1 10\n0 90\n0 361\n100 0 100 0\n",
            // Truncated candela table.
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 90\n0\n100\n",
            // Extra trailing token.
            "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 2 1 1 2 0 0 0 1 1 10\n0 90\n0\n100 0 999\n",
        ];
        for (i, case) in bad_ies_cases.iter().enumerate() {
            assert!(parse_ies(case).is_err(), "IES malformed case #{i} unexpectedly succeeded");
        }

        let lamps = [(1, 1000.0, 10.0)];
        let mk = |isym, mc, c: &[f32], g: &[f32], p: &[&[f32]]| {
            build_ldt(&LdtFixture { isym, mc, c_angles: c, gamma_angles: g, planes_cd_per_klm: p, lamp_sets: &lamps, conv_factor: 1.0 })
        };

        // Malformed LDT cases.
        assert!(parse_ldt("").is_err());
        assert!(parse_ldt("Company\n1\n1\n").is_err()); // truncated
        assert!(parse_ldt(&mk(5, 1, &[0.0], &[0.0, 90.0], &[&[100.0, 0.0]])).is_err()); // invalid Isym
        assert!(parse_ldt(&mk(2, 3, &[0.0, 120.0, 240.0], &[0.0, 90.0], &[&[100.0, 0.0], &[100.0, 0.0]])).is_err()); // odd Mc for Isym=2
        assert!(parse_ldt(&mk(4, 2, &[0.0, 180.0], &[0.0, 90.0], &[&[100.0, 0.0]])).is_err()); // Mc%4!=0 for Isym=4
        assert!(parse_ldt(&mk(1, 1, &[0.0], &[90.0, 45.0], &[&[100.0, 0.0]])).is_err()); // non-monotonic gamma
        assert!(parse_ldt(&mk(1, 1, &[0.0], &[0.0, 90.0], &[&[-1.0, 0.0]])).is_err()); // negative intensity
        assert!(parse_ldt(&mk(1, 1, &[0.0], &[0.0, 90.0], &[&[f32::NAN, 0.0]])).is_err()); // NaN intensity
        assert!(parse_ldt("Co\n1\n1\n1001\n0\n2\n0\n").is_err()); // count > 1000
    }
}
