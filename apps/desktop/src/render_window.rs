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
        Look { white_balance_k: 6500.0, contrast: 1.0, saturation: 1.0, vignette: 0.0, ae_compensation_ev: 0.0 },
    ),
    (
        "Cine",
        "Cámara de cine: las luces fuertes se van a blanco con suavidad, algo más de contraste",
        ToneMapper::Agx,
        Look { white_balance_k: 6000.0, contrast: 1.15, saturation: 1.2, vignette: 0.2, ae_compensation_ev: 0.0 },
    ),
    (
        "Foto concierto",
        "Negros profundos, color intenso y viñeta, como una foto de festival",
        ToneMapper::Agx,
        Look { white_balance_k: 5600.0, contrast: 1.35, saturation: 1.4, vignette: 0.35, ae_compensation_ev: -0.3 },
    ),
    (
        "Televisión",
        "Cámara de broadcast balanceada a 5600 K: imagen limpia y brillante",
        ToneMapper::Aces,
        Look { white_balance_k: 5600.0, contrast: 0.95, saturation: 1.05, vignette: 0.0, ae_compensation_ev: 0.3 },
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
    last_render: Option<Instant>,
    /// What the last frame showed; a different key means draw again.
    last_key: String,
    /// Frames still to draw after a change, while TAA and the auto exposure settle.
    settle: u32,
    /// Path tracing: the scene as it was when the refinement started, and the document revision.
    frozen: Option<(Scene, u64, f32)>,
    refreeze: bool,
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
            size: (1280, 720),
            stats: FrameStats::default(),
            source: Source::Viewport,
            orbit: Orbit::default(),
            focal_mm: 35.0,
            ev: 0.0,
            auto_exposure: false,
            tone: ToneMapper::default(),
            look: Look::default(),
            bloom: 0.25,
            scale: 1.0,
            fps: 30,
            max_samples: 256,
            denoise: true,
            last_render: None,
            last_key: String::new(),
            settle: 0,
            frozen: None,
            refreeze: false,
            minimized: false,
            note: String::new(),
        }
    }
}

/// Vertical field of view of a full-frame (24 mm high) lens.
fn fov_deg(focal_mm: f32) -> f32 {
    (2.0 * (12.0 / focal_mm).atan()).to_degrees()
}

/// Orbit camera that sees what `cam` sees.
fn orbit_from(cam: &Camera) -> Orbit {
    let d = cam.eye - cam.target;
    let dist = d.length().max(0.5);
    let n = d / dist;
    Orbit {
        target: cam.target,
        yaw: n.x.atan2(n.z),
        pitch: n.y.clamp(-1.0, 1.0).asin().clamp(-1.5, 1.5),
        distance: dist,
        view: View::Perspective,
    }
}

/// Frames drawn after the last change: TAA settles in ~24, the auto exposure in ~1.5 s.
const SETTLE_FRAMES: u32 = 50;

impl App {
    /// Camera of the render window, given the viewport's.
    fn render_camera(&self, viewport: &Camera) -> Camera {
        let rv = &self.rview;
        let lens = |mut c: Camera| {
            if c.ortho_height.is_none() {
                c.fov_y_deg = fov_deg(rv.focal_mm);
            }
            c
        };
        match rv.source {
            Source::Viewport => lens(*viewport),
            Source::Free => lens(rv.orbit.camera()),
            Source::Scene(id) => {
                let sc = self.scene();
                sc.get(id).and_then(|o| Camera::from_object(sc, o)).unwrap_or_else(|| lens(rv.orbit.camera()))
            }
        }
    }

    fn realistic_options(&self) -> RenderOptions {
        let rv = &self.rview;
        let (w, h) = rv.size;
        let s = rv.scale.clamp(0.25, 1.0);
        RenderOptions {
            mode: rv.mode,
            quality: rv.quality,
            width: ((w as f32 * s) as u32).max(16),
            height: ((h as f32 * s) as u32).max(16),
            exposure: DEFAULT_EXPOSURE * rv.ev.exp2(),
            auto_exposure: rv.auto_exposure,
            tone_mapper: rv.tone,
            look: rv.look,
            bloom: rv.bloom * 0.2,
            ..self.render_options()
        }
    }

    /// Draws the render window's picture when it needs it. `dynamic` = the scene changes by itself
    /// this frame (DMX, motion, haze, media). Returns how soon it wants the next frame, if at all.
    pub(crate) fn render_realistic(&mut self, view_scene: &Scene, viewport_cam: &Camera, dynamic: bool) -> Option<Duration> {
        if !self.rview.open || self.rview.minimized {
            return None;
        }
        let cam = self.render_camera(viewport_cam);
        let mut opts = self.realistic_options();
        let revision = self.mcp.session.doc.revision;
        let path = opts.mode == RenderMode::PathTraced;
        if path {
            // Refine a still: the scene as it was when the refinement started. Editing the show,
            // or the button in the panel, takes a new one.
            let stale = self.rview.frozen.as_ref().is_none_or(|(_, rev, _)| *rev != revision);
            if stale || self.rview.refreeze {
                self.rview.frozen = Some((view_scene.clone(), revision, opts.time_s));
                self.rview.refreeze = false;
            }
            let t = self.rview.frozen.as_ref().map_or(0.0, |f| f.2);
            opts = RenderOptions {
                selected: Vec::new(),
                path_spp: 1,
                path_max_samples: self.rview.max_samples,
                path_denoise: self.rview.denoise,
                time_s: t,
                ..opts
            };
        } else {
            self.rview.frozen = None;
        }
        let key = format!("{cam:?}{:?}{revision}", RenderOptions { frame: 0, time_s: 0.0, ..opts.clone() });
        let changed = key != self.rview.last_key;
        let refining = path && self.rview.stats.samples < self.rview.max_samples;
        if !(changed || refining || self.rview.settle > 0 || (dynamic && !path)) {
            return None;
        }
        // Frame cap, also while the camera moves (the path tracer is paced by the GPU instead).
        let period = Duration::from_secs_f32(1.0 / self.rview.fps.max(1) as f32);
        if !path
            && self.rview.fps > 0
            && let Some(left) = self.rview.last_render.map(|t| period.saturating_sub(t.elapsed())).filter(|d| !d.is_zero())
        {
            return Some(left);
        }
        if changed {
            self.rview.last_key = key;
            self.rview.settle = SETTLE_FRAMES;
        }
        self.rview.last_render = Some(Instant::now());
        self.rview.settle = self.rview.settle.saturating_sub(1);
        let rs = &self.render_state;
        let r = self.rview.renderer.get_or_insert_with(|| Renderer::new(rs.device.clone(), rs.queue.clone()));
        let scene = if path { self.rview.frozen.as_ref().map_or(view_scene, |f| &f.0) } else { view_scene };
        self.rview.stats = r.render(scene, &cam, &opts);
        if path {
            (self.rview.stats.samples < self.rview.max_samples).then_some(Duration::ZERO)
        } else {
            (self.rview.settle > 0 || dynamic).then_some(if self.rview.fps > 0 { period } else { Duration::ZERO })
        }
    }

    /// Separate OS window with the full simulation and a camera of its own.
    pub(crate) fn render_window(&mut self, ctx: &egui::Context) {
        if !self.rview.open {
            return;
        }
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
        if !self.rview.open {
            // Free the window's GPU targets and the frozen scene.
            if let Some((tid, _)) = self.rview.tex.take() {
                self.render_state.renderer.write().free_texture(&tid);
            }
            self.rview.renderer = None;
            self.rview.frozen = None;
            self.rview.last_key.clear();
        }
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
            if ui.button("Guardar imagen…").on_hover_text("Guarda en PNG lo que se ve ahora, a la resolución de la ventana").clicked() {
                self.save_render();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let s = &self.rview.stats;
                let detail = if self.rview.mode == RenderMode::PathTraced {
                    format!("{} / {} muestras", s.samples, self.rview.max_samples)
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

    fn render_camera_panel(&mut self, ui: &mut egui::Ui) {
        let path = self.rview.mode == RenderMode::PathTraced;
        theme::section(ui, "Vista", true, |ui| {
            let cameras: Vec<(ObjectId, String)> = self
                .scene()
                .objects
                .iter()
                .filter(|o| matches!(o.kind, ObjectKind::Camera { .. }))
                .map(|o| (o.id, o.name.clone()))
                .collect();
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
                let scene_cam = matches!(self.rview.source, Source::Scene(_));
                theme::prop(ui, "Objetivo", |ui| {
                    ui.add_enabled(
                        !scene_cam,
                        egui::Slider::new(&mut self.rview.focal_mm, 12.0..=200.0)
                            .logarithmic(true)
                            .custom_formatter(|v, _| format!("{v:.0} mm")),
                    )
                    .on_hover_text(format!(
                        "Distancia focal (equivalente full frame): {:.0}° de campo vertical",
                        fov_deg(self.rview.focal_mm)
                    ));
                });
            });
            ui.horizontal(|ui| {
                if ui.button("Traer vista del visor").on_hover_text("La cámara libre se coloca donde está la del visor").clicked() {
                    self.rview.orbit = orbit_from(&self.view_camera());
                    self.rview.source = Source::Free;
                }
            });
            theme::hint(
                ui,
                "Sobre la imagen: arrastra con el botón izquierdo para girar, con el derecho o la rueda pulsada para desplazar; la rueda acerca.",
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
                    theme::prop(ui, "Compensación", |ui| ev_slider(ui, &mut self.rview.look.ae_compensation_ev, 3.0))
                        .on_hover_text("Más claro (+) o más oscuro (−) que lo que mide la cámara");
                    theme::prop(ui, "Base", |ui| ev_slider(ui, &mut self.rview.ev, 6.0))
                        .on_hover_text("La exposición automática se mueve hasta 4 pasos alrededor de este valor");
                } else {
                    theme::prop(ui, "Exposición", |ui| ev_slider(ui, &mut self.rview.ev, 6.0));
                }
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
                    ui.add(egui::Slider::new(&mut self.rview.look.white_balance_k, 2500.0..=10000.0).step_by(50.0).custom_formatter(|v, _| format!("{v:.0} K")))
                        .on_hover_text("La luz de esta temperatura se ve blanca. 3200 K: el tungsteno se ve blanco y los LED fríos azules. 6500 K: neutro.");
                });
                theme::prop(ui, "", |ui| {
                    for (k, name) in [(3200.0, "Tungsteno"), (5600.0, "Día"), (6500.0, "Neutro")] {
                        if ui.small_button(name).clicked() {
                            self.rview.look.white_balance_k = k;
                        }
                    }
                });
                theme::prop(ui, "Contraste", |ui| ui.add(egui::Slider::new(&mut self.rview.look.contrast, 0.5..=2.0).step_by(0.01)));
                theme::prop(ui, "Saturación", |ui| {
                    ui.add(
                        egui::Slider::new(&mut self.rview.look.saturation, 0.0..=2.0)
                            .custom_formatter(|v, _| format!("{:.0} %", v * 100.0)),
                    )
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
                theme::prop(ui, "Halo (bloom)", |ui| ui.add(theme::percent(&mut self.rview.bloom)))
                    .on_hover_text("Brillo que se abre alrededor de lentes y puntos calientes, como en una lente real");
                theme::prop(ui, "Viñeta", |ui| ui.add(theme::percent(&mut self.rview.look.vignette)));
            });
        });
        if path {
            theme::section(ui, "Fotorrealista", true, |ui| {
                let s = self.rview.stats.samples;
                ui.add(
                    egui::ProgressBar::new(s as f32 / self.rview.max_samples as f32)
                        .text(format!("{s} / {} muestras", self.rview.max_samples)),
                );
                theme::props(ui, "render-path", |ui| {
                    theme::prop(ui, "Muestras", |ui| {
                        for n in [64, 256, 1024] {
                            ui.selectable_value(&mut self.rview.max_samples, n, n.to_string());
                        }
                    });
                    theme::prop(ui, "Quitar ruido", |ui| {
                        theme::toggle(ui, &mut self.rview.denoise, "Activado").on_hover_text(
                            "Filtro que respeta bordes: imagen limpia desde las primeras muestras; se retira solo al refinarse",
                        );
                    });
                });
                if ui
                    .button("Capturar el show ahora")
                    .on_hover_text("Vuelve a tomar la escena (DMX, vídeo, haze) tal como está en este momento")
                    .clicked()
                {
                    self.rview.refreeze = true;
                }
                theme::hint(
                    ui,
                    "La escena se congela al empezar para que el show en marcha no reinicie el cálculo. Editar el documento la vuelve a tomar.",
                );
            });
        }
        theme::section(ui, "Rendimiento", !path, |ui| {
            theme::props(ui, "render-perf", |ui| {
                theme::prop(ui, "Resolución", |ui| {
                    for (v, name) in [(0.5, "50 %"), (0.75, "75 %"), (1.0, "100 %")] {
                        ui.selectable_value(&mut self.rview.scale, v, name);
                    }
                });
                theme::prop(ui, "Límite fps", |ui| {
                    for (v, name) in [(15, "15"), (30, "30"), (60, "60"), (0, "Sin límite")] {
                        ui.selectable_value(&mut self.rview.fps, v, name);
                    }
                });
                theme::prop(ui, "Luz de trabajo", |ui| {
                    theme::toggle(ui, &mut self.work_light, "Encendida")
                        .on_hover_text("Luz blanca cenital para ver la escena sin show. No es DMX y no brilla en el haze.");
                });
            });
            theme::hint(ui, "Con la escena quieta la ventana deja de dibujar y no gasta GPU.");
        });
        ui.add_space(6.0);
        if ui.button("Restablecer ajustes de cámara").clicked() {
            let d = RenderView::default();
            let rv = &mut self.rview;
            (rv.focal_mm, rv.ev, rv.auto_exposure, rv.tone, rv.look, rv.bloom) =
                (d.focal_mm, d.ev, d.auto_exposure, d.tone, d.look, d.bloom);
        }
    }

    fn render_picture(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        self.rview.size = (((rect.width() * ppp) as u32).max(16), ((rect.height() * ppp) as u32).max(16));

        // Navigation: left-drag orbit, right/middle-drag pan, wheel zoom. Moving a camera that
        // follows the viewport or a show camera turns it into the free camera from that spot.
        let delta = resp.drag_delta();
        let scroll = if resp.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        let navigating = (resp.dragged() && delta != egui::Vec2::ZERO) || scroll != 0.0;
        if navigating && self.rview.source != Source::Free {
            let cam = self.render_camera(&self.view_camera());
            self.rview.orbit = orbit_from(&cam);
            self.rview.source = Source::Free;
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            self.rview.orbit.rotate(Vec2::new(delta.x, delta.y));
        } else if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            self.rview.orbit.pan(Vec2::new(delta.x, delta.y), rect.height());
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
