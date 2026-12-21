//! SMPTE Linear Timecode (LTC, SMPTE 12M) decoding from audio samples (`f32`), plus a passive
//! `cpal` audio input receiver.
//!
//! Receive only: GNOM3D never opens audio outputs or transmits LTC.

use crate::mtc::{fps_count, is_valid_timecode};
use crate::{InputState, TimeCode, TimeCodeSource};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample};
use gnom3d_i18n::{t, tf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// SMPTE 12M 16-bit forward sync word (bits 64..=79: `0011 1111 1111 1101`).
pub const SYNC_WORD: u16 = 0x3FFD;

/// Maximum input channels monitored simultaneously for LTC (covers mono, stereo L/R split, and
/// multi-channel USB interfaces without wasting CPU on huge virtual matrices).
const MAX_CHANNELS: usize = 8;

/// Decode an 80-bit SMPTE 12M LTC frame (bits 0..=79 in transmission order, LSB-first per BCD
/// digit) given the measured frame rate in frames/second.
///
/// Validates the sync word (`0x3FFD`), BCD digit bounds (`0..=9`, `0..=5`, `0..=2`), and timecode
/// range for the detected rate (drop-frame flag at bit 10 selects `29.97 DF`).
pub fn decode_frame(bits: &[u8; 80], measured_fps: f32) -> Option<TimeCode> {
    let mut sync = 0u16;
    for &b in &bits[64..80] {
        sync = (sync << 1) | ((b & 1) as u16);
    }
    if sync != SYNC_WORD {
        return None;
    }

    let bcd = |start: usize, len: usize| -> u8 {
        let mut v = 0u8;
        for i in 0..len {
            v |= (bits[start + i] & 1) << i;
        }
        v
    };

    let f_units = bcd(0, 4);
    let f_tens = bcd(8, 2);
    let drop_frame = (bits[10] & 1) != 0;
    let s_units = bcd(16, 4);
    let s_tens = bcd(24, 3);
    let m_units = bcd(32, 4);
    let m_tens = bcd(40, 3);
    let h_units = bcd(48, 4);
    let h_tens = bcd(56, 2);

    if f_units > 9 || f_tens > 2 || s_units > 9 || s_tens > 5 || m_units > 9 || m_tens > 5 || h_units > 9 || h_tens > 2 {
        return None;
    }

    let frames = f_tens * 10 + f_units;
    let seconds = s_tens * 10 + s_units;
    let minutes = m_tens * 10 + m_units;
    let hours = h_tens * 10 + h_units;

    let kind = if drop_frame {
        2
    } else if measured_fps < 24.5 {
        0
    } else if measured_fps < 27.5 {
        1
    } else {
        3
    };

    let tc = TimeCode { hours, minutes, seconds, frames, kind };
    is_valid_timecode(tc).then_some(tc)
}

/// Encode a [`TimeCode`] into an 80-bit SMPTE 12M LTC frame (bits 0..=79, including drop-frame
/// flag, polarity correction bit and `0x3FFD` sync word).
pub fn encode_frame(tc: TimeCode) -> [u8; 80] {
    let mut bits = [0u8; 80];
    let mut put = |start: usize, len: usize, val: u8| {
        for i in 0..len {
            bits[start + i] = (val >> i) & 1;
        }
    };
    put(0, 4, tc.frames % 10);
    put(8, 2, tc.frames / 10);
    put(16, 4, tc.seconds % 10);
    put(24, 3, tc.seconds / 10);
    put(32, 4, tc.minutes % 10);
    put(40, 3, tc.minutes / 10);
    put(48, 4, tc.hours % 10);
    put(56, 2, tc.hours / 10);
    bits[10] = u8::from(tc.kind == 2);

    for i in 0..16 {
        bits[64 + i] = ((SYNC_WORD >> (15 - i)) & 1) as u8;
    }

    // SMPTE 12M bi-phase mark polarity correction bit keeps even number of `0` bits per frame
    // (bit 59 for EBU 25 fps, bit 27 for 24/29.97/30 fps).
    let ones: usize = bits.iter().map(|&b| b as usize).sum();
    if !ones.is_multiple_of(2) {
        let pol_bit = if tc.kind == 1 { 59 } else { 27 };
        bits[pol_bit] = 1;
    }
    bits
}

/// Pure SMPTE LTC biphase-mark decoder over `f32` audio samples.
///
/// Polarity-independent, tracks slow DC offset and bit period across 24 / 25 / 29.97 DF / 30 fps
/// at standard audio sample rates (44.1 kHz, 48 kHz, 96 kHz, etc.).
#[derive(Debug, Clone)]
pub struct LtcDecoder {
    sample_rate: f32,
    sample_idx: u64,
    dc: f32,
    env: f32,
    polarity: Option<bool>,
    last_edge: Option<u64>,
    bit_period: f32,
    half_bit: bool,
    first_half_dt: f32,
    ring_bits: [u8; 80],
    ring_pos: [u64; 80],
    ring_head: usize,
    bits_seen: usize,
    sync_reg: u16,
}

impl LtcDecoder {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(8_000.0);
        Self {
            sample_rate: sr,
            sample_idx: 0,
            dc: 0.0,
            env: 0.0,
            polarity: None,
            last_edge: None,
            // Start at 25 fps (2000 bps): its 0.75*T threshold separates short and long pulses for
            // every SMPTE rate from 24 to 30 fps immediately on the first bit.
            bit_period: sr / (25.0 * 80.0),
            half_bit: false,
            first_half_dt: 0.0,
            ring_bits: [0; 80],
            ring_pos: [0; 80],
            ring_head: 0,
            bits_seen: 0,
            sync_reg: 0,
        }
    }

    /// Feed a single mono `f32` sample (`-1.0..=1.0`). Returns `Some(TimeCode)` at the closing
    /// edge of bit 79 whenever a valid 80-bit LTC frame finishes decoding.
    pub fn push_sample(&mut self, sample: f32) -> Option<TimeCode> {
        self.sample_idx = self.sample_idx.wrapping_add(1);
        if !sample.is_finite() {
            return None;
        }
        // Slow DC-offset tracker + adaptive Schmitt trigger threshold.
        self.dc += 0.0015 * (sample - self.dc);
        let s = sample - self.dc;
        self.env = (self.env * 0.9995).max(s.abs());
        let th = (self.env * 0.08).clamp(0.002, 0.05);

        let next_pol = if s > th {
            Some(true)
        } else if s < -th {
            Some(false)
        } else {
            // Reset polarity after sustained silence so the first edge of a new burst starts cleanly.
            let max_p = self.sample_rate / 1800.0;
            if self.last_edge.is_some_and(|e| self.sample_idx.saturating_sub(e) as f32 > max_p * 4.0) {
                self.polarity = None;
                self.half_bit = false;
            }
            return None;
        };

        let pol = next_pol?;
        match self.polarity {
            None => {
                self.polarity = Some(pol);
                self.last_edge = Some(self.sample_idx);
                return None;
            }
            Some(prev) if prev == pol => return None,
            Some(_) => self.polarity = Some(pol),
        }

        let prev_edge = self.last_edge.replace(self.sample_idx)?;
        let dt = self.sample_idx.saturating_sub(prev_edge) as f32;

        // Valid LTC bit rates span ~1920 bps (24 fps) to ~2400 bps (30 fps), with tolerance.
        let min_p = self.sample_rate / 2600.0;
        let max_p = self.sample_rate / 1800.0;
        if dt < min_p * 0.3 || dt > max_p * 1.4 {
            self.half_bit = false;
            return None;
        }

        let threshold = self.bit_period * 0.75;
        if dt >= threshold {
            // Long interval: `0` bit (always ends on a bit boundary).
            self.bit_period = (self.bit_period * 0.9 + dt * 0.1).clamp(min_p, max_p);
            self.half_bit = false;
            self.push_bit(0, self.sample_idx)
        } else if !self.half_bit {
            // First half of a `1` bit.
            self.half_bit = true;
            self.first_half_dt = dt;
            None
        } else {
            // Second half of a `1` bit.
            let full = self.first_half_dt + dt;
            self.bit_period = (self.bit_period * 0.9 + full * 0.1).clamp(min_p, max_p);
            self.half_bit = false;
            self.push_bit(1, self.sample_idx)
        }
    }

    /// Feed a slice of mono `f32` samples and collect every decoded [`TimeCode`].
    pub fn feed(&mut self, samples: &[f32]) -> Vec<TimeCode> {
        let mut out = Vec::new();
        for &s in samples {
            if let Some(tc) = self.push_sample(s) {
                out.push(tc);
            }
        }
        out
    }

    fn push_bit(&mut self, bit: u8, at_sample: u64) -> Option<TimeCode> {
        self.ring_bits[self.ring_head] = bit;
        self.ring_pos[self.ring_head] = at_sample;
        self.ring_head = (self.ring_head + 1) % 80;
        self.bits_seen = (self.bits_seen + 1).min(80);
        self.sync_reg = (self.sync_reg << 1) | (bit as u16);

        if self.bits_seen == 80 && self.sync_reg == SYNC_WORD {
            let mut frame = [0u8; 80];
            for (i, slot) in frame.iter_mut().enumerate() {
                *slot = self.ring_bits[(self.ring_head + i) % 80];
            }
            let first = self.ring_pos[self.ring_head];
            let last = self.ring_pos[(self.ring_head + 79) % 80];
            let span = last.saturating_sub(first);
            // `span` covers 79 bit periods (79 / 80 of one frame).
            let measured_fps =
                if span > 0 { self.sample_rate * (79.0 / 80.0) / span as f32 } else { self.sample_rate / (80.0 * self.bit_period) };
            return decode_frame(&frame, measured_fps);
        }
        None
    }
}

/// Nominal frames per second for a SMPTE `kind` (`0..=3`), used when synthesizing test LTC.
pub fn nominal_fps(kind: u8) -> f64 {
    match kind {
        0 => 24.0,
        1 => 25.0,
        2 => 30_000.0 / 1001.0,
        _ => fps_count(kind) as f64,
    }
}

/// List available audio input device names. Does not open any stream.
pub fn list_input_devices() -> Result<Vec<String>, String> {
    let host = cpal::default_host();
    let devices = host.input_devices().map_err(format_cpal_error)?;
    let mut names = Vec::new();
    for d in devices {
        if let Ok(desc) = d.description() {
            let name = desc.name().to_string();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

fn format_cpal_error(err: cpal::Error) -> String {
    match err.kind() {
        ErrorKind::PermissionDenied => t!("No permission to use the audio input. Check the system's microphone permissions.").into(),
        ErrorKind::DeviceBusy => t!("The audio input is in use by another application.").into(),
        ErrorKind::DeviceNotAvailable => t!("The selected audio input is not available.").into(),
        ErrorKind::UnsupportedConfig | ErrorKind::UnsupportedOperation => {
            tf!("The audio device does not support a compatible capture: {err}", err = err)
        }
        _ => tf!("Audio error: {err}", err = err),
    }
}

/// Active audio input stream decoding LTC into [`InputState`]. Dropping it stops audio capture.
pub struct LtcReceiver {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    stream_error: Arc<Mutex<Option<String>>>,
    _stream: cpal::Stream,
}

impl LtcReceiver {
    /// Open the named audio input device and feed decoded LTC into `state` under
    /// [`TimeCodeSource::Ltc`]. Decodes each input channel (up to 8) independently so LTC works
    /// whether wired to Left, Right or mono.
    pub fn open(device_name: &str, state: Arc<Mutex<InputState>>) -> Result<Self, String> {
        let host = cpal::default_host();
        let mut devices = host.input_devices().map_err(format_cpal_error)?;
        let device = devices
            .find(|d| d.description().ok().is_some_and(|desc| desc.name() == device_name))
            .ok_or_else(|| tf!("The audio input “{name}” is no longer available.", name = device_name))?;

        let supported = device.default_input_config().map_err(format_cpal_error)?;
        let sample_rate = supported.sample_rate();
        let channels = supported.channels();
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();

        let stream_error = Arc::new(Mutex::new(None));
        let stream = match sample_format {
            SampleFormat::F32 => build_input_stream::<f32>(&device, config, state, stream_error.clone()),
            SampleFormat::I16 => build_input_stream::<i16>(&device, config, state, stream_error.clone()),
            SampleFormat::U16 => build_input_stream::<u16>(&device, config, state, stream_error.clone()),
            SampleFormat::I32 => build_input_stream::<i32>(&device, config, state, stream_error.clone()),
            SampleFormat::U32 => build_input_stream::<u32>(&device, config, state, stream_error.clone()),
            SampleFormat::I8 => build_input_stream::<i8>(&device, config, state, stream_error.clone()),
            SampleFormat::U8 => build_input_stream::<u8>(&device, config, state, stream_error.clone()),
            SampleFormat::F64 => build_input_stream::<f64>(&device, config, state, stream_error.clone()),
            other => Err(tf!("Unsupported audio format ({format}).", format = format!("{other:?}"))),
        }?;

        stream.play().map_err(format_cpal_error)?;
        Ok(Self { device_name: device_name.to_string(), sample_rate, channels, stream_error, _stream: stream })
    }

    /// Last asynchronous audio stream error (for example if the device was unplugged), if any.
    pub fn error(&self) -> Option<String> {
        self.stream_error.lock().ok().and_then(|e| e.clone())
    }
}

fn build_input_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    state: Arc<Mutex<InputState>>,
    stream_error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let total_channels = (config.channels as usize).max(1);
    let active_channels = total_channels.min(MAX_CHANNELS);
    let mut decoders: Vec<LtcDecoder> = (0..active_channels).map(|_| LtcDecoder::new(config.sample_rate as f32)).collect();

    let err_slot = stream_error;
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let mut latest: Option<TimeCode> = None;
                for frame in data.chunks_exact(total_channels) {
                    for (ch, dec) in decoders.iter_mut().enumerate() {
                        let s = f32::from_sample(frame[ch]);
                        if let Some(tc) = dec.push_sample(s) {
                            latest = Some(tc);
                        }
                    }
                }
                if let Some(tc) = latest
                    && let Ok(mut st) = state.lock()
                {
                    st.accept_timecode(TimeCodeSource::Ltc, tc, Instant::now());
                }
            },
            move |err| {
                if let Ok(mut slot) = err_slot.lock() {
                    *slot = Some(format_cpal_error(err));
                }
            },
            None,
        )
        .map_err(format_cpal_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mtc::advance_frames;

    /// Synthesize a continuous biphase-mark LTC audio signal for `frames` at `sample_rate`.
    fn synthesize_ltc(frames: &[TimeCode], sample_rate: f64, amplitude: f32, dc_offset: f32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut level = 1.0f32;
        let mut time = 0.0f64; // elapsed samples (fractional)
        let mut sample_idx = 0usize;

        let mut emit_until = |target_time: f64, level: f32| {
            while (sample_idx as f64) < target_time {
                out.push(level * amplitude + dc_offset);
                sample_idx += 1;
            }
        };

        for &tc in frames {
            let bit_samples = sample_rate / (nominal_fps(tc.kind) * 80.0);
            let bits = encode_frame(tc);
            for &b in &bits {
                // Clock transition at the start of every bit cell.
                level = -level;
                if b == 1 {
                    let mid = time + bit_samples * 0.5;
                    emit_until(mid, level);
                    // Data transition in the middle of a `1` bit.
                    level = -level;
                }
                time += bit_samples;
                emit_until(time, level);
            }
        }
        // Final clock transition to close bit 79 of the last frame.
        level = -level;
        let tail = sample_rate / (25.0 * 80.0);
        emit_until(time + tail, level);
        out
    }

    #[test]
    fn encode_and_decode_80bit_frame_fields_and_sync_word() {
        let tc = TimeCode { hours: 19, minutes: 47, seconds: 58, frames: 23, kind: 2 };
        let bits = encode_frame(tc);
        // Check sync word bits 64..80 == 0x3FFD (0011 1111 1111 1101).
        let mut sync = 0u16;
        for &b in &bits[64..80] {
            sync = (sync << 1) | b as u16;
        }
        assert_eq!(sync, 0x3FFD);
        assert_eq!(bits[10], 1, "drop-frame flag set for kind 2");
        assert_eq!(decode_frame(&bits, 29.97), Some(tc));

        // Corrupt sync word -> rejected.
        let mut bad = bits;
        bad[79] ^= 1;
        assert_eq!(decode_frame(&bad, 29.97), None);

        // Illegal BCD digit (frame units = 12) -> rejected.
        let mut bad_bcd = bits;
        bad_bcd[0..4].copy_from_slice(&[0, 0, 1, 1]); // 12
        assert_eq!(decode_frame(&bad_bcd, 29.97), None);
    }

    #[test]
    fn synthesise_and_decode_all_rates_at_44100_and_48000_hz() {
        let starts = [
            TimeCode { hours: 1, minutes: 2, seconds: 3, frames: 22, kind: 0 }, // 24 fps
            TimeCode { hours: 14, minutes: 35, seconds: 59, frames: 23, kind: 1 }, // 25 fps
            TimeCode { hours: 0, minutes: 0, seconds: 59, frames: 28, kind: 2 }, // 29.97 DF (minute skip!)
            TimeCode { hours: 23, minutes: 59, seconds: 59, frames: 28, kind: 3 }, // 30 fps (midnight wrap!)
        ];

        for sr in [44_100.0f64, 48_000.0f64] {
            for start in starts {
                let mut seq = Vec::new();
                let mut cur = start;
                for _ in 0..6 {
                    seq.push(cur);
                    cur = advance_frames(cur, 1);
                }

                let audio = synthesize_ltc(&seq, sr, 0.5, 0.0);
                let mut dec = LtcDecoder::new(sr as f32);
                let decoded = dec.feed(&audio);
                assert_eq!(decoded, seq, "failed at {sr} Hz for {}", start.rate());
            }
        }
    }

    #[test]
    fn handles_inverted_polarity_low_amplitude_dc_offset_and_silence() {
        let seq = [
            TimeCode { hours: 10, minutes: 20, seconds: 30, frames: 10, kind: 1 },
            TimeCode { hours: 10, minutes: 20, seconds: 30, frames: 11, kind: 1 },
            TimeCode { hours: 10, minutes: 20, seconds: 30, frames: 12, kind: 1 },
        ];
        // Inverted (-0.08 amplitude) with DC offset (+0.15) after leading silence.
        let mut audio = vec![0.15f32; 4_800];
        audio.extend(synthesize_ltc(&seq, 48_000.0, -0.08, 0.15));
        let mut dec = LtcDecoder::new(48_000.0);
        let decoded = dec.feed(&audio);
        assert_eq!(decoded, seq);

        // Bandlimited / rounded edges (1-pole low-pass simulating an audio interface / cable).
        let raw = synthesize_ltc(&seq, 44_100.0, 0.4, 0.0);
        let mut lp = 0.0f32;
        let filtered: Vec<f32> = raw
            .into_iter()
            .map(|x| {
                lp += 0.35 * (x - lp);
                lp
            })
            .collect();
        let mut dec_lp = LtcDecoder::new(44_100.0);
        assert_eq!(dec_lp.feed(&filtered), seq);

        // Pure silence / tiny noise floor must never produce a frame.
        let mut quiet = LtcDecoder::new(48_000.0);
        let noise: Vec<f32> = (0..48_000).map(|i| if i % 2 == 0 { 0.0005 } else { -0.0005 }).collect();
        assert!(quiet.feed(&noise).is_empty());
    }
}
