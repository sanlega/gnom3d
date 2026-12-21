//! MIDI Time Code (MTC) reception: pure parser for quarter-frame (`0xF1`) and full-frame SysEx
//! (`F0 7F <cc> 01 01 hh mm ss ff F7`) messages, plus a passive `midir` input receiver.
//!
//! Receive only: GNOM3D never opens MIDI outputs or sends MIDI messages.

use crate::{InputState, TimeCode, TimeCodeSource};
use gnom3d_i18n::tf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Nominal integer frame count per second for a SMPTE rate kind (`0..=3`).
pub(crate) fn fps_count(kind: u8) -> u8 {
    match kind {
        0 => 24,
        1 => 25,
        2 | 3 => 30,
        _ => 30,
    }
}

/// Validate that a [`TimeCode`] has legal field values for its rate kind.
pub(crate) fn is_valid_timecode(tc: TimeCode) -> bool {
    tc.kind <= 3 && tc.hours < 24 && tc.minutes < 60 && tc.seconds < 60 && tc.frames < fps_count(tc.kind)
}

/// Advance a SMPTE timecode by `n` frames, honouring 29.97 drop-frame (`kind == 2`), where frames
/// `00` and `01` are skipped at the start of every minute except every 10th minute.
pub fn advance_frames(mut tc: TimeCode, n: u8) -> TimeCode {
    let fps = fps_count(tc.kind);
    for _ in 0..n {
        tc.frames += 1;
        if tc.frames >= fps {
            tc.frames = 0;
            tc.seconds += 1;
            if tc.seconds >= 60 {
                tc.seconds = 0;
                tc.minutes += 1;
                if tc.minutes >= 60 {
                    tc.minutes = 0;
                    tc.hours = (tc.hours + 1) % 24;
                }
                if tc.kind == 2 && !tc.minutes.is_multiple_of(10) {
                    tc.frames = 2;
                }
            }
        }
    }
    tc
}

/// Step a SMPTE timecode backwards by `n` frames, honouring 29.97 drop-frame (`kind == 2`).
pub fn retreat_frames(mut tc: TimeCode, n: u8) -> TimeCode {
    let fps = fps_count(tc.kind);
    for _ in 0..n {
        let min_frame = if tc.kind == 2 && tc.seconds == 0 && !tc.minutes.is_multiple_of(10) { 2 } else { 0 };
        if tc.frames > min_frame {
            tc.frames -= 1;
        } else {
            tc.frames = fps - 1;
            if tc.seconds > 0 {
                tc.seconds -= 1;
            } else {
                tc.seconds = 59;
                if tc.minutes > 0 {
                    tc.minutes -= 1;
                } else {
                    tc.minutes = 59;
                    tc.hours = if tc.hours > 0 { tc.hours - 1 } else { 23 };
                }
            }
        }
    }
    tc
}

/// Parse an MTC Full-Frame Universal Real-Time SysEx message:
/// `F0 7F <device_id> 01 01 <hr> <mn> <sc> <fr> F7`.
///
/// Full-frame messages carry the exact position (no 2-frame offset).
pub fn parse_full_frame(msg: &[u8]) -> Option<TimeCode> {
    if msg.len() != 10 || msg[0] != 0xF0 || msg[1] != 0x7F || msg[2] > 0x7F || msg[3] != 0x01 || msg[4] != 0x01 || msg[9] != 0xF7 {
        return None;
    }
    let (hr, mn, sc, fr) = (msg[5], msg[6], msg[7], msg[8]);
    if (hr | mn | sc | fr) & 0x80 != 0 {
        return None;
    }
    let kind = (hr >> 5) & 0x03;
    let tc = TimeCode { hours: hr & 0x1F, minutes: mn, seconds: sc, frames: fr, kind };
    is_valid_timecode(tc).then_some(tc)
}

/// Parse one MTC Quarter-Frame message (`F1 <data>`), returning `(piece 0..=7, nibble 0..=15)`.
pub fn parse_quarter_frame(msg: &[u8]) -> Option<(u8, u8)> {
    if msg.len() != 2 || msg[0] != 0xF1 || msg[1] > 0x7F {
        return None;
    }
    let piece = (msg[1] >> 4) & 0x07;
    let val = msg[1] & 0x0F;
    // Reject reserved high bits set in high-nibble pieces per MTC spec.
    let valid = match piece {
        1 => val <= 0x01,
        3 | 5 => val <= 0x03,
        7 => val <= 0x07,
        _ => true,
    };
    valid.then_some((piece, val))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Expected {
    #[default]
    None,
    Forward(u8),
    Reverse(u8),
}

/// Stateful pure parser that reassembles MTC quarter-frame sequences (`0..=7` forward with +2
/// frame offset, `7..=0` reverse with -2 frame offset) and accepts full-frame SysEx messages.
#[derive(Debug, Default, Clone)]
pub struct MtcParser {
    nibbles: [u8; 8],
    expected: Expected,
}

impl MtcParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.expected = Expected::None;
    }

    /// Feed one raw MIDI message. Returns `Some(TimeCode)` whenever a complete valid MTC frame
    /// is assembled (or a Full-Frame SysEx arrives). Non-MTC messages (notes, clock, etc.) are
    /// ignored without disturbing an in-progress quarter-frame sequence.
    pub fn feed(&mut self, msg: &[u8]) -> Option<TimeCode> {
        if let Some(tc) = parse_full_frame(msg) {
            self.reset();
            return Some(tc);
        }
        let Some((piece, val)) = parse_quarter_frame(msg) else {
            // Malformed F1 message resets assembly; unrelated MIDI traffic is left alone.
            if msg.first() == Some(&0xF1) {
                self.reset();
            }
            return None;
        };

        match (self.expected, piece) {
            (Expected::Forward(p), got) if p == got => {
                self.nibbles[piece as usize] = val;
                if piece == 7 {
                    self.expected = Expected::None;
                    self.assemble().map(|tc| advance_frames(tc, 2))
                } else {
                    self.expected = Expected::Forward(piece + 1);
                    None
                }
            }
            (Expected::Reverse(p), got) if p == got => {
                self.nibbles[piece as usize] = val;
                if piece == 0 {
                    self.expected = Expected::None;
                    self.assemble().map(|tc| retreat_frames(tc, 2))
                } else {
                    self.expected = Expected::Reverse(piece - 1);
                    None
                }
            }
            (_, 0) => {
                self.nibbles[0] = val;
                self.expected = Expected::Forward(1);
                None
            }
            (_, 7) => {
                self.nibbles[7] = val;
                self.expected = Expected::Reverse(6);
                None
            }
            _ => {
                self.expected = Expected::None;
                None
            }
        }
    }

    fn assemble(&self) -> Option<TimeCode> {
        let frames = self.nibbles[0] | ((self.nibbles[1] & 0x01) << 4);
        let seconds = self.nibbles[2] | ((self.nibbles[3] & 0x03) << 4);
        let minutes = self.nibbles[4] | ((self.nibbles[5] & 0x03) << 4);
        let hours = self.nibbles[6] | ((self.nibbles[7] & 0x01) << 4);
        let kind = (self.nibbles[7] >> 1) & 0x03;
        let tc = TimeCode { hours, minutes, seconds, frames, kind };
        is_valid_timecode(tc).then_some(tc)
    }
}

/// List available MIDI input port names. Does not open any port.
pub fn list_ports() -> Result<Vec<String>, String> {
    let midi_in = midir::MidiInput::new("gnom3d-mtc-scan").map_err(|e| tf!("Could not start the MIDI subsystem: {e}", e = e))?;
    let mut names = Vec::new();
    for port in midi_in.ports() {
        if let Ok(name) = midi_in.port_name(&port) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Active MIDI input connection listening for MTC. Dropping it closes the MIDI port.
pub struct MidiReceiver {
    pub port_name: String,
    _conn: midir::MidiInputConnection<()>,
}

impl MidiReceiver {
    /// Open the named MIDI input port and feed decoded MTC into `state` under
    /// [`TimeCodeSource::Midi`].
    pub fn open(port_name: &str, state: Arc<Mutex<InputState>>) -> Result<Self, String> {
        let mut midi_in = midir::MidiInput::new("gnom3d-mtc").map_err(|e| tf!("Could not start the MIDI subsystem: {e}", e = e))?;
        // Keep SysEx (full-frame MTC) and Time (quarter-frame 0xF1); only ignore Active Sensing.
        midi_in.ignore(midir::Ignore::ActiveSense);

        let port = midi_in
            .ports()
            .into_iter()
            .find(|p| midi_in.port_name(p).ok().as_deref() == Some(port_name))
            .ok_or_else(|| tf!("The MIDI port “{port}” is no longer available.", port = port_name))?;

        let mut parser = MtcParser::new();
        let conn = midi_in
            .connect(
                &port,
                "gnom3d-mtc-in",
                move |_stamp, msg, _| {
                    if let Some(tc) = parser.feed(msg)
                        && let Ok(mut s) = state.lock()
                    {
                        s.accept_timecode(TimeCodeSource::Midi, tc, Instant::now());
                    }
                },
                (),
            )
            .map_err(|e| tf!("Could not open the MIDI port “{port}”: {e}", port = port_name, e = e))?;

        Ok(Self { port_name: port_name.to_string(), _conn: conn })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode a TimeCode into its 8 MTC quarter-frame messages (pieces 0..=7 per MMA spec).
    fn encode_qf(tc: TimeCode) -> [[u8; 2]; 8] {
        [
            [0xF1, (tc.frames & 0x0F)],
            [0xF1, 0x10 | ((tc.frames >> 4) & 0x01)],
            [0xF1, 0x20 | (tc.seconds & 0x0F)],
            [0xF1, 0x30 | ((tc.seconds >> 4) & 0x03)],
            [0xF1, 0x40 | (tc.minutes & 0x0F)],
            [0xF1, 0x50 | ((tc.minutes >> 4) & 0x03)],
            [0xF1, 0x60 | (tc.hours & 0x0F)],
            [0xF1, 0x70 | ((tc.kind & 0x03) << 1) | ((tc.hours >> 4) & 0x01)],
        ]
    }

    #[test]
    fn full_frame_sysex_all_rates_and_validation() {
        // Spec layout: F0 7F 7F 01 01 [0rrhhhhh] [00mmmmmm] [00ssssss] [000fffff] F7
        // 24 fps (rr = 00): 01:02:03:23 -> hr = 0x01
        let m24 = [0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x01, 0x02, 0x03, 23, 0xF7];
        assert_eq!(parse_full_frame(&m24), Some(TimeCode { hours: 1, minutes: 2, seconds: 3, frames: 23, kind: 0 }));

        // 25 fps (rr = 01): 18:30:45:24 -> hr = (1 << 5) | 18 = 0x32
        let m25 = [0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x32, 30, 45, 24, 0xF7];
        assert_eq!(parse_full_frame(&m25), Some(TimeCode { hours: 18, minutes: 30, seconds: 45, frames: 24, kind: 1 }));

        // 29.97 DF (rr = 10): 23:59:59:29 -> hr = (2 << 5) | 23 = 0x57
        let mdf = [0xF0, 0x7F, 0x01, 0x01, 0x01, 0x57, 59, 59, 29, 0xF7];
        assert_eq!(parse_full_frame(&mdf), Some(TimeCode { hours: 23, minutes: 59, seconds: 59, frames: 29, kind: 2 }));

        // 30 fps (rr = 11): 00:00:00:29 -> hr = (3 << 5) | 0 = 0x60
        let m30 = [0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 0, 29, 0xF7];
        assert_eq!(parse_full_frame(&m30), Some(TimeCode { hours: 0, minutes: 0, seconds: 0, frames: 29, kind: 3 }));

        // Reject frame 24 in 24 fps, hours >= 24, bad framing, high bit set.
        assert_eq!(parse_full_frame(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x00, 0, 0, 24, 0xF7]), None);
        assert_eq!(parse_full_frame(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x18, 0, 0, 0, 0xF7]), None);
        assert_eq!(parse_full_frame(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x00, 60, 0, 0, 0xF7]), None);
        assert_eq!(parse_full_frame(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x80, 0, 0, 0, 0xF7]), None);
        assert_eq!(parse_full_frame(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x00, 0, 0, 0]), None);
    }

    #[test]
    fn quarter_frame_forward_spec_bytes_and_two_frame_offset() {
        // Hand-built MTC quarter-frame bytes for 17:42:53:19 @ 25 fps (kind = 1):
        // frames = 19 = 0x13 -> p0 = 0x03, p1 = 0x11
        // secs   = 53 = 0x35 -> p2 = 0x25, p3 = 0x33
        // mins   = 42 = 0x2A -> p4 = 0x4A, p5 = 0x52
        // hours  = 17 = 0x11, kind = 1 (01) -> p6 = 0x61, p7 = 0x70 | (1 << 1) | 1 = 0x73
        let raw = [[0xF1, 0x03], [0xF1, 0x11], [0xF1, 0x25], [0xF1, 0x33], [0xF1, 0x4A], [0xF1, 0x52], [0xF1, 0x61], [0xF1, 0x73]];
        let mut p = MtcParser::new();
        for msg in &raw[..7] {
            assert_eq!(p.feed(msg), None);
        }
        // Forward completion adds the MTC 2-frame offset: 19 + 2 = 21.
        assert_eq!(p.feed(&raw[7]), Some(TimeCode { hours: 17, minutes: 42, seconds: 53, frames: 21, kind: 1 }));
    }

    #[test]
    fn quarter_frame_all_rates_and_rollovers() {
        let mut p = MtcParser::new();
        // 24 fps midnight wrap: 23:59:59:23 + 2 -> 00:00:00:01
        let qf = encode_qf(TimeCode { hours: 23, minutes: 59, seconds: 59, frames: 23, kind: 0 });
        let out = qf.iter().filter_map(|m| p.feed(m)).collect::<Vec<_>>();
        assert_eq!(out, vec![TimeCode { hours: 0, minutes: 0, seconds: 0, frames: 1, kind: 0 }]);

        // 29.97 DF minute boundary (non-10th minute): 00:00:59:28 + 2 -> skips 00, 01 -> 00:01:00:02
        let qf = encode_qf(TimeCode { hours: 0, minutes: 0, seconds: 59, frames: 28, kind: 2 });
        let out = qf.iter().filter_map(|m| p.feed(m)).collect::<Vec<_>>();
        assert_eq!(out, vec![TimeCode { hours: 0, minutes: 1, seconds: 0, frames: 2, kind: 2 }]);

        // 29.97 DF 10th minute boundary: 00:09:59:28 + 2 -> does NOT skip -> 00:10:00:00
        let qf = encode_qf(TimeCode { hours: 0, minutes: 9, seconds: 59, frames: 28, kind: 2 });
        let out = qf.iter().filter_map(|m| p.feed(m)).collect::<Vec<_>>();
        assert_eq!(out, vec![TimeCode { hours: 0, minutes: 10, seconds: 0, frames: 0, kind: 2 }]);

        // 30 fps non-drop: 00:00:59:28 + 2 -> 00:01:00:00
        let qf = encode_qf(TimeCode { hours: 0, minutes: 0, seconds: 59, frames: 28, kind: 3 });
        let out = qf.iter().filter_map(|m| p.feed(m)).collect::<Vec<_>>();
        assert_eq!(out, vec![TimeCode { hours: 0, minutes: 1, seconds: 0, frames: 0, kind: 3 }]);
    }

    #[test]
    fn quarter_frame_reverse_and_drop_frame_retreat() {
        let mut p = MtcParser::new();
        // Reverse 29.97 DF: 00:01:00:02 - 2 -> skips 01, 00 -> 00:00:59:28
        let qf = encode_qf(TimeCode { hours: 0, minutes: 1, seconds: 0, frames: 2, kind: 2 });
        let out = qf.iter().rev().filter_map(|m| p.feed(m)).collect::<Vec<_>>();
        assert_eq!(out, vec![TimeCode { hours: 0, minutes: 0, seconds: 59, frames: 28, kind: 2 }]);
    }

    #[test]
    fn interleaved_midi_and_recovery_from_dropped_piece() {
        let mut p = MtcParser::new();
        let qf = encode_qf(TimeCode { hours: 1, minutes: 2, seconds: 3, frames: 10, kind: 1 });
        // Partial sequence interrupted by a skipped piece.
        assert_eq!(p.feed(&qf[0]), None);
        assert_eq!(p.feed(&qf[1]), None);
        assert_eq!(p.feed(&qf[3]), None); // dropped piece 2 -> resets

        // Fresh sequence with unrelated MIDI messages interleaved.
        let mut emitted = None;
        for msg in &qf {
            assert_eq!(p.feed(&[0xF8]), None); // MIDI Clock
            assert_eq!(p.feed(&[0x90, 0x3C, 0x7F]), None); // Note On
            if let Some(tc) = p.feed(msg) {
                emitted = Some(tc);
            }
        }
        assert_eq!(emitted, Some(TimeCode { hours: 1, minutes: 2, seconds: 3, frames: 12, kind: 1 }));

        // Full-frame interrupts a partial QF sequence and emits exact time without +2 offset.
        assert_eq!(p.feed(&qf[0]), None);
        let ff = [0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x22, 10, 20, 5, 0xF7];
        assert_eq!(p.feed(&ff), Some(TimeCode { hours: 2, minutes: 10, seconds: 20, frames: 5, kind: 1 }));
        // Stale piece 1 after full-frame must not continue the abandoned sequence.
        assert_eq!(p.feed(&qf[1]), None);
    }
}
