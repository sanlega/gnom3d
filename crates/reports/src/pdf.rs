//! Print-ready PDF: the technical dossier (A4 pages: summary, equipment, DMX patch by universe,
//! checks) followed by the plan and the front elevation (A3 landscape), and the drawings alone.
//! Pages are laid out as SVG in points and converted with krilla; text uses the system's fonts.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use gnom3d_core::{ObjectKind, Scene};
use krilla::Document;
use krilla::geom::Size;
use krilla::page::PageSettings;
use krilla_svg::{SurfaceExt, SvgSettings};

use crate::svg::{A3_H, A3_W, FONT, PlotView, drawing_svg, escape_xml, fit, fixture_types, type_letter, wrap};
use crate::{DocInfo, EquipmentKind, PHASE_VOLTAGE_V, Severity, checks, equipment, fmt_num, patch_sheet};

const A4_W: f32 = 595.28;
const A4_H: f32 = 841.89;
const LEFT: f32 = 42.0;
const RIGHT: f32 = A4_W - 42.0;
const TOP: f32 = 70.0;
const BOTTOM: f32 = A4_H - 52.0;
const ROW: f32 = 14.0;

/// A column: title, width (points), right-aligned.
type Col = (&'static str, f32, bool);

/// A4 pages laid out top to bottom; headers and page numbers are added at the end.
struct Flow {
    pages: Vec<(String, String)>, // (section, body)
    y: f32,
    section: String,
}

impl Flow {
    fn new() -> Self {
        Self { pages: Vec::new(), y: BOTTOM, section: String::new() }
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

    /// Starts a section on a new page.
    fn section(&mut self, title: &str) {
        self.section = title.to_owned();
        self.page();
        let y = self.y + 10.0;
        let _ = writeln!(self.body(), "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"16\" font-weight=\"bold\">{}</text>", escape_xml(title));
        self.y += 26.0;
    }

    fn heading(&mut self, text: &str) {
        if self.y + 22.0 + ROW * 3.0 > BOTTOM {
            self.page();
        }
        let y = self.y + 12.0;
        let _ = writeln!(self.body(), "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"10.5\" font-weight=\"bold\">{}</text>", escape_xml(text));
        self.y += 18.0;
    }

    fn paragraph(&mut self, text: &str, size: f32, color: &str) {
        for line in wrap(text, size, false, RIGHT - LEFT) {
            if self.y + size * 1.4 > BOTTOM {
                self.page();
            }
            let y = self.y + size;
            let _ =
                writeln!(self.body(), "<text x=\"{LEFT}\" y=\"{y}\" font-size=\"{size}\" fill=\"{color}\">{}</text>", escape_xml(&line));
            self.y += size * 1.4;
        }
    }

    fn table_header(&mut self, cols: &[Col]) {
        let y = self.y;
        let _ = writeln!(self.body(), "<rect x=\"{LEFT}\" y=\"{y}\" width=\"{}\" height=\"{ROW}\" fill=\"#222\"/>", RIGHT - LEFT);
        let mut x = LEFT;
        let mut s = String::new();
        for (title, w, right) in cols {
            let (tx, anchor) = if *right { (x + w - 4.0, "end") } else { (x + 4.0, "start") };
            let _ = write!(
                s,
                "<text x=\"{tx}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\" fill=\"#fff\" text-anchor=\"{anchor}\">{title}</text>",
                y + 9.5
            );
            x += w;
        }
        let _ = writeln!(self.body(), "{s}");
        self.y += ROW;
    }

    /// A table row; `shade` paints the zebra stripe, `alert` a red background.
    fn row(&mut self, cols: &[Col], cells: &[String], shade: bool, alert: bool) {
        if self.y + ROW > BOTTOM {
            self.page();
            self.table_header(cols);
        }
        let y = self.y;
        let bg = if alert {
            Some("#fbe3e1")
        } else if shade {
            Some("#f3f3f3")
        } else {
            None
        };
        if let Some(bg) = bg {
            let _ = writeln!(self.body(), "<rect x=\"{LEFT}\" y=\"{y}\" width=\"{}\" height=\"{ROW}\" fill=\"{bg}\"/>", RIGHT - LEFT);
        }
        let mut x = LEFT;
        let mut s = String::new();
        for ((_, w, right), cell) in cols.iter().zip(cells) {
            let text = escape_xml(&fit(cell, 7.5, false, w - 8.0));
            let (tx, anchor) = if *right { (x + w - 4.0, "end") } else { (x + 4.0, "start") };
            let _ = write!(s, "<text x=\"{tx}\" y=\"{}\" font-size=\"7.5\" text-anchor=\"{anchor}\">{text}</text>", y + 9.8);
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
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{A4_W}\" height=\"{A4_H}\" viewBox=\"0 0 {A4_W} {A4_H}\" font-family=\"{FONT}\">\
<rect width=\"{A4_W}\" height=\"{A4_H}\" fill=\"#fff\"/>\
<text x=\"{LEFT}\" y=\"34\" font-size=\"8\" font-weight=\"bold\">{show}</text>\
<text x=\"{RIGHT}\" y=\"34\" font-size=\"8\" text-anchor=\"end\" fill=\"#555\">{section}</text>\
<line x1=\"{LEFT}\" y1=\"42\" x2=\"{RIGHT}\" y2=\"42\" stroke=\"#000\" stroke-width=\"0.8\"/>\
{body}\
<line x1=\"{LEFT}\" y1=\"{fy}\" x2=\"{RIGHT}\" y2=\"{fy}\" stroke=\"#bbb\" stroke-width=\"0.5\"/>\
<text x=\"{LEFT}\" y=\"{ty}\" font-size=\"7\" fill=\"#666\">GNOM3D · {date}</text>\
<text x=\"{RIGHT}\" y=\"{ty}\" font-size=\"7\" fill=\"#666\" text-anchor=\"end\">Página {n} de {total}</text></svg>",
        show = escape_xml(&fit(&info.show, 8.0, true, 300.0)),
        section = escape_xml(section),
        date = escape_xml(&info.date),
        fy = A4_H - 36.0,
        ty = A4_H - 24.0,
    )
}

/// The dossier's A4 pages as SVG bodies (section, body).
fn dossier_pages(info: &DocInfo, scene: &Scene) -> Vec<(String, String)> {
    let mut f = Flow::new();
    let equip = equipment(scene);
    let patch = patch_sheet(scene);
    let found = checks(scene);
    let types = fixture_types(scene);
    let letters: BTreeMap<&str, String> = types.iter().enumerate().map(|(i, (t, _))| (t.as_str(), type_letter(i))).collect();

    // Summary.
    // The cover draws its own title, so start the page without the section heading.
    f.section = "Dossier técnico".to_owned();
    f.page();
    {
        let y = f.y;
        let mut s = String::new();
        let _ = writeln!(s, "<text x=\"{LEFT}\" y=\"{}\" font-size=\"9\" fill=\"#666\">DOSSIER TÉCNICO</text>", y + 10.0);
        let mut ty = y + 34.0;
        for l in wrap(&info.show, 22.0, true, RIGHT - LEFT).iter().take(2) {
            let _ = writeln!(s, "<text x=\"{LEFT}\" y=\"{ty}\" font-size=\"22\" font-weight=\"bold\">{}</text>", escape_xml(l));
            ty += 26.0;
        }
        let _ = writeln!(s, "<text x=\"{LEFT}\" y=\"{ty}\" font-size=\"9\" fill=\"#444\">{}</text>", escape_xml(&info.date));
        f.body().push_str(&s);
        f.y = ty + 18.0;
    }
    let fixtures: Vec<_> = equip.iter().filter(|l| l.kind == EquipmentKind::Fixture).collect();
    let power: f32 = fixtures.iter().filter_map(|l| l.total_power_w).sum();
    let weight: f32 = fixtures.iter().filter_map(|l| l.total_weight_kg).sum();
    let estimated = fixtures.iter().any(|l| l.estimated);
    let universes: std::collections::BTreeSet<u16> = patch.iter().filter_map(|l| l.patch.map(|p| p.universe)).collect();
    let unpatched = patch.iter().filter(|l| l.patch.is_none()).count();
    let est = if estimated { " (est.)" } else { "" };
    let cards = [
        ("Luminarias", scene.fixtures().count().to_string(), format!("{} tipos", types.len())),
        (
            "Universos DMX",
            universes.len().to_string(),
            if unpatched > 0 { format!("{unpatched} sin patch") } else { "todo parcheado".to_owned() },
        ),
        (
            "Potencia",
            format!("{} kW", fmt_num((power / 100.0).round() / 10.0)),
            format!("{:.0} A a {PHASE_VOLTAGE_V:.0} V{est}", power / PHASE_VOLTAGE_V),
        ),
        ("Peso", format!("{weight:.0} kg"), format!("solo luminarias{est}")),
    ];
    {
        let y = f.y;
        let cw = (RIGHT - LEFT - 18.0) / 4.0;
        let mut s = String::new();
        for (i, (k, v, sub)) in cards.iter().enumerate() {
            let x = LEFT + i as f32 * (cw + 6.0);
            let _ = writeln!(
                s,
                "<rect x=\"{x}\" y=\"{y}\" width=\"{cw}\" height=\"58\" fill=\"#f3f3f3\"/>\
<text x=\"{}\" y=\"{}\" font-size=\"7\" fill=\"#555\">{}</text>\
<text x=\"{}\" y=\"{}\" font-size=\"18\" font-weight=\"bold\">{}</text>\
<text x=\"{}\" y=\"{}\" font-size=\"7\" fill=\"#555\">{}</text>",
                x + 8.0,
                y + 14.0,
                escape_xml(&fit(k, 7.0, false, cw - 12.0)),
                x + 8.0,
                y + 36.0,
                escape_xml(v),
                x + 8.0,
                y + 50.0,
                escape_xml(&fit(sub, 7.0, false, cw - 12.0))
            );
        }
        f.body().push_str(&s);
        f.y += 74.0;
    }
    let errors = found.iter().filter(|c| c.severity == Severity::Error).count();
    let warnings = found.iter().filter(|c| c.severity == Severity::Aviso).count();
    f.paragraph(
        &format!(
            "Comprobaciones: {errors} error(es) y {warnings} aviso(s) (detalle al final). Los planos van en las últimas páginas, en A3; \
la letra de cada tipo de luminaria es la misma en la lista de equipo, en la hoja de patch y en los planos."
        ),
        8.0,
        "#333",
    );
    f.gap(6.0);

    // Equipment.
    f.heading("Equipo");
    let cols: [Col; 6] = [
        ("Sím.", 30.0, false),
        ("Cant.", 36.0, true),
        ("Equipo", 200.0, false),
        ("Fabricante", 85.0, false),
        ("Potencia", 80.0, true),
        ("Peso", 80.28, true),
    ];
    f.table_header(&cols);
    for (i, l) in equip.iter().enumerate() {
        let mark = if l.estimated { " *" } else { "" };
        let sym = l.type_id.as_deref().and_then(|t| letters.get(t)).cloned().unwrap_or_default();
        let model = l.model.clone();
        let cells = [
            sym,
            l.count.to_string(),
            model,
            l.manufacturer.clone().unwrap_or_else(|| "—".to_owned()),
            l.total_power_w.map_or_else(|| "—".to_owned(), |w| format!("{w:.0} W{mark}")),
            l.total_weight_kg.map_or_else(|| "—".to_owned(), |w| format!("{w:.0} kg{mark}")),
        ];
        f.row(&cols, &cells, i % 2 == 1, false);
    }
    f.gap(4.0);
    f.paragraph("* Estimado: tipo genérico de la biblioteca de GNOM3D, no hoja de fabricante. Confirmar con el proveedor.", 7.0, "#555");

    // Patch by universe.
    f.section("Hoja de patch DMX");
    let cols: [Col; 7] = [
        ("Dirección", 50.0, false),
        ("Nombre", 122.0, false),
        ("Sím.", 26.0, false),
        ("Modelo", 133.0, false),
        ("Modo", 72.0, false),
        ("Ch", 24.0, true),
        ("Posición", 84.28, false),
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
            Some(u) => f.heading(&format!("Universo {u} · {} aparato(s) · {used} de 512 canales", rows.len())),
            None => f.heading(&format!("Sin parchear · {} aparato(s)", rows.len())),
        }
        f.table_header(&cols);
        for (i, l) in rows.iter().enumerate() {
            let obj = scene.get(l.id);
            let sym = obj.and_then(|o| o.fixture()).and_then(|fx| letters.get(fx.type_id.as_str())).cloned().unwrap_or_default();
            let position = obj.and_then(|o| o.parent).and_then(|p| scene.get(p)).map_or_else(
                || {
                    if obj.is_some_and(|o| matches!(o.kind, ObjectKind::HazeMachine { .. })) {
                        "Suelo".to_owned()
                    } else {
                        "—".to_owned()
                    }
                },
                |p| p.name.clone(),
            );
            let cells = [
                l.address.clone().unwrap_or_else(|| "—".to_owned()),
                l.name.clone(),
                sym,
                l.model.clone(),
                l.mode.clone(),
                l.footprint.map_or_else(String::new, |n| n.to_string()),
                position,
            ];
            f.row(&cols, &cells, i % 2 == 1, l.conflict.is_some());
            if let Some(c) = &l.conflict {
                f.paragraph(&format!("   ⚠ {c}"), 7.0, "#b3261e");
            }
        }
        f.gap(8.0);
    }

    // Checks.
    f.section("Comprobaciones");
    for c in &found {
        let (bg, fg) = match c.severity {
            Severity::Error => ("#b3261e", "#fff"),
            Severity::Aviso => ("#e8a33d", "#000"),
            Severity::Info => ("#dddddd", "#000"),
        };
        let lines = wrap(&c.message, 8.0, false, RIGHT - LEFT - 56.0);
        let h = 6.0 + 11.0 * lines.len() as f32;
        if f.y + h > BOTTOM {
            f.page();
        }
        let y = f.y;
        let mut s = String::new();
        let _ = write!(
            s,
            "<rect x=\"{LEFT}\" y=\"{}\" width=\"44\" height=\"12\" rx=\"2\" fill=\"{bg}\"/><text x=\"{}\" y=\"{}\" font-size=\"7\" font-weight=\"bold\" fill=\"{fg}\" text-anchor=\"middle\">{}</text>",
            y + 1.0,
            LEFT + 22.0,
            y + 9.6,
            c.severity.label().to_uppercase()
        );
        for (k, line) in lines.iter().enumerate() {
            let _ =
                write!(s, "<text x=\"{}\" y=\"{}\" font-size=\"8\">{}</text>", LEFT + 54.0, y + 10.0 + 11.0 * k as f32, escape_xml(line));
        }
        f.body().push_str(&s);
        f.y += h + 4.0;
    }
    if found.is_empty() {
        f.paragraph("Sin observaciones.", 9.0, "#333");
    }
    f.pages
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
        let tree = usvg::Tree::from_str(svg, &opts).map_err(|e| format!("página no válida: {e}"))?;
        let size = Size::from_wh(*w, *h).ok_or("tamaño de página no válido")?;
        let mut page = doc.start_page_with(PageSettings::new(size));
        let mut surface = page.surface();
        surface.draw_svg(&tree, size, SvgSettings::default()).ok_or("no se pudo dibujar la página")?;
        surface.finish();
        page.finish();
    }
    doc.finish().map_err(|e| format!("no se pudo generar el PDF: {e:?}"))
}

/// The full technical dossier: summary, equipment, patch and checks (A4), then plan and elevation (A3).
pub fn dossier_pdf(info: &DocInfo, scene: &Scene) -> Result<Vec<u8>, String> {
    let bodies = dossier_pages(info, scene);
    let total = bodies.len() + 2;
    let mut pages: Vec<(f32, f32, String)> =
        bodies.iter().enumerate().map(|(i, (section, body))| (A4_W, A4_H, a4_page(info, section, body, i + 1, total))).collect();
    for view in [PlotView::Top, PlotView::Front] {
        pages.push((A3_W, A3_H, drawing_svg(info, scene, view)));
    }
    to_pdf(&pages)
}

/// One drawing (plan or front elevation) as a single A3 PDF page.
pub fn drawing_pdf(info: &DocInfo, scene: &Scene, view: PlotView) -> Result<Vec<u8>, String> {
    to_pdf(&[(A3_W, A3_H, drawing_svg(info, scene, view))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnom3d_core::templates;

    #[test]
    fn dossier_paginates_and_converts_to_pdf() {
        let info = DocInfo { show: "Prueba & <show>".into(), date: "2026-12-16".into() };
        let scene = templates::concert(120);
        let pages = dossier_pages(&info, &scene);
        assert!(pages.len() >= 4, "summary, patch over several pages, checks: {}", pages.len());
        assert!(pages.iter().any(|(s, _)| s == "Hoja de patch DMX"));
        for (i, (section, body)) in pages.iter().enumerate() {
            let svg = a4_page(&info, section, body, i + 1, pages.len());
            usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("every page is valid SVG");
        }
        let pdf = dossier_pdf(&info, &scene).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let plan = drawing_pdf(&info, &templates::empty(), PlotView::Front).unwrap();
        assert!(plan.starts_with(b"%PDF-"));
    }
}
