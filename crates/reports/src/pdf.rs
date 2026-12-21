//! Print-ready PDF: the technical dossier (A4: cover with contents, equipment, DMX patch by
//! universe, truss loads, checks) followed by the plan and the front elevation (A3 landscape), and
//! the drawings alone. Pages are laid out as SVG in points and converted with krilla; text uses the
//! system's fonts. Every fixture type keeps one letter and one colour on every page and drawing.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use gnom3d_core::{ObjectKind, Scene};
use gnom3d_i18n::{t, tf};
use krilla::Document;
use krilla::geom::Size;
use krilla::page::PageSettings;
use krilla_svg::{SurfaceExt, SvgSettings};

use crate::svg::{A3_H, A3_W, FONT, PlotView, drawing_svg, escape_xml, fit, fixture_types, series, type_color, type_letter, wrap};
use crate::{DocInfo, EquipmentKind, PHASE_VOLTAGE_V, Severity, checks, checks_with, equipment, fmt_num, patch_sheet, truss_loads};

const A4_W: f32 = 595.28;
const A4_H: f32 = 841.89;
const LEFT: f32 = 42.0;
const RIGHT: f32 = A4_W - 42.0;
const TOP: f32 = 76.0;
const BOTTOM: f32 = A4_H - 54.0;
const ROW: f32 = 14.0;
const ACCENT: &str = "#1f2a44";
const SOFT: &str = "#eef1f6";

/// Numbered section titles and the index of their first page.
type Toc = Vec<(String, usize)>;

/// A column: title, width (points), right-aligned.
type Col = (&'static str, f32, bool);

/// Column titles translated as one text (`|`-separated), so they stay consistent.
fn titles(joined: &'static str) -> Vec<&'static str> {
    joined.split('|').collect()
}

#[derive(Clone, Copy, Default)]
struct RowStyle {
    shade: bool,
    alert: bool,
    bold: bool,
    /// Legend index of the fixture type: a colour strip and a letter chip in the first column.
    chip: Option<usize>,
}

/// A4 pages laid out top to bottom; header, footer and page numbers are added at the end.
struct Flow {
    pages: Vec<(String, String)>, // (section, body)
    y: f32,
    section: String,
    /// (numbered title, index of its first page)
    toc: Vec<(String, usize)>,
}

impl Flow {
    fn new() -> Self {
        Self { pages: Vec::new(), y: BOTTOM, section: String::new(), toc: Vec::new() }
    }

    fn page(&mut self) {
        self.pages.push((self.section.clone(), String::new()));
        self.y = TOP;
    }

    fn body(&mut self) -> &mut String {
        if self.pages.is_empty() {
            self.page();
        }
        &mut self.pages.last_mut().expect("a page").1
    }

    /// Starts a numbered section on a new page.
    fn section(&mut self, title: &str) {
        let n = self.toc.len() + 1;
        self.section = title.to_owned();
        self.page();
        self.toc.push((title.to_owned(), self.pages.len() - 1));
        let y = self.y + 14.0;
        let _ = writeln!(
            self.body(),
            "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"18\" font-weight=\"bold\" fill=\"{ACCENT}\">{n}</text>\
<text x=\"{}\" y=\"{y}\" font-size=\"18\" font-weight=\"bold\">{}</text>\
<line x1=\"{LEFT}\" y1=\"{}\" x2=\"{RIGHT}\" y2=\"{}\" stroke=\"#c9ced8\" stroke-width=\"0.6\"/>",
            LEFT + 24.0,
            escape_xml(title),
            y + 9.0,
            y + 9.0
        );
        self.y += 36.0;
    }

    fn heading(&mut self, text: &str) {
        if self.y + 22.0 + ROW * 3.0 > BOTTOM {
            self.page();
        }
        let y = self.y + 12.0;
        let _ = writeln!(self.body(), "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"11\" font-weight=\"bold\">{}</text>", escape_xml(text));
        self.y += 19.0;
    }

    fn paragraph(&mut self, text: &str, size: f32, color: &str) {
        for line in wrap(text, size, false, RIGHT - LEFT) {
            if self.y + size * 1.45 > BOTTOM {
                self.page();
            }
            let y = self.y + size;
            let _ =
                writeln!(self.body(), "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"{size}\" fill=\"{color}\">{}</text>", escape_xml(&line));
            self.y += size * 1.45;
        }
    }

    fn table_header(&mut self, cols: &[Col]) {
        let y = self.y;
        let _ =
            writeln!(self.body(), "<rect x=\"{LEFT}\" y=\"{y}\" width=\"{}\" height=\"{}\" fill=\"{ACCENT}\"/>", RIGHT - LEFT, ROW + 1.0);
        let mut x = LEFT;
        let mut s = String::new();
        for (title, w, right) in cols {
            let (tx, anchor) = if *right { (x + w - 5.0, "end") } else { (x + 5.0, "start") };
            let _ = write!(
                s,
                "<text x=\"{tx}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\" fill=\"#fff\" text-anchor=\"{anchor}\">{title}</text>",
                y + 10.0
            );
            x += w;
        }
        let _ = writeln!(self.body(), "{s}");
        self.y += ROW + 1.0;
    }

    fn row(&mut self, cols: &[Col], cells: &[String], style: RowStyle) {
        if self.y + ROW > BOTTOM {
            self.page();
            self.table_header(cols);
        }
        let y = self.y;
        let mut s = String::new();
        let bg = if style.alert {
            Some("#fbe3e1")
        } else if style.bold {
            Some(SOFT)
        } else if style.shade {
            Some("#f6f7f9")
        } else {
            None
        };
        if let Some(bg) = bg {
            let _ = write!(s, "<rect x=\"{LEFT}\" y=\"{y}\" width=\"{}\" height=\"{ROW}\" fill=\"{bg}\"/>", RIGHT - LEFT);
        }
        let _ =
            write!(s, "<line x1=\"{LEFT}\" y1=\"{}\" x2=\"{RIGHT}\" y2=\"{}\" stroke=\"#e3e6ec\" stroke-width=\"0.4\"/>", y + ROW, y + ROW);
        if let Some(i) = style.chip {
            let (fill, ink) = type_color(i);
            let _ = write!(
                s,
                "<rect x=\"{LEFT}\" y=\"{y}\" width=\"3\" height=\"{ROW}\" fill=\"{fill}\"/>\
<rect x=\"{}\" y=\"{}\" width=\"18\" height=\"10\" rx=\"2\" fill=\"{fill}\"/>\
<text x=\"{}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\" fill=\"{ink}\" text-anchor=\"middle\">{}</text>",
                LEFT + 7.0,
                y + 2.0,
                LEFT + 16.0,
                y + 9.6,
                type_letter(i)
            );
        }
        let weight = if style.bold { " font-weight=\"bold\"" } else { "" };
        let mut x = LEFT;
        for (k, ((_, w, right), cell)) in cols.iter().zip(cells).enumerate() {
            if !(k == 0 && style.chip.is_some()) {
                let text = escape_xml(&fit(cell, 7.5, style.bold, w - 10.0));
                let (tx, anchor) = if *right { (x + w - 5.0, "end") } else { (x + 5.0, "start") };
                let _ = write!(s, "<text x=\"{tx}\" y=\"{}\" font-size=\"7.5\"{weight} text-anchor=\"{anchor}\">{text}</text>", y + 9.8);
            }
            x += w;
        }
        let _ = writeln!(self.body(), "{s}");
        self.y += ROW;
    }

    fn gap(&mut self, h: f32) {
        self.y += h;
    }
}

/// Header and footer around a laid-out A4 body.
fn a4_page(info: &DocInfo, section: &str, body: &str, n: usize, total: usize) -> String {
    let brand = match &info.logo {
        Some(logo) => logo.svg_image(LEFT, 20.0, 110.0, 20.0, "xMinYMid"),
        None => format!(
            "<text x=\"{LEFT}\" y=\"34\" font-size=\"9\" font-weight=\"bold\">{}</text>",
            escape_xml(&fit(&info.show, 9.0, true, 260.0))
        ),
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{A4_W}\" height=\"{A4_H}\" viewBox=\"0 0 {A4_W} {A4_H}\" font-family=\"{FONT}\">\
<rect width=\"{A4_W}\" height=\"{A4_H}\" fill=\"#fff\"/>\
{brand}\
<text x=\"{RIGHT}\" y=\"34\" font-size=\"8\" text-anchor=\"end\" fill=\"#555\">{right}</text>\
<line x1=\"{LEFT}\" y1=\"46\" x2=\"{RIGHT}\" y2=\"46\" stroke=\"{ACCENT}\" stroke-width=\"1\"/>\
{body}\
<line x1=\"{LEFT}\" y1=\"{fy}\" x2=\"{RIGHT}\" y2=\"{fy}\" stroke=\"#c9ced8\" stroke-width=\"0.5\"/>\
<text x=\"{LEFT}\" y=\"{ty}\" font-size=\"7\" fill=\"#666\">{footer}</text>\
<text x=\"{RIGHT}\" y=\"{ty}\" font-size=\"7\" fill=\"#666\" text-anchor=\"end\">{page}</text></svg>",
        footer = tf!(
            "Technical dossier · {show} · {date}",
            show = escape_xml(&fit(&info.show, 7.0, false, 300.0)),
            date = escape_xml(&info.date)
        ),
        page = tf!("Page {n} of {total}", n = n, total = total),
        right = escape_xml(&fit(&format!("{} · {section}", info.show), 8.0, false, 300.0)),
        fy = A4_H - 38.0,
        ty = A4_H - 26.0,
    )
}

/// Natural order for names like "Halo 2" < "Halo 10".
fn natural_key(name: &str) -> (String, u64) {
    let base = series(name);
    if base.is_empty() {
        (name.to_owned(), 0)
    } else {
        (base, name[name.trim_end_matches(|c: char| c.is_ascii_digit()).len()..].parse().unwrap_or(0))
    }
}

/// The cover: logo, title, key figures, status and contents.
fn cover(info: &DocInfo, scene: &Scene, toc: &[(String, usize)], total: usize) -> String {
    let equip = equipment(scene);
    let patch = patch_sheet(scene);
    let found = checks(scene);
    let types = fixture_types(scene);
    let fixtures: Vec<_> = equip.iter().filter(|l| l.kind == EquipmentKind::Fixture).collect();
    let power: f32 = fixtures.iter().filter_map(|l| l.total_power_w).sum();
    let weight: f32 = fixtures.iter().filter_map(|l| l.total_weight_kg).sum();
    let est = if fixtures.iter().any(|l| l.estimated) { " (est.)" } else { "" };
    let universes: std::collections::BTreeSet<u16> = patch.iter().filter_map(|l| l.patch.map(|p| p.universe)).collect();
    let unpatched = patch.iter().filter(|l| l.patch.is_none()).count();

    let mut s = String::new();
    let _ = write!(s, "<rect width=\"{A4_W}\" height=\"12\" fill=\"{ACCENT}\"/>");
    if let Some(logo) = &info.logo {
        s.push_str(&logo.svg_image(LEFT, 56.0, 220.0, 90.0, "xMinYMid"));
    }
    let mut y = 300.0;
    let _ = write!(
        s,
        "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"10\" font-weight=\"bold\" letter-spacing=\"1.6\" fill=\"{ACCENT}\">{}</text>",
        t!("LIGHTING TECHNICAL DOSSIER")
    );
    y += 40.0;
    for l in wrap(&info.show, 30.0, true, RIGHT - LEFT).iter().take(3) {
        let _ = write!(s, "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"30\" font-weight=\"bold\">{}</text>", escape_xml(l));
        y += 36.0;
    }
    let _ = write!(
        s,
        "<text x=\"{LEFT}\" y=\"{}\" font-size=\"10\" fill=\"#555\">{}</text>",
        y - 8.0,
        tf!("Issue date: {date}", date = escape_xml(&info.date))
    );
    y += 18.0;

    let cards = [
        (t!("FIXTURES"), scene.fixtures().count().to_string(), tf!("{n} types", n = types.len())),
        (
            t!("DMX UNIVERSES"),
            universes.len().to_string(),
            if unpatched > 0 { tf!("{n} not patched", n = unpatched) } else { t!("all patched").to_owned() },
        ),
        (
            t!("POWER"),
            format!("{} kW", fmt_num((power / 100.0).round() / 10.0)),
            tf!("{a} A at {v} V{est}", a = format!("{:.0}", power / PHASE_VOLTAGE_V), v = format!("{PHASE_VOLTAGE_V:.0}"), est = est),
        ),
        (t!("WEIGHT"), format!("{weight:.0} kg"), tf!("fixtures{est}", est = est)),
    ];
    let cw = (RIGHT - LEFT - 18.0) / 4.0;
    for (i, (k, v, sub)) in cards.iter().enumerate() {
        let x = LEFT + i as f32 * (cw + 6.0);
        let _ = write!(
            s,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{cw}\" height=\"66\" fill=\"{SOFT}\"/><rect x=\"{x}\" y=\"{y}\" width=\"3\" height=\"66\" fill=\"{ACCENT}\"/>\
<text x=\"{}\" y=\"{}\" font-size=\"6.5\" font-weight=\"bold\" letter-spacing=\"0.8\" fill=\"#555\">{k}</text>\
<text x=\"{}\" y=\"{}\" font-size=\"20\" font-weight=\"bold\">{}</text>\
<text x=\"{}\" y=\"{}\" font-size=\"7\" fill=\"#555\">{}</text>",
            x + 11.0,
            y + 16.0,
            x + 11.0,
            y + 41.0,
            escape_xml(v),
            x + 11.0,
            y + 56.0,
            escape_xml(&fit(sub, 7.0, false, cw - 16.0))
        );
    }
    y += 88.0;

    let errors = found.iter().filter(|c| c.severity == Severity::Error).count();
    let warnings = found.iter().filter(|c| c.severity == Severity::Aviso).count();
    let (color, status) = match (errors, warnings) {
        (0, 0) => ("#2f9e44", t!("Checks: no errors or warnings.").to_owned()),
        (0, w) => ("#c77700", tf!("Checks: {w} warning(s). See the checks section.", w = w)),
        (e, w) => ("#b3261e", tf!("Checks: {e} error(s) and {w} warning(s). See the checks section.", e = e, w = w)),
    };
    let _ = write!(
        s,
        "<circle cx=\"{}\" cy=\"{}\" r=\"4\" fill=\"{color}\"/><text x=\"{}\" y=\"{y}\" font-size=\"9\" font-weight=\"bold\" fill=\"{color}\">{}</text>",
        LEFT + 4.0,
        y - 3.2,
        LEFT + 14.0,
        escape_xml(&status)
    );
    y += 44.0;

    let _ = write!(
        s,
        "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"9\" font-weight=\"bold\" letter-spacing=\"1.2\" fill=\"{ACCENT}\">{}</text>",
        t!("CONTENTS")
    );
    y += 8.0;
    let mut entries: Vec<(String, String, usize)> =
        toc.iter().enumerate().map(|(i, (t, p))| ((i + 1).to_string(), t.clone(), p + 2)).collect();
    entries.push(("A3".to_owned(), PlotView::Top.title().to_owned(), total - 1));
    entries.push(("A3".to_owned(), PlotView::Front.title().to_owned(), total));
    for (num, title, page) in entries {
        y += 18.0;
        let tw = crate::svg::text_w(&title, 10.0, false);
        let _ = write!(
            s,
            "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"9\" font-weight=\"bold\" fill=\"{ACCENT}\">{num}</text>\
<text x=\"{}\" y=\"{y}\" font-size=\"10\">{}</text>\
<line x1=\"{}\" y1=\"{y}\" x2=\"{}\" y2=\"{y}\" stroke=\"#9aa3b2\" stroke-width=\"0.6\" stroke-dasharray=\"0.6 2.4\" stroke-linecap=\"round\"/>\
<text x=\"{RIGHT}\" y=\"{y}\" font-size=\"10\" text-anchor=\"end\">{page}</text>",
            LEFT + 26.0,
            escape_xml(&title),
            LEFT + 30.0 + tw,
            RIGHT - 18.0
        );
    }

    let note = wrap(
        t!(
            "Made with GNOM3D. Power and weight of generic library types are estimates (marked with *): confirm with the supplier and check on site."
        ),
        7.0,
        false,
        RIGHT - LEFT,
    );
    for (i, l) in note.iter().enumerate() {
        let _ =
            write!(s, "<text x=\"{LEFT}\" y=\"{}\" font-size=\"7\" fill=\"#777\">{}</text>", A4_H - 44.0 + 9.0 * i as f32, escape_xml(l));
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{A4_W}\" height=\"{A4_H}\" viewBox=\"0 0 {A4_W} {A4_H}\" font-family=\"{FONT}\">\
<rect width=\"{A4_W}\" height=\"{A4_H}\" fill=\"#fff\"/>{s}</svg>"
    )
}

/// The dossier's A4 pages after the cover, as (section, body), and the contents.
fn dossier_pages(scene: &Scene) -> (Vec<(String, String)>, Toc) {
    let mut f = Flow::new();
    let equip = equipment(scene);
    let patch = patch_sheet(scene);
    let found = checks_with(scene, false);
    let types = fixture_types(scene);
    let index_of: BTreeMap<&str, usize> = types.iter().enumerate().map(|(i, (t, _))| (t.as_str(), i)).collect();
    let worlds = scene.world_transforms();

    // 1. Equipment.
    f.section(t!("Equipment"));
    f.heading(t!("Luminaires"));
    let h = titles(t!("Type|Qty|Model|Manufacturer|W / unit|Power|Weight"));
    let cols: [Col; 7] = [
        (h[0], 34.0, false),
        (h[1], 34.0, true),
        (h[2], 172.0, false),
        (h[3], 76.0, false),
        (h[4], 56.0, true),
        (h[5], 66.0, true),
        (h[6], 73.28, true),
    ];
    f.table_header(&cols);
    let mut fixtures: Vec<_> = equip.iter().filter(|l| l.kind == EquipmentKind::Fixture).collect();
    fixtures.sort_by_key(|l| l.type_id.as_deref().and_then(|t| index_of.get(t)).copied().unwrap_or(usize::MAX));
    let (mut n, mut power, mut weight) = (0, 0.0, 0.0);
    for (i, l) in fixtures.iter().enumerate() {
        let mark = if l.estimated { " *" } else { "" };
        n += l.count;
        power += l.total_power_w.unwrap_or(0.0);
        weight += l.total_weight_kg.unwrap_or(0.0);
        let cells = [
            String::new(),
            l.count.to_string(),
            l.model.clone(),
            l.manufacturer.clone().unwrap_or_else(|| "—".to_owned()),
            l.total_power_w.map_or_else(|| "—".to_owned(), |w| format!("{:.0} W", w / l.count.max(1) as f32)),
            l.total_power_w.map_or_else(|| "—".to_owned(), |w| format!("{w:.0} W{mark}")),
            l.total_weight_kg.map_or_else(|| "—".to_owned(), |w| format!("{w:.0} kg{mark}")),
        ];
        let chip = l.type_id.as_deref().and_then(|t| index_of.get(t)).copied();
        f.row(&cols, &cells, RowStyle { shade: i % 2 == 1, chip, ..Default::default() });
    }
    if !fixtures.is_empty() {
        let cells = [
            String::new(),
            n.to_string(),
            t!("Total fixtures").to_owned(),
            String::new(),
            String::new(),
            format!("{power:.0} W"),
            format!("{weight:.0} kg"),
        ];
        f.row(&cols, &cells, RowStyle { bold: true, ..Default::default() });
        f.gap(4.0);
        f.paragraph(
            &tf!(
                "{kw} kW in total: {a} A on one {v} V phase (I = P / 230), or about {a3} A per phase spread over three phases. * Estimated: generic library type, not a manufacturer data sheet.",
                kw = fmt_num((power / 100.0).round() / 10.0),
                a = format!("{:.0}", power / PHASE_VOLTAGE_V),
                v = format!("{PHASE_VOLTAGE_V:.0}"),
                a3 = format!("{:.0}", power / PHASE_VOLTAGE_V / 3.0)
            ),
            7.0,
            "#555",
        );
    }
    let others: Vec<_> = equip.iter().filter(|l| l.kind != EquipmentKind::Fixture).collect();
    if !others.is_empty() {
        f.gap(10.0);
        f.heading(t!("Scenery, structures and other equipment"));
        let h = titles(t!("Qty|Item|Class"));
        let cols: [Col; 3] = [(h[0], 44.0, true), (h[1], 330.0, false), (h[2], 137.28, false)];
        f.table_header(&cols);
        for (i, l) in others.iter().enumerate() {
            f.row(
                &cols,
                &[l.count.to_string(), l.model.clone(), l.kind.label().to_owned()],
                RowStyle { shade: i % 2 == 1, ..Default::default() },
            );
        }
    }

    // 2. Patch by universe.
    f.section(t!("DMX patch sheet"));
    f.paragraph(
        t!("Sorted by universe and address. Each type keeps the same colour and letter as in the equipment list and the drawings."),
        8.0,
        "#555",
    );
    f.gap(4.0);
    let h = titles(t!("Type|Address|Name|Model|Mode|Ch|Position"));
    let cols: [Col; 7] = [
        (h[0], 34.0, false),
        (h[1], 50.0, false),
        (h[2], 100.0, false),
        (h[3], 156.0, false),
        (h[4], 60.0, false),
        (h[5], 24.0, true),
        (h[6], 87.28, false),
    ];
    let mut groups: BTreeMap<Option<u16>, Vec<&crate::PatchLine>> = BTreeMap::new();
    for l in &patch {
        groups.entry(l.patch.map(|p| p.universe)).or_default().push(l);
    }
    let order = groups.keys().copied().filter(Option::is_some).chain(groups.contains_key(&None).then_some(None)).collect::<Vec<_>>();
    for key in order {
        let rows = &groups[&key];
        let used: u32 = rows.iter().filter_map(|l| l.footprint).map(u32::from).sum();
        match key {
            Some(u) => {
                f.heading(&tf!("Universe {u}", u = u));
                // Channel use bar beside the heading.
                let (bw, by) = (150.0, f.y - 13.0);
                let fill = (used as f32 / 512.0).min(1.0) * bw;
                let color = if used > 512 { "#b3261e" } else { ACCENT };
                let _ = write!(
                    f.body(),
                    "<text x=\"{}\" y=\"{}\" font-size=\"7.5\" fill=\"#555\" text-anchor=\"end\">{}</text>\
<rect x=\"{}\" y=\"{by}\" width=\"{bw}\" height=\"6\" fill=\"#e3e6ec\"/><rect x=\"{}\" y=\"{by}\" width=\"{fill:.2}\" height=\"6\" fill=\"{color}\"/>",
                    RIGHT - bw - 8.0,
                    by + 6.0,
                    tf!("{n} unit(s) · {used} of 512 channels", n = rows.len(), used = used),
                    RIGHT - bw,
                    RIGHT - bw
                );
            }
            None => f.heading(&tf!("Not patched · {n} unit(s)", n = rows.len())),
        }
        f.table_header(&cols);
        for (i, l) in rows.iter().enumerate() {
            let obj = scene.get(l.id);
            let chip = obj.and_then(|o| o.fixture()).and_then(|fx| index_of.get(fx.type_id.as_str())).copied();
            let position = obj.and_then(|o| o.parent).and_then(|p| scene.get(p)).map_or_else(
                || {
                    if obj.is_some_and(|o| matches!(o.kind, ObjectKind::HazeMachine { .. })) {
                        t!("Floor").to_owned()
                    } else {
                        "—".to_owned()
                    }
                },
                |p| p.name.clone(),
            );
            let cells = [
                String::new(),
                l.address.clone().unwrap_or_else(|| "—".to_owned()),
                l.name.clone(),
                l.model.clone(),
                l.mode.clone(),
                l.footprint.map_or_else(String::new, |n| n.to_string()),
                position,
            ];
            f.row(&cols, &cells, RowStyle { shade: i % 2 == 1, alert: l.conflict.is_some(), chip, ..Default::default() });
            if let Some(c) = &l.conflict {
                f.paragraph(&format!("   ⚠ {c}"), 7.0, "#b3261e");
            }
        }
        f.gap(12.0);
    }

    // 3. Truss loads.
    let mut loads = truss_loads(scene);
    if !loads.is_empty() {
        f.section(t!("Truss loads"));
        f.paragraph(
            t!(
                "Weight of the fixtures hung on each truss (the nearest one above each fixture). Screens, machines, cabling, hoists and accessories are not included. Compare it with the truss manufacturer's load table for its span and supports: GNOM3D does not know the truss model."
            ),
            8.0,
            "#555",
        );
        f.gap(4.0);
        let height = |id| worlds.get(&id).map_or(0.0, |w| w.position.y);
        loads.sort_by(|a, b| {
            height(b.id).total_cmp(&height(a.id)).then_with(|| {
                let name = |id| scene.get(id).map_or_else(String::new, |o| o.name.clone());
                natural_key(&name(a.id)).cmp(&natural_key(&name(b.id)))
            })
        });
        let h = titles(t!("Truss|Height|Length|Fixtures|Load|kg/m"));
        let cols: [Col; 6] =
            [(h[0], 170.0, false), (h[1], 60.0, true), (h[2], 62.0, true), (h[3], 70.0, true), (h[4], 70.0, true), (h[5], 79.28, true)];
        f.table_header(&cols);
        let (mut total_n, mut total_kg) = (0, 0.0);
        for (i, l) in loads.iter().enumerate() {
            let mark = if l.estimated { " *" } else { "" };
            let unknown = if l.unknown > 0 { tf!(" (+{n} without weight)", n = l.unknown) } else { String::new() };
            total_n += l.count;
            total_kg += l.kg;
            let cells = [
                scene.get(l.id).map_or_else(String::new, |o| o.name.clone()),
                format!("+{} m", fmt_num(height(l.id))),
                format!("{} m", fmt_num(l.length)),
                format!("{}{unknown}", l.count),
                format!("{:.0} kg{mark}", l.kg),
                format!("{:.1}", l.kg / l.length.max(0.01)),
            ];
            f.row(&cols, &cells, RowStyle { shade: i % 2 == 1, ..Default::default() });
        }
        let cells =
            [t!("Total hung").to_owned(), String::new(), String::new(), total_n.to_string(), format!("{total_kg:.0} kg"), String::new()];
        f.row(&cols, &cells, RowStyle { bold: true, ..Default::default() });
    }

    // 4. Checks (truss loads are the table above).
    f.section(t!("Checks"));
    let shown: Vec<_> = found.iter().collect();
    for c in &shown {
        let (bg, fg) = match c.severity {
            Severity::Error => ("#b3261e", "#fff"),
            Severity::Aviso => ("#e8a33d", "#000"),
            Severity::Info => ("#dfe3ea", "#000"),
        };
        let lines = wrap(&c.message, 8.5, false, RIGHT - LEFT - 60.0);
        let h = 8.0 + 12.0 * lines.len() as f32;
        if f.y + h > BOTTOM {
            f.page();
        }
        let y = f.y;
        let mut s = String::new();
        let _ = write!(
            s,
            "<rect x=\"{LEFT}\" y=\"{}\" width=\"46\" height=\"13\" rx=\"2\" fill=\"{bg}\"/><text x=\"{}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\" fill=\"{fg}\" text-anchor=\"middle\">{}</text>",
            y + 1.0,
            LEFT + 23.0,
            y + 10.0,
            c.severity.label().to_uppercase()
        );
        for (k, line) in lines.iter().enumerate() {
            let _ =
                write!(s, "<text x=\"{}\" y=\"{}\" font-size=\"8.5\">{}</text>", LEFT + 58.0, y + 10.5 + 12.0 * k as f32, escape_xml(line));
        }
        let _ = write!(s, "<line x1=\"{LEFT}\" y1=\"{}\" x2=\"{RIGHT}\" y2=\"{}\" stroke=\"#e3e6ec\" stroke-width=\"0.4\"/>", y + h, y + h);
        f.body().push_str(&s);
        f.y += h + 5.0;
    }
    if shown.is_empty() {
        f.paragraph(t!("Nothing to report."), 9.0, "#333");
    }
    (f.pages, f.toc)
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
    .clone()
}

/// Converts (width, height, svg) pages into one PDF.
fn to_pdf(pages: &[(f32, f32, String)]) -> Result<Vec<u8>, String> {
    let opts = usvg::Options { fontdb: fonts(), ..Default::default() };
    let mut doc = Document::new();
    for (w, h, svg) in pages {
        let tree = usvg::Tree::from_str(svg, &opts).map_err(|e| tf!("invalid page: {e}", e = e))?;
        let size = Size::from_wh(*w, *h).ok_or(t!("invalid page size"))?;
        let mut page = doc.start_page_with(PageSettings::new(size));
        let mut surface = page.surface();
        surface.draw_svg(&tree, size, SvgSettings::default()).ok_or(t!("could not draw the page"))?;
        surface.finish();
        page.finish();
    }
    doc.finish().map_err(|e| tf!("could not make the PDF: {e}", e = format!("{e:?}")))
}

/// All dossier pages as (width, height, svg): cover, A4 sections, then plan and elevation in A3.
fn dossier_svgs(info: &DocInfo, scene: &Scene) -> Vec<(f32, f32, String)> {
    let (bodies, toc) = dossier_pages(scene);
    let total = bodies.len() + 3;
    let mut pages = vec![(A4_W, A4_H, cover(info, scene, &toc, total))];
    pages.extend(bodies.iter().enumerate().map(|(i, (section, body))| (A4_W, A4_H, a4_page(info, section, body, i + 2, total))));
    for view in [PlotView::Top, PlotView::Front] {
        pages.push((A3_W, A3_H, drawing_svg(info, scene, view)));
    }
    pages
}

/// The full technical dossier: cover, equipment, patch, truss loads and checks (A4), then plan and
/// elevation (A3).
pub fn dossier_pdf(info: &DocInfo, scene: &Scene) -> Result<Vec<u8>, String> {
    to_pdf(&dossier_svgs(info, scene))
}

/// Whether `logo` really decodes: a damaged image would otherwise make every report fail.
pub(crate) fn check_logo(logo: &crate::Logo) -> Result<(), String> {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\">{}</svg>",
        logo.svg_image(0.0, 0.0, 100.0, 50.0, "xMidYMid")
    );
    to_pdf(&[(100.0, 50.0, svg)]).map(drop).map_err(|_| t!("the logo image is damaged or cannot be read").to_owned())
}

/// One drawing (plan or front elevation) as a single A3 PDF page.
pub fn drawing_pdf(info: &DocInfo, scene: &Scene, view: PlotView) -> Result<Vec<u8>, String> {
    to_pdf(&[(A3_W, A3_H, drawing_svg(info, scene, view))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Logo;
    use gnom3d_core::templates;

    // 1×1 transparent PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
        0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63,
        0x90, 0xD7, 0x72, 0xF9, 0x0F, 0x00, 0x02, 0x86, 0x01, 0x8D, 0x98, 0x48, 0x40, 0xF9, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
        0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn dossier_paginates_and_converts_to_pdf() {
        let _lang = crate::lang_lock(gnom3d_i18n::Language::Spanish);
        let logo = Logo::from_bytes(PNG.to_vec()).unwrap();
        let info = DocInfo { show: "Prueba & <show>".into(), date: "2026-12-16".into(), logo: Some(logo) };
        let scene = templates::concert(120);
        let (pages, toc) = dossier_pages(&scene);
        assert!(pages.len() >= 3, "equipment, patch over several pages, checks: {}", pages.len());
        assert_eq!(toc.first().map(|t| t.0.as_str()), Some("Equipo"));
        assert!(toc.iter().any(|(t, _)| t == "Hoja de patch DMX"));
        let svgs = dossier_svgs(&info, &scene);
        assert!(svgs[0].2.contains("CONTENIDO") && svgs[0].2.contains("data:image/png;base64,"), "cover with contents and logo");
        for (_, _, svg) in &svgs {
            let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("every page is valid SVG");
            assert!(tree.root().has_children());
        }
        let pdf = dossier_pdf(&info, &scene).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let plan = drawing_pdf(&info, &templates::empty(), PlotView::Front).unwrap();
        assert!(plan.starts_with(b"%PDF-"));
    }

    #[test]
    fn damaged_logo_is_rejected() {
        assert!(check_logo(&Logo::from_bytes(PNG.to_vec()).unwrap()).is_ok());
        let mut bad = PNG.to_vec();
        bad[45] ^= 0xFF; // corrupt the image data; the chunk CRC no longer matches
        assert!(check_logo(&Logo::from_bytes(bad).unwrap()).is_err());
    }

    #[test]
    fn natural_order_puts_2_before_10() {
        assert!(natural_key("Halo 2") < natural_key("Halo 10"));
        assert!(natural_key("Truss A") < natural_key("Truss B"));
    }
}
