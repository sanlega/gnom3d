//! DMX session recording and playback (`.g3drec`): what arrived from the network, replayable
//! without the console.
//!
//! Format: the 8-byte magic `G3DREC1\n`, then records of `u32` milliseconds since the start (LE),
//! `u16` universe (LE) and the 512 slots. A universe is written only when it changed.

use gnom3d_core::dmx::Universes;
use std::time::Instant;

pub const EXTENSION: &str = "g3drec";
const MAGIC: &[u8; 8] = b"G3DREC1\n";
const RECORD: usize = 4 + 2 + 512;
/// Refuse recordings bigger than this when loading (about 7 h of one universe at 44 Hz).
pub const MAX_BYTES: usize = 512 * 1024 * 1024;

pub struct Recorder {
    start: Instant,
    last: Universes,
    data: Vec<u8>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self { start: Instant::now(), last: Universes::new(), data: MAGIC.to_vec() }
    }
}

impl Recorder {
    /// Store the universes that changed since the previous sample.
    pub fn sample(&mut self, universes: &Universes) {
        let ms = self.start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.sample_at(ms, universes);
    }

    fn sample_at(&mut self, ms: u32, universes: &Universes) {
        for (&u, data) in universes {
            if self.last.get(&u) == Some(data) || self.data.len() + RECORD > MAX_BYTES {
                continue;
            }
            self.data.extend_from_slice(&ms.to_le_bytes());
            self.data.extend_from_slice(&u.to_le_bytes());
            self.data.extend_from_slice(data);
            self.last.insert(u, *data);
        }
    }

    pub fn elapsed_ms(&self) -> u32 {
        self.start.elapsed().as_millis().min(u32::MAX as u128) as u32
    }

    pub fn frames(&self) -> usize {
        (self.data.len() - MAGIC.len()) / RECORD
    }

    pub fn finish(self) -> Vec<u8> {
        self.data
    }
}

/// A loaded recording with a play head.
pub struct Player {
    data: Vec<u8>,
    pub duration_ms: u32,
    /// Index of the next record to apply.
    cursor: usize,
    pub position_ms: u32,
    pub universes: Universes,
}

impl Player {
    /// Checks the whole file once (untrusted data): magic, whole records, times never go back.
    pub fn load(data: Vec<u8>) -> Result<Self, String> {
        if data.len() > MAX_BYTES {
            return Err("recording is too large".into());
        }
        if !data.starts_with(MAGIC) || !(data.len() - MAGIC.len()).is_multiple_of(RECORD) {
            return Err("not a GNOM3D DMX recording".into());
        }
        let mut last = 0;
        for r in data[MAGIC.len()..].as_chunks::<RECORD>().0 {
            let (ms, u) = header(r);
            if ms < last || u == 0 {
                return Err("corrupt recording".into());
            }
            last = ms;
        }
        Ok(Self { data, duration_ms: last, cursor: 0, position_ms: 0, universes: Universes::new() })
    }

    fn records(&self) -> usize {
        (self.data.len() - MAGIC.len()) / RECORD
    }

    fn record(&self, i: usize) -> &[u8] {
        &self.data[MAGIC.len() + i * RECORD..][..RECORD]
    }

    /// Moves the play head; the universes hold the last value written at or before `ms`.
    pub fn seek(&mut self, ms: u32) {
        if ms < self.position_ms {
            self.cursor = 0;
            self.universes.clear();
        }
        while self.cursor < self.records() {
            let r = self.record(self.cursor);
            let (t, u) = header(r);
            if t > ms {
                break;
            }
            let mut slots = [0u8; 512];
            slots.copy_from_slice(&r[6..]);
            self.universes.insert(u, slots);
            self.cursor += 1;
        }
        self.position_ms = ms;
    }
}

fn header(r: &[u8]) -> (u32, u16) {
    (u32::from_le_bytes([r[0], r[1], r[2], r[3]]), u16::from_le_bytes([r[4], r[5]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_changes_only_and_plays_back_with_seek() {
        let mut rec = Recorder::default();
        let mut u = Universes::new();
        u.insert(1, [10; 512]);
        rec.sample_at(0, &u);
        rec.sample_at(20, &u); // unchanged: not stored
        u.get_mut(&1).unwrap()[0] = 200;
        u.insert(2, [7; 512]);
        rec.sample_at(40, &u);
        assert_eq!(rec.frames(), 3);
        let mut p = Player::load(rec.finish()).unwrap();
        assert_eq!(p.duration_ms, 40);
        p.seek(30);
        assert_eq!(p.universes[&1][0], 10);
        assert!(!p.universes.contains_key(&2));
        p.seek(40);
        assert_eq!((p.universes[&1][0], p.universes[&2][0]), (200, 7));
        p.seek(0); // backwards: replays from the start
        assert_eq!(p.universes[&1][0], 10);
        assert!(!p.universes.contains_key(&2));
    }

    #[test]
    fn garbage_is_refused() {
        assert!(Player::load(b"nope".to_vec()).is_err());
        let mut bad = MAGIC.to_vec();
        bad.extend_from_slice(&[0; RECORD - 1]);
        assert!(Player::load(bad).is_err());
        let mut back_in_time = MAGIC.to_vec();
        for ms in [50u32, 10] {
            back_in_time.extend_from_slice(&ms.to_le_bytes());
            back_in_time.extend_from_slice(&1u16.to_le_bytes());
            back_in_time.extend_from_slice(&[0; 512]);
        }
        assert!(Player::load(back_in_time).is_err());
    }
}
