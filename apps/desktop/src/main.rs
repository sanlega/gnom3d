//! GNOM3D desktop application.

mod library;
mod orbit;

use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText, Sense};
use eframe::egui_wgpu;
use glam::{EulerRot, Quat, Vec2, Vec3};
use gnom3d_core::arrange::{self, Axis};
use gnom3d_core::camera::Camera;
use gnom3d_core::command::Command;
use gnom3d_core::cue;
use gnom3d_core::dmx::{self, DmxAddress};
use gnom3d_core::fixtures;
use gnom3d_core::motion::MotionSim;
use gnom3d_core::project::{self, ProjectFile};
use gnom3d_core::{Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, Transform, geometry, model, templates};
use gnom3d_mcp::{Config, Server, Session, http};
use gnom3d_renderer::{FrameStats, Quality, RenderOptions, Renderer};
use orbit::{Orbit, View};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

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
    New(fn() -> Scene),
    Open,
    Quit,
}

/// Transforms of the dragged objects when the drag started.
type Origins = Vec<(ObjectId, Transform)>;

enum Drag {
    /// Drag the picked object on a horizontal plane (or vertically with Shift); the rest of the
    /// selection follows by the same offset.
    Free { anchor: Vec3, plane_y: f32, grab_offset: Vec3, vertical: bool, origins: Origins },
    /// Translate gizmo handle along a world axis.
    Axis { axis: Vec3, pivot: Vec3, start: f32, origins: Origins },
    /// Rotate gizmo ring about a world axis through the pivot.
    Rotate { axis: Vec3, pivot: Vec3, center: egui::Pos2, start_angle: f32, toward_camera: bool, origins: Origins },
    /// Rubber-band selection.
    Box { start: egui::Pos2 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Move,
    Rotate,
    Measure,
}

const HELP: &str = "Left click: select (Ctrl: add/remove) · drag empty space: box select\n\
Drag an object: move it (Shift: height, Ctrl: 25 cm snap; truss ends snap together)\n\
W move · E rotate · M measure · F focus · Ctrl+A select all · Esc clear\n\
Right click: object menu · right-drag orbit · middle or Shift+right-drag pan · wheel zoom";

const AXES: [(Vec3, Color32); 3] =
    [(Vec3::X, Color32::from_rgb(230, 70, 70)), (Vec3::Y, Color32::from_rgb(90, 210, 90)), (Vec3::Z, Color32::from_rgb(70, 130, 240))];

// shortcut: one autosave file per machine, so two open instances overwrite each other; use a per-session name if that matters.
fn autosave_path() -> PathBuf {
    std::env::temp_dir().join("gnom3d-autosave.g3d")
}

/// A cue being recalled: fixtures crossfade from `from` (their states at GO) over the cue's fade.
struct CueFade {
    cue: usize,
    from: Vec<(ObjectId, FixtureState)>,
    start: std::time::Instant,
}

struct App {
    cue_fade: Option<CueFade>,
    next_cue: usize,
    record_fade: f32,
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
    explorer_filter: String,
    mode: Mode,
    /// Selected objects; the last one is the primary (inspector, gizmo pivot).
    selection: Vec<ObjectId>,
    tool: Tool,
    /// Measure tool points (0..2).
    measure: Vec<Vec3>,
    array_count: usize,
    array_circular: bool,
    array_offset: Vec3,
    array_center: Vec3,
    /// Scene camera the viewport looks through instead of the orbit camera.
    look_through: Option<ObjectId>,
    autosave_at: Instant,
    autosave_revision: u64,
    /// Autosave found at startup, waiting for the user to recover or discard it.
    recovery: Option<PathBuf>,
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
    library_open: bool,
    lib_filter: library::Filter,
    lib_selected: Option<library::Item>,
    /// Truss new fixtures hang on (the last truss selected while the library is open).
    lib_hang: Option<ObjectId>,
    lib_thumbs: HashMap<String, egui::TextureHandle>,
    lib_thumb_budget: u32,
    /// Live preview and thumbnail renderers, created when the library first opens.
    lib_renderers: Option<(Renderer, Renderer)>,
    lib_tex: Option<(egui::TextureId, u64)>,
    /// Preview azimuth, elevation (degrees) and zoom.
    lib_view: (f32, f32, f32),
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
            explorer_filter: String::new(),
            cue_fade: None,
            next_cue: 0,
            record_fade: 3.0,
            mode: Mode::Design,
            selection: Vec::new(),
            tool: Tool::Move,
            measure: Vec::new(),
            array_count: 4,
            array_circular: false,
            array_offset: Vec3::X,
            array_center: Vec3::ZERO,
            look_through: None,
            autosave_at: Instant::now(),
            autosave_revision: 0,
            recovery: autosave_path().exists().then(autosave_path),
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
            library_open: false,
            lib_filter: library::Filter::All,
            lib_selected: None,
            lib_hang: None,
            lib_thumbs: HashMap::new(),
            lib_thumb_budget: 0,
            lib_renderers: None,
            lib_tex: None,
            lib_view: (35.0, 18.0, 1.0),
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
        let scene = &self.mcp.session.doc.scene;
        self.selection.retain(|id| scene.get(*id).is_some());
    }

    fn autosave(&mut self, ctx: &egui::Context) {
        let s = &self.mcp.session;
        if !s.is_dirty() || s.doc.revision == self.autosave_revision {
            return;
        }
        let wait = Duration::from_secs(60).saturating_sub(self.autosave_at.elapsed());
        if !wait.is_zero() {
            // An idle window draws no frames; wake it when the autosave is due.
            ctx.request_repaint_after(wait);
            return;
        }
        self.autosave_at = Instant::now();
        self.autosave_revision = s.doc.revision;
        if let Err(e) = project::save(&autosave_path(), &ProjectFile::new(s.name.clone(), s.doc.scene.clone())) {
            self.status = format!("Error: autosave failed: {e}");
        }
    }

    fn primary(&self) -> Option<ObjectId> {
        self.selection.last().copied()
    }

    fn select(&mut self, id: Option<ObjectId>) {
        self.selection = id.into_iter().collect();
    }

    fn toggle_selected(&mut self, id: ObjectId) {
        match self.selection.iter().position(|&s| s == id) {
            Some(i) => {
                self.selection.remove(i);
            }
            None => self.selection.push(id),
        }
    }

    /// Camera the viewport renders: a scene camera when looking through one, otherwise the orbit.
    fn view_camera(&self) -> Camera {
        self.look_through.and_then(|id| self.scene().get(id)).and_then(Camera::from_object).unwrap_or_else(|| self.orbit.camera())
    }

    fn origins(&self) -> Origins {
        self.selection.iter().filter_map(|&id| self.scene().get(id)).filter(|o| !o.locked).map(|o| (o.id, o.transform)).collect()
    }

    fn title(&self) -> String {
        let s = &self.mcp.session;
        let file =
            s.path.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "unsaved".into());
        format!("GNOM3D — {} ({}){}", s.name, file, if s.is_dirty() { " •" } else { "" })
    }

    // ---------------------------------------------------------------- file actions

    fn new_project(&mut self, make: fn() -> Scene) {
        let scene = make();
        self.mcp.session = Session::new("Untitled show", scene);
        self.select(None);
        self.status = "New project".into();
    }

    fn open_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("GNOM3D project", &["g3d"]).pick_file() {
            match Session::open(&p) {
                Ok(s) => {
                    self.mcp.session = s;
                    self.select(None);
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
                let _ = std::fs::remove_file(autosave_path());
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
        let result = self.renderer.capture(&scene, &self.view_camera(), &opts).and_then(|(img, _)| img.save(&p).map_err(|e| e.to_string()));
        self.status = match result {
            Ok(()) => format!("Captured {}", p.display()),
            Err(e) => format!("Error: capture failed: {e}"),
        };
    }

    fn import_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("glTF binary", &["glb"]).pick_file() else { return };
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "model".into());
        let at = Transform::at(Vec3::new(self.orbit.target.x, 0.0, self.orbit.target.z));
        let cmds = std::fs::read(&p)
            .map_err(|e| e.to_string())
            .and_then(|b| model::import_commands(self.scene(), &name, &b, at, [0.7, 0.7, 0.72]));
        match cmds {
            Ok(commands) => {
                if let Some(o) = self.exec(Command::Batch { commands }) {
                    self.select(o.affected.last().copied());
                    self.status = format!("Imported {}", p.display());
                }
            }
            Err(e) => self.status = format!("Error: import failed: {e}"),
        }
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
            self.select(o.affected.first().copied());
        }
    }

    /// Add a library item: fixtures hang on the chosen truss (next free slot), the rest stand at the orbit target.
    fn library_add(&mut self, item: &library::Item) {
        let Some(mut obj) = library::object(self.scene(), item) else { return };
        let target = Vec3::new(self.orbit.target.x, 0.0, self.orbit.target.z);
        if let ObjectKind::Fixture(f) = &obj.kind {
            let n = self.scene().fixtures().filter(|(_, g)| g.type_id == f.type_id).count() + 1;
            obj.name = format!("{} {n}", obj.name);
            match self.lib_hang.and_then(|id| library::truss_slot(self.scene(), id)) {
                Some(at) => obj.transform = at,
                None => obj.transform.position = target,
            }
        } else {
            obj.transform.position += target;
        }
        let hung = self.lib_hang.is_some() && obj.transform.position != target;
        let name = obj.name.clone();
        self.add_object(obj.name, obj.transform, obj.kind);
        self.status = match (obj_is_fixture(item), hung, self.lib_hang.is_some()) {
            (true, false, true) => format!("{name}: the truss is full, placed on the floor"),
            _ => format!("Added {name}"),
        };
    }

    fn library_window(&mut self, ctx: &egui::Context) {
        if !self.library_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Library")
            .open(&mut open)
            .default_size([1040.0, 640.0])
            .min_size([720.0, 460.0])
            .collapsible(false)
            .show(ctx, |ui| self.library_ui(ui));
        self.library_open &= open;
    }

    fn library_ui(&mut self, ui: &mut egui::Ui) {
        self.lib_thumb_budget = 2;
        if let Some(id) = self.primary().filter(|&id| matches!(self.scene().get(id).map(|o| &o.kind), Some(ObjectKind::Truss { .. }))) {
            self.lib_hang = Some(id);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.library_filter).hint_text("Search fixtures, structures, models…").desired_width(260.0),
            );
            for (f, label) in library::FILTERS {
                if ui.selectable_label(self.lib_filter == f, label).clicked() {
                    self.lib_filter = f;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Import GLB…").clicked() {
                    self.import_dialog();
                }
            });
        });
        ui.separator();
        let items = library::items(self.scene(), self.lib_filter, &self.library_filter);
        if self.lib_selected.as_ref().is_none_or(|s| !items.contains(s)) {
            self.lib_selected = items.first().cloned();
        }
        let detail_w = 380.0;
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            let grid_w = (ui.available_width() - detail_w - 20.0).max(200.0);
            ui.allocate_ui_with_layout(egui::vec2(grid_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("lib-grid").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                    ui.horizontal_wrapped(|ui| {
                        for item in &items {
                            self.library_card(ui, item);
                        }
                    });
                    if items.is_empty() {
                        ui.label(RichText::new("Nothing matches this search.").weak());
                    }
                });
            });
            ui.separator();
            ui.allocate_ui_with_layout(egui::vec2(detail_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("lib-detail").show(ui, |ui| self.library_detail(ui));
            });
        });
    }

    fn library_card(&mut self, ui: &mut egui::Ui, item: &library::Item) {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(176.0, 172.0), Sense::click());
        let thumb = self.thumbnail(ui.ctx(), item);
        let (title, sub) = library::caption(self.scene(), item);
        let p = ui.painter();
        p.rect_filled(rect, 6.0, if resp.hovered() { Color32::from_gray(52) } else { Color32::from_gray(36) });
        let img = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 6.0), egui::vec2(164.0, 112.0));
        match thumb {
            Some(id) => p.image(id, img, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE),
            None => p.rect_filled(img, 4.0, Color32::from_gray(22)),
        };
        let text = |s: String, size: f32, color: Color32, rows: usize| {
            let mut job = egui::text::LayoutJob::simple(s, egui::FontId::proportional(size), color, 164.0);
            job.wrap.max_rows = rows;
            job.wrap.overflow_character = Some('…');
            p.layout_job(job)
        };
        let t = text(title, 13.0, Color32::from_gray(235), 2);
        let title_h = t.size().y;
        p.galley(img.left_bottom() + egui::vec2(0.0, 5.0), t, Color32::WHITE);
        p.galley(img.left_bottom() + egui::vec2(0.0, 7.0 + title_h), text(sub.clone(), 11.0, Color32::from_gray(150), 1), Color32::WHITE);
        if self.lib_selected.as_ref() == Some(item) {
            p.rect_stroke(rect, 6.0, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
        }
        if resp.clicked() {
            self.lib_selected = Some(item.clone());
        }
        if resp.double_clicked() {
            self.library_add(item);
        }
        resp.on_hover_text(sub);
    }

    fn preview_options(&self, scene: &Scene, width: u32, height: u32) -> RenderOptions {
        let (lo, hi) = library::bounds(scene);
        // Same downlight as the viewport's work light, 8 m above: readable bodies at normal exposure.
        let work_light = Some((lo + hi) / 2.0 + Vec3::new(0.0, 8.0, 3.0));
        RenderOptions { width, height, quality: Quality::Medium, exposure: self.exposure, work_light, grid: true, ..Default::default() }
    }

    fn lib_renderers(&mut self) -> &mut (Renderer, Renderer) {
        let rs = &self.render_state;
        self.lib_renderers
            .get_or_insert_with(|| (Renderer::new(rs.device.clone(), rs.queue.clone()), Renderer::new(rs.device.clone(), rs.queue.clone())))
    }

    /// Cached card picture; renders at most `lib_thumb_budget` new ones per frame.
    fn thumbnail(&mut self, ctx: &egui::Context, item: &library::Item) -> Option<egui::TextureId> {
        let key = item.key();
        if let Some(t) = self.lib_thumbs.get(&key) {
            return Some(t.id());
        }
        if self.lib_thumb_budget == 0 {
            ctx.request_repaint();
            return None;
        }
        self.lib_thumb_budget -= 1;
        let scene = library::preview_scene(self.scene(), item)?;
        let cam = library::frame(library::bounds(&scene), 35.0, 18.0, 1.0);
        let opts = self.preview_options(&scene, 328, 224);
        match self.lib_renderers().1.capture(&scene, &cam, &opts) {
            Ok((img, _)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                let tex = ctx.load_texture(key.clone(), image, egui::TextureOptions::LINEAR);
                let id = tex.id();
                self.lib_thumbs.insert(key, tex);
                Some(id)
            }
            Err(e) => {
                self.status = format!("Error: preview failed: {e}");
                None
            }
        }
    }

    fn library_detail(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.lib_selected.clone() else {
            ui.label(RichText::new("Pick an item to see it in 3D.").weak());
            return;
        };
        // Live turntable preview: drag to rotate, scroll to zoom, double-click to reset.
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 290.0), Sense::click_and_drag());
        if resp.dragged() {
            let d = resp.drag_delta();
            self.lib_view.0 -= d.x * 0.4;
            self.lib_view.1 = (self.lib_view.1 + d.y * 0.3).clamp(-10.0, 85.0);
        } else {
            self.lib_view.0 += ui.input(|i| i.stable_dt).min(0.1) * 15.0;
        }
        if resp.hovered() {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            self.lib_view.2 = (self.lib_view.2 * (1.0 + s * 0.002)).clamp(0.5, 4.0);
        }
        if resp.double_clicked() {
            self.lib_view = (35.0, 18.0, 1.0);
        }
        if let Some(scene) = library::preview_scene(self.scene(), &item) {
            let ppp = ui.ctx().pixels_per_point();
            let (w, h) = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
            let (az, el, zoom) = self.lib_view;
            let cam = library::frame(library::bounds(&scene), az, el, zoom);
            let opts = self.preview_options(&scene, w.max(16), h.max(16));
            let r = &mut self.lib_renderers().0;
            r.render(&scene, &cam, &opts);
            let (view, generation) = (r.output_view().expect("rendered").clone(), r.output_generation);
            let rs = &self.render_state;
            let tid = match self.lib_tex {
                Some((tid, g)) if g == generation => tid,
                Some((tid, _)) => {
                    rs.renderer.write().update_egui_texture_from_wgpu_texture(&rs.device, &view, eframe::wgpu::FilterMode::Linear, tid);
                    tid
                }
                None => rs.renderer.write().register_native_texture(&rs.device, &view, eframe::wgpu::FilterMode::Linear),
            };
            self.lib_tex = Some((tid, generation));
            let p = ui.painter_at(rect);
            p.image(tid, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            p.text(
                rect.left_bottom() + egui::vec2(8.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                "Drag to rotate · scroll to zoom · double-click to reset",
                egui::FontId::proportional(11.0),
                Color32::from_gray(170),
            );
            ui.ctx().request_repaint();
        }
        let (title, sub) = library::caption(self.scene(), &item);
        ui.add_space(6.0);
        ui.heading(title);
        ui.label(RichText::new(sub).weak());
        ui.add_space(6.0);

        let is_fixture = obj_is_fixture(&item);
        let truss = self.lib_hang.and_then(|id| self.scene().get(id)).filter(|o| matches!(o.kind, ObjectKind::Truss { .. }));
        let truss_name = truss.map(|o| o.name.clone());
        let label = match (&truss_name, is_fixture) {
            (Some(n), true) => format!("Hang on {n}"),
            _ => "Add to scene".to_owned(),
        };
        let add = egui::Button::new(RichText::new(label).strong().color(Color32::BLACK)).fill(ACCENT);
        if ui.add_sized([ui.available_width(), 34.0], add).clicked() {
            self.library_add(&item);
        }
        ui.horizontal_wrapped(|ui| {
            match (&truss_name, is_fixture) {
                (Some(_), true) => {
                    ui.label(RichText::new("Fills the next free 60 cm slot.").weak());
                    if ui.small_button("Stand on the floor instead").clicked() {
                        self.lib_hang = None;
                    }
                }
                (None, true) => {
                    ui.label(RichText::new("Select a truss in the scene to hang fixtures on it.").weak());
                }
                _ => {
                    ui.label(RichText::new("Placed at the view's centre.").weak());
                }
            }
            ui.label(RichText::new("Double-click a card to add it.").weak());
        });
        ui.add_space(8.0);
        self.library_specs(ui, &item);
    }

    fn library_specs(&self, ui: &mut egui::Ui, item: &library::Item) {
        let row = |ui: &mut egui::Ui, k: &str, v: String| {
            ui.label(RichText::new(k).weak());
            ui.label(v);
            ui.end_row();
        };
        egui::Grid::new("lib-specs").num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| match item {
            library::Item::Fixture(id) => {
                let Some(t) = fixtures::find(id) else { return };
                row(ui, "Manufacturer", t.manufacturer.to_owned());
                row(ui, "Type", library::category(t.category).to_owned());
                row(ui, "Power", format!("{:.0} W", t.power_w));
                row(ui, "Output", format!("{:.0} lm", t.luminous_flux_lm));
                row(ui, "Beam", library::beam(t));
                if t.is_moving() {
                    row(ui, "Pan / tilt", format!("{:.0}° / {:.0}°", t.pan_range_deg, t.tilt_range_deg));
                    row(ui, "Speed", format!("{:.0}°/s pan, {:.0}°/s tilt", t.pan_speed_deg_s, t.tilt_speed_deg_s));
                }
                let color = match t.color {
                    fixtures::ColorSystem::Rgb => "RGB mixing".to_owned(),
                    fixtures::ColorSystem::Rgbw => "RGBW mixing".to_owned(),
                    fixtures::ColorSystem::FixedCct { kelvin } => format!("White, {kelvin:.0} K"),
                };
                row(ui, "Colour", color);
                row(ui, "Weight", format!("{:.1} kg", t.weight_kg));
                let modes: Vec<_> = t.modes.iter().map(|m| format!("{} ({} ch)", m.name, m.footprint())).collect();
                row(ui, "DMX modes", modes.join(", "));
                row(ui, "Data", library::source(t.data_source).to_owned());
            }
            _ => {
                let Some(scene) = library::preview_scene(self.scene(), item) else { return };
                let (lo, hi) = library::bounds(&scene);
                let (f, u) = (self.units.factor(), self.units.suffix());
                let d = (hi - lo) * f;
                row(ui, "Size (W × H × D)", format!("{:.2} × {:.2} × {:.2}{u}", d.x, d.y, d.z));
                if let library::Item::Model(k) = item {
                    row(ui, "Triangles", self.scene().assets.get(k).map_or(0, |m| m.indices.len() / 3).to_string());
                }
            }
        });
        if let library::Item::Fixture(id) = item
            && let Some(t) = fixtures::find(id)
            && !t.notes.is_empty()
        {
            ui.add_space(4.0);
            ui.label(RichText::new(t.notes).weak().small());
        }
    }

    fn duplicate_selected(&mut self) {
        let mut commands = Vec::new();
        for id in &self.selection {
            let Some(mut o) = self.scene().get(*id).cloned() else { continue };
            o.id = ObjectId(0);
            o.name = format!("{} copy", o.name);
            o.transform.position.x += 1.0;
            if let ObjectKind::Fixture(f) = &mut o.kind {
                f.patch = None;
            }
            commands.push(Command::Insert { object: o, index: None });
        }
        if !commands.is_empty()
            && let Some(out) = self.exec(Command::Batch { commands })
        {
            self.selection = out.affected;
        }
    }

    fn delete_selected(&mut self) {
        let commands: Vec<_> = std::mem::take(&mut self.selection).into_iter().map(|id| Command::Delete { id }).collect();
        if !commands.is_empty() {
            self.exec(Command::Batch { commands });
        }
    }

    /// Above the first stage (or the orbit target), clear of the highest rigging.
    fn work_light_position(&self) -> Vec3 {
        let sc = self.scene();
        let c = sc.objects.iter().find(|o| matches!(o.kind, ObjectKind::Stage { .. })).map_or(self.orbit.target, |o| o.transform.position);
        let top =
            sc.objects.iter().filter(|o| !matches!(o.kind, ObjectKind::Camera { .. })).map(|o| o.transform.position.y).fold(6.5, f32::max);
        Vec3::new(c.x, top + 1.5, c.z)
    }

    fn render_options(&self) -> RenderOptions {
        RenderOptions {
            quality: self.quality,
            exposure: self.exposure,
            work_light: self.work_light.then(|| self.work_light_position()),
            grid: self.mode != Mode::Lighting || self.work_light,
            selected: self.selection.clone(),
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
            if pressed(sc(Modifiers::NONE, Key::F)) {
                self.focus_selection();
            }
            if pressed(sc(Modifiers::COMMAND, Key::A)) {
                self.select_all();
            }
            if pressed(sc(Modifiers::NONE, Key::Space)) {
                self.go(self.next_cue);
            }
            if pressed(sc(Modifiers::NONE, Key::L)) {
                self.library_open = !self.library_open;
            }
            if pressed(sc(Modifiers::NONE, Key::M)) {
                self.tool = Tool::Measure;
            }
            if pressed(sc(Modifiers::NONE, Key::W)) {
                self.tool = Tool::Move;
            }
            if pressed(sc(Modifiers::NONE, Key::E)) {
                self.tool = Tool::Rotate;
            }
            if pressed(sc(Modifiers::NONE, Key::Escape)) {
                self.select(None);
                self.measure.clear();
                self.look_through = None;
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("GNOM3D").strong().color(ACCENT));
            ui.separator();
            ui.menu_button("File", |ui| {
                if ui.button("New empty project").clicked() {
                    self.request(Pending::New(templates::empty));
                }
                if ui.button("New concert template (24 moving heads)").clicked() {
                    self.request(Pending::New(|| templates::concert(24)));
                }
                if ui.button("New theatre template (stage, stairs, risers, walls)").clicked() {
                    self.request(Pending::New(templates::theatre));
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
                if ui.button("Import GLB model…").clicked() {
                    self.import_dialog();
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
                if ui.add_enabled(!self.selection.is_empty(), egui::Button::new("Duplicate  Ctrl+D")).clicked() {
                    self.duplicate_selected();
                }
                if ui.add_enabled(!self.selection.is_empty(), egui::Button::new("Delete  Del")).clicked() {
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
            egui::ComboBox::from_id_salt("quality").selected_text(format!("Quality: {}", self.quality.label())).show_ui(ui, |ui| {
                for q in Quality::ALL {
                    ui.selectable_value(&mut self.quality, q, q.label());
                }
            });
            ui.add(egui::Slider::new(&mut self.exposure, 0.001..=0.2).logarithmic(true).text("Exposure"));
            egui::ComboBox::from_id_salt("units").selected_text(format!("Units: {}", self.units.suffix().trim())).width(80.0).show_ui(
                ui,
                |ui| {
                    for u in Units::ALL {
                        ui.selectable_value(&mut self.units, u, u.suffix().trim());
                    }
                },
            );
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
        ui.add(egui::TextEdit::singleline(&mut self.explorer_filter).hint_text("Search…").desired_width(f32::INFINITY));
        let mut select = None;
        let mut select_group = None;
        let mut toggle = None;
        let additive = ui.input(|i| i.modifiers.command);
        let filter = self.explorer_filter.to_lowercase();
        // Rows grouped by kind, groups in order of first appearance.
        let mut groups = Vec::<(&str, Vec<_>)>::new();
        for o in &self.scene().objects {
            if !filter.is_empty() && !o.name.to_lowercase().contains(&filter) && !o.kind.label().contains(&filter) {
                continue;
            }
            let row = (o.id, o.name.clone(), o.visible, o.locked);
            match groups.iter_mut().find(|(l, _)| *l == o.kind.label()) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((o.kind.label(), vec![row])),
            }
        }
        egui::ScrollArea::vertical().id_salt("explorer").max_height(ui.available_height() * 0.5).show(ui, |ui| {
            for (label, rows) in groups {
                egui::CollapsingHeader::new(format!("{label} ({})", rows.len()))
                    .id_salt(label)
                    .default_open(rows.len() <= 8)
                    .open(if filter.is_empty() { None } else { Some(true) })
                    .show(ui, |ui| {
                        if rows.len() > 1 && ui.small_button(format!("Select all {}", rows.len())).clicked() {
                            select_group = Some(rows.iter().map(|r| r.0).collect::<Vec<_>>());
                        }
                        for (id, name, mut visible, locked) in rows {
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut visible, "").on_hover_text("Visible").changed() {
                                    toggle = Some((id, visible));
                                }
                                let lock = if locked { " (locked)" } else { "" };
                                let row = ui.selectable_label(self.selection.contains(&id), format!("{name}{lock}"));
                                if row.clicked() {
                                    select = Some(id);
                                }
                                if row.secondary_clicked() && !self.selection.contains(&id) {
                                    self.select(Some(id));
                                }
                                row.context_menu(|ui| self.object_menu(ui));
                            });
                        }
                    });
            }
        });
        if let Some(ids) = select_group {
            self.selection = ids;
        }
        match select {
            Some(id) if additive => self.toggle_selected(id),
            Some(id) => self.select(Some(id)),
            None => {}
        }
        if let Some((id, visible)) = toggle {
            self.exec(Command::SetVisible { id, visible });
        }
        ui.separator();
        ui.heading("Add");
        let open = egui::Button::new(RichText::new("Open library  (L)").strong().color(Color32::BLACK)).fill(ACCENT);
        if ui.add_sized([ui.available_width(), 32.0], open).on_hover_text("Fixtures, structures and models, with a 3D preview").clicked() {
            self.library_open = true;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, st) in library::STRUCTURES.iter().enumerate() {
                if ui.button(st.name).on_hover_text(st.hint).clicked() {
                    self.library_add(&library::Item::Structure(i));
                }
            }
            if ui.button("Camera (from view)").clicked() {
                let c = self.view_camera();
                let n = self.scene().objects.iter().filter(|o| matches!(o.kind, ObjectKind::Camera { .. })).count() + 1;
                self.add_object(format!("Camera {n}"), c.object_transform(), ObjectKind::Camera { fov_y_deg: c.fov_y_deg });
            }
            if ui.button("Model (GLB)…").clicked() {
                self.import_dialog();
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
        let Some(o) = self.primary().and_then(|id| self.scene().get(id)).cloned() else {
            self.scene_settings(ui);
            return;
        };
        let id = o.id;
        ui.heading(o.kind.label().to_uppercase());
        if self.selection.len() > 1 {
            ui.label(
                RichText::new(format!("{} selected · gizmo, fixture controls, Delete/Duplicate act on all", self.selection.len()))
                    .color(ACCENT),
            );
        }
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
            ObjectKind::Model { asset, color } => {
                match self.scene().assets.get(asset.as_str()) {
                    Some(m) => {
                        let s = m.max - m.min;
                        ui.label(format!("{} triangles · {:.2} × {:.2} × {:.2} m", m.triangles(), s.x, s.y, s.z));
                    }
                    None => {
                        ui.colored_label(WARN, format!("Missing asset {asset}"));
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Color");
                    kind_changed |= ui.color_edit_button_rgb(color).changed();
                });
            }
            ObjectKind::Steps { width, count, step_depth, step_height } => {
                egui::Grid::new("steps").show(ui, |ui| {
                    ui.label("Width");
                    kind_changed |= self.len_edit(ui, width);
                    ui.end_row();
                    ui.label("Steps");
                    kind_changed |= ui.add(egui::DragValue::new(count).range(1..=200)).changed();
                    ui.end_row();
                    for (label, v) in [("Step depth", step_depth), ("Step height", step_height)] {
                        ui.label(label);
                        kind_changed |= self.len_edit(ui, v);
                        ui.end_row();
                    }
                });
                ui.label(RichText::new("Rises towards the object's local -Z. Rotate 180° to face the other way.").weak());
            }
            ObjectKind::Camera { fov_y_deg } => {
                ui.horizontal(|ui| {
                    ui.label("Vertical FOV");
                    kind_changed |= ui.add(egui::Slider::new(fov_y_deg, 5.0..=120.0).suffix("°")).changed();
                });
                if self.look_through == Some(id) {
                    if ui.button("Back to orbit view").clicked() {
                        self.look_through = None;
                    }
                } else if ui.button("Look through camera").clicked() {
                    self.look_through = Some(id);
                }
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
                self.focus_selection();
            }
        });
        ui.separator();
        self.arrange_panel(ui);
    }

    fn arrange_panel(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Arrange").default_open(true).show(ui, |ui| {
            let n = self.selection.len();
            let mut job = None;
            ui.horizontal(|ui| {
                ui.label("Align to primary");
                for a in Axis::ALL {
                    if ui.add_enabled(n >= 2, egui::Button::new(format!("{a:?}"))).clicked() {
                        job = Some(arrange::align(self.scene(), &self.ordered_selection(), a));
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Distribute evenly");
                for a in Axis::ALL {
                    if ui.add_enabled(n >= 3, egui::Button::new(format!("{a:?}"))).clicked() {
                        job = Some(arrange::distribute(self.scene(), &self.selection, a));
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Array");
                ui.add(egui::DragValue::new(&mut self.array_count).range(2..=200).suffix(" items"));
                ui.checkbox(&mut self.array_circular, "Circular");
            });
            let (mut v, label) = if self.array_circular { (self.array_center, "Centre") } else { (self.array_offset, "Step") };
            ui.horizontal(|ui| {
                ui.label(label);
                for k in 0..3 {
                    self.len_edit(ui, &mut v[k]);
                }
            });
            if self.array_circular {
                self.array_center = v;
                if ui.small_button("Centre = orbit target").clicked() {
                    self.array_center = self.orbit.target;
                }
            } else {
                self.array_offset = v;
            }
            if ui.add_enabled(n >= 1, egui::Button::new("Create array")).clicked() {
                let (offset, rot) =
                    if self.array_circular { (Vec3::ZERO, 360.0 / self.array_count as f32) } else { (self.array_offset, 0.0) };
                job = Some(arrange::array(self.scene(), &self.selection, self.array_count, offset, rot, self.array_center));
            }
            if let Some(job) = job {
                match job {
                    Ok(commands) => {
                        if let Some(o) = self.exec(Command::Batch { commands })
                            && !o.affected.is_empty()
                        {
                            self.selection = o.affected;
                        }
                    }
                    Err(e) => self.status = format!("Error: {e}"),
                }
            }
        });
    }

    /// Selection with the primary first (align uses the first id as reference).
    fn ordered_selection(&self) -> Vec<ObjectId> {
        let mut v = self.selection.clone();
        v.rotate_right(1);
        v
    }

    fn focus_selection(&mut self) {
        let ps: Vec<Vec3> = self.selection.iter().filter_map(|&id| self.scene().get(id)).map(|o| o.transform.position).collect();
        if !ps.is_empty() {
            self.orbit.target = ps.iter().sum::<Vec3>() / ps.len() as f32;
            self.look_through = None;
        }
    }

    fn select_all(&mut self) {
        self.selection = self.scene().objects.iter().filter(|o| o.visible && !o.locked).map(|o| o.id).collect();
    }

    fn object_menu(&mut self, ui: &mut egui::Ui) {
        let has = !self.selection.is_empty();
        let clicked = |ui: &mut egui::Ui, enabled: bool, label: &str| ui.add_enabled(enabled, egui::Button::new(label)).clicked();
        if clicked(ui, has, "Duplicate  Ctrl+D") {
            self.duplicate_selected();
        }
        if clicked(ui, has, "Delete  Del") {
            self.delete_selected();
        }
        if clicked(ui, has, "Focus  F") {
            self.focus_selection();
        }
        ui.separator();
        if clicked(ui, has, "Hide") {
            let commands = std::mem::take(&mut self.selection).into_iter().map(|id| Command::SetVisible { id, visible: false }).collect();
            self.exec(Command::Batch { commands });
        }
        let locked = self.primary().and_then(|id| self.scene().get(id)).is_some_and(|o| o.locked);
        if clicked(ui, has, if locked { "Unlock" } else { "Lock" }) {
            let commands = self.selection.iter().map(|&id| Command::SetLocked { id, locked: !locked }).collect();
            self.exec(Command::Batch { commands });
        }
        if clicked(ui, has, "Select same type") {
            let kind = self.primary().and_then(|id| self.scene().get(id)).map(|o| o.kind.label());
            self.selection = self.scene().objects.iter().filter(|o| Some(o.kind.label()) == kind && o.visible).map(|o| o.id).collect();
        }
        ui.separator();
        if clicked(ui, true, "Select all  Ctrl+A") {
            self.select_all();
        }
        if clicked(ui, true, "Show all hidden") {
            let commands =
                self.scene().objects.iter().filter(|o| !o.visible).map(|o| Command::SetVisible { id: o.id, visible: true }).collect();
            self.exec(Command::Batch { commands });
        }
    }

    /// Selected fixtures, or every fixture when the selection holds none.
    fn fixture_targets(&self) -> (Vec<ObjectId>, bool) {
        let sel: Vec<_> =
            self.selection.iter().copied().filter(|&id| self.scene().get(id).is_some_and(|o| o.fixture().is_some())).collect();
        if sel.is_empty() { (self.scene().fixtures().map(|(o, _)| o.id).collect(), true) } else { (sel, false) }
    }

    /// Apply `f` to the state of `ids` in one batch; with `gesture`, slider drags merge into one undo step.
    fn set_fixtures(&mut self, ids: &[ObjectId], gesture: Option<&str>, f: impl Fn(&mut FixtureState)) {
        let commands: Vec<_> = ids
            .iter()
            .filter_map(|&id| self.scene().get(id)?.fixture().map(|fx| (id, fx.state)))
            .map(|(id, mut state)| {
                f(&mut state);
                Command::SetFixtureState { id, state }
            })
            .collect();
        let batch = Command::Batch { commands };
        match gesture {
            Some(key) => self.exec_gesture(key.into(), batch),
            None => {
                self.exec(batch);
            }
        }
    }

    /// Start recalling cue `i` (fades from the current states).
    fn go(&mut self, i: usize) {
        let Some(c) = self.scene().cues.get(i) else { return };
        let ids: Vec<_> = c.states.iter().map(|(id, _)| *id).collect();
        let from = cue::record(self.scene(), "", 0.0, &ids).states;
        self.mcp.session.doc.end_gesture();
        self.cue_fade = Some(CueFade { cue: i, from, start: std::time::Instant::now() });
        self.next_cue = (i + 1) % self.scene().cues.len();
    }

    /// Advance a running fade one frame. The whole fade is one undo step.
    fn tick_fade(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.cue_fade else { return };
        let Some(c) = self.scene().cues.get(f.cue) else {
            self.cue_fade = None;
            return;
        };
        let t = if c.fade_s > 0.0 { f.start.elapsed().as_secs_f32() / c.fade_s } else { 1.0 };
        let cmd = cue::fade_commands(self.scene(), &f.from, c, t);
        self.exec_gesture("cue-fade".into(), cmd);
        if t >= 1.0 {
            self.cue_fade = None;
            self.mcp.session.doc.end_gesture();
        } else {
            ctx.request_repaint();
        }
    }

    fn cues_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Cues");
        let (ids, all) = self.fixture_targets();
        ui.horizontal(|ui| {
            let what = if all { "all fixtures".to_owned() } else { format!("{} selected", ids.len()) };
            if ui.button("Record").on_hover_text(format!("Store the current look of {what} as a new cue")).clicked() {
                let mut cues = self.scene().cues.clone();
                let name = format!("Cue {}", cues.len() + 1);
                cues.push(cue::record(self.scene(), &name, self.record_fade, if all { &[] } else { &ids }));
                self.exec(Command::SetCues { cues });
            }
            ui.add(egui::DragValue::new(&mut self.record_fade).range(0.0..=cue::MAX_FADE_S).speed(0.1).suffix(" s fade"));
            let next = self.next_cue;
            if !self.scene().cues.is_empty() && ui.button(format!("GO {} (Space)", next + 1)).clicked() {
                self.go(next);
            }
        });
        if let Some(f) = &self.cue_fade {
            let fade = self.scene().cues.get(f.cue).map_or(1.0, |c| c.fade_s.max(1e-3));
            ui.add(egui::ProgressBar::new(f.start.elapsed().as_secs_f32() / fade).text(format!("Fading to cue {}", f.cue + 1)));
        }
        let mut cues = self.scene().cues.clone();
        let mut edit = None;
        let mut go = None;
        for (i, c) in cues.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let marker = if i == self.next_cue {
                    RichText::new(format!("{} >", i + 1)).color(ACCENT)
                } else {
                    RichText::new(format!("{} ", i + 1))
                };
                ui.label(marker);
                let name = ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(90.0));
                let fade = ui.add(egui::DragValue::new(&mut c.fade_s).range(0.0..=cue::MAX_FADE_S).speed(0.1).suffix(" s"));
                if name.lost_focus() || fade.drag_stopped() || (fade.changed() && !fade.dragged()) {
                    edit = Some(None);
                }
                if ui.small_button("GO").clicked() {
                    go = Some(i);
                }
                if ui.small_button("Update").on_hover_text("Re-record this cue's fixtures from the current look").clicked() {
                    let ids: Vec<_> = c.states.iter().map(|(id, _)| *id).collect();
                    c.states = cue::record(self.scene(), "", 0.0, &ids).states;
                    edit = Some(None);
                }
                if ui.small_button("Del").on_hover_text("Delete cue").clicked() {
                    edit = Some(Some(i));
                }
            });
        }
        if let Some(delete) = edit {
            if let Some(i) = delete {
                cues.remove(i);
                self.next_cue = self.next_cue.min(cues.len().saturating_sub(1));
            }
            self.exec(Command::SetCues { cues });
        }
        if let Some(i) = go {
            self.go(i);
        }
        if self.scene().cues.is_empty() {
            ui.label(RichText::new("Set a look, then Record. GO (or Space) recalls cues in order with their fade.").weak());
        }
    }

    fn lighting_panel(&mut self, ui: &mut egui::Ui) {
        let (ids, all) = self.fixture_targets();
        ui.heading("Lighting");
        ui.label(
            RichText::new(if all {
                format!("All {} fixtures (select some to narrow)", ids.len())
            } else {
                format!("{} selected fixtures", ids.len())
            })
            .color(ACCENT),
        );
        let Some(first) = ids.first().and_then(|&id| self.scene().get(id)?.fixture()).map(|f| f.state) else {
            ui.label(RichText::new("No fixtures yet: open the Library (L) to add some.").weak());
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if ui.button("Select all fixtures").clicked() {
                self.selection = self.scene().fixtures().map(|(o, _)| o.id).collect();
            }
            if ui.button("Blackout").clicked() {
                self.set_fixtures(&ids, None, |s| s.dimmer = 0.0);
            }
            if ui.button("Full").clicked() {
                self.set_fixtures(&ids, None, |s| s.dimmer = 1.0);
            }
            if ui.button("Shutters open").clicked() {
                self.set_fixtures(&ids, None, |s| s.shutter_open = true);
            }
            if ui.button("Pan/tilt home").clicked() {
                self.set_fixtures(&ids, None, |s| (s.pan_deg, s.tilt_deg) = (0.0, 0.0));
            }
        });
        let mut st = first;
        egui::Grid::new("master").num_columns(2).show(ui, |ui| {
            ui.label("Dimmer");
            if ui.add(egui::Slider::new(&mut st.dimmer, 0.0..=1.0)).changed() {
                self.set_fixtures(&ids, Some("master-dimmer"), |s| s.dimmer = st.dimmer);
            }
            ui.end_row();
            ui.label("Zoom");
            if ui
                .add(egui::Slider::new(&mut st.zoom_deg, 2.0..=60.0).suffix("°"))
                .on_hover_text("Clamped to each fixture's range")
                .changed()
            {
                self.set_fixtures(&ids, Some("master-zoom"), |s| s.zoom_deg = st.zoom_deg);
            }
            ui.end_row();
            ui.label("Pan");
            if ui.add(egui::Slider::new(&mut st.pan_deg, -270.0..=270.0).suffix("°")).changed() {
                self.set_fixtures(&ids, Some("master-pan"), |s| s.pan_deg = st.pan_deg);
            }
            ui.end_row();
            ui.label("Tilt");
            if ui.add(egui::Slider::new(&mut st.tilt_deg, -135.0..=135.0).suffix("°")).changed() {
                self.set_fixtures(&ids, Some("master-tilt"), |s| s.tilt_deg = st.tilt_deg);
            }
            ui.end_row();
            ui.label("Color");
            if ui.color_edit_button_rgb(&mut st.color).changed() {
                self.set_fixtures(&ids, Some("master-color"), |s| s.color = st.color);
            }
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            const COLORS: [(&str, [f32; 3]); 9] = [
                ("Red", [1.0, 0.0, 0.0]),
                ("Amber", [1.0, 0.5, 0.05]),
                ("Yellow", [1.0, 0.9, 0.0]),
                ("Green", [0.0, 1.0, 0.1]),
                ("Cyan", [0.0, 0.8, 1.0]),
                ("Blue", [0.0, 0.2, 1.0]),
                ("Magenta", [1.0, 0.0, 0.7]),
                ("Lavender", [0.6, 0.4, 1.0]),
                ("White", [1.0, 1.0, 1.0]),
            ];
            for (label, c) in COLORS {
                let swatch = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
                if ui.add(egui::Button::new(RichText::new(label).color(Color32::BLACK)).fill(swatch)).clicked() {
                    self.set_fixtures(&ids, None, |s| s.color = c);
                }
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
            // Only the edited fields are copied, so other fixtures keep their own pan, colour, etc.
            let old = f.state;
            let mut ids = self.fixture_targets().0;
            if !ids.contains(&id) {
                ids = vec![id];
            }
            self.set_fixtures(&ids, Some(&format!("state{id}")), |x| {
                if s.pan_deg != old.pan_deg {
                    x.pan_deg = s.pan_deg;
                }
                if s.tilt_deg != old.tilt_deg {
                    x.tilt_deg = s.tilt_deg;
                }
                if s.dimmer != old.dimmer {
                    x.dimmer = s.dimmer;
                }
                if s.color != old.color {
                    x.color = s.color;
                }
                if s.zoom_deg != old.zoom_deg {
                    x.zoom_deg = s.zoom_deg;
                }
                if s.shutter_open != old.shutter_open {
                    x.shutter_open = s.shutter_open;
                }
            });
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
        ui.label(RichText::new("Select an object in the viewport or the scene list to edit it.").weak());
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
                        if ui.selectable_label(self.selection.contains(&id), name).clicked() {
                            self.select(Some(id));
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
                .primary()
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

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(Color32::from_rgb(24, 26, 30)).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, label, tip) in [
                    (Tool::Move, "Move", "W · drag the arrows, or drag objects directly"),
                    (Tool::Rotate, "Rotate", "E · drag a ring"),
                    (Tool::Measure, "Measure", "M · click two points on surfaces or the floor"),
                ] {
                    if ui.selectable_label(self.tool == t, label).on_hover_text(tip).clicked() {
                        self.tool = t;
                    }
                }
                ui.separator();
                for v in View::ALL {
                    if ui.selectable_label(self.orbit.view == v && self.look_through.is_none(), v.label()).clicked() {
                        self.orbit.view = v;
                        self.look_through = None;
                    }
                }
                ui.separator();
                ui.toggle_value(&mut self.work_light, "Work light")
                    .on_hover_text("White downlight above the stage to work by. Simulation only: not DMX, not lit in haze.");
                let mut atm = self.scene().atmosphere;
                ui.label("Haze");
                if ui.add(egui::Slider::new(&mut atm.density, 0.0..=0.1).show_value(false)).changed() {
                    self.exec_gesture("atmosphere".into(), Command::SetAtmosphere { atmosphere: atm });
                }
                ui.separator();
                if ui.add_enabled(!self.selection.is_empty(), egui::Button::new("Focus")).clicked() {
                    self.focus_selection();
                }
                if self.look_through.is_some() && ui.button("Exit camera").clicked() {
                    self.look_through = None;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(" ? ").strong().background_color(Color32::from_gray(50))).on_hover_text(HELP);
                });
            });
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        self.toolbar(ui);
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
        if w < 8 || h < 8 {
            return;
        }
        let aspect = rect.width() / rect.height();
        let ndc = |p: egui::Pos2| Vec2::new((p.x - rect.left()) / rect.width() * 2.0 - 1.0, 1.0 - (p.y - rect.top()) / rect.height() * 2.0);

        // Camera navigation: right-drag orbit, middle-drag (or shift+right) pan, wheel zoom.
        // Any navigation leaves a scene camera's view and returns to the orbit.
        let (shift, ctrl, scroll) = ui.input(|i| (i.modifiers.shift, i.modifiers.command, i.smooth_scroll_delta.y));
        let delta = resp.drag_delta();
        if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged_by(egui::PointerButton::Secondary) && shift) {
            self.orbit.pan(Vec2::new(delta.x, delta.y), rect.height());
            self.look_through = None;
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            self.orbit.rotate(Vec2::new(delta.x, delta.y));
            self.look_through = None;
        }
        if resp.hovered() && scroll != 0.0 {
            self.orbit.zoom(scroll);
            self.look_through = None;
        }
        let cam = self.view_camera();
        let view_proj = cam.view_proj(aspect);
        let to_screen = |p: Vec3| {
            let c = view_proj * p.extend(1.0);
            (c.w > 1e-4).then(|| {
                let n = c.truncate() / c.w;
                egui::pos2(rect.left() + (n.x + 1.0) / 2.0 * rect.width(), rect.top() + (1.0 - n.y) / 2.0 * rect.height())
            })
        };

        // Gizmo at the primary selection, sized to ~90 px on screen.
        let gizmo = self.primary().and_then(|id| self.scene().get(id)).filter(|o| !o.locked && self.tool != Tool::Measure).map(|o| {
            let pivot = o.transform.position;
            let world_per_px = match cam.ortho_height {
                Some(h) => h / rect.height(),
                None => 2.0 * (pivot - cam.eye).length() * (cam.fov_y_deg.to_radians() / 2.0).tan() / rect.height(),
            };
            (pivot, world_per_px * 90.0)
        });
        let ring = |pivot: Vec3, len: f32, axis: Vec3| -> Vec<Option<egui::Pos2>> {
            let (u, v) = axis.any_orthonormal_pair();
            (0..=48)
                .map(|i| i as f32 / 48.0 * std::f32::consts::TAU)
                .map(|a| to_screen(pivot + (u * a.cos() + v * a.sin()) * len))
                .collect()
        };
        let gizmo_mode = self.tool;
        // Index of the gizmo handle under `p`.
        let handle_at = |p: egui::Pos2| -> Option<usize> {
            let (pivot, len) = gizmo?;
            let near =
                |a: egui::Pos2, b: egui::Pos2| egui::Rect::from_two_pos(a, b).expand(8.0).contains(p) && dist_to_segment(p, a, b) < 8.0;
            AXES.iter().position(|&(axis, _)| match gizmo_mode {
                Tool::Move => matches!((to_screen(pivot), to_screen(pivot + axis * len)), (Some(a), Some(b)) if near(a, b)),
                Tool::Rotate => ring(pivot, len, axis).windows(2).any(|w| matches!((w[0], w[1]), (Some(a), Some(b)) if near(a, b))),
                Tool::Measure => false,
            })
        };
        let hovered_handle = if self.drag.is_none() { resp.hover_pos().and_then(handle_at) } else { None };

        // Click: pick (Ctrl toggles). Primary drag: gizmo handle, object, or rubber band.
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            let hit = geometry::pick(self.scene(), o, d);
            if self.tool == Tool::Measure {
                // Surface under the pointer, else the floor plane.
                let point = match hit {
                    Some((_, t)) => Some(o + d * t),
                    None => (d.y.abs() > 1e-4 && -o.y / d.y > 0.0).then(|| o + d * (-o.y / d.y)),
                };
                if let Some(pt) = point {
                    if self.measure.len() == 2 {
                        self.measure.clear();
                    }
                    self.measure.push(pt);
                }
            } else {
                match hit.map(|(id, _)| id) {
                    Some(id) if ctrl => self.toggle_selected(id),
                    hit => self.select(hit),
                }
            }
        }
        if resp.secondary_clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            if let Some((id, _)) = geometry::pick(self.scene(), o, d)
                && !self.selection.contains(&id)
            {
                self.select(Some(id));
            }
        }
        resp.context_menu(|ui| self.object_menu(ui));
        if self.tool != Tool::Measure
            && resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            if let (Some(k), Some((pivot, _))) = (handle_at(p), gizmo) {
                let axis = AXES[k].0;
                let origins = self.origins();
                self.drag = match self.tool {
                    Tool::Move => geometry::closest_on_axis(o, d, pivot, axis).map(|start| Drag::Axis { axis, pivot, start, origins }),
                    Tool::Rotate => to_screen(pivot).map(|center| Drag::Rotate {
                        axis,
                        pivot,
                        center,
                        start_angle: screen_angle(center, p),
                        toward_camera: axis.dot(cam.eye - pivot) > 0.0,
                        origins,
                    }),
                    Tool::Measure => None,
                };
            } else if let Some((id, t)) = geometry::pick(self.scene(), o, d) {
                if !self.selection.contains(&id) {
                    self.select(Some(id));
                }
                let obj = self.scene().get(id).expect("picked");
                if !obj.locked {
                    let (anchor, hit) = (obj.transform.position, o + d * t);
                    self.drag =
                        Some(Drag::Free { anchor, plane_y: hit.y, grab_offset: anchor - hit, vertical: shift, origins: self.origins() });
                }
            } else {
                self.drag = Some(Drag::Box { start: p });
            }
        }
        if let (Some(dr), Some(p)) = (&self.drag, resp.interact_pointer_pos())
            && resp.dragged_by(egui::PointerButton::Primary)
        {
            let (o, d) = cam.ray(ndc(p), aspect);
            let snap = |v: f32, step: f32| if ctrl { (v / step).round() * step } else { v };
            // New transform of every dragged object, or None while the pointer gives no answer.
            let moved: Option<Vec<(ObjectId, Transform)>> = match dr {
                Drag::Free { anchor, plane_y, grab_offset, vertical, origins } => {
                    let mut to = *anchor;
                    if *vertical {
                        // Move along Y on a camera-facing vertical plane through the object.
                        let n = Vec3::new(d.x, 0.0, d.z).normalize_or(Vec3::Z);
                        let denom = d.dot(n);
                        if denom.abs() > 1e-4 {
                            let hit = o + d * ((*anchor - o).dot(n) / denom);
                            to.y = (hit.y + grab_offset.y).max(-50.0);
                        }
                    } else if d.y.abs() > 1e-4 {
                        let hit = o + d * ((plane_y - o.y) / d.y);
                        to.x = snap(hit.x + grab_offset.x, 0.25);
                        to.z = snap(hit.z + grab_offset.z, 0.25);
                    }
                    let mut delta = to - *anchor;
                    if let [(id, t)] = origins.as_slice() {
                        delta += truss_snap(self.scene(), *id, *t, delta);
                    }
                    Some(origins.iter().map(|&(id, t)| (id, Transform { position: t.position + delta, ..t })).collect())
                }
                Drag::Axis { axis, pivot, start, origins } => geometry::closest_on_axis(o, d, *pivot, *axis).map(|s| {
                    let delta = *axis * snap(s - start, 0.25);
                    origins.iter().map(|&(id, t)| (id, Transform { position: t.position + delta, ..t })).collect()
                }),
                Drag::Rotate { axis, pivot, center, start_angle, toward_camera, origins } => {
                    let mut deg = (screen_angle(*center, p) - start_angle).to_degrees();
                    deg = (deg + 540.0).rem_euclid(360.0) - 180.0;
                    if !toward_camera {
                        deg = -deg;
                    }
                    let q = Quat::from_axis_angle(*axis, snap(deg, 15.0).to_radians());
                    Some(origins.iter().map(|&(id, t)| (id, rotate_about(t, *pivot, q))).collect())
                }
                Drag::Box { .. } => None,
            };
            if let Some(moved) = moved.filter(|m| !m.is_empty()) {
                let commands = moved.into_iter().map(|(id, transform)| Command::SetTransform { id, transform }).collect();
                self.exec_gesture("viewport-drag".into(), Command::Batch { commands });
            }
        }
        if resp.drag_stopped() {
            if let (Some(Drag::Box { start }), Some(end)) = (&self.drag, resp.interact_pointer_pos()) {
                let (a, b) = (ndc(*start), ndc(end));
                let hits = geometry::select_in_rect(self.scene(), view_proj, a.min(b), a.max(b));
                if !ctrl {
                    self.selection.clear();
                }
                for id in hits {
                    if !self.selection.contains(&id) {
                        self.selection.push(id);
                    }
                }
            }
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
        let painter = ui.painter_at(rect);
        if let Some((pivot, len)) = gizmo {
            for (k, &(axis, color)) in AXES.iter().enumerate() {
                let active = hovered_handle == Some(k)
                    || matches!(&self.drag, Some(Drag::Axis { axis: a, .. } | Drag::Rotate { axis: a, .. }) if *a == axis);
                let stroke =
                    egui::Stroke::new(if active { 4.0 } else { 2.5 }, if active { Color32::from_rgb(255, 220, 80) } else { color });
                match self.tool {
                    Tool::Move => {
                        if let (Some(a), Some(b)) = (to_screen(pivot), to_screen(pivot + axis * len)) {
                            painter.line_segment([a, b], stroke);
                            painter.circle_filled(b, 5.0, stroke.color);
                        }
                    }
                    Tool::Rotate => {
                        for w in ring(pivot, len, axis).windows(2) {
                            if let (Some(a), Some(b)) = (w[0], w[1]) {
                                painter.line_segment([a, b], stroke);
                            }
                        }
                    }
                    Tool::Measure => {}
                }
            }
        }
        if let (Some(Drag::Box { start }), Some(end)) = (&self.drag, resp.hover_pos().or(resp.interact_pointer_pos())) {
            let r = egui::Rect::from_two_pos(*start, end);
            painter.rect_filled(r, 0.0, ACCENT.gamma_multiply(0.12));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
        }
        let view_label = match self.look_through.and_then(|id| self.scene().get(id)) {
            Some(c) => format!("Camera: {} (navigate to return to orbit)", c.name),
            None => self.orbit.view.label().to_string(),
        };
        let pts: Vec<_> = self.measure.iter().filter_map(|&p| to_screen(p)).collect();
        for &p in &pts {
            painter.circle_filled(p, 4.0, Color32::from_rgb(255, 220, 80));
        }
        if let ([a, b], [pa, pb]) = (self.measure.as_slice(), pts.as_slice()) {
            painter.line_segment([*pa, *pb], egui::Stroke::new(2.0, Color32::from_rgb(255, 220, 80)));
            let (f, u) = (self.units.factor(), self.units.suffix());
            let d = *b - *a;
            painter.text(
                *pa + (*pb - *pa) / 2.0 + egui::vec2(0.0, -10.0),
                egui::Align2::CENTER_BOTTOM,
                format!("{:.3}{u}  (Δx {:.2} Δy {:.2} Δz {:.2})", d.length() * f, d.x * f, d.y * f, d.z * f),
                egui::FontId::proportional(14.0),
                Color32::from_rgb(255, 220, 80),
            );
        }
        let gizmo_label = match self.tool {
            Tool::Move => "Move (W)",
            Tool::Rotate => "Rotate (E)",
            Tool::Measure => "Measure (M): click two points",
        };
        painter.text(
            rect.left_top() + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            format!("{view_label} · {} · {gizmo_label}", self.quality.label()),
            egui::FontId::proportional(12.0),
            Color32::from_gray(150),
        );
    }

    fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(path) = self.recovery.clone() else { return };
        let when = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|e| format!("{} min ago", e.as_secs() / 60))
            .unwrap_or_else(|| "unknown time".into());
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
            ui.heading("Recover unsaved work?");
            ui.label(format!("GNOM3D found an autosave from {when} that was never saved to a project file."));
            ui.horizontal(|ui| {
                if ui.button("Recover").clicked() {
                    choice = Some(true);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => match Session::open(&path) {
                Ok(mut s) => {
                    // Not tied to a file and dirty, so the user picks where to save it.
                    s.path = None;
                    s.saved_revision = u64::MAX;
                    self.mcp.session = s;
                    self.select(None);
                    self.recovery = None;
                    self.status = "Recovered autosave. Save it to keep it.".into();
                }
                Err(e) => {
                    self.status = format!("Error: recovery failed: {e}");
                    self.recovery = None;
                }
            },
            Some(false) => {
                let _ = std::fs::remove_file(&path);
                self.recovery = None;
            }
            None => {}
        }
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

/// Ends of a truss (it runs along local X).
fn obj_is_fixture(item: &library::Item) -> bool {
    matches!(item, library::Item::Fixture(_))
}

fn truss_ends(t: Transform, length: f32) -> [Vec3; 2] {
    let half = t.rotation() * Vec3::X * (length / 2.0);
    [t.position - half, t.position + half]
}

/// Extra offset that joins a dragged truss end to the nearest other truss end within 40 cm.
fn truss_snap(scene: &Scene, id: ObjectId, start: Transform, delta: Vec3) -> Vec3 {
    let Some(ObjectKind::Truss { length }) = scene.get(id).map(|o| &o.kind) else { return Vec3::ZERO };
    let mine = truss_ends(Transform { position: start.position + delta, ..start }, *length);
    scene
        .objects
        .iter()
        .filter(|o| o.id != id && o.visible)
        .filter_map(|o| if let ObjectKind::Truss { length } = o.kind { Some(truss_ends(o.transform, length)) } else { None })
        .flatten()
        .flat_map(|other| mine.map(|m| other - m))
        .filter(|gap| gap.length() < 0.4)
        .min_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap_or(Vec3::ZERO)
}

fn dist_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

/// Counter-clockwise screen angle of `p` around `center` (screen y points down).
fn screen_angle(center: egui::Pos2, p: egui::Pos2) -> f32 {
    (center.y - p.y).atan2(p.x - center.x)
}

/// Rotate `t` by `q` about the world point `pivot` (position and orientation).
fn rotate_about(t: Transform, pivot: Vec3, q: Quat) -> Transform {
    let (yaw, pitch, roll) = (q * t.rotation()).to_euler(EulerRot::YXZ);
    Transform { position: pivot + q * (t.position - pivot), rotation_deg: Vec3::new(pitch, yaw, roll) * (180.0 / std::f32::consts::PI) }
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
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.serve_mcp();
        self.autosave(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        self.tick_fade(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.mcp.session.is_dirty() && !self.allow_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending = Some(Pending::Quit);
            } else if self.recovery.is_none() {
                // Clean exit (saved or changes discarded): the autosave is no longer needed.
                let _ = std::fs::remove_file(autosave_path());
            }
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.title()));

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("explorer").resizable(true).default_size(260.0).show(ui, |ui| self.explorer(ui));
        egui::Panel::right("inspector").resizable(true).default_size(330.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.mode == Mode::Ai {
                    self.ai_panel(ui);
                } else {
                    if self.mode == Mode::Lighting || self.selection.is_empty() {
                        self.lighting_panel(ui);
                        ui.separator();
                        self.cues_panel(ui);
                        ui.separator();
                    }
                    self.inspector(ui);
                }
            });
        });
        if self.mode == Mode::Patch {
            egui::Panel::bottom("patch").resizable(true).default_size(300.0).show(ui, |ui| self.patch_panel(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.library_window(&ctx);
        self.confirm_window(&ctx);
        self.recovery_window(&ctx);

        // Slider/text edits coalesce into one undo step until the interaction ends.
        if !ctx.egui_is_using_pointer() && ctx.memory(|m| m.focused().is_none()) && self.drag.is_none() && self.cue_fade.is_none() {
            self.mcp.session.doc.end_gesture();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truss_ends_snap_together() {
        let mut doc = gnom3d_core::Document::default();
        let truss = |x: f32| Command::Insert {
            object: SceneObject::new("t", Transform::at(Vec3::new(x, 6.0, 0.0)), ObjectKind::Truss { length: 2.0 }),
            index: None,
        };
        let ids = doc.execute(Command::Batch { commands: vec![truss(0.0), truss(5.0)] }).unwrap().affected;
        let start = doc.scene.get(ids[1]).unwrap().transform;
        // Dragged 2.7 m left: its left end sits at 1.3, 30 cm from the first truss's right end (1.0).
        let snap = truss_snap(&doc.scene, ids[1], start, Vec3::new(-2.7, 0.0, 0.0));
        assert!(snap.abs_diff_eq(Vec3::new(-0.3, 0.0, 0.0), 1e-5), "{snap:?}");
        assert_eq!(truss_snap(&doc.scene, ids[1], start, Vec3::new(-1.0, 0.0, 0.0)), Vec3::ZERO, "too far: no snap");
    }

    #[test]
    fn group_rotation_moves_positions_and_orientations() {
        let q = Quat::from_rotation_y(90f32.to_radians());
        let t = rotate_about(Transform::at(Vec3::new(2.0, 1.0, 0.0)), Vec3::new(1.0, 0.0, 0.0), q);
        assert!(t.position.abs_diff_eq(Vec3::new(1.0, 1.0, -1.0), 1e-5), "{:?}", t.position);
        assert!((t.rotation_deg.y - 90.0).abs() < 1e-3 && t.rotation_deg.x.abs() < 1e-3);
        let c = egui::pos2(0.0, 0.0);
        assert!((screen_angle(c, egui::pos2(0.0, -1.0)) - std::f32::consts::FRAC_PI_2).abs() < 1e-6, "up on screen is +90°");
    }
}
