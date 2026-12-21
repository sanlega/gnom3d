//! Show audio: a WAV track played on the default output, kept in step with DMX playback or with
//! incoming timecode by the caller (`AudioOut::seek`). Files are untrusted: headers are checked
//! and sizes bounded.

use crate::TimeCode;
use crate::mtc::fps_count;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use gnom3d_i18n::{t, tf};
use std::sync::{Arc, Mutex};

/// shortcut: the whole track lives in memory (4 bytes a frame), so about 83 min at 48 kHz; stream
/// from disk if longer shows need it.
pub const MAX_FRAMES: usize = 240_000_000;

/// Decoded stereo track (mono is duplicated; channels past the second are dropped).
pub struct Track {
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
}

impl Track {
    pub fn duration_s(&self) -> f64 {
        self.frames.len() as f64 / self.rate as f64
    }
}

/// Reads a RIFF/WAVE file: PCM 16, 24 or 32 bit, or 32-bit float, 1 to 8 channels.
pub fn parse_wav(b: &[u8]) -> Result<Track, String> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err(t!("not a WAV file").into());
    }
    let (mut fmt, mut data) = (None, None);
    let mut at = 12;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &b[at + 8..(at + 8).saturating_add(len).min(b.len())];
        match id {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        at = at.saturating_add(8 + len + (len & 1)); // chunks are padded to even sizes
    }
    let fmt = fmt.filter(|f| f.len() >= 16).ok_or(t!("WAV without a “fmt” header"))?;
    let data = data.ok_or(t!("WAV without data"))?;
    let u16_at = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
    let mut format = u16_at(0);
    let channels = u16_at(2) as usize;
    let rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
    let bits = u16_at(14);
    if format == 0xFFFE && fmt.len() >= 26 {
        format = u16_at(24); // WAVE_FORMAT_EXTENSIBLE: the sub-format GUID starts with the real tag
    }
    if !(1..=8).contains(&channels) || !(8_000..=192_000).contains(&rate) {
        return Err(tf!("Unsupported WAV: {channels} channels at {rate} Hz", channels = channels, rate = rate));
    }
    let to_i16: fn(&[u8]) -> i16 = match (format, bits) {
        (1, 16) => |s| i16::from_le_bytes([s[0], s[1]]),
        (1, 24) => |s| i16::from_le_bytes([s[1], s[2]]),
        (1, 32) => |s| i16::from_le_bytes([s[2], s[3]]),
        (3, 32) => |s| (f32::from_le_bytes([s[0], s[1], s[2], s[3]]).clamp(-1.0, 1.0) * 32767.0) as i16,
        _ => return Err(tf!("Unsupported WAV: format {format} with {bits} bits (use PCM or 32-bit float)", format = format, bits = bits)),
    };
    let frame_bytes = channels * bits as usize / 8;
    let count = data.len() / frame_bytes;
    if count > MAX_FRAMES {
        return Err(tf!("WAV too long (more than {min} min at 48 kHz)", min = MAX_FRAMES / 48_000 / 60));
    }
    let sample = bits as usize / 8;
    let frames = data
        .chunks_exact(frame_bytes)
        .map(|f| {
            let l = to_i16(&f[..sample]);
            let r = if channels > 1 { to_i16(&f[sample..2 * sample]) } else { l };
            [l, r]
        })
        .collect();
    Ok(Track { rate, frames })
}

/// Seconds since 00:00:00:00 (29.97 drop-frame counts dropped frame numbers out).
pub fn timecode_seconds(tc: TimeCode) -> f64 {
    let (h, m, s, f) = (tc.hours as f64, tc.minutes as f64, tc.seconds as f64, tc.frames as f64);
    if tc.kind == 2 {
        let minutes = 60.0 * h + m;
        let frame = (3600.0 * h + 60.0 * m + s) * 30.0 + f - 2.0 * (minutes - (minutes / 10.0).floor());
        return frame * 1001.0 / 30_000.0;
    }
    3600.0 * h + 60.0 * m + s + f / fps_count(tc.kind) as f64
}

/// Playback state shared with the audio callback.
#[derive(Default)]
struct State {
    track: Option<Arc<Track>>,
    /// Position in track frames.
    pos: f64,
    playing: bool,
    /// When the sound card last asked for samples (None before the first buffer).
    last_callback: Option<std::time::Instant>,
    /// The stream reported an error (device unplugged, default device changed…).
    failed: bool,
}

/// Fills interleaved `out` (`channels` per frame) from `track` at `pos`, stepping `step` track
/// frames per output frame with linear interpolation. Returns the new position.
fn render(track: &Track, mut pos: f64, step: f64, out: &mut [f32], channels: usize) -> f64 {
    for frame in out.chunks_exact_mut(channels) {
        let i = pos as usize;
        let s = match (track.frames.get(i), track.frames.get(i + 1)) {
            (Some(a), b) => {
                let b = b.unwrap_or(a);
                let t = (pos - i as f64) as f32;
                [0, 1].map(|c| (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t) / 32768.0)
            }
            _ => [0.0; 2],
        };
        for (c, v) in frame.iter_mut().enumerate() {
            *v = if channels == 1 { (s[0] + s[1]) / 2.0 } else { s.get(c).copied().unwrap_or(0.0) };
        }
        pos += step;
    }
    pos
}

/// Default audio output playing the loaded track. Dropping it stops the sound.
pub struct AudioOut {
    state: Arc<Mutex<State>>,
    pub device_name: String,
    _stream: cpal::Stream,
}

impl AudioOut {
    pub fn open() -> Result<Self, String> {
        let device = cpal::default_host().default_output_device().ok_or(t!("There is no audio output"))?;
        let device_name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
        let supported = device.default_output_config().map_err(|e| tf!("Audio output: {e}", e = e))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let state = Arc::new(Mutex::new(State::default()));
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, state.clone()),
            SampleFormat::I16 => build::<i16>(&device, config, state.clone()),
            SampleFormat::U16 => build::<u16>(&device, config, state.clone()),
            SampleFormat::I32 => build::<i32>(&device, config, state.clone()),
            SampleFormat::F64 => build::<f64>(&device, config, state.clone()),
            other => Err(tf!("Unsupported audio output format ({format})", format = format!("{other:?}"))),
        }?;
        stream.play().map_err(|e| tf!("Audio output: {e}", e = e))?;
        Ok(Self { state, device_name, _stream: stream })
    }

    pub fn set_track(&self, track: Option<Arc<Track>>) {
        if let Ok(mut s) = self.state.lock() {
            *s = State { track, last_callback: s.last_callback, failed: s.failed, ..State::default() };
        }
    }

    /// Plays or pauses, and moves to `seconds` if it is more than `tolerance` away from where the
    /// track is (small drifts are left alone: jumping would click).
    pub fn sync(&self, playing: bool, seconds: f64, tolerance: f64) {
        if let Ok(mut s) = self.state.lock() {
            let rate = s.track.as_ref().map_or(1.0, |t| t.rate as f64);
            if (s.pos / rate - seconds).abs() > tolerance {
                s.pos = (seconds * rate).max(0.0);
            }
            s.playing = playing;
        }
    }

    /// False once the stream errored or the sound card stopped asking for samples: its position
    /// then no longer moves, so it must not drive anything.
    pub fn healthy(&self) -> bool {
        self.state.lock().is_ok_and(|s| !s.failed && s.last_callback.is_none_or(|t| t.elapsed() < std::time::Duration::from_millis(500)))
    }

    pub fn position_s(&self) -> f64 {
        self.state.lock().ok().and_then(|s| s.track.as_ref().map(|t| s.pos / t.rate as f64)).unwrap_or(0.0)
    }
}

fn build<T>(device: &cpal::Device, config: cpal::StreamConfig, state: Arc<Mutex<State>>) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = (config.channels as usize).max(1);
    let rate = config.sample_rate as f64;
    let mut buf = Vec::new();
    let err_state = state.clone();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                buf.clear();
                buf.resize(out.len(), 0.0f32);
                // Never block the audio thread: on contention, play this buffer silent.
                if let Ok(mut s) = state.try_lock() {
                    s.last_callback = Some(std::time::Instant::now());
                    if s.playing
                        && let Some(t) = s.track.clone()
                    {
                        s.pos = render(&t, s.pos, t.rate as f64 / rate, &mut buf, channels);
                    }
                }
                for (o, v) in out.iter_mut().zip(&buf) {
                    *o = T::from_sample(*v);
                }
            },
            move |e| {
                eprintln!("audio: {e}");
                if let Ok(mut s) = err_state.lock() {
                    s.failed = true;
                }
            },
            None,
        )
        .map_err(|e| tf!("Audio output: {e}", e = e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(format: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVE".to_vec();
        b.extend(b"LIST\x03\0\0\0abc\0"); // odd-sized chunk with its pad byte
        b.extend(b"fmt \x10\0\0\0");
        b.extend(format.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * channels as u32 * bits as u32 / 8).to_le_bytes());
        b.extend((channels * bits / 8).to_le_bytes());
        b.extend(bits.to_le_bytes());
        b.extend(b"data");
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    }

    #[test]
    fn wav_files_decode_to_stereo() {
        let mono: Vec<u8> = [1000i16, -2000].iter().flat_map(|s| s.to_le_bytes()).collect();
        let t = parse_wav(&wav(1, 1, 48_000, 16, &mono)).unwrap();
        assert_eq!((t.rate, t.frames.clone()), (48_000, vec![[1000, 1000], [-2000, -2000]]));
        let float: Vec<u8> = [0.5f32, -1.0, 2.0, 0.0].iter().flat_map(|s| s.to_le_bytes()).collect();
        let t = parse_wav(&wav(3, 2, 44_100, 32, &float)).unwrap();
        assert_eq!(t.frames, vec![[16383, -32767], [32767, 0]], "float is clamped");
        let pcm24 = [0x00, 0x00, 0x40, 0xff, 0xff, 0xff];
        assert_eq!(parse_wav(&wav(1, 2, 48_000, 24, &pcm24)).unwrap().frames, vec![[0x4000, -1]]);
        assert!(parse_wav(b"RIFF....WAVEjunk").is_err());
        assert!(parse_wav(&wav(2, 2, 48_000, 4, &[0; 8])).is_err(), "ADPCM is refused");
        assert!(parse_wav(&wav(1, 9, 48_000, 16, &[0; 18])).is_err());
        assert!(parse_wav(&wav(1, 1, 1_000_000, 16, &[0; 2])).is_err());
    }

    #[test]
    fn rendering_resamples_and_stops_at_the_end() {
        let t = Track { rate: 24_000, frames: vec![[0, 0], [16384, -16384]] };
        let mut out = [0.0f32; 8];
        let pos = render(&t, 0.0, 0.5, &mut out, 2); // 24 kHz track on a 48 kHz output
        assert_eq!(pos, 2.0);
        assert_eq!(out, [0.0, 0.0, 0.25, -0.25, 0.5, -0.5, 0.5, -0.5]);
        let mut out = [1.0f32; 2];
        render(&t, 5.0, 1.0, &mut out, 2);
        assert_eq!(out, [0.0, 0.0], "past the end is silence");
        let mut mono = [0.0f32; 1];
        render(&Track { rate: 48_000, frames: vec![[16384, 0]] }, 0.0, 1.0, &mut mono, 1);
        assert_eq!(mono, [0.25]);
    }

    /// Needs a sound card: `cargo test -p gnom3d-artnet -- --ignored`. Plays 1 s of near-silence.
    #[test]
    #[ignore]
    fn the_default_output_plays_and_follows_seeks() {
        let out = AudioOut::open().unwrap();
        out.set_track(Some(Arc::new(Track { rate: 44_100, frames: vec![[1, 1]; 44_100 * 10] })));
        out.sync(true, 2.0, 0.15);
        std::thread::sleep(std::time::Duration::from_millis(500));
        let p = out.position_s();
        assert!((2.3..2.8).contains(&p), "plays in real time from the seek: {p}");
        out.sync(false, p, 0.15);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!((out.position_s() - p).abs() < 0.1, "paused");
    }

    #[test]
    fn timecode_to_seconds() {
        let tc = |h, m, s, f, kind| TimeCode { hours: h, minutes: m, seconds: s, frames: f, kind };
        assert_eq!(timecode_seconds(tc(1, 2, 3, 12, 1)), 3723.48);
        assert_eq!(timecode_seconds(tc(0, 0, 1, 12, 0)), 1.5);
        // 29.97 DF: 00:10:00;00 is frame 17982, exactly 600 s × 29.97.
        assert!((timecode_seconds(tc(0, 10, 0, 0, 2)) - 17_982.0 * 1001.0 / 30_000.0).abs() < 1e-9);
        assert!((timecode_seconds(tc(0, 1, 0, 2, 2)) - 1800.0 * 1001.0 / 30_000.0).abs() < 1e-9, "01:00;02 follows 00:59;29");
    }
}
