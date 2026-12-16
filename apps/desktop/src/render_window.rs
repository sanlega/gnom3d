//! Realistic render window: its own camera, lens, exposure and colour, drawn at a capped frame
//! rate and only when something it shows changed. The path tracer refines a frozen copy of the
//! scene, so a playing show or a video on an LED wall does not restart it every frame.

use crate::orbit::{Orbit, View};
use crate::{App, DEFAULT_EXPOSURE, lux_legend, quality_name, theme};
use eframe::egui::{self, Color32, RichText, Sense};
use glam::Vec2;
use gnom3d_core::camera::Camera;
use gnom3d_core::{ObjectId, ObjectKind, Scene};
use gnom3d_renderer::{FrameStats, Look, Quality, RenderMode, RenderOptions, Renderer, ToneMapper};
use std::time::{Duration, Instant};

/// Where the render window looks from.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    /// Same view as the main viewport.
    Viewport,
    /// Its own orbit camera, moved with the mouse in the render window.
    Free,
    /// A camera object of the show.
    Scene(ObjectId),
}

/// Camera presets: how a kind of camera would record the show.
const LOOKS: [(&str, &str, ToneMapper, Look); 4] = [
    (
        "Natural",
        "Lo que ve el ojo: colores de los LED tal cual, sin retoque",
        ToneMapper::Neutral,
        Look { white_balance_k: 6500.0, contrast: 1.0, saturation: 1.0, vignette: 0.0 },
    ),
    (
        "Cine",
        "Cámara de cine: las luces fuertes se van a blanco con suavidad, algo más de contraste",
        ToneMapper::Agx,
        Look { white_balance_k: 6000.0, contrast: 1.15, saturation: 1.15, vignette: 0.2 },
    ),
    (
        "Foto concierto",
        "Negros profundos, color intenso y viñeta, como una foto de festival",
        ToneMapper::Agx,
        Look { white_balance_k: 5600.0, contrast: 1.35, saturation: 1.3, vignette: 0.35 },
    ),
    (
        "Televisión",
        "Cámara de broadcast balanceada a 5600 K: imagen limpia y brillante",
        ToneMapper::Aces,
        Look { white_balance_k: 5600.0, contrast: 0.9, saturation: 1.05, vignette: 0.0 },
    ),
];

pub struct RenderView {
    pub open: bool,
    pub mode: RenderMode,
    quality: Quality,
    renderer: Option<Renderer>,
    tex: Option<(egui::TextureId, u64)>,
    /// Size of the picture area in physical pixels.
    size: (u32, u32),
    stats: FrameStats,
    source: Source,
    orbit: Orbit,
    /// Lens focal length (full-frame equivalent) for the viewport and free cameras.
    focal_mm: f32,
    /// Manual exposure in stops over the app default.
    ev: f32,
    auto_exposure: bool,
    /// Auto exposure: stops brighter (+) or darker (−) than what the meter asks for.
    ae_comp: f32,
    tone: ToneMapper,
    look: Look,
    /// Glow around lenses and hot spots, 0..1 of the renderer's range.
    bloom: f32,
    /// Internal resolution as a share of the window.
    scale: f32,
    /// Frame rate cap; 0 = as fast as the screen.
    fps: u32,
    max_samples: u32,
    denoise: bool,
    /// The plain white light over the stage, for this window only.
    work_light: bool,
    /// House light: what lights the venue without the show (lux, as a uniform sky).
    house_lux: f32,
    last_render: Option<Instant>,
    /// What the last frame showed; a different key means draw again.
    last_key: String,
    /// The show changed since the last drawn frame (a frame skipped by the cap still owes a draw).
    owed: bool,
    /// Keep drawing until then after a change, while the auto exposure adapts.
    settle_until: Option<Instant>,
    /// Path tracing: the scene as it was when the refinement started, and the document revision.
    frozen: Option<(Scene, u64, f32)>,
    refreeze: bool,
    /// Bumped by "Capturar el show ahora", so the refinement restarts even when converged.
    freeze_gen: u32,
    minimized: bool,
    /// Last message about saving an image.
    note: String,
}

impl Default for RenderView {
    fn default() -> Self {
        Self {
            open: false,
            mode: RenderMode::Realistic,
            quality: Quality::High,
            renderer: None,
            tex: None,
            size: (0, 0),
            stats: FrameStats::default(),
            source: Source::Viewport,
            orbit: Orbit::default(),
            focal_mm: 29.0,
            ev: 0.0,
            auto_exposure: false,
            ae_comp: 0.0,
            tone: ToneMapper::default(),
            look: Look::default(),
            bloom: 0.25,
            scale: 1.0,
            fps: 30,
            max_samples: 256,
            denoise: true,
            work_light: false,
            house_lux: 3.0,
            last_render: None,
            last_key: String::new(),
            owed: false,
            settle_until: None,
            frozen: None,
            refreeze: false,
            freeze_gen: 0,
            minimized: false,
            note: String::new(),
        }
    }
}

/// Vertical field of view of a full-frame (24 mm high) lens.
fn fov_deg(focal_mm: f32) -> f32 {
    (2.0 * (12.0 / focal_mm).atan()).to_degrees()
}

/// Full-frame focal length with this vertical field of view.
fn focal_mm(fov_deg: f32) -> f32 {
    12.0 / (fov_deg.to_radians() / 2.0).tan()
}

/// Perspective orbit camera that sees what `cam` sees. A plan or elevation becomes the same
/// direction seen from far enough to frame the same height.
fn orbit_from(cam: &Camera, fov_y_deg: f32) -> Orbit {
    let d = cam.eye - cam.target;
    let n = d.normalize_or(glam::Vec3::Z);
    let dist = match cam.ortho_height {
        Some(h) => h / 2.0 / (fov_y_deg.to_radians() / 2.0).tan(),
        None => d.length(),
    }
    .clamp(0.5, 800.0);
    Orbit {
        target: cam.target,
        yaw: n.x.atan2(n.z),
        pitch: n.y.clamp(-1.0, 1.0).asin().clamp(-1.5, 1.5),
        distance: dist,
        view: View::Perspective,
        fov_y_deg,
    }
}

/// How long the window keeps drawing after a change so the auto exposure can adapt (~0.5 s
/// time constant).
const AE_SETTLE: Duration = Duration::from_secs(2);

impl App {
    /// Camera of the render window, given the viewport's.
    fn render_camera(&self, viewport: &Camera) -> Camera {
        self.camera_of(self.rview.source, viewport)
    }

    /// What the window shows from \`source\`, before any navigation.
    fn render_camera_from(&self, source: Source) -> Camera {
        self.camera_of(source, &self.view_camera())
    }

    fn camera_of(&self, source: Source, viewport: &Camera) -> Camera {
        let rv = &self.rview;
        let free = || Camera { fov_y_deg: fov_deg(rv.focal_mm), ..rv.orbit.camera() };
        match source {
            Source::Viewport => *viewport,
            Source::Free => free(),
            Source::Scene(id) => {
                let sc = self.scene();
                sc.get(id).and_then(|o| Camera::from_object(sc, o)).unwrap_or_else(free)
            }
        }
    }

    fn realistic_options(&self) -> RenderOptions {
        let rv = &self.rview;
        let (w, h) = rv.size;
        // The Resolución control is the internal resolution: undo the quality's own scale, which
        // the renderer applies on top (Ultra would otherwise trace 2.25× the pixels).
        let s = rv.scale.clamp(0.25, 1.0) / rv.quality.render_scale();
        RenderOptions {
            mode: rv.mode,
            quality: rv.quality,
            width: ((w as f32 * s).round() as u32).max(16),
            height: ((h as f32 * s).round() as u32).max(16),
            // In Auto the hidden manual setting must not move the meter's range.
            exposure: if rv.auto_exposure && rv.mode != RenderMode::PathTraced {
                DEFAULT_EXPOSURE
            } else {
                DEFAULT_EXPOSURE * rv.ev.exp2()
            },
            auto_exposure: rv.auto_exposure,
            ae_compensation_ev: rv.ae_comp,
            tone_mapper: rv.tone,
            look: rv.look,
            bloom: rv.bloom * 0.2,
            work_light: rv.work_light.then(|| self.work_light_position()),
            ambient_lux: rv.house_lux,
            path_denoise: rv.denoise,
            grid: false,
            selected: Vec::new(),
            ..self.render_options()
        }
    }

    /// Draws the render window's picture when it needs it. `dynamic` = the scene changes by itself
    /// this frame (DMX, motion, haze, media); `show` fingerprints the DMX input, so a paused
    /// playback scrubbed or a console's last look also redraws. Returns how soon it wants the next
    /// frame, if at all.
    pub(crate) fn render_realistic(&mut self, view_scene: &Scene, viewport_cam: &Camera, dynamic: bool, show: u64) -> Option<Duration> {
        if !self.rview.open || self.rview.minimized || self.rview.size.0 == 0 {
            return None;
        }
        let cam = self.render_camera(viewport_cam);
        let mut opts = self.realistic_options();
        let revision = self.mcp.session.doc.revision;
        let path = opts.mode == RenderMode::PathTraced;
        let rv = &mut self.rview;
        if path {
            // Refine a still: the scene as it was when the refinement started. Editing the show,
            // or the button in the panel, takes a new one.
            let stale = rv.frozen.as_ref().is_none_or(|(_, rev, _)| *rev != revision);
            if stale || rv.refreeze {
                rv.frozen = Some((view_scene.clone(), revision, opts.time_s));
                rv.refreeze = false;
            }
            let t = rv.frozen.as_ref().map_or(0.0, |f| f.2);
            opts = RenderOptions {
                path_spp: 1,
                path_max_samples: rv.max_samples,
                path_denoise: rv.denoise,
                auto_exposure: false,
                time_s: t,
                ..opts
            };
        } else {
            rv.frozen = None;
            rv.owed |= dynamic;
        }
        let show = if path { rv.freeze_gen as u64 } else { show };
        let key = format!("{cam:?}{:?}{revision}/{show}", RenderOptions { frame: 0, time_s: 0.0, ..opts.clone() });
        let changed = key != rv.last_key;
        let refining = path && rv.stats.samples < rv.max_samples;
        let r = rv.renderer.as_ref();
        let settling = !path && (rv.settle_until.is_some_and(|t| Instant::now() < t) || r.is_some_and(|r| r.taa_converging()));
        if !(changed || refining || settling || rv.owed) {
            return None;
        }
        // Frame cap, also while the camera moves (the path tracer is paced by the GPU instead).
        let period = if rv.fps > 0 && !path { Duration::from_secs_f32(1.0 / rv.fps as f32) } else { Duration::ZERO };
        if let Some(left) = rv.last_render.map(|t| period.saturating_sub(t.elapsed())).filter(|d| !d.is_zero()) {
            return Some(left);
        }
        if changed {
            rv.last_key = key;
            rv.settle_until = (rv.auto_exposure && !path).then(|| Instant::now() + AE_SETTLE);
        }
        rv.last_render = Some(Instant::now());
        rv.owed = false;
        let rs = &self.render_state;
        let r = rv.renderer.get_or_insert_with(|| Renderer::new(rs.device.clone(), rs.queue.clone()));
        let scene = if path { rv.frozen.as_ref().map_or(view_scene, |f| &f.0) } else { view_scene };
        rv.stats = r.render(scene, &cam, &opts);
        let more = if path {
            rv.stats.samples < rv.max_samples
        } else {
            dynamic || r.taa_converging() || rv.settle_until.is_some_and(|t| Instant::now() < t)
        };
        more.then_some(period)
    }

    /// Separate OS window with the full simulation and a camera of its own.
    pub(crate) fn render_window(&mut self, ctx: &egui::Context) {
        if !self.rview.open {
            // Closed from here, the R key, the toolbar or the menu: free the window's GPU targets
            // and the frozen scene.
            if let Some((tid, _)) = self.rview.tex.take() {
                self.render_state.renderer.write().free_texture(&tid);
            }
            self.rview.renderer = None;
            self.rview.frozen = None;
            self.rview.last_key.clear();
            self.rview.size = (0, 0);
            return;
        }
        // The picture is drawn before this UI runs (with the main viewport): a change made here
        // needs one more frame to show.
        let before = self.render_state_key();
        let id = egui::ViewportId::from_hash_of("gnom3d-realistic-render");
        let builder = egui::ViewportBuilder::default().with_title("GNOM3D · Render realista").with_inner_size([1440.0, 820.0]);
        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            if ui.input(|i| i.viewport().close_requested()) {
                self.rview.open = false;
            }
            self.rview.minimized = ui.input(|i| i.viewport().minimized.unwrap_or(false));
            egui::Panel::top("render-top").show(ui, |ui| self.render_top_bar(ui));
            egui::Panel::right("render-camera").resizable(true).default_size(300.0).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.render_camera_panel(ui));
            });
            egui::CentralPanel::no_frame().show(ui, |ui| self.render_picture(ui));
        });
        if self.render_state_key() != before {
            ctx.request_repaint();
        }
    }

    /// Everything the window's settings decide about its picture.
    fn render_state_key(&self) -> String {
        let rv = &self.rview;
        let opts = RenderOptions { frame: 0, time_s: 0.0, ..self.realistic_options() };
        format!("{:?}{opts:?}{}{}{}{}", self.render_camera(&self.view_camera()), rv.open, rv.freeze_gen, rv.max_samples, rv.fps)
    }

    fn render_top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            theme::segmented(
                ui,
                &mut self.rview.mode,
                &[
                    (RenderMode::Realistic, "Realista", "Simulación fotométrica en tiempo real: haces, haze, sombras, reflejos"),
                    (
                        RenderMode::PathTraced,
                        "Fotorrealista",
                        "Path tracing: luz rebotada exacta. Congela la escena y la refina hasta las muestras elegidas",
                    ),
                    (RenderMode::LuxMap, "Lux", "Iluminancia sobre las superficies, solo con la luz del show"),
                    (RenderMode::Clay, "Arcilla", "Luz y sombras sobre material gris neutro, sin haze"),
                    (RenderMode::BeamsOnly, "Haces", "Solo los haces y las lentes sobre negro"),
                    (RenderMode::Wireframe, "Alambre", "Aristas sobre relleno oscuro"),
                ],
            );
            ui.separator();
            ui.label(RichText::new("Calidad").color(theme::MUTED));
            egui::ComboBox::from_id_salt("render-quality").selected_text(quality_name(self.rview.quality)).show_ui(ui, |ui| {
                for q in Quality::ALL {
                    ui.selectable_value(&mut self.rview.quality, q, quality_name(q));
                }
            });
            ui.separator();
            if ui
                .button("Guardar imagen…")
                .on_hover_text("Guarda en PNG la imagen tal como se ve, a la resolución interna del render")
                .clicked()
            {
                self.save_render();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let s = &self.rview.stats;
                let detail = if self.rview.mode == RenderMode::PathTraced {
                    let rt = self.rview.renderer.as_ref().is_some_and(|r| r.path_hardware_active());
                    format!(
                        "{} / {} muestras · {}",
                        s.samples.min(self.rview.max_samples),
                        self.rview.max_samples,
                        if rt { "RT por hardware" } else { "RT por software" }
                    )
                } else {
                    format!("CPU {:.1} ms", s.cpu_ms)
                };
                ui.label(
                    RichText::new(format!("{}×{} · {} luces · {detail}", s.internal_width, s.internal_height, s.active_lights))
                        .color(theme::MUTED),
                );
                if !self.rview.note.is_empty() {
                    ui.label(RichText::new(&self.rview.note).color(theme::status_color(&self.rview.note)));
                }
            });
        });
    }

    fn path_section(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Fotorrealista", true, |ui| {
            let max = self.rview.max_samples;
            let s = self.rview.stats.samples.min(max);
            ui.add(egui::ProgressBar::new(s as f32 / max as f32).text(if s >= max {
                format!("Terminado · {max} muestras")
            } else {
                format!("{s} / {max} muestras")
            }));
            theme::props(ui, "render-path", |ui| {
                theme::prop(ui, "Muestras", |ui| {
                    for (n, tip) in [(64, "Vista previa rápida"), (256, "Buena para revisar"), (1024, "Imagen final, la más limpia")] {
                        ui.selectable_value(&mut self.rview.max_samples, n, n.to_string()).on_hover_text(tip);
                    }
                });
                theme::prop(ui, "Quitar ruido", |ui| {
                    theme::toggle(ui, &mut self.rview.denoise, "Activado")
                        .on_hover_text("Filtro que respeta bordes: imagen limpia desde las primeras muestras; se retira solo al refinarse");
                });
            });
            if ui
                .button("Capturar el show ahora")
                .on_hover_text("Vuelve a tomar la escena (DMX, vídeo, haze) tal como está en este momento y empieza de nuevo")
                .clicked()
            {
                self.rview.refreeze = true;
                self.rview.freeze_gen += 1;
            }
            theme::hint(
                ui,
                "La escena se congela al empezar para que el show en marcha no reinicie el cálculo. Mover la cámara o editar el documento empieza de nuevo.",
            );
        });
    }

    fn render_camera_panel(&mut self, ui: &mut egui::Ui) {
        let path = self.rview.mode == RenderMode::PathTraced;
        if path {
            self.path_section(ui);
        }
        theme::section(ui, "Vista", true, |ui| {
            let cameras: Vec<(ObjectId, String)> = self
                .scene()
                .objects
                .iter()
                .filter(|o| matches!(o.kind, ObjectKind::Camera { .. }))
                .map(|o| (o.id, o.name.clone()))
                .collect();
            if let Source::Scene(id) = self.rview.source
                && !cameras.iter().any(|c| c.0 == id)
            {
                self.rview.source = Source::Free; // the show camera was deleted
            }
            let was = self.rview.source;
            let label = match self.rview.source {
                Source::Viewport => "Igual que el visor".to_string(),
                Source::Free => "Cámara libre".to_string(),
                Source::Scene(id) => cameras.iter().find(|c| c.0 == id).map_or("Cámara libre".into(), |c| c.1.clone()),
            };
            theme::props(ui, "render-view", |ui| {
                theme::prop(ui, "Cámara", |ui| {
                    egui::ComboBox::from_id_salt("render-source").selected_text(label).width(170.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.rview.source, Source::Viewport, "Igual que el visor");
                        ui.selectable_value(&mut self.rview.source, Source::Free, "Cámara libre");
                        for (id, name) in &cameras {
                            ui.selectable_value(&mut self.rview.source, Source::Scene(*id), name);
                        }
                    });
                });
                if was != Source::Free && self.rview.source == Source::Free {
                    // The free camera starts where the window was looking from.
                    let cam = self.render_camera_from(was);
                    self.rview.focal_mm = focal_mm(cam.fov_y_deg).clamp(12.0, 200.0);
                    self.rview.orbit = orbit_from(&cam, fov_deg(self.rview.focal_mm));
                }
                theme::prop(ui, "Objetivo", |ui| {
                    ui.add_enabled(
                        self.rview.source == Source::Free,
                        egui::Slider::new(&mut self.rview.focal_mm, 12.0..=200.0)
                            .logarithmic(true)
                            .custom_formatter(|v, _| format!("{v:.0} mm")),
                    )
                    .on_hover_text(format!(
                        "Distancia focal (equivalente full frame): {:.0}° de campo vertical. Solo en la cámara libre: la del visor y las del show tienen su propio objetivo.",
                        fov_deg(self.rview.focal_mm)
                    ));
                });
            });
            ui.horizontal(|ui| {
                if ui.button("Traer vista del visor").on_hover_text("La cámara libre se coloca donde está la del visor").clicked() {
                    let cam = self.view_camera();
                    self.rview.focal_mm = focal_mm(cam.fov_y_deg).clamp(12.0, 200.0);
                    self.rview.orbit = orbit_from(&cam, fov_deg(self.rview.focal_mm));
                    self.rview.source = Source::Free;
                }
            });
            theme::hint(
                ui,
                "Sobre la imagen: arrastra para girar, con la rueda pulsada o Mayús para desplazar; la rueda acerca. Mover la imagen pasa a la cámara libre.",
            );
        });
        theme::section(ui, "Exposición", true, |ui| {
            theme::props(ui, "render-exposure", |ui| {
                theme::prop(ui, "Modo", |ui| {
                    let mut auto = self.rview.auto_exposure && !path;
                    ui.add_enabled_ui(!path, |ui| {
                        let mut m = auto;
                        theme::segmented(ui, &mut m, &[(false, "Manual", "Exposición fija: la imagen no cambia con el show"), (true, "Auto", "Mide la imagen como una cámara (ponderada al centro, ignora el cielo negro y las lentes) y se adapta en ~0,5 s")]);
                        auto = m;
                    });
                    if !path {
                        self.rview.auto_exposure = auto;
                    }
                });
                if self.rview.auto_exposure && !path {
                    theme::prop(ui, "Compensación", |ui| ev_slider(ui, &mut self.rview.ae_comp, 3.0))
                        .on_hover_text("Más claro (+) o más oscuro (−) que lo que mide la cámara");
                } else {
                    theme::prop(ui, "Exposición", |ui| ev_slider(ui, &mut self.rview.ev, 6.0));
                }
                theme::prop(ui, "Luz de sala", |ui| {
                    let r = ui
                        .add(egui::Slider::new(&mut self.rview.house_lux, 0.0..=100.0).logarithmic(true).smallest_positive(0.5).custom_formatter(|v, _| format!("{v:.1} lx")))
                        .on_hover_text("Luz del recinto sin el show (luna, pantallas de servicio, rebote). 0: negro total; 3: noche de festival; 50+: pabellón con luz. Doble clic: 3 lx.");
                    reset(&r, &mut self.rview.house_lux, 3.0);
                });
            });
            if path {
                theme::hint(ui, "En fotorrealista la exposición es manual: un cambio no reinicia el cálculo.");
            }
        });
        theme::section(ui, "Color", true, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (name, tip, tone, look) in LOOKS {
                    let on = self.rview.tone == tone && self.rview.look == look;
                    if ui.selectable_label(on, name).on_hover_text(tip).clicked() {
                        self.rview.tone = tone;
                        self.rview.look = look;
                    }
                }
            });
            ui.add_space(4.0);
            theme::props(ui, "render-color", |ui| {
                theme::prop(ui, "Balance blancos", |ui| {
                    let r = ui.add(egui::Slider::new(&mut self.rview.look.white_balance_k, 2500.0..=10000.0).step_by(50.0).custom_formatter(|v, _| format!("{v:.0} K")))
                        .on_hover_text("La luz de esta temperatura se ve blanca. 3200 K: el tungsteno se ve blanco y los LED fríos azules. 6500 K: neutro. Doble clic: 6500 K.");
                    reset(&r, &mut self.rview.look.white_balance_k, 6500.0);
                });
                theme::prop(ui, "", |ui| {
                    for (k, name) in [(3200.0, "Tungsteno"), (5600.0, "Día"), (6500.0, "Neutro")] {
                        if ui.small_button(name).clicked() {
                            self.rview.look.white_balance_k = k;
                        }
                    }
                });
                theme::prop(ui, "Contraste", |ui| {
                    let r = ui
                        .add(egui::Slider::new(&mut self.rview.look.contrast, 0.5..=2.0).step_by(0.01))
                        .on_hover_text("Separa sombras y luces alrededor del gris medio; el blanco sigue siendo blanco. Doble clic: 1.");
                    reset(&r, &mut self.rview.look.contrast, 1.0);
                });
                theme::prop(ui, "Saturación", |ui| {
                    let r = ui
                        .add(
                            egui::Slider::new(&mut self.rview.look.saturation, 0.0..=2.0)
                                .custom_formatter(|v, _| format!("{:.0} %", v * 100.0)),
                        )
                        .on_hover_text("Intensidad del color. Doble clic: 100 %.");
                    reset(&r, &mut self.rview.look.saturation, 1.0);
                });
                theme::prop(ui, "Altas luces", |ui| {
                    egui::ComboBox::from_id_salt("render-curve").selected_text(curve_name(self.rview.tone)).width(170.0).show_ui(
                        ui,
                        |ui| {
                            for t in [ToneMapper::Neutral, ToneMapper::Agx, ToneMapper::Aces] {
                                ui.selectable_value(&mut self.rview.tone, t, curve_name(t)).on_hover_text(curve_tip(t));
                            }
                        },
                    );
                });
            });
        });
        theme::section(ui, "Lente", true, |ui| {
            theme::props(ui, "render-lens", |ui| {
                theme::prop(ui, "Halo (bloom)", |ui| {
                    let r = ui.add(theme::percent(&mut self.rview.bloom)).on_hover_text(
                        "Brillo que se abre alrededor de lentes y puntos calientes, como en una lente real. Doble clic: 25 %.",
                    );
                    reset(&r, &mut self.rview.bloom, 0.25);
                });
                theme::prop(ui, "Viñeta", |ui| {
                    let r = ui
                        .add(theme::percent(&mut self.rview.look.vignette))
                        .on_hover_text("Oscurece las esquinas como un objetivo real. Doble clic: 0.");
                    reset(&r, &mut self.rview.look.vignette, 0.0);
                });
            });
        });
        theme::section(ui, "Rendimiento", !path, |ui| {
            theme::props(ui, "render-perf", |ui| {
                theme::prop(ui, "Resolución", |ui| {
                    for (v, name) in [(0.5, "50 %"), (0.75, "75 %"), (1.0, "100 %")] {
                        ui.selectable_value(&mut self.rview.scale, v, name);
                    }
                });
                // Photoreal refines as fast as the GPU allows and then stops: the cap does not apply.
                if self.rview.mode != RenderMode::PathTraced {
                    theme::prop(ui, "Límite fps", |ui| {
                        for (v, name) in [(15, "15"), (30, "30"), (60, "60"), (0, "Sin límite")] {
                            ui.selectable_value(&mut self.rview.fps, v, name);
                        }
                    });
                }
                theme::prop(ui, "Luz de trabajo", |ui| {
                    theme::toggle(ui, &mut self.rview.work_light, "Encendida").on_hover_text(
                        "Luz blanca cenital solo en esta ventana, para ver la escena sin show. No es DMX y no brilla en el haze.",
                    );
                });
            });
            theme::hint(ui, "Con la escena quieta la ventana deja de dibujar y no gasta GPU.");
        });
        ui.add_space(6.0);
        if ui.button("Restablecer ajustes de cámara").clicked() {
            let d = RenderView::default();
            let rv = &mut self.rview;
            (rv.focal_mm, rv.ev, rv.auto_exposure, rv.ae_comp, rv.tone, rv.look, rv.bloom, rv.house_lux) =
                (d.focal_mm, d.ev, d.auto_exposure, d.ae_comp, d.tone, d.look, d.bloom, d.house_lux);
        }
    }

    fn render_picture(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        self.rview.size = (((rect.width() * ppp) as u32).max(16), ((rect.height() * ppp) as u32).max(16));

        // Navigation: drag orbits, middle-drag or Shift+drag pans, wheel zooms. Moving a camera
        // that follows the viewport or a show camera turns it into the free camera from that spot.
        let delta = resp.drag_delta();
        let scroll = if resp.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        let navigating = (resp.dragged() && delta != egui::Vec2::ZERO) || scroll != 0.0;
        if navigating && self.rview.source != Source::Free {
            let cam = self.render_camera_from(self.rview.source);
            self.rview.focal_mm = focal_mm(cam.fov_y_deg).clamp(12.0, 200.0);
            self.rview.orbit = orbit_from(&cam, fov_deg(self.rview.focal_mm));
            self.rview.source = Source::Free;
        }
        self.rview.orbit.fov_y_deg = fov_deg(self.rview.focal_mm);
        let shift = ui.input(|i| i.modifiers.shift);
        if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged() && shift) {
            self.rview.orbit.pan(Vec2::new(delta.x, delta.y), rect.height());
        } else if resp.dragged() {
            self.rview.orbit.rotate(Vec2::new(delta.x, delta.y));
        }
        if scroll != 0.0 {
            self.rview.orbit.zoom(scroll);
        }
        if navigating {
            ui.ctx().request_repaint();
        }

        let Some(r) = &self.rview.renderer else {
            ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
            ui.ctx().request_repaint();
            return;
        };
        let Some(view) = r.output_view() else { return };
        let generation = r.output_generation;
        let rs = &self.render_state;
        let tid = match self.rview.tex {
            Some((tid, g)) if g == generation => tid,
            Some((tid, _)) => {
                rs.renderer.write().update_egui_texture_from_wgpu_texture(&rs.device, view, eframe::wgpu::FilterMode::Linear, tid);
                tid
            }
            None => rs.renderer.write().register_native_texture(&rs.device, view, eframe::wgpu::FilterMode::Linear),
        };
        self.rview.tex = Some((tid, generation));
        ui.painter().image(tid, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        if self.rview.mode == RenderMode::LuxMap {
            lux_legend(ui.painter(), rect);
        }
    }

    fn save_render(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("render.png").save_file() else { return };
        let result = match &self.rview.renderer {
            Some(r) => r.read_output().and_then(|img| img.save(&p).map_err(|e| e.to_string())),
            None => Err("todavía no hay imagen".into()),
        };
        self.rview.note = match result {
            Ok(()) => format!("Guardado {}", p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())),
            Err(e) => format!("Error: no se pudo guardar: {e}"),
        };
    }
}

/// Double click puts a slider back to its default.
fn reset(r: &egui::Response, v: &mut f32, default: f32) {
    if r.double_clicked() {
        *v = default;
    }
}

fn ev_slider(ui: &mut egui::Ui, ev: &mut f32, range: f32) -> egui::Response {
    let r = ui
        .add(egui::Slider::new(ev, -range..=range).step_by(0.1).custom_formatter(|v, _| format!("{v:+.1} EV")))
        .on_hover_text("Doble clic: 0 EV");
    if r.double_clicked() {
        *ev = 0.0;
    }
    r
}

fn curve_name(t: ToneMapper) -> &'static str {
    match t {
        ToneMapper::Neutral => "Neutra (color fiel)",
        ToneMapper::Agx => "Fílmica (AgX)",
        ToneMapper::Aces => "Contraste (ACES)",
    }
}

fn curve_tip(t: ToneMapper) -> &'static str {
    match t {
        ToneMapper::Neutral => {
            "Los colores bajo el blanco quedan tal cual; solo se comprimen las luces muy fuertes. Para juzgar colores de LED."
        }
        ToneMapper::Agx => {
            "Las luces fuertes se van a blanco como en una cámara de cine, sin virar de tono. Más natural en haces saturados."
        }
        ToneMapper::Aces => "Curva de cine con más contraste; los colores muy saturados viran (azul a violeta, rojo a naranja).",
    }
}
