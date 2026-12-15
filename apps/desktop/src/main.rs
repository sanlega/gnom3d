//! GNOM3D desktop application.

mod orbit;

use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText, Sense};
use eframe::egui_wgpu;
use glam::{Vec2, Vec3};
use gnom3d_core::command::Command;
use gnom3d_core::dmx::{self, DmxAddress};
use gnom3d_core::fixtures::{self, DataSource};
use gnom3d_core::motion::MotionSim;
use gnom3d_core::{Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, Transform, geometry, templates};
use gnom3d_mcp::{Config, Server, Session, http};
use gnom3d_renderer::{FrameStats, Quality, RenderOptions, Renderer};
use orbit::{Orbit, View};
use std::path::PathBuf;
use std::time::Instant;

const ACCENT: Color32 = Color32::from_rgb(0, 190, 170);
const WARN: Color32 = Color32::from_rgb(240, 170, 40);
const DEFAULT_MCP_ADDR: &str = "127.0.0.1:7431";

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GNOM3D")
            .with_inner_size([1400.0, 820.0])
            .with_min_inner_size([900.0, 600.0])
            .with_maximized(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("GNOM3D", options, Box::new(move |cc| Ok(Box::new(App::new(cc, &args)?))))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Design,
    Lighting,
    Patch,
    Ai,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Units {
    M,
    Cm,
    Mm,
    Ft,
    In,
}

impl Units {
    const ALL: [Units; 5] = [Units::M, Units::Cm, Units::Mm, Units::Ft, Units::In];
    fn factor(self) -> f32 {
        match self {
            Units::M => 1.0,
            Units::Cm => 100.0,
            Units::Mm => 1000.0,
            Units::Ft => 3.280_84,
            Units::In => 39.370_08,
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Units::M => " m",
            Units::Cm => " cm",
            Units::Mm => " mm",
            Units::Ft => " ft",
            Units::In => " in",
        }
    }
}

enum Pending {
    New(usize),
    Open,
    Quit,
}

struct Drag {
    id: ObjectId,
    plane_y: f32,
    grab_offset: Vec3,
    vertical: bool,
}

struct App {
    mcp: Server,
    http: Option<http::HttpServer>,
    http_error: Option<String>,
    render_state: egui_wgpu::RenderState,
    renderer: Renderer,
    texture: Option<(egui::TextureId, u64)>,
    orbit: Orbit,
    quality: Quality,
    exposure: f32,
    work_light: bool,
    units: Units,
    mode: Mode,
    selected: Option<ObjectId>,
    motion: MotionSim,
    last_frame: Instant,
    frame: u32,
    stats: FrameStats,
    frame_ms: f32,
    artnet: Option<gnom3d_artnet::Receiver>,
    artnet_error: Option<String>,
    status: String,
    drag: Option<Drag>,
    library_filter: String,
    patch_universe: u16,
    monitor_universe: u16,
    pending: Option<Pending>,
    allow_close: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, args: &[String]) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.clone().ok_or("GNOM3D needs the wgpu renderer")?;
        style(&cc.egui_ctx);
        let flag = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
        let file = args.iter().find(|a| a.ends_with(".g3d")).map(PathBuf::from);
        let mut status = "Simulation mode: no DMX is sent to physical devices.".to_string();
        let session = match &file {
            Some(p) => Session::open(p).unwrap_or_else(|e| {
                status = e;
                Session::new("Untitled show", templates::empty())
            }),
            None => Session::new("Untitled show", templates::concert(24)),
        };
        let root = file.as_ref().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let mut mcp = Server::new(Config { root, read_only: false }, session);
        mcp.set_renderer(Renderer::new(rs.device.clone(), rs.queue.clone()));
        let renderer = Renderer::new(rs.device.clone(), rs.queue.clone());
        let mut app = Self {
            mcp,
            http: None,
            http_error: None,
            render_state: rs,
            renderer,
            texture: None,
            orbit: Orbit::default(),
            quality: Quality::Medium,
            exposure: 0.02,
            work_light: true,
            units: Units::M,
            mode: Mode::Design,
            selected: None,
            motion: MotionSim::default(),
            last_frame: Instant::now(),
            frame: 0,
            stats: FrameStats::default(),
            frame_ms: 0.0,
            artnet: None,
            artnet_error: None,
            status,
            drag: None,
            library_filter: String::new(),
            patch_universe: 1,
            monitor_universe: 1,
            pending: None,
            allow_close: false,
        };
        if let Some(addr) = flag("--mcp-http") {
            app.start_http(&cc.egui_ctx, &addr);
        }
        Ok(app)
    }

    fn doc(&self) -> &gnom3d_core::Document {
        &self.mcp.session.doc
    }

    fn scene(&self) -> &Scene {
        &self.mcp.session.doc.scene
    }

    /// Run a command through the bus; errors go to the status bar.
    fn exec(&mut self, cmd: Command) -> Option<gnom3d_core::Outcome> {
        match self.mcp.session.doc.execute(cmd) {
            Ok(o) => {
                if let Some(w) = o.warnings.first() {
                    self.status = w.clone();
                }
                Some(o)
            }
            Err(e) => {
                self.status = format!("Error: {e}");
                None
            }
        }
    }

    fn exec_gesture(&mut self, key: String, cmd: Command) {
        if let Err(e) = self.mcp.session.doc.execute_gesture(&key, cmd) {
            self.status = format!("Error: {e}");
        }
    }

    fn start_http(&mut self, ctx: &egui::Context, addr: &str) {
        let wake = ctx.clone();
        match http::start(addr, None, move || wake.request_repaint()) {
            Ok(h) => {
                self.status = format!("MCP server listening on http://{}/mcp", h.addr);
                self.http = Some(h);
                self.http_error = None;
            }
            Err(e) => self.http_error = Some(e),
        }
    }

    fn serve_mcp(&mut self) {
        let Some(h) = &self.http else { return };
        let reqs: Vec<_> = h.requests.try_iter().collect();
        for r in reqs {
            let resp = self.mcp.handle_text(&r.body);
            let _ = r.reply.send(resp);
        }
        if self.selected.is_some_and(|id| self.scene().get(id).is_none()) {
            self.selected = None;
        }
    }

    fn title(&self) -> String {
        let s = &self.mcp.session;
        let file =
            s.path.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "unsaved".into());
        format!("GNOM3D — {} ({}){}", s.name, file, if s.is_dirty() { " •" } else { "" })
    }

    // ---------------------------------------------------------------- file actions

    fn new_project(&mut self, heads: usize) {
        let scene = if heads == 0 { templates::empty() } else { templates::concert(heads) };
        self.mcp.session = Session::new("Untitled show", scene);
        self.selected = None;
        self.status = "New project".into();
    }

    fn open_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("GNOM3D project", &["g3d"]).pick_file() {
            match Session::open(&p) {
                Ok(s) => {
                    self.mcp.session = s;
                    self.selected = None;
                    self.status = format!("Opened {}", p.display());
                }
                Err(e) => self.status = format!("Error: {e}"),
            }
        }
    }

    fn save(&mut self, save_as: bool) -> bool {
        let path = match (&self.mcp.session.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => match rfd::FileDialog::new().add_filter("GNOM3D project", &["g3d"]).set_file_name("show.g3d").save_file() {
                Some(p) => p,
                None => return false,
            },
        };
        match self.mcp.session.save(&path) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                true
            }
            Err(e) => {
                self.status = format!("Error: {e}");
                false
            }
        }
    }

    fn capture_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("view.png").save_file() else { return };
        let opts = RenderOptions { width: 1920, height: 1080, quality: Quality::High, ..self.render_options() };
        let scene = self.scene().clone();
        let result =
            self.renderer.capture(&scene, &self.orbit.camera(), &opts).and_then(|(img, _)| img.save(&p).map_err(|e| e.to_string()));
        self.status = match result {
            Ok(()) => format!("Captured {}", p.display()),
            Err(e) => format!("Error: capture failed: {e}"),
        };
    }

    fn request(&mut self, action: Pending) {
        if self.mcp.session.is_dirty() {
            self.pending = Some(action);
        } else {
            self.run_pending(action);
        }
    }

    fn run_pending(&mut self, action: Pending) {
        match action {
            Pending::New(n) => self.new_project(n),
            Pending::Open => self.open_dialog(),
            Pending::Quit => self.allow_close = true,
        }
    }

    // ---------------------------------------------------------------- object actions

    fn add_object(&mut self, name: String, transform: Transform, kind: ObjectKind) {
        let cmd = Command::Insert { object: SceneObject::new(name, transform, kind), index: None };
        if let Some(o) = self.exec(cmd) {
            self.selected = o.affected.first().copied();
        }
    }

    fn add_fixture(&mut self, type_id: &'static str) {
        let t = fixtures::find(type_id).expect("library id");
        // Hang under the selected truss if there is one, otherwise stand at the orbit target.
        let transform = match self.selected.and_then(|id| self.scene().get(id)) {
            Some(o) if matches!(o.kind, ObjectKind::Truss { .. }) => Transform {
                position: o.transform.position - Vec3::Y * 0.18,
                rotation_deg: Vec3::new(180.0, o.transform.rotation_deg.y, 0.0),
            },
            _ => Transform::at(Vec3::new(self.orbit.target.x, 0.0, self.orbit.target.z)),
        };
        let state = FixtureState { dimmer: 1.0, zoom_deg: t.beam_angle_deg.0.max(t.beam_angle_deg.1.min(20.0)), ..Default::default() };
        let n = self.scene().fixtures().filter(|(_, f)| f.type_id == type_id).count() + 1;
        self.add_object(
            format!("{} {n}", t.model),
            transform,
            ObjectKind::Fixture(Fixture { type_id: type_id.into(), mode: 0, patch: None, state }),
        );
    }

    fn duplicate_selected(&mut self) {
        let Some(mut o) = self.selected.and_then(|id| self.scene().get(id)).cloned() else { return };
        o.id = ObjectId(0);
        o.name = format!("{} copy", o.name);
        o.transform.position.x += 1.0;
        if let ObjectKind::Fixture(f) = &mut o.kind {
            f.patch = None;
        }
        if let Some(out) = self.exec(Command::Insert { object: o, index: None }) {
            self.selected = out.affected.first().copied();
        }
    }

    fn delete_selected(&mut self) {
        if let Some(id) = self.selected.take() {
            self.exec(Command::Delete { id });
        }
    }

    fn render_options(&self) -> RenderOptions {
        RenderOptions {
            quality: self.quality,
            exposure: self.exposure,
            ambient_lux: if self.work_light { 60.0 } else { 2.0 },
            grid: self.mode != Mode::Lighting || self.work_light,
            selected: self.selected,
            frame: self.frame,
            ..Default::default()
        }
    }

    // ---------------------------------------------------------------- UI

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m, k| KeyboardShortcut::new(m, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        let typing = ctx.memory(|m| m.focused().is_some());
        if pressed(sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) || pressed(sc(Modifiers::COMMAND, Key::Y)) {
            let _ = self.mcp.session.doc.redo();
        }
        if pressed(sc(Modifiers::COMMAND, Key::Z)) {
            let _ = self.mcp.session.doc.undo();
        }
        if pressed(sc(Modifiers::COMMAND, Key::S)) {
            self.save(false);
        }
        if pressed(sc(Modifiers::COMMAND, Key::O)) {
            self.request(Pending::Open);
        }
        if !typing {
            if pressed(sc(Modifiers::COMMAND, Key::D)) {
                self.duplicate_selected();
            }
            if pressed(sc(Modifiers::NONE, Key::Delete)) {
                self.delete_selected();
            }
            if pressed(sc(Modifiers::NONE, Key::F))
                && let Some(o) = self.selected.and_then(|id| self.scene().get(id))
            {
                self.orbit.target = o.transform.position;
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("GNOM3D").strong().color(ACCENT));
            ui.separator();
            ui.menu_button("File", |ui| {
                if ui.button("New empty project").clicked() {
                    self.request(Pending::New(0));
                }
                if ui.button("New concert template (24 moving heads)").clicked() {
                    self.request(Pending::New(24));
                }
                if ui.button("Open…  Ctrl+O").clicked() {
                    self.request(Pending::Open);
                }
                if ui.button("Save  Ctrl+S").clicked() {
                    self.save(false);
                }
                if ui.button("Save as…").clicked() {
                    self.save(true);
                }
                ui.separator();
                if ui.button("Capture view as PNG (1920×1080)…").clicked() {
                    self.capture_dialog();
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(self.doc().can_undo(), egui::Button::new("Undo  Ctrl+Z")).clicked() {
                    let _ = self.mcp.session.doc.undo();
                }
                if ui.add_enabled(self.doc().can_redo(), egui::Button::new("Redo  Ctrl+Y")).clicked() {
                    let _ = self.mcp.session.doc.redo();
                }
                ui.separator();
                if ui.add_enabled(self.selected.is_some(), egui::Button::new("Duplicate  Ctrl+D")).clicked() {
                    self.duplicate_selected();
                }
                if ui.add_enabled(self.selected.is_some(), egui::Button::new("Delete  Del")).clicked() {
                    self.delete_selected();
                }
            });
            ui.separator();
            for (m, label) in [(Mode::Design, "Design"), (Mode::Lighting, "Lighting"), (Mode::Patch, "Patch"), (Mode::Ai, "AI / MCP")] {
                if ui.selectable_label(self.mode == m, label).clicked() {
                    self.mode = m;
                    self.work_light = m != Mode::Lighting;
                }
            }
            ui.separator();
            for v in View::ALL {
                if ui.selectable_label(self.orbit.view == v, v.label()).clicked() {
                    self.orbit.view = v;
                }
            }
            ui.separator();
            egui::ComboBox::from_id_salt("quality").selected_text(format!("Quality: {}", self.quality.label())).show_ui(ui, |ui| {
                for q in Quality::ALL {
                    ui.selectable_value(&mut self.quality, q, q.label());
                }
            });
            ui.checkbox(&mut self.work_light, "Work light");
            ui.add(egui::Slider::new(&mut self.exposure, 0.001..=0.2).logarithmic(true).text("Exposure"));
            egui::ComboBox::from_id_salt("units").selected_text(self.units.suffix().trim()).width(50.0).show_ui(ui, |ui| {
                for u in Units::ALL {
                    ui.selectable_value(&mut self.units, u, u.suffix().trim());
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("CPU {:.2} ms/frame", self.frame_ms))
                .on_hover_text("CPU time to build and submit the frame. GPU time: see gnom3d-cli bench.");
            ui.separator();
            let s = self.stats;
            ui.label(format!(
                "{} fixtures · {} active lights · {} instances · {} draws · {} tris · {}×{}",
                s.fixtures, s.active_lights, s.instances, s.draw_calls, s.triangles, s.internal_width, s.internal_height
            ));
            ui.separator();
            match &self.artnet {
                Some(rx) => {
                    let st = rx.snapshot();
                    let (c, t) = if st.is_live() {
                        (ACCENT, format!("Art-Net IN live ({} pkts)", st.packets))
                    } else {
                        (WARN, "Art-Net IN: no signal".into())
                    };
                    ui.label(RichText::new(t).color(c));
                }
                None => {
                    ui.label("DMX: simulation");
                }
            }
            ui.separator();
            ui.label(if self.http.is_some() { RichText::new("MCP on").color(ACCENT) } else { RichText::new("MCP off") });
            ui.separator();
            ui.label(&self.status);
        });
    }

    fn explorer(&mut self, ui: &mut egui::Ui) {
        ui.heading("Scene");
        let mut select = None;
        let mut toggle = None;
        egui::ScrollArea::vertical().id_salt("explorer").max_height(ui.available_height() * 0.55).show(ui, |ui| {
            for o in &self.scene().objects {
                ui.horizontal(|ui| {
                    let mut visible = o.visible;
                    if ui.checkbox(&mut visible, "").on_hover_text("Visible").changed() {
                        toggle = Some((o.id, visible));
                    }
                    let lock = if o.locked { " (locked)" } else { "" };
                    if ui.selectable_label(self.selected == Some(o.id), format!("{}{lock}", o.name)).clicked() {
                        select = Some(o.id);
                    }
                    ui.label(RichText::new(o.kind.label()).weak().small());
                });
            }
        });
        if let Some(id) = select {
            self.selected = Some(id);
        }
        if let Some((id, visible)) = toggle {
            self.exec(Command::SetVisible { id, visible });
        }
        ui.separator();
        ui.heading("Add");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Stage").clicked() {
                self.add_object("Stage".into(), Transform::default(), ObjectKind::Stage { width: 12.0, depth: 8.0, height: 1.2 });
            }
            if ui.button("Truss").clicked() {
                self.add_object("Truss".into(), Transform::at(Vec3::new(0.0, 6.0, 0.0)), ObjectKind::Truss { length: 6.0 });
            }
            if ui.button("Block").clicked() {
                self.add_object(
                    "Block".into(),
                    Transform::at(Vec3::new(0.0, 0.5, 0.0)),
                    ObjectKind::Block { size: Vec3::ONE, color: [0.4, 0.4, 0.42] },
                );
            }
        });
        ui.label("Fixture library (select a truss to hang on it)");
        ui.add(egui::TextEdit::singleline(&mut self.library_filter).hint_text("search…"));
        egui::ScrollArea::vertical().id_salt("library").show(ui, |ui| {
            for t in fixtures::search(&self.library_filter) {
                let src = match t.data_source {
                    DataSource::Estimated => "est.",
                    DataSource::Manufacturer => "mfr",
                    DataSource::Measured => "meas.",
                };
                if ui.button(format!("+ {} [{src}]", t.model)).on_hover_text(format!("{}\n{}", t.id, t.notes)).clicked() {
                    self.add_fixture(t.id);
                }
            }
        });
    }

    fn len_edit(&self, ui: &mut egui::Ui, v: &mut f32) -> bool {
        let f = self.units.factor();
        let mut d = *v * f;
        let changed = ui.add(egui::DragValue::new(&mut d).speed(0.01 * f).suffix(self.units.suffix()).max_decimals(3)).changed();
        if changed {
            *v = d / f;
        }
        changed
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let Some(o) = self.selected.and_then(|id| self.scene().get(id)).cloned() else {
            self.scene_settings(ui);
            return;
        };
        let id = o.id;
        ui.heading(o.kind.label().to_uppercase());
        ui.label(RichText::new(format!("id {id}")).weak());
        let mut name = o.name.clone();
        if ui.text_edit_singleline(&mut name).changed() {
            self.exec_gesture(format!("name{id}"), Command::SetName { id, name });
        }
        ui.horizontal(|ui| {
            let mut v = o.visible;
            if ui.checkbox(&mut v, "Visible").changed() {
                self.exec(Command::SetVisible { id, visible: v });
            }
            let mut l = o.locked;
            if ui.checkbox(&mut l, "Locked").changed() {
                self.exec(Command::SetLocked { id, locked: l });
            }
        });
        ui.separator();
        let mut t = o.transform;
        let mut changed = false;
        ui.add_enabled_ui(!o.locked, |ui| {
            egui::Grid::new("transform").num_columns(4).show(ui, |ui| {
                ui.label("Position");
                for k in 0..3 {
                    changed |= self.len_edit(ui, &mut t.position[k]);
                }
                ui.end_row();
                ui.label("Rotation");
                for k in 0..3 {
                    changed |= ui.add(egui::DragValue::new(&mut t.rotation_deg[k]).speed(0.5).suffix("°")).changed();
                }
                ui.end_row();
            });
        });
        if changed {
            self.exec_gesture(format!("tf{id}"), Command::SetTransform { id, transform: t });
        }
        ui.separator();
        let mut kind = o.kind.clone();
        let mut kind_changed = false;
        match &mut kind {
            ObjectKind::Stage { width, depth, height } => {
                egui::Grid::new("stage").show(ui, |ui| {
                    for (label, v) in [("Width", width), ("Depth", depth), ("Height", height)] {
                        ui.label(label);
                        kind_changed |= self.len_edit(ui, v);
                        ui.end_row();
                    }
                });
            }
            ObjectKind::Truss { length } => {
                ui.horizontal(|ui| {
                    ui.label("Length");
                    kind_changed |= self.len_edit(ui, length);
                });
                ui.label(RichText::new("Generic square truss (~290 mm class). Dimensions representative, not a specific product.").weak());
            }
            ObjectKind::Block { size, color } => {
                ui.horizontal(|ui| {
                    ui.label("Size");
                    for k in 0..3 {
                        kind_changed |= self.len_edit(ui, &mut size[k]);
                    }
                });
                kind_changed |= ui.color_edit_button_rgb(color).changed();
            }
            ObjectKind::Fixture(f) => {
                self.fixture_inspector(ui, id, f);
            }
        }
        if kind_changed {
            self.exec_gesture(format!("kind{id}"), Command::SetKind { id, kind });
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Duplicate").clicked() {
                self.duplicate_selected();
            }
            if ui.button("Delete").clicked() {
                self.delete_selected();
            }
            if ui.button("Focus").clicked() {
                self.orbit.target = o.transform.position;
            }
        });
    }

    fn fixture_inspector(&mut self, ui: &mut egui::Ui, id: ObjectId, f: &Fixture) {
        let Some(t) = fixtures::find(&f.type_id) else {
            ui.colored_label(WARN, format!("Unknown fixture type {}", f.type_id));
            return;
        };
        ui.label(RichText::new(format!("{} — {}", t.manufacturer, t.model)).strong());
        ui.label(
            RichText::new(format!(
                "{:?} · {} lm · {} W · {} kg · data: {:?}",
                t.category, t.luminous_flux_lm, t.power_w, t.weight_kg, t.data_source
            ))
            .weak(),
        );
        let mut s = f.state;
        let mut changed = false;
        egui::Grid::new("fixture").num_columns(2).show(ui, |ui| {
            if t.is_moving() {
                ui.label("Pan");
                changed |= ui.add(egui::Slider::new(&mut s.pan_deg, -t.pan_range_deg / 2.0..=t.pan_range_deg / 2.0).suffix("°")).changed();
                ui.end_row();
                ui.label("Tilt");
                changed |=
                    ui.add(egui::Slider::new(&mut s.tilt_deg, -t.tilt_range_deg / 2.0..=t.tilt_range_deg / 2.0).suffix("°")).changed();
                ui.end_row();
            }
            ui.label("Dimmer");
            changed |= ui.add(egui::Slider::new(&mut s.dimmer, 0.0..=1.0)).changed();
            ui.end_row();
            if !matches!(t.color, fixtures::ColorSystem::FixedCct { .. }) {
                ui.label("Color");
                changed |= ui.color_edit_button_rgb(&mut s.color).changed();
                ui.end_row();
            }
            if t.has_zoom() {
                ui.label("Zoom (beam)");
                changed |= ui.add(egui::Slider::new(&mut s.zoom_deg, t.beam_angle_deg.0..=t.beam_angle_deg.1).suffix("°")).changed();
                ui.end_row();
            }
            ui.label("Shutter");
            changed |= ui.checkbox(&mut s.shutter_open, "open").changed();
            ui.end_row();
        });
        if changed {
            self.exec_gesture(format!("state{id}"), Command::SetFixtureState { id, state: s });
        }
        ui.separator();
        let mode = t.mode(f.mode).map(|m| format!("{} ({} ch)", m.name, m.footprint())).unwrap_or_default();
        ui.label(format!("DMX mode: {mode}"));
        let mut p = f.patch.unwrap_or(DmxAddress { universe: 1, address: 1 });
        let mut patched = f.patch.is_some();
        let mut pc = false;
        ui.horizontal(|ui| {
            pc |= ui.checkbox(&mut patched, "Patched").changed();
            ui.add_enabled_ui(patched, |ui| {
                pc |= ui.add(egui::DragValue::new(&mut p.universe).range(1..=63999).prefix("U ")).changed();
                pc |= ui.add(egui::DragValue::new(&mut p.address).range(1..=512).prefix("@ ")).changed();
            });
        });
        if pc {
            self.exec_gesture(format!("patch{id}"), Command::SetPatch { id, patch: patched.then_some(p) });
        }
        // Live illuminance straight below the beam axis hit point is a useful sanity check.
        if let Some(beam) = self.scene().get(id).and_then(geometry::fixture_beam)
            && beam.direction.y < -0.05
        {
            let hit = beam.origin + beam.direction * (-beam.origin.y / beam.direction.y);
            let lux = gnom3d_core::photometry::illuminance(&gnom3d_core::photometry::emitters(self.scene()), hit, Vec3::Y);
            ui.label(RichText::new(format!("Floor hit ({:.1}, {:.1}): {lux:.0} lx total (direct, estimated)", hit.x, hit.z)).weak());
        }
    }

    fn scene_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Atmosphere");
        let mut a = self.scene().atmosphere;
        let mut changed = ui.add(egui::Slider::new(&mut a.density, 0.0..=0.2).text("Haze density (1/m)")).changed();
        changed |= ui.add(egui::Slider::new(&mut a.anisotropy, -0.9..=0.95).text("Anisotropy g")).changed();
        if changed {
            self.exec_gesture("atmosphere".into(), Command::SetAtmosphere { atmosphere: a });
        }
        ui.label(RichText::new("Single scattering, Beer-Lambert extinction, Henyey-Greenstein phase. Homogeneous medium.").weak());
        ui.separator();
        ui.heading("Lighting");
        if ui.button("Blackout (all dimmers 0)").clicked() {
            self.set_all(|s| s.dimmer = 0.0);
        }
        if ui.button("Full (all dimmers 100 %)").clicked() {
            self.set_all(|s| s.dimmer = 1.0);
        }
        ui.horizontal(|ui| {
            for (label, c) in [("Blue", [0.0, 0.2, 1.0]), ("Magenta", [1.0, 0.0, 0.7]), ("Amber", [1.0, 0.5, 0.05]), ("White", [1.0; 3])] {
                if ui.button(label).clicked() {
                    self.set_all(|s| s.color = c);
                }
            }
        });
        ui.separator();
        ui.label(RichText::new("Select an object in the viewport or the scene list to edit it.").weak());
    }

    fn set_all(&mut self, f: impl Fn(&mut FixtureState)) {
        let cmds = self
            .scene()
            .fixtures()
            .map(|(o, fx)| {
                let mut s = fx.state;
                f(&mut s);
                Command::SetFixtureState { id: o.id, state: s }
            })
            .collect();
        self.exec(Command::Batch { commands: cmds });
    }

    fn patch_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Patch");
            ui.add(egui::DragValue::new(&mut self.patch_universe).range(1..=63999).prefix("start U "));
            if ui.button("Auto-patch unpatched").clicked() {
                let plan = dmx::auto_patch(self.scene(), DmxAddress { universe: self.patch_universe, address: 1 }, false);
                let n = plan.len();
                self.exec(Command::Batch { commands: plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect() });
                self.status = format!("Auto-patched {n} fixtures");
            }
            if ui.button("Re-patch all").clicked() {
                let plan = dmx::auto_patch(self.scene(), DmxAddress { universe: self.patch_universe, address: 1 }, true);
                self.exec(Command::Batch { commands: plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect() });
            }
            ui.separator();
            if ui
                .selectable_label(self.artnet.is_some(), "Art-Net input (UDP 6454)")
                .on_hover_text("Receive DMX from a console or DMX-GNOME device. Receive only.")
                .clicked()
                && self.artnet.take().is_none()
            {
                match gnom3d_artnet::Receiver::start(&format!("0.0.0.0:{}", gnom3d_artnet::PORT)) {
                    Ok(r) => {
                        self.artnet = Some(r);
                        self.artnet_error = None;
                    }
                    Err(e) => self.artnet_error = Some(format!("cannot listen on UDP {}: {e}", gnom3d_artnet::PORT)),
                }
            }
            if let Some(e) = &self.artnet_error {
                ui.colored_label(WARN, e);
            }
        });
        let issues = dmx::find_conflicts(self.scene());
        if !issues.is_empty() {
            ui.colored_label(WARN, format!("{} patch conflict(s): {}", issues.len(), serde_issue_list(&issues, self.scene())));
        }
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical().id_salt("patch").show(&mut cols[0], |ui| {
                egui::Grid::new("patchgrid").striped(true).num_columns(4).show(ui, |ui| {
                    for h in ["Fixture", "Type", "Address", "Ch"] {
                        ui.label(RichText::new(h).strong());
                    }
                    ui.end_row();
                    let rows: Vec<_> = self
                        .scene()
                        .fixtures()
                        .map(|(o, f)| (o.id, o.name.clone(), f.type_id.clone(), f.patch, dmx::footprint(f).unwrap_or(0)))
                        .collect();
                    for (id, name, ty, patch, fp) in rows {
                        if ui.selectable_label(self.selected == Some(id), name).clicked() {
                            self.selected = Some(id);
                            if let Some(p) = patch {
                                self.monitor_universe = p.universe;
                            }
                        }
                        ui.label(ty);
                        ui.label(patch.map(|p| p.to_string()).unwrap_or("—".into()));
                        ui.label(fp.to_string());
                        ui.end_row();
                    }
                });
            });
            let ui = &mut cols[1];
            ui.horizontal(|ui| {
                ui.label("DMX monitor, universe");
                ui.add(egui::DragValue::new(&mut self.monitor_universe).range(1..=63999));
                ui.label(if self.artnet.as_ref().is_some_and(|r| r.snapshot().is_live()) {
                    "(Art-Net input)"
                } else {
                    "(from fixture state)"
                });
            });
            let values = match self.artnet.as_ref().map(|r| r.snapshot()).filter(|s| s.is_live()) {
                Some(s) => s.universes.get(&self.monitor_universe).copied(),
                None => dmx::encode(self.scene()).get(&self.monitor_universe).copied(),
            }
            .unwrap_or([0; 512]);
            let sel = self
                .selected
                .and_then(|id| self.scene().get(id))
                .and_then(|o| o.fixture())
                .and_then(|f| Some((f.patch?, dmx::footprint(f)?)));
            egui::ScrollArea::vertical().id_salt("monitor").show(ui, |ui| {
                egui::Grid::new("dmx").spacing([2.0, 2.0]).show(ui, |ui| {
                    for (i, v) in values.iter().enumerate() {
                        let ch = i as u16 + 1;
                        let owned = sel.is_some_and(|(p, n)| p.universe == self.monitor_universe && ch >= p.address && ch < p.address + n);
                        let bg = if owned { ACCENT.gamma_multiply(0.5) } else { Color32::from_gray((*v as f32 * 0.35) as u8 + 20) };
                        egui::Frame::new().fill(bg).inner_margin(1.0).show(ui, |ui| {
                            ui.set_min_width(26.0);
                            ui.label(RichText::new(format!("{v:3}")).monospace().size(10.0)).on_hover_text(format!("channel {ch}"));
                        });
                        if ch.is_multiple_of(16) {
                            ui.end_row();
                        }
                    }
                });
            });
        });
    }

    fn ai_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("MCP server");
        ui.label("Agents (Claude, any MCP client) edit this same project, with the same undo history.");
        let running = self.http.is_some();
        if running {
            ui.colored_label(ACCENT, "HTTP server running (until the app closes)");
        } else if ui.button("Start HTTP server on 127.0.0.1:7431").clicked() {
            let ctx = ui.ctx().clone();
            self.start_http(&ctx, DEFAULT_MCP_ADDR);
        }
        if let Some(e) = &self.http_error {
            ui.colored_label(WARN, e);
        }
        if let Some(h) = &self.http {
            let cmd = format!("claude mcp add --transport http gnom3d http://{}/mcp", h.addr);
            ui.label("Connect Claude Code:");
            ui.code(&cmd);
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(cmd);
            }
        }
        ui.label(RichText::new("Local only. No tool can send DMX to physical devices.").weak());
        ui.separator();
        ui.heading("Operation log");
        egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
            for l in &self.mcp.log {
                ui.monospace(l);
            }
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
        if w < 8 || h < 8 {
            return;
        }
        let aspect = rect.width() / rect.height();
        let ndc = |p: egui::Pos2| Vec2::new((p.x - rect.left()) / rect.width() * 2.0 - 1.0, 1.0 - (p.y - rect.top()) / rect.height() * 2.0);

        // Camera navigation: right-drag orbit, middle-drag (or shift+right) pan, wheel zoom.
        let (shift, scroll) = ui.input(|i| (i.modifiers.shift, i.smooth_scroll_delta.y));
        let delta = resp.drag_delta();
        if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged_by(egui::PointerButton::Secondary) && shift) {
            self.orbit.pan(Vec2::new(delta.x, delta.y), rect.height());
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            self.orbit.rotate(Vec2::new(delta.x, delta.y));
        }
        if resp.hovered() && scroll != 0.0 {
            self.orbit.zoom(scroll);
        }
        let cam = self.orbit.camera();

        // Selection and object dragging with the primary button.
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            self.selected = geometry::pick(self.scene(), o, d).map(|(id, _)| id);
        }
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            if let Some((id, t)) = geometry::pick(self.scene(), o, d) {
                let obj = self.scene().get(id).expect("picked");
                let (locked, pos) = (obj.locked, obj.transform.position);
                self.selected = Some(id);
                if !locked {
                    let hit = o + d * t;
                    self.drag = Some(Drag { id, plane_y: hit.y, grab_offset: pos - hit, vertical: shift });
                }
            }
        }
        if let (Some(dr), Some(p)) = (&self.drag, resp.interact_pointer_pos())
            && resp.dragged_by(egui::PointerButton::Primary)
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            let obj = self.scene().get(dr.id).cloned();
            if let Some(obj) = obj {
                let mut t = obj.transform;
                if dr.vertical {
                    // Move along Y on a camera-facing vertical plane through the object.
                    let n = Vec3::new(d.x, 0.0, d.z).normalize_or(Vec3::Z);
                    let denom = d.dot(n);
                    if denom.abs() > 1e-4 {
                        let hit = o + d * ((t.position - o).dot(n) / denom);
                        t.position.y = (hit.y + dr.grab_offset.y).max(-50.0);
                    }
                } else if d.y.abs() > 1e-4 {
                    let hit = o + d * ((dr.plane_y - o.y) / d.y);
                    let snap = |v: f32| if ui.input(|i| i.modifiers.command) { (v * 4.0).round() / 4.0 } else { v };
                    t.position.x = snap(hit.x + dr.grab_offset.x);
                    t.position.z = snap(hit.z + dr.grab_offset.z);
                }
                let id = dr.id;
                self.exec_gesture(format!("drag{id}"), Command::SetTransform { id, transform: t });
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
            self.mcp.session.doc.end_gesture();
        }

        // Build the frame: document state, then live DMX input, then mechanical motion.
        let dt = self.last_frame.elapsed().as_secs_f32().min(0.1);
        self.last_frame = Instant::now();
        let mut view_scene = self.scene().clone();
        let mut live = false;
        if let Some(rx) = &self.artnet {
            let st = rx.snapshot();
            if st.is_live() {
                dmx::decode_into(&mut view_scene, &st.universes);
                live = true;
            }
        }
        let moving = self.motion.step(&mut view_scene, dt);
        let opts = RenderOptions { width: w, height: h, ..self.render_options() };
        let t0 = Instant::now();
        self.stats = self.renderer.render(&view_scene, &cam, &opts);
        self.frame_ms = self.frame_ms * 0.9 + t0.elapsed().as_secs_f32() * 1000.0 * 0.1;
        self.frame = self.frame.wrapping_add(1);
        if moving || live || self.artnet.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }

        let view = self.renderer.output_view().expect("rendered").clone();
        let rs = &self.render_state;
        let generation = self.renderer.output_generation;
        let tex = match self.texture {
            Some((tid, g)) if g == generation => tid,
            Some((tid, _)) => {
                rs.renderer.write().update_egui_texture_from_wgpu_texture(&rs.device, &view, eframe::wgpu::FilterMode::Linear, tid);
                self.texture = Some((tid, generation));
                tid
            }
            None => {
                let tid = rs.renderer.write().register_native_texture(&rs.device, &view, eframe::wgpu::FilterMode::Linear);
                self.texture = Some((tid, generation));
                tid
            }
        };
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(tex, rect, uv, Color32::WHITE);
        ui.painter().text(
            rect.left_top() + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            format!("{} · {}", self.orbit.view.label(), self.quality.label()),
            egui::FontId::proportional(12.0),
            Color32::from_gray(150),
        );
        resp.on_hover_text_at_pointer(
            "Click select · drag move (Shift: height, Ctrl: 25 cm snap) · right-drag orbit · middle/Shift+right pan · wheel zoom · F focus",
        );
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(action) = &self.pending else { return };
        let what = match action {
            Pending::New(_) => "create a new project",
            Pending::Open => "open another project",
            Pending::Quit => "quit",
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            ui.label(format!("Save changes to \"{}\" before you {what}?", self.mcp.session.name));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(2);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(0);
                }
            });
        });
        match choice {
            Some(1) if self.save(false) => {
                let a = self.pending.take().expect("pending");
                self.run_pending(a);
            }
            Some(2) => {
                let a = self.pending.take().expect("pending");
                self.run_pending(a);
            }
            Some(0) => self.pending = None,
            _ => {}
        }
    }
}

fn serde_issue_list(issues: &[dmx::PatchIssue], scene: &Scene) -> String {
    let name = |id: ObjectId| scene.get(id).map(|o| o.name.clone()).unwrap_or_default();
    issues
        .iter()
        .take(4)
        .map(|i| match i {
            dmx::PatchIssue::Overlap { a, b, universe, first_channel } => {
                format!("{} <-> {} at {universe}.{first_channel:03}", name(*a), name(*b))
            }
            dmx::PatchIssue::OutOfUniverse { id, universe, last_channel } => format!("{} runs to {universe}.{last_channel}", name(*id)),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.selection.bg_fill = ACCENT.gamma_multiply(0.55);
    v.hyperlink_color = ACCENT;
    v.panel_fill = Color32::from_rgb(18, 20, 23);
    v.window_fill = Color32::from_rgb(24, 26, 30);
    v.extreme_bg_color = Color32::from_rgb(10, 11, 13);
    ctx.set_visuals(v);
}

impl eframe::App for App {
    // MCP requests are served here: eframe calls `logic` even while the window is hidden or
    // minimised, so agents never stall waiting for a repaint.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.serve_mcp();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) && self.mcp.session.is_dirty() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Quit);
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.title()));

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("explorer").resizable(true).default_size(260.0).show(ui, |ui| self.explorer(ui));
        egui::Panel::right("inspector").resizable(true).default_size(330.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| if self.mode == Mode::Ai { self.ai_panel(ui) } else { self.inspector(ui) });
        });
        if self.mode == Mode::Patch {
            egui::Panel::bottom("patch").resizable(true).default_size(300.0).show(ui, |ui| self.patch_panel(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.confirm_window(&ctx);

        // Slider/text edits coalesce into one undo step until the interaction ends.
        if !ctx.egui_is_using_pointer() && ctx.memory(|m| m.focused().is_none()) && self.drag.is_none() {
            self.mcp.session.doc.end_gesture();
        }
    }
}
