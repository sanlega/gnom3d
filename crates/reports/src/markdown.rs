use std::collections::BTreeSet;
use std::fmt::Write as _;

use gnom3d_core::Scene;

use crate::{EquipmentKind, checks, equipment, fmt_num, patch_sheet};

const PHASE_VOLTAGE_V: f32 = 230.0;

/// Escape a Markdown table cell so pipes and newlines do not break columns.
fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|").replace('\r', "").replace('\n', " ")
}

/// Escape a single CSV field according to RFC 4180 (with `;` as the separator).
pub(crate) fn csv_escape(field: &str) -> String {
    if field.contains([';', ',', '"', '\r', '\n']) { format!("\"{}\"", field.replace('"', "\"\"")) } else { field.to_owned() }
}

/// Generate a Spanish technical rider in Markdown from `scene` and project `name`.
///
/// Only states facts present in `scene`. Power and weight values derived from
/// `DataSource::Estimated` fixture types are explicitly labelled as estimates.
pub fn rider_markdown(name: &str, scene: &Scene) -> String {
    let equip = equipment(scene);
    let patch = patch_sheet(scene);
    let check_list = checks(scene);

    let total_fixtures = patch.len();
    let patched_fixtures = patch.iter().filter(|p| p.patch.is_some()).count();
    let unpatched_fixtures = total_fixtures - patched_fixtures;

    let universes: BTreeSet<u16> = patch.iter().filter_map(|p| p.patch.map(|a| a.universe)).collect();

    let mut total_power_w = 0.0f32;
    let mut total_weight_kg = 0.0f32;
    let mut any_estimated = false;
    let mut unknown_fixture_count = 0usize;
    let mut known_fixture_count = 0usize;

    for line in &equip {
        if line.kind == EquipmentKind::Fixture {
            if let (Some(p), Some(w)) = (line.total_power_w, line.total_weight_kg) {
                total_power_w += p;
                total_weight_kg += w;
                known_fixture_count += line.count;
                if line.estimated {
                    any_estimated = true;
                }
            } else {
                unknown_fixture_count += line.count;
            }
        }
    }

    let mut out = String::new();
    let title = name.trim();
    if title.is_empty() {
        let _ = writeln!(out, "# Rider técnico");
    } else {
        let _ = writeln!(out, "# Rider técnico — {title}");
    }
    let _ = writeln!(out);

    // Summary section (counts only, no placeholders or invented dates).
    let _ = writeln!(out, "## Resumen");
    let _ = writeln!(out);
    let _ = writeln!(out, "- Objetos totales en escena: {}", scene.objects.len());
    let _ = writeln!(out, "- Luminarias: {total_fixtures} ({patched_fixtures} parcheadas, {unpatched_fixtures} sin parchear)");
    if universes.is_empty() {
        let _ = writeln!(out, "- Universos DMX en uso: ninguno");
    } else {
        let list = universes.iter().map(|u| format!("U{u}")).collect::<Vec<_>>().join(", ");
        let _ = writeln!(out, "- Universos DMX en uso ({}): {list}", universes.len());
    }

    let non_fixtures = scene.objects.len().saturating_sub(total_fixtures);
    let _ = writeln!(out, "- Estructuras y cámaras: {non_fixtures}");

    if known_fixture_count > 0 {
        let current_a = total_power_w / PHASE_VOLTAGE_V;
        let est_tag = if any_estimated { " (estimado)" } else { "" };
        let missing_note = if unknown_fixture_count > 0 {
            format!("; excluye {unknown_fixture_count} luminaria(s) de tipo desconocido")
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "- Potencia eléctrica de luminarias{est_tag}: {:.0} W ({:.1} A en fase de 230 V, estimación lineal I = P/230{missing_note})",
            total_power_w, current_a
        );
        let _ = writeln!(out, "- Peso total de luminarias{est_tag}: {} kg{missing_note}", fmt_num(total_weight_kg));
    }
    let _ = writeln!(out);

    // Equipment section.
    let _ = writeln!(out, "## Listado de equipo");
    let _ = writeln!(out);
    if equip.is_empty() {
        let _ = writeln!(out, "La escena no contiene objetos.");
    } else {
        let _ = writeln!(
            out,
            "| Categoría | Cantidad | Modelo / especificación | Fabricante | Potencia total (W) | Peso total (kg) | Origen |"
        );
        let _ = writeln!(out, "| --- | ---: | --- | --- | ---: | ---: | --- |");
        for line in &equip {
            let mfr = line.manufacturer.as_deref().unwrap_or("—");
            let power = match line.total_power_w {
                Some(p) if line.estimated => format!("{p:.0} W (est.)"),
                Some(p) => format!("{p:.0} W"),
                None => "—".to_owned(),
            };
            let weight = match line.total_weight_kg {
                Some(w) if line.estimated => format!("{} kg (est.)", fmt_num(w)),
                Some(w) => format!("{} kg", fmt_num(w)),
                None => "—".to_owned(),
            };
            let origin = match line.kind {
                EquipmentKind::Fixture if line.total_power_w.is_none() => "Desconocido",
                EquipmentKind::Fixture if line.estimated => "Estimados",
                EquipmentKind::Fixture => "Biblioteca",
                _ => "Escena",
            };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} |",
                md_cell(line.kind.label()),
                line.count,
                md_cell(&line.model),
                md_cell(mfr),
                power,
                weight,
                origin
            );
        }
        if any_estimated {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "> Nota: los datos marcados como estimados proceden de tipos genéricos de la biblioteca de GNOM3D, no de hojas de fabricante."
            );
        }
    }
    let _ = writeln!(out);

    // Patch sheet section.
    let _ = writeln!(out, "## Hoja de patch DMX");
    let _ = writeln!(out);
    if patch.is_empty() {
        let _ = writeln!(out, "La escena no contiene luminarias.");
    } else {
        let _ = writeln!(out, "| Dirección | Luminaria | Modelo | Modo | Canales | Conflicto |");
        let _ = writeln!(out, "| --- | --- | --- | --- | ---: | --- |");
        for line in &patch {
            let addr = line.address.as_deref().unwrap_or("Sin parchear");
            let fp = line.footprint.map_or_else(|| "—".to_owned(), |n| n.to_string());
            let conflict = line.conflict.as_deref().unwrap_or("—");
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                md_cell(addr),
                md_cell(&line.name),
                md_cell(&line.model),
                md_cell(&line.mode),
                fp,
                md_cell(conflict)
            );
        }
    }
    let _ = writeln!(out);

    // Checks section.
    let _ = writeln!(out, "## Comprobaciones");
    let _ = writeln!(out);
    if check_list.is_empty() {
        let _ = writeln!(out, "Sin comprobaciones que mostrar.");
    } else {
        for c in &check_list {
            let _ = writeln!(out, "- **{}**: {}", c.severity.label(), c.message);
        }
    }

    out
}

/// Export the DMX patch sheet as CSV for spreadsheets and consoles: UTF-8 with BOM, `;`-separated
/// (what Excel opens in columns with a Spanish locale), universe and channel in separate numeric
/// columns (a `1.045` cell would be read as the number 1045), and the hang position.
pub fn patch_csv(scene: &Scene) -> String {
    let mut out = String::from("\u{feff}");
    let header = ["Universo", "Canal", "Luminaria", "Modelo", "Modo", "Canales", "Posición", "Conflicto"];
    out.push_str(&header.iter().map(|h| csv_escape(h)).collect::<Vec<_>>().join(";"));
    out.push_str("\r\n");

    for line in patch_sheet(scene) {
        let (universe, channel) = line.patch.map_or((String::new(), String::new()), |p| (p.universe.to_string(), p.address.to_string()));
        let fp = line.footprint.map_or_else(String::new, |n| n.to_string());
        let position = scene.get(line.id).and_then(|o| o.parent).and_then(|p| scene.get(p)).map_or_else(String::new, |p| p.name.clone());
        let conflict = match (&line.conflict, line.patch) {
            (Some(c), _) => c.clone(),
            (None, None) => "Sin parchear".to_owned(),
            (None, Some(_)) => String::new(),
        };
        let fields = [&universe, &channel, &line.name, &line.model, &line.mode, &fp, &position, &conflict];
        out.push_str(&fields.iter().map(|f| csv_escape(f)).collect::<Vec<_>>().join(";"));
        out.push_str("\r\n");
    }

    out
}
