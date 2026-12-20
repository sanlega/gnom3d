//! GPU time per render pass from timestamp queries, for profiling. Only exists when the device has
//! `TIMESTAMP_QUERY`; reading it back blocks, so callers use it in benchmarks and profile mode only.

pub const STAGES: [&str; 8] = ["shadows", "scene", "volume", "bloom", "tonemap", "taa", "screen_space", "splats"];

pub struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    period_ns: f32,
    /// Stages that wrote both timestamps in the last frame.
    pub written: [bool; STAGES.len()],
}

impl GpuTimer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let count = STAGES.len() as u32 * 2;
        let size = count as u64 * 8;
        Some(Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("pass timer"), ty: wgpu::QueryType::Timestamp, count }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass timer resolve"),
                size,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass timer read"),
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            period_ns: queue.get_timestamp_period(),
            written: [false; STAGES.len()],
        })
    }

    /// Timestamp writes for a pass: the start of `stage` when `first`, its end when `last`.
    pub fn writes(&self, stage: usize, first: bool, last: bool) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        (first || last).then_some(wgpu::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: first.then_some(stage as u32 * 2),
            end_of_pass_write_index: last.then_some(stage as u32 * 2 + 1),
        })
    }

    pub fn resolve(&self, enc: &mut wgpu::CommandEncoder) {
        enc.resolve_query_set(&self.set, 0..STAGES.len() as u32 * 2, &self.resolve, 0);
        enc.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, self.resolve.size());
    }

    /// Milliseconds per stage of the last submitted frame (0 for a stage that did not run). Blocks.
    pub fn read(&self, device: &wgpu::Device) -> [f32; STAGES.len()] {
        let slice = self.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let mut out = [0.0; STAGES.len()];
        if let Ok(data) = slice.get_mapped_range() {
            let ts: &[u64] = bytemuck::cast_slice(&data);
            for (i, o) in out.iter_mut().enumerate() {
                if self.written[i] && ts[i * 2 + 1] > ts[i * 2] {
                    *o = (ts[i * 2 + 1] - ts[i * 2]) as f32 * self.period_ns / 1e6;
                }
            }
        }
        self.read.unmap();
        out
    }
}
