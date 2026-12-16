//! Frame profiler for the live app: with `GNOM3D_PROFILE=1` it prints, every 2 s, the frame rate and
//! where each frame's time went (stages marked in order). `GNOM3D_PROFILE=gpu` also waits for the GPU
//! after rendering, to show its time, at the cost of the CPU/GPU overlap (so a lower frame rate).
//! Off by default; then `mark` does nothing.

use std::time::Instant;

pub struct Profiler {
    on: bool,
    gpu: bool,
    frame_start: Instant,
    last: Instant,
    window: Instant,
    frames: u32,
    worst_ms: f64,
    stages: Vec<(&'static str, f64)>,
}

impl Profiler {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            on: std::env::var_os("GNOM3D_PROFILE").is_some(),
            gpu: std::env::var("GNOM3D_PROFILE").is_ok_and(|v| v == "gpu"),
            frame_start: now,
            last: now,
            window: now,
            frames: 0,
            worst_ms: 0.0,
            stages: Vec::new(),
        }
    }

    /// Whether to wait for the GPU and time it as its own stage.
    pub fn gpu_wait(&self) -> bool {
        self.gpu
    }

    /// Start of a frame: what happened since the last mark (egui paint, present, vsync) is "egui+present".
    pub fn begin_frame(&mut self) {
        if !self.on {
            return;
        }
        let now = Instant::now();
        if self.frames > 0 {
            self.add("egui+present", (now - self.last).as_secs_f64());
            self.worst_ms = self.worst_ms.max((now - self.frame_start).as_secs_f64() * 1000.0);
        }
        self.frames += 1;
        self.frame_start = now;
        self.last = now;
        let window = (now - self.window).as_secs_f64();
        if window >= 2.0 && self.frames > 1 {
            let n = (self.frames - 1) as f64;
            let parts: Vec<String> = self.stages.iter().map(|(k, v)| format!("{k} {:.2}", v / n * 1000.0)).collect();
            eprintln!("[profile] {:.1} fps, worst {:.1} ms | {}", n / window, self.worst_ms, parts.join(" | "));
            self.stages.clear();
            self.frames = 1;
            self.worst_ms = 0.0;
            self.window = now;
        }
    }

    /// Time since the previous mark goes to `stage`.
    pub fn mark(&mut self, stage: &'static str) {
        if !self.on {
            return;
        }
        let now = Instant::now();
        self.add(stage, (now - self.last).as_secs_f64());
        self.last = now;
    }

    fn add(&mut self, stage: &'static str, secs: f64) {
        match self.stages.iter_mut().find(|(k, _)| *k == stage) {
            Some((_, v)) => *v += secs,
            None => self.stages.push((stage, secs)),
        }
    }
}
