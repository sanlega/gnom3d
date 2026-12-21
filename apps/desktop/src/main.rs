//! GNOM3D desktop application.

mod library;
mod orbit;
mod profile;
mod render_window;
mod theme;

use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText, Sense};
use eframe::egui_wgpu;
use glam::{EulerRot, Quat, Vec2, Vec3};
use gnom3d_artnet::discovery::{self, NodeStatus};
use gnom3d_artnet::ltc::{self, LtcReceiver};
use gnom3d_artnet::mtc::{self, MidiReceiver};
use gnom3d_artnet::recording::{self, Player, Recorder};
use gnom3d_artnet::{InputState, Merge, Protocol, Receiver, TimeCodeSource};
use gnom3d_core::arrange::{self, Axis};
use gnom3d_core::camera::Camera;
use gnom3d_core::command::Command;
use gnom3d_core::dmx::{self, DmxAddress};
use gnom3d_core::fixtures::{self, Attribute};
use gnom3d_core::ground;
use gnom3d_core::motion::MotionSim;
use gnom3d_core::project::{self, ProjectFile};
use gnom3d_core::splat::{self, SplatCut};
use gnom3d_core::{
    DrapeStyle, Fixture, FixtureState, ObjectId, ObjectKind, Scene, SceneObject, SpeakerModel, Transform, TrussProfile, geometry, model,
    templates,
};
use gnom3d_i18n::{t, tf};
use gnom3d_mcp::{Config, Server, Session, http};
use gnom3d_renderer::{FrameStats, LUX_STOPS, Quality, RenderMode, RenderOptions, Renderer};
use orbit::{Orbit, View};
use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use theme::{ACCENT, WARN};
/// Default exposure (scale from HDR radiance to display). The toolbar shows offsets from it in EV.
const DEFAULT_EXPOSURE: f32 = 0.02;
/// Frame rate cap of the viewport while the show animates (DMX, motion, haze, video).
const MAX_SCENE_FPS: f32 = 60.0;
const DEFAULT_MCP_ADDR: &str = "127.0.0.1:7431";

fn main() -> eframe::Result {
    gnom3d_i18n::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The renderer asks for what eframe does not request by itself: line fill for Wireframe and,
    // where the GPU has them, ray queries for hardware path tracing.
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    let base = setup.device_descriptor.clone();
    setup.device_descriptor = std::sync::Arc::new(move |adapter| {
        let (wanted, limits, experimental_features) = gnom3d_renderer::device_wishes(adapter);
        let base = base(adapter);
        eframe::wgpu::DeviceDescriptor {
            required_features: base.required_features | (wanted & !eframe::wgpu::Features::TIMESTAMP_QUERY),
            required_limits: limits,
            experimental_features,
            ..base
        }
    });
    let viewport = egui::ViewportBuilder::default()
        .with_title("GNOM3D")
        .with_inner_size([1400.0, 820.0])
        .with_min_inner_size([900.0, 600.0])
        .with_maximized(true);
    // Window and taskbar icon. On macOS the bundle's .icns is used, and setting one here would
    // replace it in the Dock.
    #[cfg(not(target_os = "macos"))]
    let viewport = match eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon-256.png")) {
        Ok(icon) => viewport.with_icon(icon),
        Err(_) => viewport,
    };
    let options = eframe::NativeOptions {
        wgpu_options: egui_wgpu::WgpuConfiguration { wgpu_setup: setup.into(), ..Default::default() },
        viewport,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("GNOM3D", options, Box::new(move |cc| Ok(Box::new(App::new(cc, &args)?))))
}

/// View › Language: follow the system or pick one; the choice is saved for the next start.
fn language_menu(ui: &mut egui::Ui) {
    use gnom3d_i18n::{Language, Preference, preference, set_preference, system_language};
    // Always also in English, so someone stuck in a language they do not read can find it.
    let title =
        if gnom3d_i18n::language() == Language::English { "Language".to_string() } else { format!("{} (Language)", t!("Language")) };
    ui.menu_button(title, |ui| {
        let current = preference();
        let system = tf!("System ({lang})", lang = system_language().native_name());
        let mut choice = None;
        if ui.radio(current == Preference::System, system).clicked() {
            choice = Some(Preference::System);
        }
        for l in Language::ALL {
            if ui.radio(current == Preference::Fixed(l), l.native_name()).clicked() {
                choice = Some(Preference::Fixed(l));
            }
        }
        if let Some(p) = choice {
            if let Err(e) = set_preference(p) {
                eprintln!("language not saved: {e}");
            }
            ui.ctx().request_repaint();
            ui.close();
        }
    });
}

/// Colour bar for the lux map, bottom left of `rect`: the renderer's stops, log-spaced like the map.
fn lux_legend(p: &egui::Painter, rect: egui::Rect) {
    let (w, h) = (260.0, 14.0);
    let bar = egui::Rect::from_min_size(egui::pos2(rect.left() + 16.0, rect.bottom() - 40.0), egui::vec2(w, h));
    let panel = egui::Rect::from_min_max(bar.min - egui::vec2(10.0, 24.0), bar.max + egui::vec2(10.0, 20.0));
    p.rect_filled(panel, theme::RADIUS, Color32::from_black_alpha(180));
    let col = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let (lo, hi) = (LUX_STOPS[0].0.log10(), LUX_STOPS[LUX_STOPS.len() - 1].0.log10());
    let x_of = |lux: f32| bar.left() + (lux.log10() - lo) / (hi - lo) * w;
    for pair in LUX_STOPS.windows(2) {
        let seg = egui::Rect::from_x_y_ranges(x_of(pair[0].0)..=x_of(pair[1].0), bar.y_range());
        let mut mesh = egui::Mesh::default();
        for (x, c) in [(seg.left(), col(pair[0].1)), (seg.right(), col(pair[1].1))] {
            mesh.colored_vertex(egui::pos2(x, seg.top()), c);
            mesh.colored_vertex(egui::pos2(x, seg.bottom()), c);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        p.add(mesh);
    }
    for (lux, _) in LUX_STOPS {
        let x = x_of(lux);
        p.vline(x, bar.bottom()..=bar.bottom() + 3.0, egui::Stroke::new(1.0, theme::MUTED));
        let label = if lux >= 1000.0 { format!("{}k", lux / 1000.0) } else { format!("{lux}") };
        p.text(egui::pos2(x, bar.bottom() + 4.0), egui::Align2::CENTER_TOP, label, egui::FontId::proportional(10.0), theme::MUTED);
    }
    p.text(
        bar.left_top() - egui::vec2(0.0, 4.0),
        egui::Align2::LEFT_BOTTOM,
        t!("Illuminance (lux)"),
        egui::FontId::proportional(11.0),
        theme::TEXT,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Design,
    Live,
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

/// World transforms of the dragged objects when the drag started, plus their parent's world
/// transform (if any) so world-space drags convert back into local coordinates.
type Origins = Vec<(ObjectId, Transform, Option<Transform>)>;

/// What a finished capture job adds to the show as it is by then.
type SplatApply = Box<dyn FnOnce(&Scene) -> Result<Vec<Command>, String> + Send>;
type SplatJob = Result<(String, SplatApply), String>;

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

fn help_text() -> &'static str {
    t!("Click: select (Ctrl+click: add or remove) · drag on empty space: box select\n\
Drag an object: move it (Shift: height, Ctrl: 25 cm grid; trusses join at their ends)\n\
W move · E rotate · G rest on the ground · M measure · F frame · L library · R realistic render · 1-4 workspaces\n\
Right click: object menu · right drag: orbit · middle or Shift+right: pan · wheel: zoom")
}

fn splat_tip() -> &'static str {
    t!("Gaussian splat of a real place (.ply, .splat or .spz)")
}

const AXES: [(Vec3, Color32); 3] =
    [(Vec3::X, Color32::from_rgb(230, 70, 70)), (Vec3::Y, Color32::from_rgb(90, 210, 90)), (Vec3::Z, Color32::from_rgb(70, 130, 240))];

// shortcut: one autosave file per machine, so two open instances overwrite each other; use a per-session name if that matters.
/// Folder for the MCP root when no show is opened: the current directory, except when the app is
/// started from Finder, a desktop launcher or a Start menu shortcut, which leave it at `/` or in
/// the install folder. Then `Documents/GNOM3D`, so an agent never gets the whole disk or the
/// program's own files.
fn default_root() -> PathBuf {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    let cwd = std::env::current_dir().ok().filter(|d| d.parent().is_some() && Some(d) != exe_dir.as_ref());
    cwd.unwrap_or_else(|| {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let dir = home.map_or_else(std::env::temp_dir, |h| h.join("Documents").join("GNOM3D"));
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

fn autosave_path() -> PathBuf {
    // Its own folder: the captures saved next to it are deleted with it.
    std::env::temp_dir().join("gnom3d-autosave").join("show.g3d")
}

/// Warning for a show whose captures are not next to it.
fn missing_captures(scene: &Scene) -> Option<String> {
    let missing = splat::missing(scene);
    (!missing.is_empty()).then(|| tf!("Warning: capture {names} missing next to the project", names = missing.join(", ")))
}

/// Network DMX input: Art-Net and sACN listen from launch (receive only) into one shared state.
struct Playback {
    player: Player,
    playing: bool,
    name: String,
}

/// Show audio track and what it follows.
struct ShowAudio {
    out: gnom3d_artnet::audio::AudioOut,
    duration_s: f64,
    name: String,
    /// Follow incoming timecode (else the open DMX recording).
    follow_timecode: bool,
    /// Timecode (seconds) at which the track starts.
    tc_start: f64,
}

/// External timecode source state (Art-Net by default; MIDI/audio open only when chosen).
struct TimeCodeInput {
    source: TimeCodeSource,
    midi_ports: Option<Result<Vec<String>, String>>,
    midi_selected: Option<String>,
    midi: Option<Result<MidiReceiver, String>>,
    audio_devices: Option<Result<Vec<String>, String>>,
    audio_selected: Option<String>,
    ltc: Option<Result<LtcReceiver, String>>,
}

impl Default for TimeCodeInput {
    fn default() -> Self {
        Self {
            source: TimeCodeSource::ArtNet,
            midi_ports: None,
            midi_selected: None,
            midi: None,
            audio_devices: None,
            audio_selected: None,
            ltc: None,
        }
    }
}

impl TimeCodeInput {
    fn set_source(&mut self, source: TimeCodeSource, state: &Arc<Mutex<InputState>>) {
        if self.source == source {
            return;
        }
        // Close any previously opened MIDI/audio device immediately.
        self.midi = None;
        self.midi_selected = None;
        self.ltc = None;
        self.audio_selected = None;
        self.source = source;
        if let Ok(mut s) = state.lock() {
            s.set_timecode_source(source);
        }
        match source {
            TimeCodeSource::Midi => self.refresh_midi_ports(),
            TimeCodeSource::Ltc => self.refresh_audio_devices(),
            TimeCodeSource::ArtNet | TimeCodeSource::None => {}
        }
    }

    fn refresh_midi_ports(&mut self) {
        self.midi_ports = Some(mtc::list_ports());
    }

    fn refresh_audio_devices(&mut self) {
        self.audio_devices = Some(ltc::list_input_devices());
    }

    fn select_midi_port(&mut self, port: Option<String>, state: &Arc<Mutex<InputState>>) {
        self.midi = None;
        self.midi_selected = port.clone();
        if let Ok(mut s) = state.lock() {
            s.timecode = None;
        }
        if let Some(name) = port {
            self.midi = Some(MidiReceiver::open(&name, state.clone()));
        }
    }

    fn select_audio_device(&mut self, device: Option<String>, state: &Arc<Mutex<InputState>>) {
        self.ltc = None;
        self.audio_selected = device.clone();
        if let Ok(mut s) = state.lock() {
            s.timecode = None;
        }
        if let Some(name) = device {
            self.ltc = Some(LtcReceiver::open(&name, state.clone()));
        }
    }

    fn listening(&self) -> bool {
        matches!(self.midi, Some(Ok(_))) || matches!(self.ltc, Some(Ok(_)))
    }
}

struct Input {
    state: Arc<Mutex<InputState>>,
    artnet: Option<Result<Receiver, String>>,
    sacn: Option<Result<Receiver, String>>,
    timecode: TimeCodeInput,
}

impl Input {
    fn listen(p: Protocol, state: &Arc<Mutex<InputState>>) -> Result<Receiver, String> {
        Receiver::start(p, &format!("0.0.0.0:{}", p.port()), state.clone())
            .map_err(|e| tf!("Cannot listen on UDP {port} (is another app using it?): {e}", port = p.port(), e = e))
    }

    fn new() -> Self {
        let state = Arc::default();
        Self {
            artnet: Some(Self::listen(Protocol::ArtNet, &state)),
            sacn: Some(Self::listen(Protocol::Sacn, &state)),
            timecode: TimeCodeInput::default(),
            state,
        }
    }

    fn slot(&mut self, p: Protocol) -> &mut Option<Result<Receiver, String>> {
        match p {
            Protocol::ArtNet => &mut self.artnet,
            Protocol::Sacn => &mut self.sacn,
        }
    }

    fn set(&mut self, p: Protocol, on: bool) {
        let state = self.state.clone();
        *self.slot(p) = on.then(|| Self::listen(p, &state));
    }

    fn snapshot(&self) -> InputState {
        self.state.lock().expect("dmx input state poisoned").clone()
    }

    fn listening(&self) -> bool {
        [&self.artnet, &self.sacn].iter().any(|r| matches!(r, Some(Ok(_))))
    }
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
    explorer_filter: String,
    mode: Mode,
    /// Selected objects; the last one is the primary (inspector, gizmo pivot).
    selection: Vec<ObjectId>,
    tool: Tool,
    /// Measure tool points (0..2).
    measure: Vec<Vec3>,
    /// Real distance between the two measured points, to scale a capture by.
    real_distance: f32,
    /// A capture being imported or turned on a thread: the message and commands for when it ends.
    splat_job: Option<mpsc::Receiver<SplatJob>>,
    /// Object to stand on the ground again when the edit (undo key) that moved it ends.
    rerest: Option<(ObjectId, String)>,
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
    haze: gnom3d_core::haze::HazeSim,
    /// Fill of each haze machine in the last frame shown (for the inspector).
    haze_fill: std::collections::HashMap<ObjectId, f32>,
    last_frame: Instant,
    /// Show clock for strobes and rotating optics.
    started: Instant,
    frame: u32,
    stats: FrameStats,
    rview: render_window::RenderView,
    /// What the viewport drew last (camera, options, document revision).
    view_key: String,
    view_dynamic: bool,
    view_drawn: Instant,
    window_title: String,
    frame_ms: f32,
    prof: profile::Profiler,
    input: Input,
    /// Recording what arrives from the network.
    recorder: Option<Recorder>,
    /// A loaded recording; while it exists it replaces the network input.
    playback: Option<Playback>,
    audio: Option<ShowAudio>,
    /// Clock LED screen clips loop on.
    media_clock: Instant,
    /// DMX-GNOME `GET /api/status` answers, filled by background threads (read only).
    node_status: Arc<Mutex<BTreeMap<Ipv4Addr, Result<NodeStatus, String>>>>,
    /// Last mDNS search (`None` before the first; cleared when a new one starts).
    mdns_nodes: Arc<Mutex<Option<MdnsSearch>>>,
    mdns_busy: Arc<std::sync::atomic::AtomicBool>,
    status: String,
    drag: Option<Drag>,
    library_filter: String,
    /// Manufacturer the library shows; empty = every brand.
    lib_maker: String,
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
        theme::apply(&cc.egui_ctx);
        let flag = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
        let file = args.iter().find(|a| a.ends_with(".g3d")).map(PathBuf::from);
        let mut status = t!("Simulation mode: no DMX is sent to physical devices.").to_string();
        let session = match &file {
            Some(p) => Session::open(p).unwrap_or_else(|e| {
                status = e;
                Session::new(t!("Untitled show"), templates::empty())
            }),
            None => Session::new(t!("Untitled show"), templates::concert(24)),
        };
        // A bare file name ("show.g3d") has an empty parent: that means the current directory.
        let root =
            file.as_ref().and_then(|p| p.parent().filter(|d| !d.as_os_str().is_empty()).map(PathBuf::from)).unwrap_or_else(default_root);
        let mut mcp = Server::new(Config { root, read_only: false }, session);
        mcp.set_renderer(Renderer::new(rs.device.clone(), rs.queue.clone()));
        let renderer = Renderer::new(rs.device.clone(), rs.queue.clone());
        if let Some(w) = missing_captures(&mcp.session.doc.scene) {
            status = w;
        }
        let mut app = Self {
            mcp,
            http: None,
            http_error: None,
            render_state: rs,
            renderer,
            texture: None,
            orbit: Orbit::default(),
            quality: Quality::Medium,
            exposure: DEFAULT_EXPOSURE,
            work_light: true,
            units: Units::M,
            explorer_filter: String::new(),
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
            haze: Default::default(),
            haze_fill: Default::default(),
            last_frame: Instant::now(),
            started: Instant::now(),
            frame: 0,
            stats: FrameStats::default(),
            rview: Default::default(),
            view_key: String::new(),
            view_dynamic: false,
            view_drawn: Instant::now(),
            window_title: String::new(),
            frame_ms: 0.0,
            prof: profile::Profiler::new(),
            input: Input::new(),
            recorder: None,
            playback: None,
            audio: None,
            media_clock: Instant::now(),
            node_status: Arc::default(),
            mdns_nodes: Arc::default(),
            mdns_busy: Arc::default(),
            status,
            drag: None,
            real_distance: 1.0,
            splat_job: None,
            rerest: None,
            library_filter: String::new(),
            lib_maker: String::new(),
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
                self.status = tf!("Error: {e}", e = e);
                None
            }
        }
    }

    fn exec_gesture(&mut self, key: String, cmd: Command) {
        if let Err(e) = self.mcp.session.doc.execute_gesture(&key, cmd) {
            self.status = tf!("Error: {e}", e = e);
        }
    }

    /// Starts a new undo step that later commands with the same `key` join.
    fn exec_step(&mut self, key: &str, cmd: Command) -> Option<gnom3d_core::Outcome> {
        let doc = &mut self.mcp.session.doc;
        doc.end_gesture();
        doc.execute_gesture(key, cmd).map_err(|e| self.status = tf!("Error: {e}", e = e)).ok()
    }

    fn start_http(&mut self, ctx: &egui::Context, addr: &str) {
        let wake = ctx.clone();
        match http::start(addr, None, move || wake.request_repaint()) {
            Ok(h) => {
                self.status = tf!("MCP server listening on http://{addr}/mcp", addr = h.addr);
                self.http = Some(h);
                self.http_error = None;
            }
            Err(e) => self.http_error = Some(e),
        }
    }

    fn serve_mcp(&mut self) {
        let Some(h) = &self.http else { return };
        let reqs: Vec<_> = h.requests.try_iter().collect();
        let changes = self.mcp.session_changes;
        for r in reqs {
            let resp = self.mcp.handle_text(&r.body);
            let _ = r.reply.send(resp);
        }
        if self.mcp.session_changes != changes {
            // An agent opened another show: ids start over, so nothing selected or simulated carries.
            self.haze = Default::default();
            self.select(None);
            self.look_through = None;
            self.splat_job = None;
            self.rerest = None;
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
        let path = autosave_path();
        let _ = std::fs::create_dir_all(path.parent().expect("in a folder")); // a failure shows up in `save`
        if let Err(e) = project::save(&path, &ProjectFile::new(s.name.clone(), s.doc.scene.clone())) {
            self.status = tf!("Error: could not autosave: {e}", e = e);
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
        let sc = self.scene();
        self.look_through.and_then(|id| sc.get(id).and_then(|o| Camera::from_object(sc, o))).unwrap_or_else(|| self.orbit.camera())
    }

    fn origins(&self) -> Origins {
        let sc = self.scene();
        let worlds = sc.world_transforms();
        let moving: Vec<ObjectId> = self.selection.iter().copied().filter(|&id| sc.get(id).is_some_and(|o| !o.locked)).collect();
        moving
            .iter()
            .copied()
            .filter(|&id| {
                // Skip children whose unlocked ancestor is also moving (avoids double transform).
                let mut cur = sc.get(id).and_then(|o| o.parent);
                let mut steps = 0;
                while let Some(pid) = cur {
                    if moving.contains(&pid) {
                        return false;
                    }
                    steps += 1;
                    if steps > sc.objects.len() {
                        break;
                    }
                    cur = sc.get(pid).and_then(|o| o.parent);
                }
                true
            })
            .filter_map(|id| {
                let o = sc.get(id)?;
                let w = worlds.get(&id).copied().unwrap_or(o.transform);
                let pw = o.parent.and_then(|pid| worlds.get(&pid).copied());
                Some((id, w, pw))
            })
            .collect()
    }

    fn title(&self) -> String {
        let s = &self.mcp.session;
        let file =
            s.path.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| t!("unsaved").into());
        format!("GNOM3D — {} ({}){}", s.name, file, if s.is_dirty() { " •" } else { "" })
    }

    // ---------------------------------------------------------------- file actions

    fn new_project(&mut self, make: fn() -> Scene) {
        let scene = make();
        self.splat_job = None; // it was for the other show
        self.mcp.session = Session::new(t!("Untitled show"), scene);
        self.haze = Default::default(); // ids restart: another show's machine must not start full
        self.select(None);
        self.status = t!("New project").into();
    }

    fn open_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("GNOM3D project", &["g3d"]).pick_file() {
            match Session::open(&p) {
                Ok(s) => {
                    self.splat_job = None;
                    self.mcp.session = s;
                    self.haze = Default::default();
                    self.select(None);
                    self.status = missing_captures(self.scene()).unwrap_or_else(|| tf!("Opened {path}", path = p.display()));
                }
                Err(e) => self.status = tf!("Error: {e}", e = e),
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
                self.status = tf!("Saved {path}", path = path.display());
                let _ = std::fs::remove_file(autosave_path());
                splat::discard_all(&autosave_path());
                true
            }
            Err(e) => {
                self.status = tf!("Error: {e}", e = e);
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
            Ok(()) => tf!("View exported to {path}", path = p.display()),
            Err(e) => tf!("Error: could not export the view: {e}", e = e),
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
                    self.status = tf!("Imported {path}", path = p.display());
                }
            }
            Err(e) => self.status = tf!("Error: could not import: {e}", e = e),
        }
    }

    /// Import a capture of a real venue. Reading it and building its proxy takes seconds: on a thread.
    fn import_splat_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = rfd::FileDialog::new().add_filter(t!("Gaussian splat capture"), &["ply", "splat", "spz"]).pick_file() else { return };
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| t!("Venue").into());
        self.splat_work(ctx, tf!("Importing {path} and building its shadow mesh…", path = p.display()), move || {
            let cloud = splat::load_file(&p)?;
            let done = tf!("Imported {path}: {n} splats", path = p.display(), n = cloud.splats.len());
            Ok((done, Box::new(move |scene| Ok(splat::import_commands(scene, &name, cloud, Transform::default(), 1.0)))))
        });
    }

    fn splat_work(&mut self, ctx: &egui::Context, doing: String, work: impl FnOnce() -> SplatJob + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.splat_job = Some(rx);
        self.status = doing;
    }

    /// Applies a finished capture job.
    fn finish_splat(&mut self) {
        let result = match self.splat_job.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return,
            Some(Ok(r)) => r,
            Some(Err(mpsc::TryRecvError::Disconnected)) => Err(t!("the file could not be read").into()),
        };
        self.splat_job = None;
        match result.and_then(|(done, apply)| Ok((done, apply(self.scene())?))) {
            Ok((done, commands)) => {
                if let Some(o) = self.exec(Command::Batch { commands }) {
                    self.select(o.affected.last().copied());
                    self.focus_selection();
                    self.status = done;
                }
            }
            Err(e) => self.status = tf!("Error: invalid capture: {e}", e = e),
        }
    }

    fn import_mvr_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("MVR", &["mvr"]).pick_file() else { return };
        match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| gnom3d_mvr::import_commands(&b)) {
            Ok((commands, warnings)) => {
                if let Some(o) = self.exec(Command::Batch { commands }) {
                    let n = o.affected.len();
                    self.status = match warnings.first() {
                        Some(w) => {
                            tf!("Warning: {n} objects imported from MVR ({count} warnings). {w}", n = n, count = warnings.len(), w = w)
                        }
                        None => tf!("{n} objects imported from {path}", n = n, path = p.display()),
                    };
                }
            }
            Err(e) => self.status = tf!("Error: could not import the MVR: {e}", e = e),
        }
    }

    fn export_mvr_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("MVR", &["mvr"]).set_file_name("show.mvr").save_file() else { return };
        let session = &self.mcp.session;
        self.status = match gnom3d_mvr::export_mvr(&session.doc.scene, &session.name)
            .and_then(|b| std::fs::write(&p, b).map_err(|e| e.to_string()))
        {
            Ok(()) => tf!("MVR exported to {path}", path = p.display()),
            Err(e) => tf!("Error: could not export the MVR: {e}", e = e),
        };
    }

    fn export_reports_dialog(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title(t!("Folder for the reports")).pick_folder() else { return };
        let (name, scene) = (&self.mcp.session.name, &self.mcp.session.doc.scene);
        let files = match gnom3d_reports::paperwork(&gnom3d_reports::DocInfo::today(name), scene) {
            Ok(files) => files,
            Err(e) => {
                self.status = tf!("Error: could not generate the reports: {e}", e = e);
                return;
            }
        };
        let existing: Vec<&str> = files.iter().map(|(f, _)| *f).filter(|f| dir.join(f).exists()).collect();
        if !existing.is_empty()
            && rfd::MessageDialog::new()
                .set_title(t!("Overwrite reports"))
                .set_description(tf!("Already in that folder: {files}. Overwrite them?", files = existing.join(", ")))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                != rfd::MessageDialogResult::Yes
        {
            return;
        }
        self.status = match files.iter().try_for_each(|(f, text)| std::fs::write(dir.join(f), text)) {
            Ok(()) => tf!("Reports saved in {path}", path = dir.display()),
            Err(e) => tf!("Error: could not save the reports: {e}", e = e),
        };
    }

    fn logo_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new()
            .set_title(t!("Logo for the reports"))
            .add_filter(t!("Image"), &["png", "jpg", "jpeg", "svg", "PNG", "JPG", "JPEG", "SVG"])
            .pick_file()
        else {
            return;
        };
        self.status = match gnom3d_reports::save_logo(&p) {
            Ok(()) => t!("Logo saved: it will appear in the next reports").to_owned(),
            Err(e) => tf!("Error: {e}", e = e),
        };
    }

    fn apply_photometry_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter(t!("Photometry"), &["ies", "ldt", "IES", "LDT"]).pick_file() else { return };
        let ids = self.fixture_targets().0;
        let name = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let result =
            std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| gnom3d_core::ies::apply_commands(self.scene(), &ids, &b, &name));
        match result {
            Ok((commands, _)) => {
                if self.exec(Command::Batch { commands }).is_some() {
                    self.status = tf!("Photometry {name} applied to {n} fixtures", name = name, n = ids.len());
                }
            }
            Err(e) => self.status = tf!("Error: could not read the photometry: {e}", e = e),
        }
    }

    fn import_gdtf_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("GDTF", &["gdtf"]).pick_file() else { return };
        match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| gnom3d_gdtf::import_command(&b)) {
            Ok((cmd, id, warnings)) => {
                if self.exec(cmd).is_some() {
                    let model = fixtures::find(&id).map_or(id.clone(), |t| t.model.clone());
                    self.library_filter = model.clone();
                    self.lib_filter = library::Filter::All;
                    self.status = match warnings.first() {
                        Some(w) => tf!("Warning: imported {model}. {w}", model = model, w = w),
                        None => tf!("Imported {model}", model = model),
                    };
                }
            }
            Err(e) => self.status = tf!("Error: could not import the GDTF: {e}", e = e),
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

    /// Whether the show has a captured venue, whose ground is rarely flat.
    fn captured(&self) -> bool {
        let sc = self.scene();
        sc.objects.iter().any(|o| o.visible && matches!(&o.kind, ObjectKind::Splat { asset, .. } if sc.splats.contains_key(asset)))
    }

    fn rests(&self, id: ObjectId) -> bool {
        self.scene().get(id).is_some_and(|o| o.feet.is_some() && !o.locked)
    }

    /// Stands `ids` on the ground under them, as part of the undo step of `key`.
    fn rest(&mut self, ids: &[ObjectId], together: bool, key: &str) -> bool {
        let commands = ground::rest_commands(self.scene(), ids, together);
        self.join(commands, key)
    }

    fn join(&mut self, commands: Result<Vec<Command>, String>, key: &str) -> bool {
        let done = commands.and_then(|commands| {
            if commands.is_empty() {
                return Ok(());
            }
            self.mcp.session.doc.execute_joined(key, Command::Batch { commands }).map(|_| ()).map_err(|e| e.to_string())
        });
        if let Err(e) = &done {
            self.status = tf!("Error: {e}", e = e);
        }
        done.is_ok()
    }

    fn rest_selected(&mut self, together: bool) {
        self.mcp.session.doc.end_gesture();
        if self.rest(&self.selection.clone(), together, "rest") {
            self.status = if together { t!("Rested together, at the same height") } else { t!("Rested on the ground") }.into();
        }
        self.mcp.session.doc.end_gesture();
    }

    /// After a move: what rested on the ground rests again.
    fn rest_again(&mut self, ids: &[ObjectId], key: &str) {
        let commands = ground::rest_again_commands(self.scene(), ids);
        self.join(commands, key);
    }

    /// Commands that change nothing, put first in an edit that will end by resting `ids` again: an
    /// undo step keeps what its first command replaced.
    fn settled(&self, ids: impl Iterator<Item = ObjectId>) -> Vec<Command> {
        ids.filter(|&id| self.rests(id))
            .filter_map(|id| self.scene().get(id))
            .flat_map(|o| [Command::SetTransform { id: o.id, transform: o.transform }, Command::SetFeet { id: o.id, feet: o.feet.clone() }])
            .collect()
    }

    /// Add a library item: fixtures hang on the chosen truss (next free slot), the rest stand at the orbit target.
    fn library_add(&mut self, item: &library::Item) {
        let Some(mut obj) = library::object(self.scene(), item) else { return };
        // What stands on the floor (or is a block, centred on its height) lands on the captured ground.
        let stands = obj.transform.position.y == 0.0 || matches!(obj.kind, ObjectKind::Block { .. });
        let lands = stands && ground::can_rest(&obj.kind) && self.captured();
        let target = self.orbit.target.with_y(if lands { self.orbit.target.y } else { 0.0 });
        if let ObjectKind::Fixture(f) = &obj.kind {
            let n = self.scene().fixtures().filter(|(_, g)| g.type_id == f.type_id).count() + 1;
            obj.name = format!("{} {n}", obj.name);
            match self.lib_hang.and_then(|tid| library::truss_slot(self.scene(), tid).map(|at| (tid, at))) {
                Some((tid, world_at)) => {
                    let tw = self.scene().world_transform(tid).unwrap_or_default();
                    obj.parent = Some(tid);
                    obj.transform = world_at.relative_to(tw);
                }
                None => obj.transform.position = target,
            }
        } else {
            obj.transform.position += target;
        }
        let hung = obj.parent.is_some();
        let name = obj.name.clone();
        if let Some(o) = self.exec_step("library", Command::Insert { object: obj, index: None }) {
            self.select(o.affected.first().copied());
            if lands && !hung {
                self.rest(&o.affected, false, "library");
            }
        }
        self.status = match (obj_is_fixture(item), hung, self.lib_hang.is_some()) {
            (true, false, true) => tf!("{name}: the truss is full, placed on the ground", name = name),
            _ => tf!("Added {name}", name = name),
        };
    }

    fn library_window(&mut self, ctx: &egui::Context) {
        if !self.library_open {
            return;
        }
        let mut open = true;
        egui::Window::new(t!("Library"))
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
                egui::TextEdit::singleline(&mut self.library_filter)
                    .hint_text(t!("Search fixtures, structures, models…"))
                    .desired_width(260.0),
            );
            let filters: Vec<_> = library::filters().iter().map(|&(f, label)| (f, label, "")).collect();
            theme::segmented(ui, &mut self.lib_filter, &filters);
            egui::ComboBox::from_id_salt("lib-maker")
                .selected_text(if self.lib_maker.is_empty() { t!("All brands") } else { self.lib_maker.as_str() })
                .height(420.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.lib_maker, String::new(), t!("All brands"));
                    for (maker, n) in library::manufacturers() {
                        ui.selectable_value(&mut self.lib_maker, maker.to_owned(), format!("{maker}  ({n})"));
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t!("Import GLB…")).clicked() {
                    self.import_dialog();
                }
                if ui.add_enabled(self.splat_job.is_none(), egui::Button::new(t!("Import capture…"))).on_hover_text(splat_tip()).clicked()
                {
                    self.import_splat_dialog(ui.ctx());
                }
                if ui.button(t!("Import GDTF…")).on_hover_text(t!("Add a real fixture from its GDTF file")).clicked() {
                    self.import_gdtf_dialog();
                }
            });
        });
        ui.separator();
        let items = library::items(self.scene(), self.lib_filter, &self.library_filter, &self.lib_maker);
        if self.lib_selected.as_ref().is_none_or(|s| !items.contains(s)) {
            self.lib_selected = items.first().cloned();
        }
        // Split the space left in the window into two fixed rects. Child UIs do not allocate in the
        // parent, so the content can never push the window bigger: it stays movable and resizable.
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let detail_w = 380.0_f32.min(full.width() * 0.45);
        let split = full.right() - detail_w;
        let grid = egui::Rect::from_min_max(full.min, egui::pos2(split - 12.0, full.bottom()));
        let detail = egui::Rect::from_min_max(egui::pos2(split, full.top()), full.max);
        ui.painter().vline(split - 6.0, full.y_range(), egui::Stroke::new(1.0, theme::BORDER));
        let mut gui = ui.new_child(egui::UiBuilder::new().max_rect(grid));
        gui.set_clip_rect(grid.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("lib-grid").auto_shrink([false, false]).show(&mut gui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
            ui.horizontal_wrapped(|ui| {
                for item in &items {
                    self.library_card(ui, item);
                }
            });
            if items.is_empty() {
                theme::empty(ui, t!("No matches"), t!("Try another word or change the filter."));
            }
        });
        let mut dui = ui.new_child(egui::UiBuilder::new().max_rect(detail).layout(egui::Layout::top_down(egui::Align::Min)));
        dui.set_clip_rect(detail.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("lib-detail").auto_shrink([false, false]).show(&mut dui, |ui| self.library_detail(ui));
    }

    fn library_card(&mut self, ui: &mut egui::Ui, item: &library::Item) {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(176.0, 172.0), Sense::click());
        // Only cards on screen spend the thumbnail budget: the library holds hundreds of fixtures.
        let thumb = if ui.is_rect_visible(rect) { self.thumbnail(ui.ctx(), item) } else { None };
        let (title, sub) = library::caption(self.scene(), item);
        let p = ui.painter();
        p.rect_filled(rect, theme::RADIUS_CARD, if resp.hovered() { theme::RAISED } else { theme::SURFACE });
        p.rect_stroke(rect, theme::RADIUS_CARD, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        let img = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 6.0), egui::vec2(164.0, 112.0));
        match thumb {
            Some(id) => p.image(id, img, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE),
            None => p.rect_filled(img, theme::RADIUS, theme::WELL),
        };
        let text = |s: String, size: f32, color: Color32, rows: usize| {
            let mut job = egui::text::LayoutJob::simple(s, egui::FontId::proportional(size), color, 164.0);
            job.wrap.max_rows = rows;
            job.wrap.overflow_character = Some('…');
            p.layout_job(job)
        };
        let t = text(title, 13.0, theme::TEXT, 2);
        let title_h = t.size().y;
        p.galley(img.left_bottom() + egui::vec2(0.0, 5.0), t, Color32::WHITE);
        p.galley(img.left_bottom() + egui::vec2(0.0, 7.0 + title_h), text(sub.clone(), 11.0, theme::MUTED, 1), Color32::WHITE);
        if self.lib_selected.as_ref() == Some(item) {
            p.rect_stroke(rect, theme::RADIUS_CARD, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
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
        RenderOptions {
            mode: RenderMode::Work,
            width,
            height,
            quality: Quality::Medium,
            exposure: self.exposure,
            work_light,
            grid: true,
            ..Default::default()
        }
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
                self.status = tf!("Error: could not preview: {e}", e = e);
                None
            }
        }
    }

    fn library_detail(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.lib_selected.clone() else {
            theme::empty(ui, t!("Nothing chosen"), t!("Pick a card to see it in 3D."));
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
                t!("Drag to rotate · wheel to zoom · double click to reset"),
                egui::FontId::proportional(11.0),
                theme::MUTED,
            );
            // The turntable spins smoothly at 30 fps; more only heats the GPU.
            ui.ctx().request_repaint_after(Duration::from_millis(33));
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
            (Some(n), true) => tf!("Hang on {n}", n = n),
            _ => t!("Add to the scene").to_owned(),
        };
        if theme::primary_wide(ui, &label).clicked() {
            self.library_add(&item);
        }
        ui.horizontal_wrapped(|ui| {
            match (&truss_name, is_fixture) {
                (Some(_), true) => {
                    theme::hint(ui, t!("Takes the next free 60 cm slot."));
                    if ui.small_button(t!("On the ground instead")).clicked() {
                        self.lib_hang = None;
                    }
                }
                (None, true) => {
                    theme::hint(ui, t!("Select a truss in the scene to hang the fixtures on it."));
                }
                _ => {
                    theme::hint(ui, t!("It is placed at the centre of the view."));
                }
            }
            theme::hint(ui, t!("Double click a card to add it."));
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
                row(ui, t!("Manufacturer"), t.manufacturer.to_owned());
                row(ui, t!("Type"), library::category(t.category).to_owned());
                row(ui, t!("Power"), format!("{:.0} W", t.power_w));
                row(ui, t!("Flux"), format!("{:.0} lm", t.luminous_flux_lm));
                row(ui, t!("Beam"), library::beam(t));
                if t.is_moving() {
                    row(ui, "Pan / tilt", format!("{:.0}° / {:.0}°", t.pan_range_deg, t.tilt_range_deg));
                    row(ui, t!("Speed"), format!("{:.0}°/s pan, {:.0}°/s tilt", t.pan_speed_deg_s, t.tilt_speed_deg_s));
                }
                let color = match t.color {
                    fixtures::ColorSystem::Rgb => t!("RGB mixing").to_owned(),
                    fixtures::ColorSystem::Rgbw => t!("RGBW mixing").to_owned(),
                    fixtures::ColorSystem::Cmy => match (
                        t.supports(&Attribute::Cyan) || t.supports(&Attribute::Magenta) || t.supports(&Attribute::Yellow),
                        t.supports(&Attribute::Cto),
                        t.supports(&Attribute::ColorWheel { slots: Vec::new() }),
                    ) {
                        (true, true, true) => t!("CMY + CTO + color wheel").to_owned(),
                        (true, true, false) => t!("CMY + CTO mixing").to_owned(),
                        (true, false, true) => t!("CMY + color wheel").to_owned(),
                        (true, false, false) => t!("CMY mixing").to_owned(),
                        (false, true, true) => t!("CTO + color wheel").to_owned(),
                        (false, true, false) => t!("White with CTO").to_owned(),
                        (false, false, _) => t!("Subtractive mixing").to_owned(),
                    },
                    fixtures::ColorSystem::ColorWheel => t!("Color wheel").to_owned(),
                    fixtures::ColorSystem::FixedCct { kelvin } => tf!("White, {k} K", k = format!("{kelvin:.0}")),
                };
                row(ui, t!("Color"), color);
                if t.is_pixel() {
                    row(ui, t!("Cells"), tf!("{n} cells", n = t.cell_count()));
                }
                row(ui, t!("Weight"), format!("{:.1} kg", t.weight_kg));
                let modes: Vec<_> = t.modes.iter().map(|m| tf!("{mode} ({n} ch.)", mode = m.name, n = m.footprint())).collect();
                row(ui, t!("DMX modes"), modes.join(", "));
                row(ui, t!("Data"), library::source(t.data_source).to_owned());
            }
            _ => {
                let Some(scene) = library::preview_scene(self.scene(), item) else { return };
                let (lo, hi) = library::bounds(&scene);
                let (f, u) = (self.units.factor(), self.units.suffix());
                let d = (hi - lo) * f;
                row(ui, t!("Size (w × h × d)"), format!("{:.2} × {:.2} × {:.2}{u}", d.x, d.y, d.z));
                if let library::Item::Model(k) = item {
                    row(ui, t!("Triangles"), self.scene().assets.get(k).map_or(0, |m| m.indices.len() / 3).to_string());
                }
            }
        });
        if let library::Item::Fixture(id) = item
            && let Some(t) = fixtures::find(id)
            && !t.notes.is_empty()
        {
            ui.add_space(4.0);
            ui.label(RichText::new(&t.notes).weak().small());
        }
    }

    fn duplicate_selected(&mut self) {
        let worlds = self.scene().world_transforms();
        let mut commands = Vec::new();
        for id in &self.selection {
            let Some(mut o) = self.scene().get(*id).cloned() else { continue };
            let w = worlds.get(id).copied().unwrap_or(o.transform);
            let pw = o.parent.and_then(|pid| worlds.get(&pid).copied());
            o.id = ObjectId(0);
            o.name = format!("{} copy", o.name);
            if let Some(pw) = pw {
                let shifted = Transform { position: w.position + Vec3::X, ..w };
                o.transform = shifted.relative_to(pw);
            } else {
                o.transform.position.x += 1.0;
            }
            match &mut o.kind {
                ObjectKind::Fixture(f) => f.patch = None,
                ObjectKind::LedScreen { patch, .. } | ObjectKind::HazeMachine { patch, .. } => *patch = None,
                _ => {}
            }
            commands.push(Command::Insert { object: o, index: None });
        }
        if !commands.is_empty()
            && let Some(out) = self.exec_step("duplicate", Command::Batch { commands })
        {
            self.rest_again(&out.affected, "duplicate");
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
        let worlds = sc.world_transforms();
        let pos = |o: &SceneObject| worlds.get(&o.id).copied().unwrap_or(o.transform).position;
        let c = sc.objects.iter().find(|o| matches!(o.kind, ObjectKind::Stage { .. })).map_or(self.orbit.target, pos);
        let top = sc.objects.iter().filter(|o| !matches!(o.kind, ObjectKind::Camera { .. })).map(pos).map(|p| p.y).fold(6.5, f32::max);
        Vec3::new(c.x, top + 1.5, c.z)
    }

    fn render_options(&self) -> RenderOptions {
        RenderOptions {
            quality: self.quality,
            exposure: self.exposure,
            work_light: self.work_light.then(|| self.work_light_position()),
            grid: self.mode != Mode::Live || self.work_light,
            selected: self.selection.clone(),
            frame: self.frame,
            time_s: self.started.elapsed().as_secs_f32(),
            ..Default::default()
        }
    }

    // ---------------------------------------------------------------- UI

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m, k| KeyboardShortcut::new(m, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        // Only text fields swallow shortcuts; a clicked button keeps focus but must not block 1–4, W, E…
        let typing = ctx.text_edit_focused();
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
            if pressed(sc(Modifiers::NONE, Key::G)) && !self.selection.is_empty() {
                self.rest_selected(false);
            }
            if pressed(sc(Modifiers::COMMAND, Key::A)) {
                self.select_all();
            }
            for (k, m) in [(Key::Num1, Mode::Design), (Key::Num2, Mode::Live), (Key::Num3, Mode::Patch), (Key::Num4, Mode::Ai)] {
                if pressed(sc(Modifiers::NONE, k)) {
                    self.set_mode(m);
                }
            }
            if pressed(sc(Modifiers::NONE, Key::L)) {
                self.library_open = !self.library_open;
            }
            if pressed(sc(Modifiers::NONE, Key::R)) {
                self.rview.open = !self.rview.open;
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
            if self.library_open && pressed(sc(Modifiers::NONE, Key::Escape)) {
                self.library_open = false;
            }
            if pressed(sc(Modifiers::NONE, Key::Escape)) {
                self.select(None);
                self.measure.clear();
                self.look_through = None;
            }
        }
    }

    fn set_mode(&mut self, m: Mode) {
        self.mode = m;
        // Lighting work happens in the dark; every other workspace keeps the work light on.
        self.work_light = m != Mode::Live;
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("GNOM3D").strong().color(ACCENT));
            ui.add_space(4.0);
            ui.menu_button(t!("File"), |ui| {
                if ui.button(t!("New empty project")).clicked() {
                    self.request(Pending::New(templates::empty));
                }
                if ui.button(t!("New from concert template")).clicked() {
                    self.request(Pending::New(|| templates::concert(24)));
                }
                if ui.button(t!("New from theatre template")).clicked() {
                    self.request(Pending::New(templates::theatre));
                }
                if ui.button(t!("New from club template")).clicked() {
                    self.request(Pending::New(templates::club));
                }
                if ui.button(t!("New from arena template")).clicked() {
                    self.request(Pending::New(templates::arena));
                }
                if ui.button(t!("New from outdoor template")).clicked() {
                    self.request(Pending::New(templates::outdoor));
                }
                ui.separator();
                if ui.button(t!("Open…   Ctrl+O")).clicked() {
                    self.request(Pending::Open);
                }
                if ui.button(t!("Save   Ctrl+S")).clicked() {
                    self.save(false);
                }
                if ui.button(t!("Save as…")).clicked() {
                    self.save(true);
                }
                ui.separator();
                if ui.button(t!("Import MVR…")).clicked() {
                    self.import_mvr_dialog();
                }
                if ui.button(t!("Export MVR…")).clicked() {
                    self.export_mvr_dialog();
                }
                if ui
                    .button(t!("Export reports…"))
                    .on_hover_text(t!("Technical dossier, top and front plots in PDF and CSV patch sheet in a folder"))
                    .clicked()
                {
                    self.export_reports_dialog();
                }
                let has_logo = gnom3d_reports::logo_path().is_some_and(|p| p.exists());
                if ui
                    .button(if has_logo { t!("Change report logo…") } else { t!("Report logo…") })
                    .on_hover_text(t!(
                        "PNG, JPEG or SVG. It appears on the cover, the headers and the title block of the plots of every show"
                    ))
                    .clicked()
                {
                    self.logo_dialog();
                }
                if has_logo && ui.button(t!("Remove report logo")).clicked() {
                    self.status = match gnom3d_reports::remove_logo() {
                        Ok(()) => t!("Logo removed from the reports").to_owned(),
                        Err(e) => tf!("Error: {e}", e = e),
                    };
                }
                if ui.button(t!("Import GLB model…")).clicked() {
                    self.import_dialog();
                }
                let idle = self.splat_job.is_none();
                if ui.add_enabled(idle, egui::Button::new(t!("Import venue capture…"))).on_hover_text(splat_tip()).clicked() {
                    self.import_splat_dialog(ui.ctx());
                }
                if ui.button(t!("Export view as PNG (1920×1080)…")).clicked() {
                    self.capture_dialog();
                }
            });
            ui.menu_button(t!("Edit"), |ui| {
                if ui.add_enabled(self.doc().can_undo(), egui::Button::new(t!("Undo   Ctrl+Z"))).clicked() {
                    let _ = self.mcp.session.doc.undo();
                }
                if ui.add_enabled(self.doc().can_redo(), egui::Button::new(t!("Redo   Ctrl+Y"))).clicked() {
                    let _ = self.mcp.session.doc.redo();
                }
                ui.separator();
                if ui.add_enabled(!self.selection.is_empty(), egui::Button::new(t!("Duplicate   Ctrl+D"))).clicked() {
                    self.duplicate_selected();
                }
                if ui.add_enabled(!self.selection.is_empty(), egui::Button::new(t!("Delete   Del"))).clicked() {
                    self.delete_selected();
                }
                ui.separator();
                if ui.button(t!("Select all   Ctrl+A")).clicked() {
                    self.select_all();
                }
            });
            ui.menu_button(t!("View"), |ui| {
                ui.menu_button(t!("Render quality"), |ui| {
                    for q in Quality::ALL {
                        if ui.radio(self.quality == q, quality_name(q)).clicked() {
                            self.quality = q;
                        }
                    }
                });
                ui.menu_button(t!("Units"), |ui| {
                    for u in Units::ALL {
                        if ui.radio(self.units == u, u.suffix().trim()).clicked() {
                            self.units = u;
                        }
                    }
                });
                language_menu(ui);
                ui.separator();
                ui.checkbox(&mut self.rview.open, t!("Realistic render window   R"));
                if ui.button(t!("Library   L")).clicked() {
                    self.library_open = true;
                }
                if ui.button(t!("Save camera from this view")).on_hover_text(t!("Adds a fixed camera with the current framing")).clicked() {
                    let c = self.view_camera();
                    let n = self.scene().objects.iter().filter(|o| matches!(o.kind, ObjectKind::Camera { .. })).count() + 1;
                    self.add_object(tf!("Camera {n}", n = n), c.object_transform(), ObjectKind::Camera { fov_y_deg: c.fov_y_deg });
                    ui.close();
                }
            });
            ui.add_space(12.0);
            let mut m = self.mode;
            let spaces = [
                (Mode::Design, t!("Design"), t!("1 · Build the venue and the rig")),
                (Mode::Live, t!("Live"), t!("2 · See what your console sends over Art-Net or sACN")),
                (Mode::Patch, t!("Patch"), t!("3 · DMX addresses and monitor")),
                (Mode::Ai, t!("Agents"), t!("4 · MCP server for AI agents")),
            ];
            if theme::tabs(ui, &mut m, &spaces) {
                self.set_mode(m);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                theme::badge(ui, t!("SIMULATION"), theme::INFO)
                    .on_hover_text(t!("GNOM3D sends nothing to real devices. Art-Net and sACN only listen."));
                let name = &self.mcp.session.name;
                let text = if self.mcp.session.is_dirty() { tf!("{name} · unsaved", name = name) } else { name.clone() };
                ui.label(RichText::new(text).color(theme::MUTED));
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.status).color(theme::status_color(&self.status)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let s = self.stats;
                ui.label(RichText::new(format!("{:.1} ms", self.frame_ms)).small().color(theme::FAINT)).on_hover_text(tf!(
                    "CPU per frame (GPU: gnom3d-cli bench)\n{fixtures} fixtures · {lights} active lights · {instances} instances · {draws} draws · {triangles} triangles · {w}×{h} px",
                    fixtures = s.fixtures,
                    lights = s.active_lights,
                    instances = s.instances,
                    draws = s.draw_calls,
                    triangles = s.triangles,
                    w = s.internal_width,
                    h = s.internal_height
                ));
                if let Some(h) = &self.http {
                    theme::badge(ui, "MCP", theme::SUCCESS).on_hover_text(tf!("MCP server at http://{addr}/mcp", addr = h.addr));
                }
                if let Some(r) = &self.recorder {
                    theme::badge(ui, &format!("REC {}", clock(r.elapsed_ms())), theme::DANGER);
                }
                if let Some(pb) = &self.playback {
                    theme::badge(ui, t!("RECORDING"), WARN).on_hover_text(tf!("Playing {name} instead of the network", name = pb.name));
                }
                let st = self.input.snapshot();
                if let Some((tc, src, _)) = st.timecode.filter(|(_, _, at)| at.elapsed() < Duration::from_secs(2)) {
                    ui.label(RichText::new(format!("TC {} {tc}", src.label())).monospace().color(theme::TEXT))
                        .on_hover_text(tf!("Timecode over {source} ({rate})", source = src.label(), rate = tc.rate()));
                }
                for p in [Protocol::Sacn, Protocol::ArtNet] {
                    let live = st.universe_ids().filter(|&u| st.sources(u).iter().any(|s| s.protocol == p && s.is_live())).count();
                    match self.input.slot(p) {
                        Some(Err(e)) => {
                            theme::badge(ui, &format!("{}: ERROR", p.name().to_uppercase()), theme::DANGER).on_hover_text(e.as_str());
                        }
                        Some(Ok(_)) if live > 0 => {
                            theme::badge(ui, &format!("{} IN", p.name().to_uppercase()), theme::SUCCESS)
                                .on_hover_text(tf!("{live} live universes", live = live));
                        }
                        _ => {}
                    }
                }
                if self.input.listening() && !st.is_live() {
                    if st.universes.is_empty() {
                        ui.label(RichText::new(t!("No DMX signal")).small().color(theme::FAINT))
                            .on_hover_text(t!("Listening for Art-Net (UDP 6454) and sACN (UDP 5568). Nothing received yet."));
                    } else {
                        ui.label(RichText::new(t!("No signal · holding the last look")).small().color(WARN))
                            .on_hover_text(t!("The network stopped sending DMX. The last look stays, like a DMX-GNOME node. Release it in “Live”."));
                    }
                }
            });
        });
    }

    /// Layer names in use, sorted, with how many objects each has.
    fn layers(&self) -> Vec<(String, usize)> {
        let mut out: std::collections::BTreeMap<String, usize> = Default::default();
        for o in self.scene().objects.iter().filter(|o| !o.layer.is_empty()) {
            *out.entry(o.layer.clone()).or_default() += 1;
        }
        out.into_iter().collect()
    }

    fn explorer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if theme::primary_wide(ui, t!("Add from the library   L"))
            .on_hover_text(t!("Fixtures, structures and models with a 3D view"))
            .clicked()
        {
            self.library_open = true;
        }
        ui.add_space(6.0);
        ui.separator();
        let count = self.scene().objects.len();
        theme::title(ui, t!("Scene"), Some(&tf!("{n} objects", n = count)));
        ui.add(egui::TextEdit::singleline(&mut self.explorer_filter).hint_text(t!("Search…")).desired_width(f32::INFINITY));
        let layers = self.layers();
        if !layers.is_empty() {
            egui::CollapsingHeader::new(tf!("Layers · {n}", n = layers.len())).id_salt("layers").default_open(true).show(ui, |ui| {
                // Its own scroll, so a show with many layers never pushes the object tree off the panel.
                egui::ScrollArea::vertical().id_salt("layers-scroll").max_height(180.0).show(ui, |ui| {
                    for (name, n) in layers {
                        let ids: Vec<ObjectId> = self.scene().objects.iter().filter(|o| o.layer == name).map(|o| o.id).collect();
                        let all_visible = self.scene().objects.iter().filter(|o| o.layer == name).all(|o| o.visible);
                        let all_locked = self.scene().objects.iter().filter(|o| o.layer == name).all(|o| o.locked);
                        ui.horizontal(|ui| {
                            // Buttons first, so a long layer name never pushes them out of the panel.
                            if ui.small_button(if all_visible { t!("Hide") } else { t!("Show") }).clicked() {
                                let commands = ids.iter().map(|&id| Command::SetVisible { id, visible: !all_visible }).collect();
                                self.exec(Command::Batch { commands });
                            }
                            if ui.small_button(if all_locked { t!("Unlock") } else { t!("Lock") }).clicked() {
                                let commands = ids.iter().map(|&id| Command::SetLocked { id, locked: !all_locked }).collect();
                                self.exec(Command::Batch { commands });
                            }
                            let label = egui::Label::new(RichText::new(format!("{name} · {n}"))).truncate().sense(egui::Sense::click());
                            if ui.add(label).on_hover_text(tf!("{name}: select its visible, unlocked objects", name = name)).clicked() {
                                // Like Ctrl+A: locked or hidden objects stay out (Supr must not delete them).
                                let scene = self.scene();
                                self.selection =
                                    ids.iter().copied().filter(|&id| scene.get(id).is_some_and(|o| o.visible && !o.locked)).collect();
                            }
                        });
                    }
                });
            });
        }
        let mut select = None;
        let mut select_group = None;
        let mut toggle = None;
        let additive = ui.input(|i| i.modifiers.command);
        let filter = self.explorer_filter.to_lowercase();
        let sc = self.scene();
        let rows: Vec<TreeRow> = sc
            .objects
            .iter()
            .map(|o| {
                let kind = kind_names(o.kind.label());
                let matches = filter.is_empty()
                    || o.name.to_lowercase().contains(&filter)
                    || o.layer.to_lowercase().contains(&filter)
                    || kind.0.to_lowercase().contains(&filter)
                    || kind.1.to_lowercase().contains(&filter);
                TreeRow {
                    id: o.id,
                    parent: o.parent.filter(|&pid| sc.get(pid).is_some()),
                    name: o.name.clone(),
                    kind: o.kind.label(),
                    visible: o.visible,
                    locked: o.locked,
                    matches,
                }
            })
            .collect();
        let mut children_map: std::collections::HashMap<ObjectId, Vec<usize>> = Default::default();
        for (idx, r) in rows.iter().enumerate() {
            if let Some(pid) = r.parent {
                children_map.entry(pid).or_default().push(idx);
            }
        }
        let mut subtree_match = vec![false; rows.len()];
        fn mark_match(
            idx: usize,
            rows: &[TreeRow],
            children_map: &std::collections::HashMap<ObjectId, Vec<usize>>,
            out: &mut [bool],
            depth: usize,
        ) -> bool {
            if depth > 64 {
                return rows[idx].matches;
            }
            let mut m = rows[idx].matches;
            if let Some(kids) = children_map.get(&rows[idx].id) {
                for &k in kids {
                    if mark_match(k, rows, children_map, out, depth + 1) {
                        m = true;
                    }
                }
            }
            out[idx] = m;
            m
        }
        // Root objects grouped by kind, in order of first appearance.
        let mut groups = Vec::<(&'static str, Vec<usize>)>::new();
        for (idx, r) in rows.iter().enumerate() {
            if r.parent.is_some() {
                continue;
            }
            if !mark_match(idx, &rows, &children_map, &mut subtree_match, 0) {
                continue;
            }
            match groups.iter_mut().find(|(l, _)| *l == r.kind) {
                Some((_, list)) => list.push(idx),
                None => groups.push((r.kind, vec![idx])),
            }
        }
        egui::ScrollArea::vertical().id_salt("explorer").auto_shrink([false, false]).show(ui, |ui| {
            for (label, roots) in groups {
                egui::CollapsingHeader::new(RichText::new(format!("{} · {}", kind_names(label).1, roots.len())).color(theme::TEXT))
                    .id_salt(label)
                    .default_open(roots.len() <= 8)
                    .open(if filter.is_empty() { None } else { Some(true) })
                    .show(ui, |ui| {
                        if roots.len() > 1 && ui.small_button(tf!("Select all {n}", n = roots.len())).clicked() {
                            select_group = Some(roots.iter().map(|&idx| rows[idx].id).collect::<Vec<_>>());
                        }
                        for idx in roots {
                            self.draw_explorer_row(
                                ui,
                                idx,
                                0,
                                &rows,
                                &children_map,
                                &subtree_match,
                                !filter.is_empty(),
                                &mut select,
                                &mut toggle,
                            );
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
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_explorer_row(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        depth: usize,
        rows: &[TreeRow],
        children_map: &std::collections::HashMap<ObjectId, Vec<usize>>,
        subtree_match: &[bool],
        searching: bool,
        select: &mut Option<ObjectId>,
        toggle: &mut Option<(ObjectId, bool)>,
    ) {
        if depth > 64 {
            return;
        }
        let r = &rows[idx];
        let visible_kids: Vec<usize> =
            children_map.get(&r.id).map(|kids| kids.iter().copied().filter(|&k| subtree_match[k]).collect()).unwrap_or_default();
        let total_kids = children_map.get(&r.id).map_or(0, Vec::len);
        let mut visible = r.visible;
        let lock = if r.locked { t!("  · locked") } else { "" };

        if visible_kids.is_empty() {
            ui.horizontal(|ui| {
                if depth > 0 {
                    // Align child checkboxes clearly to the right of their parent's toggle + checkbox.
                    ui.add_space(depth as f32 * 22.0 + 18.0);
                }
                if ui.checkbox(&mut visible, "").on_hover_text(t!("Visible")).changed() {
                    *toggle = Some((r.id, visible));
                }
                let row = ui.selectable_label(self.selection.contains(&r.id), format!("{}{lock}", r.name));
                if row.clicked() {
                    *select = Some(r.id);
                }
                if row.secondary_clicked() && !self.selection.contains(&r.id) {
                    self.select(Some(r.id));
                }
                row.context_menu(|ui| self.object_menu(ui));
            });
            return;
        }

        let mut state =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), ui.make_persistent_id(("tree", r.id)), true);
        if searching {
            state.set_open(true);
        }
        ui.horizontal(|ui| {
            if depth > 0 {
                ui.add_space(depth as f32 * 22.0);
            }
            state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
            if ui.checkbox(&mut visible, "").on_hover_text(t!("Visible")).changed() {
                *toggle = Some((r.id, visible));
            }
            let row = ui.selectable_label(self.selection.contains(&r.id), format!("{}{lock}", r.name));
            ui.label(RichText::new(format!("· {total_kids}")).small().color(theme::FAINT));
            if row.clicked() {
                *select = Some(r.id);
            }
            if row.secondary_clicked() && !self.selection.contains(&r.id) {
                self.select(Some(r.id));
            }
            row.context_menu(|ui| self.object_menu(ui));
        });
        state.show_body_unindented(ui, |ui| {
            for kid in visible_kids {
                self.draw_explorer_row(ui, kid, depth + 1, rows, children_map, subtree_match, searching, select, toggle);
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
            theme::title(ui, "Inspector", None);
            theme::empty(ui, t!("Nothing selected"), t!("Click an object in the view or in the list. Ctrl+click adds to the selection."));
            self.atmosphere_section(ui);
            return;
        };
        let id = o.id;
        let n = self.selection.len();
        let kind = kind_names(o.kind.label()).0;
        if n > 1 {
            theme::title(
                ui,
                &tf!("{n} objects", n = n),
                Some(&tf!("Editing {name} ({kind}). Arrange and light changes affect them all.", name = o.name, kind = kind)),
            );
        } else {
            theme::title(ui, &o.name, Some(if o.locked { t!("Locked") } else { kind }));
        }
        theme::section(ui, t!("Object"), true, |ui| {
            theme::props(ui, "object", |ui| {
                theme::prop(ui, t!("Name"), |ui| {
                    let mut name = o.name.clone();
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(170.0)).changed() {
                        self.exec_gesture(format!("name{id}"), Command::SetName { id, name });
                    }
                });
                theme::prop(ui, t!("Layer"), |ui| {
                    let mut layer = o.layer.clone();
                    if ui.add(egui::TextEdit::singleline(&mut layer).hint_text(t!("No layer")).desired_width(130.0)).changed() {
                        self.exec_gesture(format!("layer{id}"), Command::SetLayer { id, layer });
                    }
                    let layers = self.layers();
                    if !layers.is_empty() {
                        ui.menu_button("▾", |ui| {
                            for (name, _) in std::iter::once((String::new(), 0)).chain(layers) {
                                let label = if name.is_empty() { t!("No layer").to_owned() } else { name.clone() };
                                if ui.button(label).clicked() {
                                    self.exec(Command::SetLayer { id, layer: name });
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text(t!("Pick an existing layer"));
                    }
                });
                theme::prop(ui, t!("State"), |ui| {
                    let mut v = o.visible;
                    if ui.checkbox(&mut v, t!("Visible")).changed() {
                        self.exec(Command::SetVisible { id, visible: v });
                    }
                    let mut l = o.locked;
                    if ui.checkbox(&mut l, t!("Locked")).changed() {
                        self.exec(Command::SetLocked { id, locked: l });
                    }
                });
                if ground::can_rest(&o.kind) {
                    theme::prop(ui, t!("Ground"), |ui| {
                        let mut on = o.feet.is_some();
                        let tip = t!("Stands on the ground below it, also when moved. Structures stay level and adjust each leg");
                        if ui.add_enabled(!o.locked, egui::Checkbox::new(&mut on, t!("Resting"))).on_hover_text(tip).changed() {
                            if on {
                                self.mcp.session.doc.end_gesture();
                                self.rest(&[id], false, "rest");
                                self.mcp.session.doc.end_gesture();
                            } else {
                                self.exec(Command::SetFeet { id, feet: None });
                            }
                        }
                        if let (ObjectKind::Platform { height, .. } | ObjectKind::Stage { height, .. }, Some(legs)) = (&o.kind, &o.feet)
                            && !legs.is_empty()
                        {
                            let (lo, hi) = legs.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &l| (lo.min(l), hi.max(l)));
                            ui.label(tf!(
                                "Legs from {lo} to {hi} m",
                                lo = format!("{:.2}", height + lo),
                                hi = format!("{:.2}", height + hi)
                            ));
                        }
                    });
                }
                theme::prop(ui, t!("Hang from"), |ui| {
                    let current_label =
                        o.parent.and_then(|pid| self.scene().get(pid)).map(|p| p.name.as_str()).unwrap_or(t!("None")).to_owned();
                    let mut candidates: Vec<(ObjectId, String, bool)> = self
                        .scene()
                        .objects
                        .iter()
                        .filter(|c| c.id != id && !self.scene().would_cycle(id, c.id))
                        .map(|c| (c.id, c.name.clone(), matches!(c.kind, ObjectKind::Truss { .. })))
                        .collect();
                    candidates.sort_by_key(|&(_, _, is_truss)| !is_truss);
                    let mut chosen = o.parent;
                    ui.add_enabled_ui(!o.locked, |ui| {
                        egui::ComboBox::from_id_salt(("parent", id)).width(170.0).selected_text(current_label).show_ui(ui, |ui| {
                            ui.selectable_value(&mut chosen, None, t!("None"));
                            let mut saw_truss = false;
                            let mut separated = false;
                            for (cid, cname, is_truss) in &candidates {
                                if *is_truss {
                                    saw_truss = true;
                                } else if saw_truss && !separated {
                                    ui.separator();
                                    separated = true;
                                }
                                ui.selectable_value(&mut chosen, Some(*cid), cname);
                            }
                        });
                    });
                    if chosen != o.parent {
                        self.exec(Command::SetParent { id, parent: chosen, keep_world: true });
                    }
                });
            });
        });
        theme::section(ui, t!("Position"), true, |ui| {
            if let Some(pname) = o.parent.and_then(|pid| self.scene().get(pid)).map(|p| p.name.as_str()) {
                theme::hint(ui, &tf!("Local to {name}.", name = pname));
            }
            let mut t = o.transform;
            let mut changed = false;
            ui.add_enabled_ui(!o.locked, |ui| {
                theme::props(ui, "transform", |ui| {
                    theme::prop(ui, t!("Position"), |ui| {
                        for k in 0..3 {
                            changed |= self.len_edit(ui, &mut t.position[k]);
                        }
                    });
                    theme::prop(ui, t!("Rotation"), |ui| {
                        for k in 0..3 {
                            changed |= ui.add(egui::DragValue::new(&mut t.rotation_deg[k]).speed(0.5).suffix("°")).changed();
                        }
                    });
                });
            });
            if o.locked {
                theme::hint(ui, t!("Unlock it to move it."));
            }
            if changed {
                let key = format!("tf{id}");
                let mut commands = self.settled(std::iter::once(id));
                commands.push(Command::SetTransform { id, transform: t });
                if t.position.y != o.transform.position.y {
                    commands.push(Command::SetFeet { id, feet: None }); // lifted by hand: no longer on the ground
                }
                self.exec_gesture(key.clone(), Command::Batch { commands });
                self.rerest = Some((id, key));
            }
        });
        let mut kind = o.kind.clone();
        let mut kind_changed = false;
        match &mut kind {
            ObjectKind::Stage { width, depth, height } => theme::section(ui, t!("Dimensions"), true, |ui| {
                theme::props(ui, "stage", |ui| {
                    for (label, v) in [(t!("Width"), width), (t!("Depth"), depth), (t!("Height"), height)] {
                        theme::prop(ui, label, |ui| kind_changed |= self.len_edit(ui, v));
                    }
                });
            }),
            ObjectKind::Truss { length, profile, arc_radius } => theme::section(ui, t!("Truss"), true, |ui| {
                theme::props(ui, "truss", |ui| {
                    theme::prop(ui, t!("Length"), |ui| kind_changed |= self.len_edit(ui, length));
                    theme::prop(ui, t!("Profile"), |ui| {
                        kind_changed |= pick(ui, ("profile", id), profile, &TrussProfile::ALL, TrussProfile::label)
                    });
                    theme::prop(ui, t!("Curve radius"), |ui| {
                        let before = *arc_radius;
                        kind_changed |= self.len_edit(ui, arc_radius);
                        // Below 0.5 m snaps: up from straight jumps to 0.5, down from a curve goes straight.
                        if *arc_radius < 0.5 {
                            *arc_radius = if *arc_radius > before { 0.5 } else { 0.0 };
                        }
                    });
                });
                theme::hint(
                    ui,
                    t!(
                        "Generic truss (~290 mm class), representative sizes. Radius 0 = straight; with a radius it curves around its origin \
                     and a length of 2π·radius closes the circle."
                    ),
                );
            }),
            ObjectKind::TrussCorner => theme::section(ui, t!("Truss corner"), true, |ui| {
                theme::hint(
                    ui,
                    t!("Generic ~290 mm junction block for corners, tees and crosses. Drag a truss to one of its faces and it snaps on."),
                );
            }),
            ObjectKind::Block { size, color } => theme::section(ui, t!("Block"), true, |ui| {
                theme::props(ui, "block", |ui| {
                    theme::prop(ui, t!("Size"), |ui| {
                        for k in 0..3 {
                            kind_changed |= self.len_edit(ui, &mut size[k]);
                        }
                    });
                    theme::prop(ui, t!("Color"), |ui| kind_changed |= ui.color_edit_button_rgb(color).changed());
                });
            }),
            ObjectKind::Fixture(f) => self.fixture_inspector(ui, id, f),
            ObjectKind::Model { asset, color } => theme::section(ui, t!("Model"), true, |ui| {
                theme::props(ui, "model", |ui| {
                    match self.scene().assets.get(asset.as_str()) {
                        Some(m) => {
                            let d = m.max - m.min;
                            theme::prop(ui, t!("Geometry"), |ui| ui.label(tf!("{n} triangles", n = m.triangles())));
                            theme::prop(ui, t!("Size"), |ui| ui.label(format!("{:.2} × {:.2} × {:.2} m", d.x, d.y, d.z)));
                        }
                        None => {
                            theme::prop(ui, t!("Geometry"), |ui| theme::warn(ui, &tf!("Asset {asset} is missing", asset = asset)));
                        }
                    }
                    theme::prop(ui, t!("Color"), |ui| kind_changed |= ui.color_edit_button_rgb(color).changed());
                });
            }),
            ObjectKind::Splat { .. } => kind_changed |= self.splat_inspector(ui, &o, &mut kind),
            ObjectKind::Steps { width, count, step_depth, step_height } => theme::section(ui, t!("Steps"), true, |ui| {
                theme::props(ui, "steps", |ui| {
                    theme::prop(ui, t!("Width"), |ui| kind_changed |= self.len_edit(ui, width));
                    theme::prop(ui, t!("Step count"), |ui| kind_changed |= ui.add(egui::DragValue::new(count).range(1..=200)).changed());
                    theme::prop(ui, t!("Step depth"), |ui| kind_changed |= self.len_edit(ui, step_depth));
                    theme::prop(ui, t!("Step height"), |ui| kind_changed |= self.len_edit(ui, step_height));
                });
                theme::hint(ui, t!("They rise towards the object's local -Z. Turn it 180° to reverse them."));
            }),
            ObjectKind::Audience { width, depth, spacing } => theme::section(ui, t!("Audience"), true, |ui| {
                let before = (*width, *depth, *spacing);
                theme::props(ui, "audience", |ui| {
                    theme::prop(ui, t!("Width"), |ui| kind_changed |= self.len_edit(ui, width));
                    theme::prop(ui, t!("Depth"), |ui| kind_changed |= self.len_edit(ui, depth));
                    theme::prop(ui, t!("Spacing"), |ui| {
                        kind_changed |= ui.add(egui::DragValue::new(spacing).range(0.4..=5.0).speed(0.01).suffix(" m")).changed()
                    });
                });
                let people = geometry::audience_size(*width, *depth, *spacing);
                if people > geometry::MAX_AUDIENCE {
                    // Keep the last size that fit instead of sending a command that will be refused.
                    (*width, *depth, *spacing) = before;
                    kind_changed = false;
                    theme::warn(ui, &tf!("At most {n} people per area: use more spacing or several areas.", n = geometry::MAX_AUDIENCE));
                } else {
                    theme::hint(
                        ui,
                        &tf!("{people} people standing, facing local -Z. Visual only: they give no light and get no DMX.", people = people),
                    );
                }
            }),
            ObjectKind::HazeVolume { size, density } => theme::section(ui, t!("Local haze"), true, |ui| {
                theme::props(ui, "haze_volume", |ui| {
                    theme::prop(ui, t!("Width"), |ui| kind_changed |= self.len_edit(ui, &mut size.x));
                    theme::prop(ui, t!("Height"), |ui| kind_changed |= self.len_edit(ui, &mut size.y));
                    theme::prop(ui, t!("Depth"), |ui| kind_changed |= self.len_edit(ui, &mut size.z));
                    theme::prop(ui, t!("Density"), |ui| {
                        kind_changed |= ui.add(egui::Slider::new(density, 0.0..=0.5).suffix(" /m").logarithmic(true)).changed()
                    });
                });
                theme::hint(ui, t!("Adds to the general haze and fades towards the edges. Only visible where beams cross it."));
                let volumes = self.scene().objects.iter().filter(|o| o.visible && matches!(o.kind, ObjectKind::HazeVolume { .. })).count();
                if volumes > gnom3d_core::MAX_HAZE_VOLUMES {
                    theme::warn(ui, &tf!("Only the first {n} visible haze volumes are drawn.", n = gnom3d_core::MAX_HAZE_VOLUMES));
                }
            }),
            ObjectKind::HazeMachine { output, patch, low_fog, fill } => {
                let title = if *low_fog { t!("Low fog machine") } else { t!("Haze machine") };
                theme::section(ui, title, true, |ui| {
                    theme::props(ui, "haze-machine", |ui| {
                        theme::prop(ui, t!("Output"), |ui| {
                            ui.add_enabled_ui(patch.is_none(), |ui| kind_changed |= ui.add(theme::percent(output)).changed())
                                .response
                                .on_disabled_hover_text(t!("With a DMX patch the output comes from the console."));
                        });
                        theme::prop(ui, t!("Type"), |ui| {
                            kind_changed |= ui
                                .checkbox(low_fog, t!("Low fog"))
                                .on_hover_text(t!("Low fog: a dense layer at floor level that does not fill the room"))
                                .changed();
                        });
                    });
                    let live = self.haze_fill.get(&id).copied().unwrap_or(*fill);
                    let what = if *low_fog {
                        t!("Spreads a layer of fog at floor level towards its local +Z")
                    } else {
                        t!("Blows towards its local +Z and slowly fills the room")
                    };
                    theme::hint(
                        ui,
                        &tf!("{fill} % full. {what} (estimated, no measured data).", fill = format!("{:.0}", live * 100.0), what = what),
                    );
                });
                theme::section(ui, "DMX", true, |ui| {
                    let mut p = patch.unwrap_or(DmxAddress { universe: 1, address: 1 });
                    let mut patched = patch.is_some();
                    let mut pc = false;
                    theme::props(ui, "haze-machine-dmx", |ui| {
                        theme::prop(ui, t!("Address"), |ui| {
                            pc |= ui.checkbox(&mut patched, "").on_hover_text(t!("Patched to DMX")).changed();
                            ui.add_enabled_ui(patched, |ui| {
                                pc |= ui.add(egui::DragValue::new(&mut p.universe).range(1..=63999).prefix("U ")).changed();
                                pc |= ui.add(egui::DragValue::new(&mut p.address).range(1..=512).prefix("@ ")).changed();
                            });
                        });
                    });
                    if pc {
                        *patch = patched.then_some(p);
                        kind_changed = true;
                    }
                    theme::hint(ui, t!("One channel: output 0–255. GNOM3D only listens; it never drives the real machine."));
                });
            }
            ObjectKind::Tower { height, sleeve } => theme::section(ui, t!("Ground support tower"), true, |ui| {
                theme::props(ui, "tower", |ui| {
                    theme::prop(ui, t!("Total height"), |ui| kind_changed |= self.len_edit(ui, height));
                    theme::prop(ui, t!("Sleeve block"), |ui| kind_changed |= self.len_edit(ui, sleeve));
                });
                theme::hint(ui, t!("Base, square truss mast and top section. Sleeve at 0 = no sleeve. Generic, no load calculation."));
            }),
            ObjectKind::Hoist { chain } => theme::section(ui, t!("Chain hoist"), true, |ui| {
                theme::props(ui, "hoist", |ui| theme::prop(ui, t!("Chain"), |ui| kind_changed |= self.len_edit(ui, chain)));
                theme::hint(ui, t!("The origin is the hook; the chain rises to its rigging point. Visual only: it moves nothing."));
            }),
            ObjectKind::Stand { height } => theme::section(ui, t!("Stand"), true, |ui| {
                theme::props(ui, "stand", |ui| theme::prop(ui, t!("Total height"), |ui| kind_changed |= self.len_edit(ui, height)));
            }),
            ObjectKind::Platform { width, depth, height, skirt, casters } => theme::section(ui, t!("Platform"), true, |ui| {
                theme::props(ui, "platform", |ui| {
                    for (label, v) in [(t!("Width"), width), (t!("Depth"), depth), (t!("Height"), height)] {
                        theme::prop(ui, label, |ui| kind_changed |= self.len_edit(ui, v));
                    }
                    theme::prop(ui, t!("Finish"), |ui| {
                        kind_changed |= ui.checkbox(skirt, t!("Skirt")).changed();
                        kind_changed |= ui.checkbox(casters, t!("Casters")).changed();
                    });
                });
                theme::hint(ui, t!("2 × 1 m decks; without a skirt the legs show."));
            }),
            ObjectKind::Ramp { width, length, height } => theme::section(ui, t!("Ramp"), true, |ui| {
                theme::props(ui, "ramp", |ui| {
                    for (label, v) in [(t!("Width"), width), (t!("Run"), length), (t!("Rise"), height)] {
                        theme::prop(ui, label, |ui| kind_changed |= self.len_edit(ui, v));
                    }
                });
                theme::hint(ui, t!("It rises towards local -Z, like the stairs."));
            }),
            ObjectKind::Railing { length, height } => theme::section(ui, t!("Railing"), true, |ui| {
                theme::props(ui, "railing", |ui| {
                    theme::prop(ui, t!("Length"), |ui| kind_changed |= self.len_edit(ui, length));
                    theme::prop(ui, t!("Total height"), |ui| kind_changed |= self.len_edit(ui, height));
                });
            }),
            ObjectKind::Barrier { length } => theme::section(ui, t!("Crowd barrier"), true, |ui| {
                theme::props(ui, "barrier", |ui| theme::prop(ui, t!("Length"), |ui| kind_changed |= self.len_edit(ui, length)));
                theme::hint(ui, t!("1 m sections; the audience stands on its local +Z side, on the base plates."));
            }),
            ObjectKind::Lectern => theme::section(ui, t!("Lectern"), true, |ui| theme::hint(ui, t!("Faces its local +Z."))),
            ObjectKind::Table { width, depth, height } | ObjectKind::Tent { width, depth, height } => {
                let title = if matches!(o.kind, ObjectKind::Tent { .. }) { t!("Tent") } else { t!("Table") };
                theme::section(ui, title, true, |ui| {
                    theme::props(ui, "table", |ui| {
                        for (label, v) in [(t!("Width"), width), (t!("Depth"), depth), (t!("Height"), height)] {
                            theme::prop(ui, label, |ui| kind_changed |= self.len_edit(ui, v));
                        }
                    });
                })
            }
            ObjectKind::Drape { width, height, style, color } => theme::section(ui, t!("Drape"), true, |ui| {
                theme::props(ui, "drape", |ui| {
                    theme::prop(ui, t!("Width"), |ui| kind_changed |= self.len_edit(ui, width));
                    theme::prop(ui, t!("Height"), |ui| kind_changed |= self.len_edit(ui, height));
                    theme::prop(ui, t!("Type"), |ui| kind_changed |= pick(ui, ("drape", id), style, &DrapeStyle::ALL, DrapeStyle::label));
                    theme::prop(ui, t!("Color"), |ui| kind_changed |= ui.color_edit_button_rgb(color).changed());
                });
                theme::hint(ui, t!("Hangs in the local XY plane from the floor up to its height, facing +Z."));
            }),
            ObjectKind::LineArray { boxes, splay_deg } => theme::section(ui, t!("Line array"), true, |ui| {
                theme::props(ui, "line-array", |ui| {
                    theme::prop(ui, t!("Boxes"), |ui| kind_changed |= ui.add(egui::DragValue::new(boxes).range(1..=32)).changed());
                    theme::prop(ui, t!("Splay"), |ui| {
                        kind_changed |=
                            ui.add(egui::DragValue::new(splay_deg).range(0.0..=15.0).speed(0.1).suffix(t!("° per box"))).changed()
                    });
                });
                theme::hint(ui, t!("The origin is the bumper; the boxes hang below facing +Z. Generic, visual only."));
            }),
            ObjectKind::Speaker { model } => theme::section(ui, t!("Speaker"), true, |ui| {
                theme::props(ui, "speaker", |ui| {
                    theme::prop(ui, t!("Type"), |ui| {
                        kind_changed |= pick(ui, ("speaker", id), model, &SpeakerModel::ALL, SpeakerModel::label)
                    });
                });
                theme::hint(ui, t!("Faces its local +Z. Generic, visual only."));
            }),
            ObjectKind::Column { height, diameter } => theme::section(ui, t!("Column"), true, |ui| {
                theme::props(ui, "column", |ui| {
                    theme::prop(ui, t!("Total height"), |ui| kind_changed |= self.len_edit(ui, height));
                    theme::prop(ui, t!("Diameter"), |ui| kind_changed |= self.len_edit(ui, diameter));
                });
            }),
            ObjectKind::Camera { fov_y_deg } => theme::section(ui, t!("Camera"), true, |ui| {
                theme::props(ui, "camera", |ui| {
                    theme::prop(ui, t!("Vertical field of view"), |ui| {
                        kind_changed |= ui.add(egui::Slider::new(fov_y_deg, 5.0..=120.0).suffix("°")).changed()
                    });
                });
                if self.look_through == Some(id) {
                    if ui.button(t!("Back to orbit")).clicked() {
                        self.look_through = None;
                    }
                } else if ui.button(t!("Look through camera")).clicked() {
                    self.look_through = Some(id);
                }
            }),
            ObjectKind::LedScreen { width, height, pixels_x, pixels_y, patch, media, .. } => {
                theme::section(ui, t!("Content"), true, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button(t!("Image or clip (PNG)…"))
                            .on_hover_text(t!("One image, or several PNGs in order as the frames of a clip"))
                            .clicked()
                            && let Some(mut files) = rfd::FileDialog::new().add_filter("PNG", &["png", "PNG"]).pick_files()
                        {
                            files.sort();
                            let fps = media.as_ref().map_or(25.0, |m| m.fps);
                            let loaded = gnom3d_core::media::from_png_files(&files, *pixels_x, *pixels_y, fps);
                            match loaded {
                                Ok(m) => {
                                    *media = Some(m);
                                    kind_changed = true;
                                }
                                Err(e) => self.status = tf!("Error: could not load the content: {e}", e = e),
                            }
                        }
                        if media.is_some() && ui.button(t!("Remove")).clicked() {
                            *media = None;
                            kind_changed = true;
                        }
                    });
                    match media {
                        Some(m) => {
                            let n = m.frames(*pixels_x, *pixels_y);
                            if n > 1 {
                                theme::props(ui, "led-media", |ui| {
                                    theme::prop(ui, t!("Speed"), |ui| {
                                        kind_changed |= ui
                                            .add(
                                                egui::DragValue::new(&mut m.fps)
                                                    .range(0.0..=120.0)
                                                    .clamp_existing_to_range(false)
                                                    .suffix(" fps"),
                                            )
                                            .on_hover_text(t!("0 fps: stays on the first frame"))
                                            .changed();
                                    });
                                });
                            }
                            theme::hint(
                                ui,
                                &tf!(
                                    "{n} frame(s) at {w}×{h} px. It loops until DMX reaches the screen; after that the last DMX look rules.",
                                    n = n,
                                    w = pixels_x,
                                    h = pixels_y
                                ),
                            );
                        }
                        None => theme::hint(ui, t!("No content: the screen only shows what arrives over DMX.")),
                    }
                });
                theme::section(ui, t!("LED screen"), true, |ui| {
                    theme::props(ui, "led-screen", |ui| {
                        theme::prop(ui, t!("Width"), |ui| kind_changed |= self.len_edit(ui, width));
                        theme::prop(ui, t!("Height"), |ui| kind_changed |= self.len_edit(ui, height));
                        theme::prop(ui, t!("Resolution"), |ui| {
                            kind_changed |=
                                ui.add(egui::DragValue::new(pixels_x).range(1..=gnom3d_core::MAX_LED_SCREEN_WIDTH).suffix(" px")).changed();
                            ui.label("×");
                            kind_changed |= ui
                                .add(egui::DragValue::new(pixels_y).range(1..=gnom3d_core::MAX_LED_SCREEN_HEIGHT).suffix(" px"))
                                .changed();
                        });
                    });
                    let total_px = *pixels_x as usize * *pixels_y as usize;
                    let total_ch = total_px * 3;
                    let unis_needed = total_px.div_ceil(gnom3d_core::LED_SCREEN_PIXELS_PER_UNIVERSE);
                    theme::hint(
                        ui,
                        &tf!(
                            "{px} pixels · {ch} RGB channels (170 px/universe, min. {unis} univ.).",
                            px = total_px,
                            ch = total_ch,
                            unis = unis_needed
                        ),
                    );
                });
                theme::section(ui, "DMX", true, |ui| {
                    let mut p = patch.unwrap_or(DmxAddress { universe: 1, address: 1 });
                    let mut patched = patch.is_some();
                    let mut pc = false;
                    theme::props(ui, "led-screen-dmx", |ui| {
                        theme::prop(ui, t!("Address"), |ui| {
                            pc |= ui.checkbox(&mut patched, "").on_hover_text(t!("Patched to DMX")).changed();
                            ui.add_enabled_ui(patched, |ui| {
                                pc |= ui.add(egui::DragValue::new(&mut p.universe).range(1..=63999).prefix("U ")).changed();
                                pc |= ui.add(egui::DragValue::new(&mut p.address).range(1..=510).prefix("@ ")).changed();
                            });
                        });
                    });
                    if pc {
                        *patch = patched.then_some(p);
                        kind_changed = true;
                    }
                    if let Some(p) = *patch {
                        let spans = dmx::led_screen_spans(p, *pixels_x, *pixels_y);
                        if let (Some(&(u0, a0, _)), Some(&(u1, _, a1))) = (spans.first(), spans.last()) {
                            theme::hint(
                                ui,
                                &tf!(
                                    "Takes U{from}–U{to} ({n} universes, rows top to bottom, no pixel split).",
                                    from = format!("{u0}.{a0:03}"),
                                    to = format!("{u1}.{a1:03}"),
                                    n = spans.len()
                                ),
                            );
                        }
                    } else {
                        theme::hint(ui, t!("No DMX patch: set a universe and address to show content from the console."));
                    }
                });
            }
        }
        if kind_changed {
            let key = format!("kind{id}");
            let mut commands = self.settled(std::iter::once(id));
            commands.push(Command::SetKind { id, kind });
            self.exec_gesture(key.clone(), Command::Batch { commands });
            self.rerest = Some((id, key));
        }
        theme::section(ui, t!("Arrange"), n >= 2, |ui| self.arrange_panel(ui));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(t!("Duplicate")).on_hover_text("Ctrl+D").clicked() {
                self.duplicate_selected();
            }
            if ui.button(t!("Frame")).on_hover_text("F").clicked() {
                self.focus_selection();
            }
            if theme::danger(ui, t!("Delete")).on_hover_text(t!("Del")).clicked() {
                self.delete_selected();
            }
        });
    }

    /// Controls of a captured venue. They work while it is locked, its normal state: locking only
    /// keeps it from being picked and dragged.
    fn splat_inspector(&mut self, ui: &mut egui::Ui, o: &SceneObject, kind: &mut ObjectKind) -> bool {
        let ObjectKind::Splat { asset, scale, light_lux, gain, show_proxy, cuts } = kind else { return false };
        let id = o.id;
        let mut changed = false;
        theme::section(ui, t!("Environment"), true, |ui| {
            theme::props(ui, "splat", |ui| {
                match self.scene().splats.get(asset.as_str()) {
                    Some(c) => {
                        let d = (c.max - c.min) * *scale;
                        theme::prop(ui, t!("Capture"), |ui| ui.label(format!("{:.2} M splats", c.splats.len() as f32 / 1e6)));
                        theme::prop(ui, t!("Size"), |ui| ui.label(format!("{:.2} × {:.2} × {:.2} m", d.x, d.y, d.z)));
                        if c.splats.len() > self.renderer.max_splats() {
                            theme::prop(ui, "", |ui| theme::warn(ui, t!("Too big for this GPU: only its mesh is shown.")));
                        }
                    }
                    None => {
                        theme::prop(ui, t!("Capture"), |ui| {
                            theme::warn(ui, &tf!("Missing splats/{file}", file = format!("{asset}.{}", splat::EXTENSION)))
                        });
                    }
                }
                theme::prop(ui, t!("Venue light"), |ui| {
                    let s = egui::Slider::new(light_lux, 0.0..=1000.0).logarithmic(true).smallest_positive(1.0).suffix(" lx");
                    changed |= ui.add(s.fixed_decimals(0)).on_hover_text(t!("0 = only the show's light")).changed();
                });
                theme::prop(ui, t!("Brightness"), |ui| changed |= ui.add(egui::Slider::new(gain, 0.2..=3.0).fixed_decimals(2)).changed());
                theme::prop(ui, t!("Mesh"), |ui| {
                    changed |= ui
                        .checkbox(show_proxy, t!("Show instead of the capture"))
                        .on_hover_text(t!("The rough mesh that casts shadows and blocks the beams"))
                        .changed();
                });
            });
        });
        theme::section(ui, t!("Fit to a real measurement"), true, |ui| {
            theme::props(ui, "splat_fit", |ui| {
                theme::prop(ui, t!("Marked"), |ui| match self.measure.as_slice() {
                    [a, b] => {
                        let d = a.distance(*b) * self.units.factor();
                        ui.label(format!("{d:.3}{}", self.units.suffix()));
                        if ui.button(t!("Mark again")).clicked() {
                            self.measure.clear();
                            self.tool = Tool::Measure;
                        }
                    }
                    points => {
                        if self.tool == Tool::Measure {
                            ui.label(tf!("{n} of 2 points", n = points.len()));
                        } else if ui.button(t!("Mark two points")).clicked() {
                            self.measure.clear();
                            self.tool = Tool::Measure;
                        }
                    }
                });
                theme::prop(ui, t!("Real distance"), |ui| {
                    let mut d = self.real_distance;
                    if self.len_edit(ui, &mut d) {
                        self.real_distance = d.max(0.001);
                    }
                    let ready = self.measure.len() == 2;
                    if ui.add_enabled(ready, egui::Button::new(t!("Fit scale"))).clicked() {
                        match splat::calibrate_commands(self.scene(), id, self.measure[0], self.measure[1], self.real_distance) {
                            Ok(commands) => {
                                if self.exec(Command::Batch { commands }).is_some() {
                                    self.focus_selection();
                                    self.status = t!("Scale fitted to the real measurement.").into();
                                }
                                self.measure.clear();
                                self.tool = Tool::Move;
                            }
                            Err(e) => self.status = tf!("Error: {e}", e = e),
                        }
                    }
                });
                theme::prop(ui, t!("Ground"), |ui| {
                    let turns = [
                        (t!("Turn on X"), Vec3::X, t!("If the room lies on its back: 90° and levels the ground again")),
                        (t!("Turn on Z"), Vec3::Z, t!("If the room lies on its side: 90° and levels the ground again")),
                    ];
                    for (label, axis, tip) in turns {
                        if ui.add_enabled(self.splat_job.is_none(), egui::Button::new(label)).on_hover_text(tip).clicked()
                            && let Some(cloud) = self.scene().splats.get(asset).cloned()
                        {
                            let q = Quat::from_axis_angle(axis, std::f32::consts::FRAC_PI_2);
                            let was = asset.clone();
                            self.splat_work(ui.ctx(), t!("Turning and levelling the capture…").into(), move || {
                                let cloud = cloud.turned(q)?;
                                Ok((t!("Capture levelled.").into(), Box::new(move |scene| splat::turn_commands(scene, id, &was, cloud))))
                            });
                        }
                    }
                });
            });
            theme::hint(ui, t!("Mark two points of the capture whose distance you know (a door, the width of the room) and type it in."));
        });
        theme::section(ui, t!("Crops"), !cuts.is_empty(), |ui| {
            let mut remove = None;
            for (k, c) in cuts.iter_mut().enumerate() {
                theme::props(ui, &format!("cut{k}"), |ui| {
                    theme::prop(ui, &tf!("Zone {n}", n = k + 1), |ui| {
                        let label = |keep| if keep { t!("Keep only this") } else { t!("Delete this") };
                        changed |= pick(ui, ("cut", id, k), &mut c.keep_inside, &[false, true], label);
                        if ui.button(t!("Remove")).clicked() {
                            remove = Some(k);
                        }
                    });
                    let (mut center, mut size) = ((c.min + c.max) / 2.0, c.max - c.min);
                    let mut edited = false;
                    theme::prop(ui, t!("Centre"), |ui| (0..3).for_each(|i| edited |= self.len_edit(ui, &mut center[i])));
                    theme::prop(ui, t!("Size"), |ui| (0..3).for_each(|i| edited |= self.len_edit(ui, &mut size[i])));
                    if edited {
                        let half = size.max(Vec3::splat(0.01)) / 2.0;
                        (c.min, c.max) = (center - half, center + half);
                        changed = true;
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(k) = remove {
                cuts.remove(k);
                changed = true;
            }
            if ui.add_enabled(cuts.len() < splat::MAX_CUTS, egui::Button::new(t!("Add zone"))).clicked() {
                // Around the measured points, or where the view looks.
                let world = self.scene().world_transform(id).unwrap_or(o.transform);
                let local = |p: Vec3| world.rotation().conjugate() * (p - world.position);
                let (a, b) = match self.measure.as_slice() {
                    [a, b] => (local(*a), local(*b)),
                    _ => (local(self.orbit.target), local(self.orbit.target)),
                };
                let (center, half) = ((a + b) / 2.0, ((a - b).abs() / 2.0).max(Vec3::splat(0.5)));
                cuts.push(SplatCut { min: center - half, max: center + half, keep_inside: false });
                changed = true;
            }
            theme::hint(ui, t!("Delete clutter, people or noise from the capture, or keep only the room. They also leave the shadows."));
        });
        changed
    }

    fn arrange_panel(&mut self, ui: &mut egui::Ui) {
        let n = self.selection.len();
        let mut job = None;
        let mut lifted = false;
        theme::props(ui, "arrange", |ui| {
            theme::prop(ui, t!("Align"), |ui| {
                for a in Axis::ALL {
                    let b = ui.add_enabled(n >= 2, egui::Button::new(format!("{a:?}")));
                    if b.on_hover_text(t!("Aligns with the primary object (the last one clicked)")).clicked() {
                        job = Some(arrange::align(self.scene(), &self.ordered_selection(), a));
                        lifted = a == Axis::Y;
                    }
                }
            });
            theme::prop(ui, t!("Distribute"), |ui| {
                for a in Axis::ALL {
                    let b = ui.add_enabled(n >= 3, egui::Button::new(format!("{a:?}")));
                    if b.on_hover_text(t!("Spreads at equal distances between the two ends")).clicked() {
                        job = Some(arrange::distribute(self.scene(), &self.selection, a));
                        lifted = a == Axis::Y;
                    }
                }
            });
            theme::prop(ui, t!("Array"), |ui| {
                ui.add(egui::DragValue::new(&mut self.array_count).range(2..=200).suffix(t!(" copies")));
                ui.checkbox(&mut self.array_circular, t!("Circular"));
            });
            let (mut v, label) = if self.array_circular { (self.array_center, t!("Centre")) } else { (self.array_offset, t!("Step")) };
            theme::prop(ui, label, |ui| {
                for k in 0..3 {
                    self.len_edit(ui, &mut v[k]);
                }
            });
            if self.array_circular {
                self.array_center = v;
            } else {
                self.array_offset = v;
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(n >= 1, egui::Button::new(t!("Create array"))).clicked() {
                let (offset, rot) =
                    if self.array_circular { (Vec3::ZERO, 360.0 / self.array_count as f32) } else { (self.array_offset, 0.0) };
                job = Some(arrange::array(self.scene(), &self.selection, self.array_count, offset, rot, self.array_center));
                lifted = offset.y != 0.0;
            }
            if self.array_circular && ui.small_button(t!("Centre = orbit point")).clicked() {
                self.array_center = self.orbit.target;
            }
        });
        if n < 2 {
            theme::hint(ui, t!("Select 2 or more objects to align, 3 or more to distribute."));
        }
        if let Some(job) = job {
            match job {
                Ok(mut commands) => {
                    if lifted {
                        // Placed at a height on purpose: no longer on the ground.
                        let mut free = Vec::new();
                        for c in &mut commands {
                            match c {
                                Command::Insert { object, .. } => object.feet = None,
                                Command::SetTransform { id, .. } => free.push(Command::SetFeet { id: *id, feet: None }),
                                _ => {}
                            }
                        }
                        commands.extend(free);
                    }
                    if let Some(o) = self.exec_step("arrange", Command::Batch { commands })
                        && !o.affected.is_empty()
                    {
                        // Each on its own ground, not as one rig.
                        let resting: Vec<ObjectId> = o.affected.iter().copied().filter(|&id| self.rests(id)).collect();
                        if !resting.is_empty() {
                            self.rest(&resting, false, "arrange");
                        }
                        self.selection = o.affected;
                    }
                }
                Err(e) => self.status = tf!("Error: {e}", e = e),
            }
        }
    }

    /// Selection with the primary first (align uses the first id as reference).
    fn ordered_selection(&self) -> Vec<ObjectId> {
        let mut v = self.selection.clone();
        v.rotate_right(1);
        v
    }

    fn focus_selection(&mut self) {
        let sc = self.scene();
        if let &[id] = self.selection.as_slice()
            && matches!(sc.get(id), Some(SceneObject { kind: ObjectKind::Splat { .. }, .. }))
        {
            // A venue is seen from inside: stand back as far as its walls allow.
            let floor = sc.world_transform(id).unwrap_or_default().position;
            let reach = |from: Vec3, d: Vec3| splat::pick(sc, from, d, true).map(|(_, t)| t);
            let target = floor + Vec3::Y * reach(floor + Vec3::Y * 0.3, Vec3::Y).map_or(1.5, |h| (h * 0.4).clamp(0.3, 3.0));
            let (yaw, d) = (0..8)
                .map(|k| k as f32 * std::f32::consts::FRAC_PI_4)
                .map(|yaw| (yaw, reach(target, Vec3::new(yaw.sin(), 0.18, yaw.cos()).normalize()).unwrap_or(10.0)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .expect("eight directions");
            self.orbit = Orbit { target, yaw, distance: (d * 0.8).clamp(0.5, 30.0), ..Default::default() };
            self.look_through = None;
            return;
        }
        let worlds = sc.world_transforms();
        let ps: Vec<Vec3> =
            self.selection.iter().filter_map(|&id| sc.get(id).map(|o| worlds.get(&id).copied().unwrap_or(o.transform).position)).collect();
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
        if clicked(ui, has, t!("Duplicate   Ctrl+D")) {
            self.duplicate_selected();
        }
        if clicked(ui, has, t!("Delete   Del")) {
            self.delete_selected();
        }
        if clicked(ui, has, t!("Frame   F")) {
            self.focus_selection();
        }
        ui.separator();
        if clicked(ui, has, t!("Rest on the ground   G")) {
            self.rest_selected(false);
        }
        if clicked(ui, self.selection.len() > 1, t!("Rest together, at the same height")) {
            self.rest_selected(true);
        }
        ui.separator();
        if clicked(ui, has, t!("Hide")) {
            let commands = std::mem::take(&mut self.selection).into_iter().map(|id| Command::SetVisible { id, visible: false }).collect();
            self.exec(Command::Batch { commands });
        }
        let locked = self.primary().and_then(|id| self.scene().get(id)).is_some_and(|o| o.locked);
        if clicked(ui, has, if locked { t!("Unlock") } else { t!("Lock") }) {
            let commands = self.selection.iter().map(|&id| Command::SetLocked { id, locked: !locked }).collect();
            self.exec(Command::Batch { commands });
        }
        if clicked(ui, has, t!("Select all of the same type")) {
            let kind = self.primary().and_then(|id| self.scene().get(id)).map(|o| o.kind.label());
            self.selection = self.scene().objects.iter().filter(|o| Some(o.kind.label()) == kind && o.visible).map(|o| o.id).collect();
        }
        ui.separator();
        if clicked(ui, true, t!("Select all   Ctrl+A")) {
            self.select_all();
        }
        if clicked(ui, true, t!("Show hidden")) {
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
            .filter_map(|&id| self.scene().get(id)?.fixture().map(|fx| (id, fx.state.clone())))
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

    fn nodes_section(&mut self, ui: &mut egui::Ui) {
        let can_poll = matches!(self.input.artnet, Some(Ok(_)));
        if ui
            .add_enabled(can_poll, egui::Button::new(t!("Find nodes")))
            .on_hover_text(t!("Sends an ArtPoll: Art-Net nodes reply with who they are"))
            .clicked()
            && let Some(Ok(rx)) = &self.input.artnet
            && let Err(e) = rx.poll()
        {
            self.status = tf!("Error: could not send the ArtPoll: {e}", e = e);
        }
        let nodes = self.input.snapshot().nodes;
        if nodes.is_empty() {
            theme::hint(ui, t!("No nodes yet. Nodes answer within seconds; DMX-GNOME, at most every 2 s."));
        }
        for (ip, (node, seen)) in &nodes {
            let r = &node.reply;
            ui.horizontal(|ui| {
                let name = if r.short_name.is_empty() { ip.to_string() } else { r.short_name.clone() };
                // Dimmed once it stops answering polls; a label here would widen the panel.
                let stale = seen.elapsed() > Duration::from_secs(30);
                let color = if stale { theme::FAINT } else { theme::TEXT };
                let hover = format!("{}\n{}{}", r.long_name, r.node_report, if stale { t!("\nNo answer for more than 30 s") } else { "" });
                ui.label(RichText::new(name).color(color)).on_hover_text(hover);
                ui.label(RichText::new(ip.to_string()).monospace().color(theme::MUTED));
                if node.is_dmxgnome {
                    theme::badge(ui, "DMX-GNOME", ACCENT);
                }
            });
            if node.is_dmxgnome {
                self.dmxgnome_rows(ui, *ip);
            }
        }
        let busy = self.mdns_busy.load(std::sync::atomic::Ordering::Relaxed);
        if ui
            .add_enabled(!busy, egui::Button::new(if busy { t!("Searching over mDNS…") } else { t!("Find DMX-GNOME over mDNS") }))
            .on_hover_text(t!("Looks for the _dmxgnome._tcp service on the local network for 3 s (mDNS query only)"))
            .clicked()
        {
            let (store, flag, ctx) = (self.mdns_nodes.clone(), self.mdns_busy.clone(), ui.ctx().clone());
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut m) = store.lock() {
                *m = None;
            }
            std::thread::spawn(move || {
                let r = gnom3d_artnet::mdns::browse(Duration::from_secs(3));
                if let Ok(mut m) = store.lock() {
                    *m = Some(r);
                }
                flag.store(false, std::sync::atomic::Ordering::Relaxed);
                ctx.request_repaint();
            });
        }
        let found = self.mdns_nodes.lock().ok().and_then(|m| m.clone());
        match found {
            Some(Ok(list)) if list.is_empty() => theme::hint(ui, t!("mDNS: no DMX-GNOME on this network.")),
            Some(Ok(list)) => {
                for n in list.iter().filter(|n| !nodes.contains_key(&n.ip)) {
                    ui.horizontal(|ui| {
                        ui.label(&n.name).on_hover_text(&n.host);
                        ui.label(RichText::new(n.ip.to_string()).monospace().color(theme::MUTED));
                        theme::badge(ui, "mDNS", ACCENT);
                        if !n.version.is_empty() {
                            ui.label(RichText::new(&n.version).color(theme::MUTED));
                        }
                    });
                    self.dmxgnome_rows(ui, n.ip);
                }
            }
            Some(Err(e)) => theme::warn(ui, &e),
            None => {}
        }
        theme::hint(
            ui,
            t!(
                "To see a cabled console here: on the node's web page, DMX input mode with Art-Net sent to this computer. GNOM3D only reads the node; it never changes its settings."
            ),
        );
    }

    /// Read-only controls of a DMX-GNOME node: read its status, open its web page.
    fn dmxgnome_rows(&mut self, ui: &mut egui::Ui, ip: Ipv4Addr) {
        ui.horizontal(|ui| {
            if ui.button(t!("Read status")).on_hover_text(t!("GET /api/status: read only")).clicked() {
                let store = self.node_status.clone();
                std::thread::spawn(move || {
                    let r = discovery::fetch_status(ip, Duration::from_secs(2));
                    if let Ok(mut m) = store.lock() {
                        m.insert(ip, r);
                    }
                });
            }
            if ui.button(t!("Open its web page")).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(format!("http://{ip}/")));
            }
        });
        let status = self.node_status.lock().ok().and_then(|m| m.get(&ip).cloned());
        match status {
            Some(Ok(st)) => {
                let mode = match st.port_mode() {
                    Some(discovery::PortMode::DmxOut) => t!("DMX output"),
                    Some(discovery::PortMode::DmxIn) => t!("DMX input"),
                    Some(discovery::PortMode::Pixels) => t!("pixels"),
                    None => "—",
                };
                let merge = match st.merge() {
                    Some(Merge::Ltp) => "LTP",
                    Some(Merge::Htp) => "HTP",
                    None => "—",
                };
                let mut line = tf!(
                    "{mode} · universe {universe} · merge {merge} · {n} sources",
                    mode = mode,
                    universe = st.port_universe().map_or("—".into(), |u| u.to_string()),
                    merge = merge,
                    n = st.sources().len()
                );
                if st.port_mode() == Some(discovery::PortMode::DmxIn)
                    && let Some(t) = st.raw()["port"]["inTarget"].as_str()
                {
                    line.push_str(&tf!(" · sends Art-Net to {target}", target = t));
                }
                if st.holding() == Some(true) {
                    line.push_str(t!(" · holds the last look"));
                }
                theme::hint(ui, &format!("{} {}: {line}", st.name().unwrap_or(t!("Node")), st.firmware_version().unwrap_or("")));
            }
            Some(Err(e)) => theme::warn(ui, &tf!("No answer to /api/status: {e}", e = e)),
            None => {}
        }
    }

    fn recording_section(&mut self, ui: &mut egui::Ui) {
        if let Some(pb) = &mut self.playback {
            ui.label(RichText::new(&pb.name).color(theme::TEXT));
            ui.horizontal(|ui| {
                let label = if pb.playing { t!("Pause") } else { t!("Play") };
                if ui.button(label).clicked() {
                    if !pb.playing && pb.player.position_ms >= pb.player.duration_ms {
                        pb.player.seek(0);
                    }
                    pb.playing = !pb.playing;
                }
                ui.label(RichText::new(format!("{} / {}", clock(pb.player.position_ms), clock(pb.player.duration_ms))).monospace());
            });
            let mut pos = pb.player.position_ms;
            let slider = egui::Slider::new(&mut pos, 0..=pb.player.duration_ms.max(1)).show_value(false);
            if ui.add(slider).changed() {
                pb.player.seek(pos);
            }
            if ui.button(t!("Close the recording")).clicked() {
                self.playback = None;
            }
            theme::hint(ui, t!("While a recording is open, the scene follows it and not the network."));
            return;
        }
        ui.horizontal(|ui| {
            match &self.recorder {
                None => {
                    if ui.button(t!("Record")).on_hover_text(t!("Records what arrives over Art-Net and sACN")).clicked() {
                        self.recorder = Some(Recorder::default());
                    }
                }
                Some(_) => {
                    if ui.button(t!("Stop and save…")).clicked() {
                        self.save_recording();
                    }
                }
            }
            if ui.add_enabled(self.recorder.is_none(), egui::Button::new(t!("Open recording…"))).clicked() {
                self.open_recording();
            }
        });
        match &self.recorder {
            Some(r) => theme::hint(ui, &tf!("Recording {time} · {n} changes", time = clock(r.elapsed_ms()), n = r.frames())),
            None => theme::hint(ui, t!("Record a session with the console and go over it later without it.")),
        }
    }

    fn save_recording(&mut self) {
        let Some(r) = self.recorder.take() else { return };
        let frames = r.frames();
        let Some(p) =
            rfd::FileDialog::new().add_filter(t!("DMX recording"), &[recording::EXTENSION]).set_file_name(t!("session.g3drec")).save_file()
        else {
            self.status = tf!("Warning: recording discarded ({frames} changes)", frames = frames);
            return;
        };
        self.status = match std::fs::write(&p, r.finish()) {
            Ok(()) => tf!("Recording saved in {path}", path = p.display()),
            Err(e) => tf!("Error: could not save the recording: {e}", e = e),
        };
    }

    fn open_recording(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter(t!("DMX recording"), &[recording::EXTENSION]).pick_file() else { return };
        match std::fs::read(&p).map_err(|e| e.to_string()).and_then(Player::load) {
            Ok(player) => {
                let name = p.file_name().map_or(t!("recording").into(), |n| n.to_string_lossy().into_owned());
                self.playback = Some(Playback { player, playing: true, name });
            }
            Err(e) => self.status = tf!("Error: could not open the recording: {e}", e = e),
        }
    }

    fn audio_section(&mut self, ui: &mut egui::Ui) {
        let Some(a) = &mut self.audio else {
            if ui.button(t!("Load WAV track…")).on_hover_text(t!("Plays through the default audio output")).clicked() {
                self.open_audio();
            }
            theme::hint(ui, t!("A WAV track that plays along with a DMX recording or follows the console's timecode."));
            return;
        };
        ui.label(RichText::new(&a.name).color(theme::TEXT)).on_hover_text(tf!("Output: {device}", device = a.out.device_name));
        ui.label(
            RichText::new(format!("{} / {}", clock((a.out.position_s() * 1000.0) as u32), clock((a.duration_s * 1000.0) as u32)))
                .monospace(),
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut a.follow_timecode, false, t!("Follows the recording"));
            ui.radio_value(&mut a.follow_timecode, true, t!("Follows the timecode"));
        });
        if a.follow_timecode {
            ui.horizontal(|ui| {
                ui.label(t!("Starts at"));
                ui.add(egui::DragValue::new(&mut a.tc_start).range(0.0..=86_400.0).speed(0.1).suffix(" s"))
                    .on_hover_text(t!("Timecode seconds at which the track starts (01:00:00:00 = 3600 s)"));
                if let Some((tc, _, _)) = self.input.snapshot().timecode
                    && ui.button(t!("Here")).on_hover_text(t!("Takes the timecode arriving right now")).clicked()
                {
                    a.tc_start = gnom3d_artnet::audio::timecode_seconds(tc);
                }
            });
            theme::hint(ui, t!("Plays while timecode arrives (up to 0.5 s without it) and jumps if the console jumps."));
        } else {
            theme::hint(ui, t!("Plays while the open DMX recording plays; the recording follows the audio."));
        }
        if ui.button(t!("Remove the track")).clicked() {
            self.audio = None;
        }
    }

    fn open_audio(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("Audio WAV", &["wav"]).pick_file() else { return };
        let loaded = std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| gnom3d_artnet::audio::parse_wav(&b));
        let opened = loaded.and_then(|track| Ok((track.duration_s(), gnom3d_artnet::audio::AudioOut::open()?, track)));
        match opened {
            Ok((duration_s, out, track)) => {
                out.set_track(Some(Arc::new(track)));
                let name = p.file_name().map_or("audio".into(), |n| n.to_string_lossy().into_owned());
                self.audio = Some(ShowAudio { out, duration_s, name, follow_timecode: false, tc_start: 0.0 });
            }
            Err(e) => self.status = tf!("Error: could not load the audio: {e}", e = e),
        }
    }

    fn timecode_section(&mut self, ui: &mut egui::Ui) {
        let mut source = self.input.timecode.source;
        let options = [
            (TimeCodeSource::ArtNet, "Art-Net", t!("ArtTimeCode on UDP port 6454")),
            (TimeCodeSource::Midi, "MIDI", t!("MIDI Time Code (MTC) from a MIDI port")),
            (TimeCodeSource::Ltc, "LTC", t!("SMPTE audio timecode (LTC)")),
            (TimeCodeSource::None, t!("None"), t!("No timecode reception")),
        ];
        if theme::segmented(ui, &mut source, &options) {
            let state = self.input.state.clone();
            self.input.timecode.set_source(source, &state);
        }

        let state = self.input.state.clone();
        match source {
            TimeCodeSource::ArtNet => {
                if !matches!(self.input.artnet, Some(Ok(_))) {
                    theme::hint(ui, t!("Turn on Art-Net in Inputs to receive ArtTimeCode on UDP 6454."));
                }
            }
            TimeCodeSource::Midi => {
                let mut pick: Option<Option<String>> = None;
                let refresh = match self.input.timecode.midi_ports.clone() {
                    Some(Ok(ports)) if ports.is_empty() => {
                        theme::warn(ui, t!("No MIDI input port found."));
                        let r = ui.button(t!("Refresh ports")).clicked();
                        theme::hint(ui, t!("Connect an interface or virtual MIDI port and press “Refresh ports”."));
                        r
                    }
                    Some(Ok(ports)) => {
                        let cur = self.input.timecode.midi_selected.clone();
                        let selected = cur.as_deref().unwrap_or(t!("Not selected"));
                        theme::props(ui, "tc-midi", |ui| {
                            theme::prop(ui, t!("Port"), |ui| {
                                let mut next = cur.clone();
                                let cb = egui::ComboBox::from_id_salt("tc-midi-port")
                                    .width(190.0)
                                    .truncate()
                                    .selected_text(selected)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut next, None, t!("Not selected"));
                                        for p in &ports {
                                            ui.selectable_value(&mut next, Some(p.clone()), p);
                                        }
                                    });
                                if let Some(full) = &cur {
                                    cb.response.on_hover_text(full);
                                }
                                if next != cur {
                                    pick = Some(next);
                                }
                            });
                        });
                        ui.small_button(t!("Refresh ports")).clicked()
                    }
                    Some(Err(e)) => {
                        theme::warn(ui, &e);
                        ui.button(t!("Retry")).clicked()
                    }
                    None => true,
                };
                if refresh {
                    self.input.timecode.refresh_midi_ports();
                }
                if let Some(port) = pick {
                    self.input.timecode.select_midi_port(port, &state);
                }
                if let Some(Err(e)) = &self.input.timecode.midi {
                    theme::warn(ui, e);
                }
            }
            TimeCodeSource::Ltc => {
                let mut pick: Option<Option<String>> = None;
                let refresh = match self.input.timecode.audio_devices.clone() {
                    Some(Ok(devices)) if devices.is_empty() => {
                        theme::warn(ui, t!("No audio input found."));
                        let r = ui.button(t!("Refresh inputs")).clicked();
                        theme::hint(ui, t!("Check the connections and the system's microphone permissions."));
                        r
                    }
                    Some(Ok(devices)) => {
                        let cur = self.input.timecode.audio_selected.clone();
                        let selected = cur.as_deref().unwrap_or(t!("Not selected"));
                        theme::props(ui, "tc-ltc", |ui| {
                            theme::prop(ui, "Audio", |ui| {
                                let mut next = cur.clone();
                                let cb = egui::ComboBox::from_id_salt("tc-ltc-device")
                                    .width(190.0)
                                    .truncate()
                                    .selected_text(selected)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut next, None, t!("Not selected"));
                                        for d in &devices {
                                            ui.selectable_value(&mut next, Some(d.clone()), d);
                                        }
                                    });
                                if let Some(full) = &cur {
                                    cb.response.on_hover_text(full);
                                }
                                if next != cur {
                                    pick = Some(next);
                                }
                            });
                        });
                        ui.small_button(t!("Refresh inputs")).clicked()
                    }
                    Some(Err(e)) => {
                        theme::warn(ui, &e);
                        ui.button(t!("Retry")).clicked()
                    }
                    None => true,
                };
                if refresh {
                    self.input.timecode.refresh_audio_devices();
                }
                if let Some(dev) = pick {
                    self.input.timecode.select_audio_device(dev, &state);
                }
                match &self.input.timecode.ltc {
                    Some(Err(e)) => theme::warn(ui, e),
                    Some(Ok(rx)) => {
                        if let Some(e) = rx.error() {
                            theme::warn(ui, &e);
                        } else {
                            theme::hint(ui, &tf!("Listening at {rate} Hz ({n} ch).", rate = rx.sample_rate, n = rx.channels));
                        }
                    }
                    None => {}
                }
            }
            TimeCodeSource::None => {}
        }

        let snap = self.input.snapshot();
        theme::props(ui, "tc-value", |ui| {
            theme::prop(ui, t!("Value"), |ui| {
                if let Some((tc, _, _)) = snap.timecode.filter(|(_, _, at)| at.elapsed() < Duration::from_secs(2)) {
                    ui.label(RichText::new(tc.to_string()).monospace().color(theme::TEXT));
                    ui.label(RichText::new(format!("· {}", tc.rate())).small().color(theme::MUTED));
                } else {
                    let msg = match source {
                        TimeCodeSource::None => t!("Off"),
                        TimeCodeSource::Midi if self.input.timecode.midi_selected.is_none() => t!("Pick a port"),
                        TimeCodeSource::Ltc if self.input.timecode.audio_selected.is_none() => t!("Pick an input"),
                        _ => t!("No signal"),
                    };
                    ui.label(RichText::new(msg).color(theme::FAINT));
                }
            });
        });
        theme::hint(ui, t!("For information only: shown in the status bar and not saved in .g3drec."));
    }

    fn live_panel(&mut self, ui: &mut egui::Ui) {
        theme::title(ui, t!("Live"), Some(t!("GNOM3D draws what your console sends over the network. It only listens: it never sends.")));
        theme::section(ui, t!("Inputs"), true, |ui| {
            theme::props(ui, "inputs", |ui| {
                for p in [Protocol::ArtNet, Protocol::Sacn] {
                    theme::prop(ui, p.name(), |ui| {
                        let mut on = self.input.slot(p).is_some();
                        if theme::toggle(ui, &mut on, &format!("UDP {}", p.port())).clicked() {
                            self.input.set(p, on);
                        }
                    });
                }
            });
            for p in [Protocol::ArtNet, Protocol::Sacn] {
                if let Some(Err(e)) = self.input.slot(p) {
                    theme::warn(ui, e);
                }
            }
            theme::hint(
                ui,
                t!(
                    "sACN: multicast of the universes the rig uses, or unicast to this computer. If both arrive, the highest priority wins (Art-Net counts as 100)."
                ),
            );
        });
        theme::section(ui, "Timecode", true, |ui| self.timecode_section(ui));
        theme::section(ui, t!("Recording"), true, |ui| self.recording_section(ui));
        theme::section(ui, t!("Show audio"), false, |ui| self.audio_section(ui));
        theme::section(ui, t!("Nodes"), false, |ui| self.nodes_section(ui));
        theme::section(ui, t!("Merge"), true, |ui| {
            let mut merge = self.input.state.lock().map(|s| s.merge).unwrap_or_default();
            let options =
                [(Merge::Htp, "HTP", t!("The highest value of each channel")), (Merge::Ltp, "LTP", t!("The last value that changed"))];
            if theme::segmented(ui, &mut merge, &options)
                && let Ok(mut s) = self.input.state.lock()
            {
                s.merge = merge;
            }
            theme::hint(
                ui,
                t!(
                    "With several sources in a universe: HTP keeps the highest value of each channel; LTP the last one that changed. The highest priority always wins."
                ),
            );
            let holding = {
                let s = self.input.snapshot();
                !s.is_live() && !s.universes.is_empty()
            };
            if holding {
                theme::warn(ui, t!("No signal: the last look is held."));
            }
            if ui.add_enabled(holding, egui::Button::new(t!("Release the last look"))).clicked()
                && let Ok(mut s) = self.input.state.lock()
            {
                s.clear();
            }
        });
        let snap = self.input.snapshot();
        let rig = dmx::scene_universes(self.scene());
        let universes: std::collections::BTreeSet<u16> = rig.iter().copied().chain(snap.universe_ids()).collect();
        theme::section(ui, t!("Universes"), true, |ui| {
            if universes.is_empty() {
                theme::empty(ui, t!("Nothing patched"), t!("Patch the fixtures (Patch workspace) and send DMX to those universes."));
                return;
            }
            egui::Grid::new("live-universes").striped(true).num_columns(4).spacing([12.0, 4.0]).show(ui, |ui| {
                for h in [t!("UNIV."), t!("SOURCE"), t!("PRIO."), t!("STATE")] {
                    ui.label(RichText::new(h).size(11.0).strong().color(theme::MUTED));
                }
                ui.end_row();
                for u in universes {
                    ui.label(RichText::new(u.to_string()).monospace());
                    let sources = snap.sources(u);
                    match sources.first() {
                        Some(&src) => {
                            let who = if src.name.is_empty() { src.from.ip().to_string() } else { src.name.clone() };
                            let mixing = sources.iter().filter(|s| s.is_live() && s.priority == src.priority).count();
                            let origin = match mixing {
                                0 | 1 => format!("{} · {who}", src.protocol.name()),
                                n => tf!("{n} sources · {merge}", n = n, merge = if snap.merge == Merge::Htp { "HTP" } else { "LTP" }),
                            };
                            let detail: Vec<String> = sources
                                .iter()
                                .map(|s| {
                                    tf!(
                                        "{protocol} {from} · prio {priority} · {n} packets",
                                        protocol = s.protocol.name(),
                                        from = s.from,
                                        priority = s.priority,
                                        n = s.packets
                                    )
                                })
                                .collect();
                            ui.label(origin).on_hover_text(detail.join("\n"));
                            ui.label(RichText::new(src.priority.to_string()).monospace().color(theme::MUTED));
                            if src.is_live() {
                                ui.label(RichText::new(t!("live")).color(theme::SUCCESS));
                            } else {
                                ui.label(RichText::new(t!("stopped · holding")).color(WARN));
                            }
                        }
                        None => {
                            ui.label(RichText::new("—").color(theme::FAINT));
                            ui.label("");
                            ui.label(RichText::new(t!("no data")).color(WARN));
                        }
                    }
                    if !rig.contains(&u) {
                        ui.label(RichText::new(t!("no fixtures")).color(theme::FAINT));
                    }
                    ui.end_row();
                }
            });
            if snap.universes.is_empty() {
                theme::hint(ui, t!("To test without a console: gnom3d-cli artnet-test show.g3d (add --sacn for sACN)."));
            }
        });
    }

    fn fixture_inspector(&mut self, ui: &mut egui::Ui, id: ObjectId, f: &Fixture) {
        let Some(t) = fixtures::find(&f.type_id) else {
            theme::warn(ui, &tf!("Unknown fixture type: {id}", id = f.type_id));
            return;
        };
        let mut apply_ies = false;
        theme::section(ui, t!("Fixture"), true, |ui| {
            theme::props(ui, "fixture-type", |ui| {
                theme::prop(ui, t!("Model"), |ui| ui.add(egui::Label::new(RichText::new(&t.model).color(theme::TEXT)).wrap()));
                theme::prop(ui, t!("Type"), |ui| ui.label(library::category(t.category)));
                theme::prop(ui, t!("Output"), |ui| ui.label(format!("{:.0} W · {:.0} lm", t.power_w, t.luminous_flux_lm)));
                if t.is_pixel() {
                    theme::prop(ui, t!("Cells"), |ui| ui.label(tf!("{n} cells", n = t.cell_count())));
                }
                theme::prop(ui, t!("Data"), |ui| {
                    ui.label(RichText::new(library::source_short(t.data_source)).color(theme::MUTED))
                        .on_hover_text(library::source(t.data_source))
                });
                theme::prop(ui, t!("Beam"), |ui| match t.beam_profile {
                    Some(_) => ui.label(t!("measured (IES/LDT)")).on_hover_text(&t.notes),
                    None => ui
                        .label(RichText::new(t!("analytic")).color(theme::MUTED))
                        .on_hover_text(t!("Generic Gaussian curve; apply the manufacturer's IES or LDT for the real beam")),
                });
            });
            apply_ies = ui.button(t!("Apply IES/LDT photometry…")).on_hover_text(t!("To the selected fixtures")).clicked();
        });
        if apply_ies {
            self.apply_photometry_dialog();
        }
        let mut s = f.state.clone();
        let mut changed = false;
        let n = self.fixture_targets().0.len();
        theme::section(ui, t!("Light"), true, |ui| {
            theme::props(ui, "fixture-light", |ui| {
                theme::prop(ui, t!("Intensity"), |ui| changed |= ui.add(theme::percent(&mut s.dimmer)).changed());
                if t.has_zoom() {
                    theme::prop(ui, "Zoom", |ui| {
                        changed |= ui.add(egui::Slider::new(&mut s.zoom_deg, t.beam_angle_deg.0..=t.beam_angle_deg.1).suffix("°")).changed()
                    });
                }
                if t.is_moving() {
                    theme::prop(ui, "Pan", |ui| {
                        changed |=
                            ui.add(egui::Slider::new(&mut s.pan_deg, -t.pan_range_deg / 2.0..=t.pan_range_deg / 2.0).suffix("°")).changed()
                    });
                    theme::prop(ui, "Tilt", |ui| {
                        changed |= ui
                            .add(egui::Slider::new(&mut s.tilt_deg, -t.tilt_range_deg / 2.0..=t.tilt_range_deg / 2.0).suffix("°"))
                            .changed()
                    });
                }
                if !matches!(t.color, fixtures::ColorSystem::FixedCct { .. }) {
                    theme::prop(ui, t!("Color"), |ui| {
                        changed |= ui.color_edit_button_rgb(&mut s.color).on_hover_text(t!("Free color")).changed()
                    });
                }
                theme::prop(ui, t!("Shutter"), |ui| changed |= ui.checkbox(&mut s.shutter_open, t!("Open")).changed());
                if t.supports(&Attribute::Shutter) {
                    theme::prop(ui, t!("Strobe"), |ui| {
                        changed |= ui
                            .add(egui::Slider::new(&mut s.strobe_hz, 0.0..=fixtures::MAX_STROBE_HZ).suffix(" Hz"))
                            .on_hover_text(t!("0 = steady light"))
                            .changed()
                    });
                }
            });
            if !matches!(t.color, fixtures::ColorSystem::FixedCct { .. }) {
                // Own row below the grid so the chips wrap with the panel instead of widening it.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (name, value, chip) in theme::LIGHT_PRESETS {
                        if theme::swatch(ui, chip, name).clicked() {
                            s.color = value;
                            changed = true;
                        }
                    }
                });
            }
            if !f.state.cell_colors.is_empty() {
                theme::hint(
                    ui,
                    &tf!("Pixel mode: {n} cells with their own color. Picking a color here evens them out.", n = f.state.cell_colors.len()),
                );
            }
            if n > 1 {
                theme::hint(ui, &tf!("Changes apply to the {n} selected fixtures (only the value you touch).", n = n));
            }
        });
        let optics = [Attribute::Iris, Attribute::Frost, Attribute::Gobo, Attribute::Prism];
        if optics.iter().any(|a| t.supports(a)) {
            theme::section(ui, t!("Optics"), true, |ui| {
                let here = t.mode(f.mode).is_some_and(|m| optics.iter().any(|a| m.channels.iter().any(|c| c.attribute == *a)));
                theme::props(ui, "fixture-optics", |ui| {
                    if t.supports(&Attribute::Iris) {
                        theme::prop(ui, t!("Iris (closing)"), |ui| changed |= ui.add(theme::percent(&mut s.iris)).changed());
                    }
                    if t.supports(&Attribute::Frost) {
                        theme::prop(ui, "Frost", |ui| changed |= ui.add(theme::percent(&mut s.frost)).changed());
                    }
                    if t.supports(&Attribute::Gobo) {
                        theme::prop(ui, "Gobo", |ui| {
                            // Image gobos from the fixture's GDTF replace the generic ones with the same number.
                            let name = |i: u8| match i {
                                0 => t!("Open").to_string(),
                                i if (i as usize) <= t.gobo_images.len() => tf!("Gobo {i} (image)", i = i),
                                i => library::gobos().get(i as usize).unwrap_or(&"?").to_string(),
                            };
                            egui::ComboBox::from_id_salt("gobo").selected_text(name(s.gobo)).show_ui(ui, |ui| {
                                for i in 0..=t.max_gobo() {
                                    changed |= ui.selectable_value(&mut s.gobo, i, name(i)).changed();
                                }
                            })
                        });
                        theme::prop(ui, t!("Gobo rotation"), |ui| {
                            let m = fixtures::MAX_GOBO_RPM;
                            changed |= ui
                                .add(egui::Slider::new(&mut s.gobo_rpm, -m..=m).suffix(" rpm"))
                                .on_hover_text(t!("0 = still; negative = counter-clockwise"))
                                .changed()
                        });
                    }
                    if t.supports(&Attribute::Prism) {
                        theme::prop(ui, t!("Prism"), |ui| changed |= ui.checkbox(&mut s.prism, t!("3 facets")).changed());
                        theme::prop(ui, t!("Prism rotation"), |ui| {
                            ui.add_enabled_ui(s.prism, |ui| {
                                changed |=
                                    ui.add(egui::Slider::new(&mut s.prism_rpm, 0.0..=fixtures::MAX_PRISM_RPM).suffix(" rpm")).changed();
                            });
                        });
                    }
                });
                if !here {
                    theme::hint(
                        ui,
                        t!("The current DMX mode does not control the optics: pick an “Extended” mode so the console can move them."),
                    );
                }
            });
        }
        if changed {
            // Only the edited fields are copied, so other fixtures keep their own pan, colour, etc.
            let old = f.state.clone();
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
                    x.cell_colors.clear();
                }
                if s.zoom_deg != old.zoom_deg {
                    x.zoom_deg = s.zoom_deg;
                }
                if s.shutter_open != old.shutter_open {
                    x.shutter_open = s.shutter_open;
                }
                if s.strobe_hz != old.strobe_hz {
                    x.strobe_hz = s.strobe_hz;
                }
                if s.iris != old.iris {
                    x.iris = s.iris;
                }
                if s.frost != old.frost {
                    x.frost = s.frost;
                }
                if s.gobo != old.gobo {
                    x.gobo = s.gobo;
                }
                if s.gobo_rpm != old.gobo_rpm {
                    x.gobo_rpm = s.gobo_rpm;
                }
                if s.prism != old.prism {
                    x.prism = s.prism;
                }
                if s.prism_rpm != old.prism_rpm {
                    x.prism_rpm = s.prism_rpm;
                }
            });
        }
        theme::section(ui, "DMX", true, |ui| {
            let mut p = f.patch.unwrap_or(DmxAddress { universe: 1, address: 1 });
            let mut patched = f.patch.is_some();
            let mut pc = false;
            theme::props(ui, "fixture-dmx", |ui| {
                let label = |m: &fixtures::DmxMode| tf!("{mode} · {n} channels", mode = m.name, n = m.footprint());
                theme::prop(ui, t!("Mode"), |ui| {
                    let mut mode = f.mode;
                    let r = egui::ComboBox::from_id_salt("dmx-mode").selected_text(t.mode(f.mode).map(label).unwrap_or_default()).show_ui(
                        ui,
                        |ui| {
                            for (i, m) in t.modes.iter().enumerate() {
                                ui.selectable_value(&mut mode, i, label(m));
                            }
                        },
                    );
                    if let Some(m) = t.mode(f.mode) {
                        r.response.on_hover_text(mode_channels_summary(m));
                    }
                    if mode != f.mode {
                        self.exec(Command::SetKind { id, kind: ObjectKind::Fixture(Fixture { mode, ..f.clone() }) });
                    }
                });
                theme::prop(ui, t!("Address"), |ui| {
                    pc |= ui.checkbox(&mut patched, "").on_hover_text(t!("Patched")).changed();
                    ui.add_enabled_ui(patched, |ui| {
                        pc |= ui.add(egui::DragValue::new(&mut p.universe).range(1..=63999).prefix("U ")).changed();
                        pc |= ui.add(egui::DragValue::new(&mut p.address).range(1..=512).prefix("@ ")).changed();
                    });
                });
            });
            if pc {
                self.exec_gesture(format!("patch{id}"), Command::SetPatch { id, patch: patched.then_some(p) });
            }
            // Illuminance where the beam axis meets the floor: a quick sanity check of the photometry.
            if let Some(beam) = self.scene().get(id).and_then(|o| geometry::fixture_beam(self.scene(), o))
                && beam.direction.y < -0.05
            {
                let hit = beam.origin + beam.direction * (-beam.origin.y / beam.direction.y);
                let lux = gnom3d_core::photometry::illuminance(&gnom3d_core::photometry::emitters(self.scene()), hit, Vec3::Y);
                theme::hint(
                    ui,
                    &tf!(
                        "On the ground under the beam ({x}, {z}): {lux} lx in total (direct, estimated)",
                        x = format!("{:.1}", hit.x),
                        z = format!("{:.1}", hit.z),
                        lux = format!("{lux:.0}")
                    ),
                );
            }
        });
    }

    fn atmosphere_section(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, t!("Atmosphere"), true, |ui| {
            let mut a = self.scene().atmosphere;
            let mut changed = false;
            theme::props(ui, "atmosphere", |ui| {
                theme::prop(ui, t!("Haze"), |ui| {
                    changed |= ui
                        .add(egui::Slider::new(&mut a.density, 0.0..=0.2).suffix(" /m").clamping(egui::SliderClamping::Edits))
                        .on_hover_text(t!("Scattering coefficient of the medium. 0.03 /m is a light theatre haze."))
                        .changed()
                });
                theme::prop(ui, t!("Front brightness"), |ui| {
                    changed |= ui
                        .add(egui::Slider::new(&mut a.anisotropy, -0.9..=0.95))
                        .on_hover_text(t!("Henyey-Greenstein anisotropy g: how much brighter the beam looks when facing the fixture."))
                        .changed()
                });
                theme::prop(ui, t!("Wind"), |ui| {
                    let max = gnom3d_core::command::MAX_WIND / 2.0_f32.sqrt();
                    for (v, axis) in [(&mut a.wind.x, "X "), (&mut a.wind.z, "Z ")] {
                        // Never trim a stronger wind an agent set: drawing the panel must not edit the show.
                        changed |= ui
                            .add(
                                egui::DragValue::new(v)
                                    .range(-max..=max)
                                    .clamp_existing_to_range(false)
                                    .speed(0.05)
                                    .prefix(axis)
                                    .suffix(" m/s"),
                            )
                            .on_hover_text(t!("Air current that carries the plumes of the haze and low fog machines"))
                            .changed();
                    }
                });
            });
            if changed {
                self.exec_gesture("atmosphere".into(), Command::SetAtmosphere { atmosphere: a });
            }
            theme::hint(ui, t!("Single scattering in a homogeneous medium."));
        });
    }

    fn patch_panel(&mut self, ui: &mut egui::Ui) {
        theme::bar(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("Patch")).size(15.0).strong());
                ui.add_space(8.0);
                ui.label(RichText::new(t!("First universe")).color(theme::MUTED));
                ui.add(egui::DragValue::new(&mut self.patch_universe).range(1..=63999));
                if theme::primary(ui, t!("Patch the missing ones")).clicked() {
                    let plan = dmx::auto_patch(self.scene(), DmxAddress { universe: self.patch_universe, address: 1 }, false);
                    let n = plan.len();
                    self.exec(Command::Batch {
                        commands: plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect(),
                    });
                    self.status = tf!("{n} fixtures patched", n = n);
                }
                if ui.button(t!("Repatch all")).clicked() {
                    let plan = dmx::auto_patch(self.scene(), DmxAddress { universe: self.patch_universe, address: 1 }, true);
                    self.exec(Command::Batch {
                        commands: plan.into_iter().map(|(id, p)| Command::SetPatch { id, patch: Some(p) }).collect(),
                    });
                }
            });
        });
        let issues = dmx::find_conflicts(self.scene());
        if !issues.is_empty() {
            theme::warn(ui, &tf!("{n} patch conflicts: {list}", n = issues.len(), list = serde_issue_list(&issues, self.scene())));
        }
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical().id_salt("patch").show(&mut cols[0], |ui| {
                egui::Grid::new("patchgrid").striped(true).num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                    for h in [t!("FIXTURE"), t!("TYPE"), t!("ADDRESS"), t!("CHANNELS")] {
                        ui.label(RichText::new(h).size(11.0).strong().color(theme::MUTED));
                    }
                    ui.end_row();
                    let rows: Vec<_> = self
                        .scene()
                        .objects
                        .iter()
                        .filter_map(|o| match &o.kind {
                            ObjectKind::Fixture(f) => {
                                let ty = fixtures::find(&f.type_id).map_or(f.type_id.clone(), |t| t.model.to_owned());
                                let addr = f.patch.map(|p| p.to_string()).unwrap_or_else(|| "—".into());
                                Some((o.id, o.name.clone(), ty, f.patch.map(|p| p.universe), addr, dmx::footprint(f).unwrap_or(0) as usize))
                            }
                            ObjectKind::LedScreen { pixels_x, pixels_y, patch, .. } => {
                                let ty = tf!("LED screen {w}×{h} px", w = pixels_x, h = pixels_y);
                                let addr = match patch {
                                    Some(p) => {
                                        let spans = dmx::led_screen_spans(*p, *pixels_x, *pixels_y);
                                        match (spans.first(), spans.last()) {
                                            (Some(&(u0, a0, _)), Some(&(u1, _, a1))) if u0 == u1 => format!("{u0}.{a0:03}–{a1:03}"),
                                            (Some(&(u0, a0, _)), Some(&(u1, _, a1))) => format!("{u0}.{a0:03}–{u1}.{a1:03}"),
                                            _ => p.to_string(),
                                        }
                                    }
                                    None => "—".into(),
                                };
                                Some((
                                    o.id,
                                    o.name.clone(),
                                    ty,
                                    patch.map(|p| p.universe),
                                    addr,
                                    *pixels_x as usize * *pixels_y as usize * 3,
                                ))
                            }
                            ObjectKind::HazeMachine { patch, .. } => Some((
                                o.id,
                                o.name.clone(),
                                t!("Haze machine").to_string(),
                                patch.map(|p| p.universe),
                                patch.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
                                1,
                            )),
                            _ => None,
                        })
                        .collect();
                    for (id, name, ty, uni, addr, fp) in rows {
                        if ui.selectable_label(self.selection.contains(&id), name).clicked() {
                            self.select(Some(id));
                            if let Some(u) = uni {
                                self.monitor_universe = u;
                            }
                        }
                        ui.label(RichText::new(ty).color(theme::MUTED));
                        ui.label(RichText::new(addr).monospace());
                        ui.label(RichText::new(fp.to_string()).monospace().color(theme::MUTED));
                        ui.end_row();
                    }
                });
            });
            let ui = &mut cols[1];
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("DMX MONITOR")).size(11.0).strong().color(theme::MUTED));
                ui.label(RichText::new(t!("universe")).color(theme::MUTED));
                ui.add(egui::DragValue::new(&mut self.monitor_universe).range(1..=63999));
                let net = !self.input.snapshot().universes.is_empty();
                theme::hint(ui, if net { t!("what arrives over the network") } else { t!("computed from the fixtures' state") });
            });
            let snap = self.input.snapshot();
            let values = match !snap.universes.is_empty() {
                true => snap.universes.get(&self.monitor_universe).copied(),
                false => dmx::encode(self.scene()).get(&self.monitor_universe).copied(),
            }
            .unwrap_or([0; 512]);
            let sel_fx = self
                .primary()
                .and_then(|id| self.scene().get(id))
                .and_then(|o| o.fixture())
                .and_then(|f| Some((f.patch?, dmx::footprint(f)?, fixtures::find(&f.type_id)?.mode(f.mode)?)));
            let sel_screen = self.primary().and_then(|id| self.scene().get(id)).and_then(|o| match o.kind {
                ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(p), .. } => dmx::led_screen_spans(p, pixels_x, pixels_y)
                    .into_iter()
                    .find(|&(u, _, _)| u == self.monitor_universe)
                    .map(|(_, s, e)| (s, e)),
                _ => None,
            });
            egui::ScrollArea::vertical().id_salt("monitor").show(ui, |ui| {
                egui::Grid::new("dmx").spacing([2.0, 2.0]).show(ui, |ui| {
                    for (i, v) in values.iter().enumerate() {
                        let ch = i as u16 + 1;
                        let owned_fx =
                            sel_fx.is_some_and(|(p, n, _)| p.universe == self.monitor_universe && ch >= p.address && ch < p.address + n);
                        let owned_screen = sel_screen.is_some_and(|(s, e)| ch >= s && ch <= e);
                        let owned = owned_fx || owned_screen;
                        let hover = match sel_fx {
                            Some((p, _, m)) if owned_fx => match channel_label_at(m, (ch - p.address) as usize) {
                                Some(name) => tf!("Channel {ch} · {name}", ch = ch, name = name),
                                None => tf!("Channel {ch}", ch = ch),
                            },
                            _ if owned_screen => tf!("Channel {ch} · LED screen", ch = ch),
                            _ => tf!("Channel {ch}", ch = ch),
                        };
                        let level = *v as f32 / 255.0;
                        let bg = if owned { ACCENT.gamma_multiply(0.35) } else { theme::WELL.lerp_to_gamma(theme::HOVER, level) };
                        let fg = if *v == 0 { theme::FAINT } else { theme::TEXT };
                        egui::Frame::new().fill(bg).corner_radius(3).inner_margin(1).show(ui, |ui| {
                            ui.set_min_width(26.0);
                            ui.label(RichText::new(format!("{v:03}")).monospace().size(10.0).color(fg)).on_hover_text(hover);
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
        theme::title(ui, t!("Agents"), Some(t!("Claude or another MCP client edit this same project, with the same undo history.")));
        match &self.http {
            Some(h) => {
                ui.horizontal(|ui| {
                    theme::badge(ui, t!("SERVER RUNNING"), theme::SUCCESS);
                    ui.label(RichText::new(format!("http://{}/mcp", h.addr)).monospace().color(theme::MUTED));
                });
            }
            None => {
                if theme::primary_wide(ui, &tf!("Start MCP server on {addr}", addr = DEFAULT_MCP_ADDR)).clicked() {
                    let ctx = ui.ctx().clone();
                    self.start_http(&ctx, DEFAULT_MCP_ADDR);
                }
            }
        }
        if let Some(e) = &self.http_error {
            theme::warn(ui, e);
        }
        theme::hint(ui, t!("Local only. No tool can send DMX to physical devices."));
        if let Some(h) = &self.http {
            let cmd = format!("claude mcp add --transport http gnom3d http://{}/mcp", h.addr);
            theme::section(ui, t!("Connect Claude Code"), true, |ui| {
                ui.add(egui::Label::new(RichText::new(&cmd).monospace()).wrap());
                if ui.button(t!("Copy command")).clicked() {
                    ui.ctx().copy_text(cmd.clone());
                }
            });
        }
        theme::section(ui, t!("Activity"), true, |ui| {
            if self.mcp.log.is_empty() {
                theme::hint(ui, t!("No agent operations yet."));
            }
            egui::ScrollArea::vertical().max_height(360.0).stick_to_bottom(true).show(ui, |ui| {
                for l in &self.mcp.log {
                    ui.label(RichText::new(l).monospace().size(11.0).color(theme::MUTED));
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        theme::bar(ui, |ui| {
            ui.horizontal(|ui| {
                let mut t = self.tool;
                let tools = [
                    (Tool::Move, t!("Move"), t!("W · drag the arrows or the object itself")),
                    (Tool::Rotate, t!("Rotate"), t!("E · drag a ring")),
                    (Tool::Measure, t!("Measure"), t!("M · click two points")),
                ];
                if theme::segmented(ui, &mut t, &tools) {
                    self.tool = t;
                }
                ui.add_space(4.0);
                let mut v = if self.look_through.is_some() { None } else { Some(self.orbit.view) };
                let views: Vec<_> = View::ALL.iter().map(|&w| (Some(w), view_name(w), "")).collect();
                if theme::segmented(ui, &mut v, &views)
                    && let Some(w) = v
                {
                    self.orbit.view = w;
                    self.look_through = None;
                }
                ui.add_space(4.0);
                if ui
                    .selectable_label(self.rview.open, t!("Realistic render"))
                    .on_hover_text(t!("Opens a window with the full simulation: photometric light, shadows, haze and bloom. R"))
                    .clicked()
                {
                    self.rview.open = !self.rview.open;
                }
                ui.spacing_mut().slider_width = 80.0;
                ui.label(RichText::new(t!("Haze")).color(theme::MUTED));
                let mut atm = self.scene().atmosphere;
                if ui.add(egui::Slider::new(&mut atm.density, 0.0..=0.1).show_value(false).clamping(egui::SliderClamping::Edits)).changed()
                {
                    self.exec_gesture("atmosphere".into(), Command::SetAtmosphere { atmosphere: atm });
                }
                ui.label(RichText::new(t!("Exposure")).color(theme::MUTED));
                let mut ev = (self.exposure / DEFAULT_EXPOSURE).log2();
                let r = ui
                    .add(egui::Slider::new(&mut ev, -4.0..=4.0).step_by(0.1).custom_formatter(|v, _| format!("{v:+.1} EV")))
                    .on_hover_text(t!("Double click: back to 0 EV"));
                if r.double_clicked() {
                    ev = 0.0;
                }
                self.exposure = DEFAULT_EXPOSURE * ev.exp2();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::Button::new(RichText::new("?").strong()).frame(false)).on_hover_text(help_text());
                    if self.look_through.is_some() && ui.button(t!("Leave the camera")).clicked() {
                        self.look_through = None;
                    }
                    if ui.add_enabled(!self.selection.is_empty(), egui::Button::new(t!("Frame"))).on_hover_text("F").clicked() {
                        self.focus_selection();
                    }
                });
            });
        });
    }

    /// Nearest object along a world ray. `any` also finds locked captures: to measure on them.
    fn pick_at(&self, o: Vec3, d: Vec3, any: bool) -> Option<(ObjectId, f32)> {
        let hits = [geometry::pick(self.scene(), o, d), splat::pick(self.scene(), o, d, any)];
        hits.into_iter().flatten().min_by(|a, b| a.1.total_cmp(&b.1))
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

        // Gizmo at the primary selection (world position), sized to ~90 px on screen.
        let gizmo = self.primary().and_then(|id| self.scene().get(id)).filter(|o| !o.locked && self.tool != Tool::Measure).map(|o| {
            let pivot = self.scene().world_transform(o.id).unwrap_or(o.transform).position;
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
            let hit = self.pick_at(o, d, self.tool == Tool::Measure);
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
            if let Some((id, _)) = self.pick_at(o, d, false)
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
            } else if let Some((id, t)) = self.pick_at(o, d, false) {
                if !self.selection.contains(&id) {
                    self.select(Some(id));
                }
                let obj = self.scene().get(id).expect("picked");
                if !obj.locked {
                    let (anchor, hit) = (self.scene().world_transform(id).unwrap_or(obj.transform).position, o + d * t);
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
                    if let [(id, t, _)] = origins.as_slice() {
                        delta += truss_snap(self.scene(), *id, *t, delta);
                    }
                    Some(origins.iter().map(|&(id, t, pw)| (id, to_local(Transform { position: t.position + delta, ..t }, pw))).collect())
                }
                Drag::Axis { axis, pivot, start, origins } => geometry::closest_on_axis(o, d, *pivot, *axis).map(|s| {
                    let delta = *axis * snap(s - start, 0.25);
                    origins.iter().map(|&(id, t, pw)| (id, to_local(Transform { position: t.position + delta, ..t }, pw))).collect()
                }),
                Drag::Rotate { axis, pivot, center, start_angle, toward_camera, origins } => {
                    let mut deg = (screen_angle(*center, p) - start_angle).to_degrees();
                    deg = (deg + 540.0).rem_euclid(360.0) - 180.0;
                    if !toward_camera {
                        deg = -deg;
                    }
                    let q = Quat::from_axis_angle(*axis, snap(deg, 15.0).to_radians());
                    Some(origins.iter().map(|&(id, t, pw)| (id, to_local(rotate_about(t, *pivot, q), pw))).collect())
                }
                Drag::Box { .. } => None,
            };
            if let Some(moved) = moved.filter(|m| !m.is_empty()) {
                let lifted = matches!(dr, Drag::Free { vertical: true, .. }) || matches!(dr, Drag::Axis { axis, .. } if axis.y != 0.0);
                let resting: Vec<ObjectId> = moved.iter().map(|m| m.0).filter(|&id| self.rests(id)).collect();
                let mut commands = self.settled(moved.iter().map(|m| m.0));
                commands.extend(moved.into_iter().map(|(id, transform)| Command::SetTransform { id, transform }));
                if lifted {
                    commands.extend(resting.into_iter().map(|id| Command::SetFeet { id, feet: None }));
                }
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
            if let Some(Drag::Free { origins, .. } | Drag::Axis { origins, .. } | Drag::Rotate { origins, .. }) = self.drag.take() {
                self.rest_again(&origins.iter().map(|o| o.0).collect::<Vec<_>>(), "viewport-drag");
            }
            self.mcp.session.doc.end_gesture();
        }

        // Build the frame: document state, then live DMX input, then mechanical motion.
        let dt = self.last_frame.elapsed().as_secs_f32().min(0.1);
        self.last_frame = Instant::now();
        self.prof.mark("viewport input");
        let mut view_scene = self.scene().clone();
        self.prof.mark("clone");
        let mut live = false;
        // Fingerprint of the DMX driving the view: a paused playback scrubbed, or the last look a
        // console left, changes the picture without anything else changing.
        let mut show = 0u64;
        if let Some(Ok(rx)) = &self.input.sacn
            && let Err(e) = rx.join(dmx::scene_universes(self.scene()))
        {
            self.status = tf!("Warning: sACN cannot join the multicast: {e}", e = e);
        }
        let st = self.input.snapshot();
        if st.timecode.is_some_and(|(_, _, at)| at.elapsed() < Duration::from_secs(2)) {
            live = true;
        }
        if let Some(r) = &mut self.recorder {
            r.sample(&st.universes);
            live = true; // keep the recording clock on screen ticking
        }
        if let Some(pb) = &mut self.playback {
            if pb.playing {
                let next = pb.player.position_ms.saturating_add((dt * 1000.0) as u32);
                pb.player.seek(next.min(pb.player.duration_ms));
                pb.playing = next < pb.player.duration_ms;
                live = true;
            }
            if let Some(a) = self.audio.as_ref().filter(|a| !a.follow_timecode) {
                // The audio clock leads: frames can be late, the sound card is not. A slider jump
                // (more than 150 ms off) moves the audio instead.
                a.out.sync(pb.playing, pb.player.position_ms as f64 / 1000.0, 0.15);
                if !a.out.healthy() {
                    // A dead output no longer moves: keep the recording on the wall clock.
                    let lost = t!("Error: audio output lost; the recording goes on without sound. Load the audio again.");
                    if pb.playing && self.status != lost {
                        self.status = lost.into();
                    }
                } else if pb.playing {
                    pb.player.seek(((a.out.position_s() * 1000.0) as u32).min(pb.player.duration_ms));
                }
            }
            dmx::decode_into(&mut view_scene, &pb.player.universes);
            show = hash_of(&pb.player.universes);
        } else if !st.universes.is_empty() {
            // The last look stays after the network goes quiet, like a DMX-GNOME node.
            dmx::decode_into(&mut view_scene, &st.universes);
            show = hash_of(&st.universes);
            live |= st.is_live();
        }
        if let Some(a) = &self.audio {
            if a.follow_timecode {
                match st.timecode.filter(|(_, _, at)| at.elapsed() < Duration::from_millis(500)) {
                    Some((tc, _, at)) => {
                        let t = gnom3d_artnet::audio::timecode_seconds(tc) - a.tc_start + at.elapsed().as_secs_f64();
                        a.out.sync(t >= 0.0, t.max(0.0), 0.15);
                        live = true;
                    }
                    None => a.out.sync(false, a.out.position_s(), f64::INFINITY),
                }
            } else if self.playback.is_none() {
                a.out.sync(false, a.out.position_s(), f64::INFINITY);
            }
        }
        self.prof.mark("dmx");
        gnom3d_core::media::apply(&mut view_scene, self.media_clock.elapsed().as_secs_f64());
        self.prof.mark("media");
        live |= view_scene.objects.iter().any(|o| {
            matches!(&o.kind, ObjectKind::LedScreen { pixels_x, pixels_y, media: Some(m), .. } if o.visible && m.fps > 0.0 && m.frames(*pixels_x, *pixels_y) > 1)
        });
        let moving = self.motion.step(&mut view_scene, dt);
        let hazing = self.haze.step(&mut view_scene, dt);
        self.haze_fill = view_scene
            .objects
            .iter()
            .filter_map(|o| match o.kind {
                ObjectKind::HazeMachine { fill, .. } => Some((o.id, fill)),
                _ => None,
            })
            .collect();
        let opts = RenderOptions { mode: RenderMode::Work, width: w, height: h, grid: true, ..self.render_options() };
        self.prof.mark("motion");
        let animated = view_scene.fixtures().any(|(_, f)| {
            let s = &f.state;
            s.dimmer > 0.0 && (s.strobe_hz > 0.0 || s.gobo_rpm != 0.0 || (s.prism && s.prism_rpm > 0.0))
        });
        let dynamic = moving || live || animated || hazing;
        let t0 = Instant::now();
        // A still scene seen from the same place looks the same: skip the draw (egui repaints on
        // every hover, and the render window repaints this window while it refines).
        let key = format!("{cam:?}{:?}{}/{show}", RenderOptions { frame: 0, time_s: 0.0, ..opts.clone() }, self.mcp.session.doc.revision);
        // A show that animates is drawn at most at MAX_SCENE_FPS: a 240 Hz display would otherwise
        // run the GPU flat out for frames the eye and the DMX (44 Hz) cannot tell apart.
        let since = self.view_drawn.elapsed();
        let due = since >= Duration::from_secs_f32(1.0 / MAX_SCENE_FPS);
        // The last step of a motion or a fade may have fallen between two capped frames: draw it.
        let ended = self.view_dynamic && !dynamic;
        self.view_dynamic = dynamic;
        // Minimised, nobody sees the viewport (the render window may still be open and drawing).
        let hidden = ui.input(|i| i.viewport().minimized == Some(true)) && self.renderer.output_view().is_some();
        if !hidden && ((dynamic && due) || ended || key != self.view_key || self.renderer.sorting()) {
            self.stats = self.renderer.render(&view_scene, &cam, &opts);
            self.view_key = key;
            self.view_drawn = Instant::now();
        }
        self.prof.mark("render cpu");
        let realistic_next = self.render_realistic(&view_scene, &cam, dynamic || ended, show);
        self.prof.mark("render realistic");
        if self.prof.gpu_wait() {
            self.renderer.wait_idle();
            self.prof.mark("gpu wait");
        }
        self.frame_ms = self.frame_ms * 0.9 + t0.elapsed().as_secs_f32() * 1000.0 * 0.1;
        self.frame = self.frame.wrapping_add(1);
        if self.renderer.sorting() {
            ui.ctx().request_repaint();
        }
        let scene_next = dynamic.then(|| Duration::from_secs_f32(1.0 / MAX_SCENE_FPS).saturating_sub(self.view_drawn.elapsed()));
        if let Some(d) = [scene_next, realistic_next].into_iter().flatten().min() {
            ui.ctx().request_repaint_after(d);
        } else if self.input.listening() || self.input.timecode.listening() {
            // Idle but listening: wake up often enough to notice a console or timecode starting.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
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
        // Haze volumes and the cuts of a selected capture have no surfaces: outline them so they can
        // be seen and placed.
        let worlds = self.scene().world_transforms();
        for o in self.scene().objects.iter().filter(|o| o.visible) {
            let selected = self.selection.contains(&o.id);
            let boxes: Vec<(Vec3, Vec3)> = match &o.kind {
                ObjectKind::HazeVolume { size, .. } => vec![(-*size / 2.0, *size / 2.0)],
                ObjectKind::Splat { cuts, .. } if selected => cuts.iter().map(|c| (c.min, c.max)).collect(),
                _ => continue,
            };
            let m = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
            let color = if selected { ACCENT } else { theme::OVERLAY.gamma_multiply(0.35) };
            for (lo, hi) in boxes {
                let c = |i: usize| m.transform_point3(Vec3::select(glam::BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0), hi, lo));
                for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
                    if let (Some(a), Some(b)) = (to_screen(c(a)), to_screen(c(b))) {
                        painter.line_segment([a, b], egui::Stroke::new(1.0, color));
                    }
                }
            }
        }
        if let Some((pivot, len)) = gizmo {
            for (k, &(axis, color)) in AXES.iter().enumerate() {
                let active = hovered_handle == Some(k)
                    || matches!(&self.drag, Some(Drag::Axis { axis: a, .. } | Drag::Rotate { axis: a, .. }) if *a == axis);
                let stroke = egui::Stroke::new(if active { 4.0 } else { 2.5 }, if active { theme::OVERLAY } else { color });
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
        let pts: Vec<_> = self.measure.iter().filter_map(|&p| to_screen(p)).collect();
        for &p in &pts {
            painter.circle_filled(p, 4.0, theme::OVERLAY);
        }
        if let ([a, b], [pa, pb]) = (self.measure.as_slice(), pts.as_slice()) {
            painter.line_segment([*pa, *pb], egui::Stroke::new(2.0, theme::OVERLAY));
            let (f, u) = (self.units.factor(), self.units.suffix());
            let d = *b - *a;
            painter.text(
                *pa + (*pb - *pa) / 2.0 + egui::vec2(0.0, -10.0),
                egui::Align2::CENTER_BOTTOM,
                format!("{:.3}{u}  (Δx {:.2} Δy {:.2} Δz {:.2})", d.length() * f, d.x * f, d.y * f, d.z * f),
                egui::FontId::proportional(14.0),
                theme::OVERLAY,
            );
        }
        // Only what the toolbar does not already say: the camera being looked through, or how to measure.
        let note = match self.look_through.and_then(|id| self.scene().get(id)) {
            Some(c) => Some(tf!("Looking through {name} · navigate to go back to the orbit", name = c.name)),
            None if matches!(self.tool, Tool::Measure) && self.measure.len() < 2 => Some(t!("Measure: click two points").to_owned()),
            None => None,
        };
        if let Some(note) = note {
            painter.text(
                rect.left_top() + egui::vec2(10.0, 8.0),
                egui::Align2::LEFT_TOP,
                note,
                egui::FontId::proportional(12.0),
                theme::MUTED,
            );
        }
    }

    fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(path) = self.recovery.clone() else { return };
        let when = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|e| tf!("{n} min", n = e.as_secs() / 60))
            .unwrap_or_else(|| t!("an unknown time").into());
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
            theme::title(ui, t!("Recover the unsaved work?"), None);
            ui.label(tf!("There is an autosave from {when} ago that was never saved to a project.", when = when));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::primary(ui, t!("Recover")).clicked() {
                    choice = Some(true);
                }
                if theme::danger(ui, t!("Discard")).clicked() {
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
                    self.haze = Default::default();
                    self.select(None);
                    self.recovery = None;
                    self.splat_job = None;
                    self.status = missing_captures(self.scene()).unwrap_or_else(|| t!("Autosave recovered. Save it to keep it.").into());
                }
                Err(e) => {
                    self.status = tf!("Error: could not recover: {e}", e = e);
                    self.recovery = None;
                }
            },
            Some(false) => {
                let _ = std::fs::remove_file(&path);
                splat::discard_all(&path);
                self.recovery = None;
            }
            None => {}
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(action) = &self.pending else { return };
        let name = &self.mcp.session.name;
        let question = match action {
            Pending::New(_) => tf!("Save the changes to “{name}” before creating a new project?", name = name),
            Pending::Open => tf!("Save the changes to “{name}” before opening another project?", name = name),
            Pending::Quit => tf!("Save the changes to “{name}” before quitting?", name = name),
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            theme::title(ui, t!("Unsaved changes"), None);
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::primary(ui, t!("Save")).clicked() {
                    choice = Some(1);
                }
                if theme::danger(ui, t!("Discard")).clicked() {
                    choice = Some(2);
                }
                if ui.button(t!("Cancel")).clicked() {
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

struct TreeRow {
    id: ObjectId,
    parent: Option<ObjectId>,
    name: String,
    kind: &'static str,
    visible: bool,
    locked: bool,
    matches: bool,
}

fn to_local(world: Transform, parent_world: Option<Transform>) -> Transform {
    match parent_world {
        Some(pw) => world.relative_to(pw),
        None => world,
    }
}

/// Ends of a truss (it runs along local X).
/// Outcome of an mDNS search for DMX-GNOME nodes.
type MdnsSearch = Result<Vec<gnom3d_artnet::mdns::MdnsNode>, String>;

fn obj_is_fixture(item: &library::Item) -> bool {
    matches!(item, library::Item::Fixture(_))
}

fn truss_ends(t: Transform, length: f32) -> [Vec3; 2] {
    let half = t.rotation() * Vec3::X * (length / 2.0);
    [t.position - half, t.position + half]
}

/// Points where truss pieces join: the two ends of a truss, the six face centres of a corner box.
fn truss_joints(kind: &ObjectKind, t: Transform) -> Vec<Vec3> {
    match kind {
        ObjectKind::Truss { length, arc_radius, .. } if *arc_radius > 0.0 => {
            let l = geometry::truss_length(*length, *arc_radius);
            [-l / 2.0, l / 2.0].map(|x| t.position + t.rotation() * geometry::truss_point(*arc_radius, Vec3::X * x)).to_vec()
        }
        ObjectKind::Truss { length, .. } => truss_ends(t, *length).to_vec(),
        ObjectKind::TrussCorner => {
            let half = gnom3d_core::scene::TRUSS_CORNER_SIZE / 2.0;
            [Vec3::X, Vec3::Y, Vec3::Z].into_iter().flat_map(|a| [a, -a]).map(|a| t.position + t.rotation() * a * half).collect()
        }
        _ => Vec::new(),
    }
}

/// Extra offset that joins a dragged truss or corner to the nearest other joint within 40 cm.
fn truss_snap(scene: &Scene, id: ObjectId, start: Transform, delta: Vec3) -> Vec3 {
    let Some(kind) = scene.get(id).map(|o| &o.kind) else { return Vec3::ZERO };
    let mine = truss_joints(kind, Transform { position: start.position + delta, ..start });
    if mine.is_empty() {
        return Vec3::ZERO;
    }
    let worlds = scene.world_transforms();
    scene
        .objects
        .iter()
        .filter(|o| o.id != id && o.visible && !scene.would_cycle(id, o.id))
        .flat_map(|o| truss_joints(&o.kind, worlds.get(&o.id).copied().unwrap_or(o.transform)))
        .flat_map(|other| mine.iter().map(move |m| other - *m))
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

fn quality_name(q: Quality) -> &'static str {
    match q {
        Quality::UltraLow => t!("Lowest"),
        Quality::Low => t!("Low"),
        Quality::Medium => t!("Medium"),
        Quality::High => t!("High"),
        Quality::Ultra => "Ultra",
    }
}

fn view_name(v: View) -> &'static str {
    match v {
        View::Perspective => t!("Perspective"),
        View::Top => t!("Top"),
        View::Front => t!("Front"),
        View::Side => t!("Side"),
    }
}

/// Drop-down over the values of a small enum; true when the choice changed.
fn pick<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    v: &mut T,
    all: &[T],
    label: fn(T) -> &'static str,
) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(salt).selected_text(label(*v)).show_ui(ui, |ui| {
        for &x in all {
            changed |= ui.selectable_value(v, x, label(x)).changed();
        }
    });
    changed
}

/// Singular and plural display names for an object kind (`ObjectKind::label`).
fn kind_names(label: &str) -> (&'static str, &'static str) {
    match label {
        "stage" => (t!("Stage"), t!("Stages")),
        "truss" => (t!("Truss"), t!("Trusses")),
        "truss_corner" => (t!("Truss corner"), t!("Truss corners")),
        "block" => (t!("Block"), t!("Blocks")),
        "fixture" => (t!("Fixture"), t!("Fixtures")),
        "model" => (t!("Model"), t!("Models")),
        "splat" => (t!("Environment"), t!("Environments")),
        "steps" => (t!("Steps"), t!("Steps")),
        "camera" => (t!("Camera"), t!("Cameras")),
        "led_screen" => (t!("LED screen"), t!("LED screens")),
        "audience" => (t!("Audience"), t!("Audience")),
        "haze_volume" => (t!("Local haze"), t!("Local haze")),
        "haze_machine" => (t!("Haze machine"), t!("Haze machines")),
        "tower" => (t!("Tower"), t!("Towers")),
        "hoist" => (t!("Chain hoist"), t!("Chain hoists")),
        "stand" => (t!("Stand"), t!("Stands")),
        "platform" => (t!("Platform"), t!("Platforms")),
        "ramp" => (t!("Ramp"), t!("Ramps")),
        "railing" => (t!("Railing"), t!("Railings")),
        "barrier" => (t!("Barrier"), t!("Barriers")),
        "lectern" => (t!("Lectern"), t!("Lecterns")),
        "table" => (t!("Table"), t!("Tables")),
        "tent" => (t!("Tent"), t!("Tents")),
        "drape" => (t!("Drape"), t!("Drapes")),
        "line_array" => (t!("Line array"), t!("Line arrays")),
        "speaker" => (t!("Speaker"), t!("Speakers")),
        "column" => (t!("Column"), t!("Columns")),
        _ => (t!("Object"), t!("Objects")),
    }
}

fn attribute_label(a: &Attribute) -> String {
    match a {
        Attribute::Pan => "Pan".into(),
        Attribute::Tilt => "Tilt".into(),
        Attribute::Dimmer => "Dimmer".into(),
        Attribute::Shutter | Attribute::ShutterTable { .. } => t!("Shutter").into(),
        Attribute::Red => t!("Red").into(),
        Attribute::Green => t!("Green").into(),
        Attribute::Blue => t!("Blue").into(),
        Attribute::White => t!("White").into(),
        Attribute::Cyan => t!("Cyan").into(),
        Attribute::Magenta => "Magenta".into(),
        Attribute::Yellow => t!("Yellow").into(),
        Attribute::Cto => "CTO".into(),
        Attribute::Amber => t!("Amber").into(),
        Attribute::Lime => t!("Lime").into(),
        Attribute::Uv => "UV".into(),
        Attribute::ColorWheel { .. } => t!("Color wheel").into(),
        Attribute::Zoom => "Zoom".into(),
        Attribute::Iris => "Iris".into(),
        Attribute::Frost => "Frost".into(),
        Attribute::Gobo | Attribute::GoboTable { .. } => "Gobo".into(),
        Attribute::GoboRotation => t!("Gobo rotation").into(),
        Attribute::Prism | Attribute::PrismTable { .. } => t!("Prism").into(),
        Attribute::CellRed { cell } => tf!("C{n} Red", n = cell + 1),
        Attribute::CellGreen { cell } => tf!("C{n} Green", n = cell + 1),
        Attribute::CellBlue { cell } => tf!("C{n} Blue", n = cell + 1),
        Attribute::CellWhite { cell } => tf!("C{n} White", n = cell + 1),
        Attribute::Other => t!("Other").into(),
    }
}

fn channel_label_at(m: &fixtures::DmxMode, offset: usize) -> Option<String> {
    let mut pos = 0usize;
    for c in &m.channels {
        let name = attribute_label(&c.attribute);
        if offset == pos {
            return Some(name);
        }
        if c.fine && offset == pos + 1 {
            return Some(tf!("{name} (fine)", name = name));
        }
        pos += if c.fine { 2 } else { 1 };
    }
    None
}

fn mode_channels_summary(m: &fixtures::DmxMode) -> String {
    let cell_max = m.channels.iter().filter_map(|c| c.attribute.cell_index()).max();
    if let Some(last_cell) = cell_max {
        let has_w = m.channels.iter().any(|c| matches!(c.attribute, Attribute::CellWhite { .. }));
        let has_dim = m.channels.iter().any(|c| c.attribute == Attribute::Dimmer);
        let prefix = if has_dim { "1 Dimmer · " } else { "" };
        let kind = if has_w { "RGBW" } else { "RGB" };
        return tf!("{prefix}{n} {kind} cells ({ch} channels)", prefix = prefix, n = last_cell + 1, kind = kind, ch = m.footprint());
    }
    let mut out = Vec::with_capacity(m.channels.len());
    let mut ch = 1usize;
    for c in &m.channels {
        let name = attribute_label(&c.attribute);
        if c.fine {
            out.push(format!("{ch}–{} {name}", ch + 1));
            ch += 2;
        } else {
            out.push(format!("{ch} {name}"));
            ch += 1;
        }
    }
    out.join(" · ")
}

impl eframe::App for App {
    // MCP requests are served here: eframe calls `logic` even while the window is hidden or
    // minimised, so agents never stall waiting for a repaint.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.serve_mcp();
        self.finish_splat();
        self.autosave(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.prof.begin_frame();
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.mcp.session.is_dirty() && !self.allow_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending = Some(Pending::Quit);
            } else if self.recovery.is_none() {
                // Clean exit (saved or changes discarded): the autosave is no longer needed.
                let _ = std::fs::remove_file(autosave_path());
                splat::discard_all(&autosave_path());
            }
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Only on change: every viewport command repaints, so sending it each frame never let the app idle.
        let title = self.title();
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("explorer").resizable(true).default_size(270.0).show(ui, |ui| self.explorer(ui));
        egui::Panel::right("inspector").resizable(true).default_size(340.0).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.mode {
                Mode::Ai => self.ai_panel(ui),
                Mode::Live => {
                    self.live_panel(ui);
                    self.atmosphere_section(ui);
                }
                Mode::Design | Mode::Patch => self.inspector(ui),
            });
        });
        if self.mode == Mode::Patch {
            egui::Panel::bottom("patch").resizable(true).default_size(300.0).show(ui, |ui| self.patch_panel(ui));
        }
        self.prof.mark("panels");
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.prof.mark("overlay");
        self.library_window(&ctx);
        self.render_window(&ctx);
        self.confirm_window(&ctx);
        self.recovery_window(&ctx);

        // Not while dragging, nor at every digit typed.
        if !ctx.input(|i| i.pointer.any_down())
            && ctx.memory(|m| m.focused().is_none())
            && let Some((id, key)) = self.rerest.take()
        {
            self.rest_again(&[id], &key);
        }
        // Slider/text edits coalesce into one undo step until the interaction ends.
        if !ctx.egui_is_using_pointer() && ctx.memory(|m| m.focused().is_none()) && self.drag.is_none() {
            self.mcp.session.doc.end_gesture();
        }
    }
}

/// m:ss.d for recording times.
fn clock(ms: u32) -> String {
    format!("{}:{:02}.{}", ms / 60_000, ms / 1000 % 60, ms / 100 % 10)
}

fn hash_of(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truss_ends_snap_together() {
        let mut doc = gnom3d_core::Document::default();
        let truss = |x: f32| Command::Insert {
            object: SceneObject::new("t", Transform::at(Vec3::new(x, 6.0, 0.0)), ObjectKind::truss(2.0)),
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
    fn a_truss_end_snaps_to_a_corner_face() {
        let mut doc = gnom3d_core::Document::default();
        let corner = SceneObject::new("c", Transform::at(Vec3::new(0.0, 6.0, 0.0)), ObjectKind::TrussCorner);
        let truss = SceneObject::new("t", Transform::at(Vec3::new(0.0, 6.0, 3.0)), ObjectKind::truss(2.0));
        let ids = doc
            .execute(Command::Batch {
                commands: vec![Command::Insert { object: corner, index: None }, Command::Insert { object: truss, index: None }],
            })
            .unwrap()
            .affected;
        let start = doc.scene.get(ids[1]).unwrap().transform;
        // Dragged to x = 1.3, z = 0: its left end (0.3) is 15.5 cm from the corner's +X face (0.145).
        let snap = truss_snap(&doc.scene, ids[1], start, Vec3::new(1.3, 0.0, -3.0));
        assert!(snap.abs_diff_eq(Vec3::new(-0.155, 0.0, 0.0), 1e-5), "{snap:?}");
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
