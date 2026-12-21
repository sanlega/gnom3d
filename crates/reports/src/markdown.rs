use std::collections::BTreeSet;
use std::fmt::Write as _;

use gnom3d_core::Scene;
use gnom3d_i18n::{Language, t, tf};

use crate::{EquipmentKind, checks, equipment, fmt_num, patch_sheet};

const PHASE_VOLTAGE_V: f32 = 230.0;

/// Escape a Markdown table cell so pipes and newlines do not break columns.
fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|").replace('\r', "").replace('\n', " ")
}

/// Escape a single CSV field according to RFC 4180 (quoted when it holds `;` or `,`).
pub(crate) fn csv_escape(field: &str) -> String {
    if field.contains([';', ',', '"', '\r', '\n']) { format!("\"{}\"", field.replace('"', "\"\"")) } else { field.to_owned() }
}

/// Generate a technical rider in Markdown, in the current language, from `scene` and project `name`.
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
        let _ = writeln!(out, "{}", t!("# Technical rider"));
    } else {
        let _ = writeln!(out, "{}", tf!("# Technical rider — {title}", title = title));
    }
    let _ = writeln!(out);

    // Summary section (counts only, no placeholders or invented dates).
    let _ = writeln!(out, "{}", t!("## Summary"));
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", tf!("- Objects in the scene: {n}", n = scene.objects.len()));
    let _ = writeln!(
        out,
        "{}",
        tf!(
            "- Fixtures: {total} ({patched} patched, {unpatched} not patched)",
            total = total_fixtures,
            patched = patched_fixtures,
            unpatched = unpatched_fixtures
        )
    );
    if universes.is_empty() {
        let _ = writeln!(out, "{}", t!("- DMX universes in use: none"));
    } else {
        let list = universes.iter().map(|u| format!("U{u}")).collect::<Vec<_>>().join(", ");
        let _ = writeln!(out, "{}", tf!("- DMX universes in use ({n}): {list}", n = universes.len(), list = list));
    }

    let non_fixtures = scene.objects.len().saturating_sub(total_fixtures);
    let _ = writeln!(out, "{}", tf!("- Structures and cameras: {n}", n = non_fixtures));

    if known_fixture_count > 0 {
        let current_a = total_power_w / PHASE_VOLTAGE_V;
        let est_tag = if any_estimated { t!(" (estimated)") } else { "" };
        let missing_note = if unknown_fixture_count > 0 {
            tf!("; excludes {n} fixture(s) of unknown type", n = unknown_fixture_count)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "{}",
            tf!(
                "- Fixture electrical power{est}: {w} W ({a} A on a 230 V phase, linear estimate I = P/230{missing})",
                est = est_tag,
                w = format!("{total_power_w:.0}"),
                a = format!("{current_a:.1}"),
                missing = missing_note
            )
        );
        let _ = writeln!(
            out,
            "{}",
            tf!("- Total fixture weight{est}: {kg} kg{missing}", est = est_tag, kg = fmt_num(total_weight_kg), missing = missing_note)
        );
    }
    let _ = writeln!(out);

    // Equipment section.
    let _ = writeln!(out, "{}", t!("## Equipment list"));
    let _ = writeln!(out);
    if equip.is_empty() {
        let _ = writeln!(out, "{}", t!("The scene has no objects."));
    } else {
        let _ = writeln!(
            out,
            "{}",
            t!("| Category | Qty | Model / specification | Manufacturer | Total power (W) | Total weight (kg) | Source |")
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
                EquipmentKind::Fixture if line.total_power_w.is_none() => t!("Unknown"),
                EquipmentKind::Fixture if line.estimated => t!("Estimated data"),
                EquipmentKind::Fixture => t!("Library"),
                _ => t!("Scene"),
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
                "{}",
                t!("> Note: data marked as estimated come from generic types in the GNOM3D library, not from manufacturer data sheets.")
            );
        }
    }
    let _ = writeln!(out);

    // Patch sheet section.
    let _ = writeln!(out, "{}", t!("## DMX patch sheet"));
    let _ = writeln!(out);
    if patch.is_empty() {
        let _ = writeln!(out, "{}", t!("The scene has no fixtures."));
    } else {
        let _ = writeln!(out, "{}", t!("| Address | Fixture | Model | Mode | Channels | Conflict |"));
        let _ = writeln!(out, "| --- | --- | --- | --- | ---: | --- |");
        for line in &patch {
            let addr = line.address.as_deref().unwrap_or(t!("Not patched"));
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
    let _ = writeln!(out, "{}", t!("## Checks"));
    let _ = writeln!(out);
    if check_list.is_empty() {
        let _ = writeln!(out, "{}", t!("No checks to show."));
    } else {
        for c in &check_list {
            let _ = writeln!(out, "- **{}**: {}", c.severity.label(), c.message);
        }
    }

    out
}

/// Export the DMX patch sheet as CSV for spreadsheets and consoles, in the current language: UTF-8
/// with BOM, `;`-separated in Spanish (what Excel opens in columns with a Spanish locale, where `,`
/// is the decimal mark) and `,`-separated in English, universe and channel in separate numeric
/// columns (a `1.045` cell would be read as the number 1045), and the hang position. Every number
/// in it is a whole number, so the decimal mark never matters.
pub fn patch_csv(scene: &Scene) -> String {
    let sep = if gnom3d_i18n::language() == Language::Spanish { ";" } else { "," };
    let mut out = String::from("\u{feff}");
    // One text, so the column names translate together.
    let header = t!("Universe,Channel,Fixture,Model,Mode,Channels,Position,Conflict");
    out.push_str(&header.split(',').map(csv_escape).collect::<Vec<_>>().join(sep));
    out.push_str("\r\n");

    for line in patch_sheet(scene) {
        let (universe, channel) = line.patch.map_or((String::new(), String::new()), |p| (p.universe.to_string(), p.address.to_string()));
        let fp = line.footprint.map_or_else(String::new, |n| n.to_string());
        let position = scene.get(line.id).and_then(|o| o.parent).and_then(|p| scene.get(p)).map_or_else(String::new, |p| p.name.clone());
        let conflict = match (&line.conflict, line.patch) {
            (Some(c), _) => c.clone(),
            (None, None) => t!("Not patched").to_owned(),
            (None, Some(_)) => String::new(),
        };
        let fields = [&universe, &channel, &line.name, &line.model, &line.mode, &fp, &position, &conflict];
        out.push_str(&fields.iter().map(|f| csv_escape(f)).collect::<Vec<_>>().join(sep));
        out.push_str("\r\n");
    }

    out
}
