//! DMX input over the network: Art-Net 4 (ArtDmx) and sACN (ANSI E1.31). Receiving is passive and
//! safe; it feeds the digital twin. Sending exists only for the virtual test device (loopback default).
//!
//! Universes: Art-Net port-address `n` (0-based, 15 bit) is GNOM3D universe `n + 1`; sACN universe
//! `n` (1..=63999) is GNOM3D universe `n`. Both protocols write one shared [`InputState`].

pub mod audio;
pub mod discovery;
pub mod ltc;
pub mod mdns;
pub mod mtc;
pub mod recording;
pub mod sacn;

use gnom3d_core::dmx::Universes;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 6454;
const ID: &[u8; 8] = b"Art-Net\0";
const OP_DMX: u16 = 0x5000;
/// E1.31 network data loss timeout: a source silent this long no longer owns its universe.
pub const SOURCE_TIMEOUT: Duration = Duration::from_millis(2500);
/// Priority given to Art-Net data when arbitrating against sACN (sACN's default priority).
pub const ARTNET_PRIORITY: u8 = 100;

#[derive(Debug, PartialEq)]
pub struct ArtDmx {
    pub port_address: u16,
    pub sequence: u8,
    pub data: Vec<u8>,
}

pub fn parse(packet: &[u8]) -> Option<ArtDmx> {
    if packet.len() < 18 || &packet[..8] != ID || u16::from_le_bytes([packet[8], packet[9]]) != OP_DMX {
        return None;
    }
    let port_address = (((packet[15] & 0x7f) as u16) << 8) | packet[14] as u16;
    let len = u16::from_be_bytes([packet[16], packet[17]]) as usize;
    if !(2..=512).contains(&len) || packet.len() < 18 + len {
        return None;
    }
    Some(ArtDmx { port_address, sequence: packet[12], data: packet[18..18 + len].to_vec() })
}

pub fn encode(port_address: u16, sequence: u8, data: &[u8]) -> Vec<u8> {
    let len = data.len().clamp(2, 512);
    let mut p = Vec::with_capacity(18 + len);
    p.extend_from_slice(ID);
    p.extend_from_slice(&OP_DMX.to_le_bytes());
    p.extend_from_slice(&[0, 14, sequence, 0, (port_address & 0xff) as u8, ((port_address >> 8) & 0x7f) as u8]);
    p.extend_from_slice(&(len as u16).to_be_bytes());
    p.extend_from_slice(&data[..len.min(data.len())]);
    p.resize(18 + len, 0);
    p
}

const OP_TIMECODE: u16 = 0x9700;

/// SMPTE timecode received from a console or show playback (ArtTimeCode, MTC or LTC). Display only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeCode {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
    /// 0 Film 24 fps, 1 EBU 25, 2 DF 29.97, 3 SMPTE 30.
    pub kind: u8,
}

impl TimeCode {
    pub fn rate(&self) -> &'static str {
        match self.kind {
            0 => "24 fps",
            1 => "25 fps",
            2 => "29.97 DF",
            _ => "30 fps",
        }
    }
}

/// Active timecode source feeding [`InputState::timecode`]. Defaults to Art-Net.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TimeCodeSource {
    None,
    #[default]
    ArtNet,
    Midi,
    Ltc,
}

impl TimeCodeSource {
    pub fn label(self) -> &'static str {
        match self {
            TimeCodeSource::None => gnom3d_i18n::t!("None"),
            TimeCodeSource::ArtNet => "Art-Net",
            TimeCodeSource::Midi => "MIDI",
            TimeCodeSource::Ltc => "LTC",
        }
    }
}

impl std::fmt::Display for TimeCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}:{:02}:{:02}", self.hours, self.minutes, self.seconds, self.frames)
    }
}

/// Layout: ID, OpCode 0x9700 LE, ProtVer, Filler1, StreamId, Frames, Seconds, Minutes, Hours, Type.
pub fn parse_timecode(p: &[u8]) -> Option<TimeCode> {
    if p.len() < 19 || &p[..8] != ID || u16::from_le_bytes([p[8], p[9]]) != OP_TIMECODE {
        return None;
    }
    let t = TimeCode { frames: p[14], seconds: p[15], minutes: p[16], hours: p[17], kind: p[18] };
    (t.frames < 30 && t.seconds < 60 && t.minutes < 60 && t.hours < 24 && t.kind <= 3).then_some(t)
}

pub fn encode_timecode(t: TimeCode) -> Vec<u8> {
    let mut p = ID.to_vec();
    p.extend_from_slice(&OP_TIMECODE.to_le_bytes());
    p.extend_from_slice(&[0, 14, 0, 0, t.frames, t.seconds, t.minutes, t.hours, t.kind]);
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    ArtNet,
    Sacn,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Protocol::ArtNet => "Art-Net",
            Protocol::Sacn => "sACN",
        }
    }

    pub fn port(self) -> u16 {
        match self {
            Protocol::ArtNet => PORT,
            Protocol::Sacn => sacn::PORT,
        }
    }
}

/// Who is driving one universe right now.
#[derive(Debug, Clone)]
pub struct UniverseSource {
    pub protocol: Protocol,
    pub from: SocketAddr,
    /// sACN source name; empty for Art-Net.
    pub name: String,
    pub priority: u8,
    pub last: Instant,
    pub packets: u64,
}

impl UniverseSource {
    pub fn is_live(&self) -> bool {
        self.last.elapsed() < SOURCE_TIMEOUT
    }
}

/// How sources of equal priority on one universe combine (same choices as the DMX-GNOME node).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// Highest value per channel wins.
    #[default]
    Htp,
    /// Per channel, the source that changed it last wins.
    Ltp,
}

/// Most senders kept per universe; more are ignored (the network is untrusted input).
pub const MAX_SOURCES_PER_UNIVERSE: usize = 8;

#[derive(Debug, Clone)]
struct Frame {
    info: UniverseSource,
    data: [u8; 512],
    /// Per channel: input tick of the last change (LTP).
    changed: [u64; 512],
}

#[derive(Debug, Default, Clone)]
pub struct InputState {
    /// Merged levels. They are kept when every source stops (hold the last look, like the
    /// DMX-GNOME node) until [`InputState::clear`].
    pub universes: Universes,
    pub merge: Merge,
    pub packets: u64,
    pub last_packet: Option<Instant>,
    /// Senders ignored because a universe already had `MAX_SOURCES_PER_UNIVERSE`.
    pub dropped: u64,
    /// Active timecode source filter. Defaults to Art-Net.
    pub timecode_source: TimeCodeSource,
    /// Last timecode received from the active source, with its source and arrival time.
    pub timecode: Option<(TimeCode, TimeCodeSource, Instant)>,
    /// Art-Net nodes heard on port 6454 (ArtPollReply), by IP, with when they last answered.
    pub nodes: BTreeMap<Ipv4Addr, (discovery::Node, Instant)>,
    frames: BTreeMap<u16, Vec<Frame>>,
    tick: u64,
}

impl InputState {
    /// True if data arrived recently (DMX refresh is at least ~1 Hz on any sane source).
    pub fn is_live(&self) -> bool {
        self.last_packet.is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    /// Every sender seen on `universe`, contributing ones first.
    pub fn sources(&self, universe: u16) -> Vec<&UniverseSource> {
        let mut v: Vec<_> = self.frames.get(&universe).into_iter().flatten().map(|f| &f.info).collect();
        let top = Self::top_priority(self.frames.get(&universe));
        v.sort_by_key(|s| std::cmp::Reverse((s.is_live() && Some(s.priority) == top, s.last)));
        v
    }

    /// Universes that ever received data.
    pub fn universe_ids(&self) -> impl Iterator<Item = u16> + '_ {
        self.frames.keys().copied()
    }

    /// Forget everything received: the scene goes back to its own state.
    pub fn clear(&mut self) {
        let merge = self.merge;
        let timecode_source = self.timecode_source;
        *self = Self { merge, timecode_source, ..Default::default() };
    }

    /// Change the active timecode source and drop any stale value from the previous source.
    pub fn set_timecode_source(&mut self, source: TimeCodeSource) {
        if self.timecode_source != source {
            self.timecode_source = source;
            self.timecode = None;
        }
    }

    /// Store an incoming timecode frame if it matches the selected [`TimeCodeSource`].
    pub fn accept_timecode(&mut self, source: TimeCodeSource, tc: TimeCode, at: Instant) {
        if self.timecode_source == source && source != TimeCodeSource::None {
            self.timecode = Some((tc, source, at));
        }
    }

    fn top_priority(frames: Option<&Vec<Frame>>) -> Option<u8> {
        frames?.iter().filter(|f| f.info.is_live()).map(|f| f.info.priority).max()
    }

    /// Apply one received DMX frame. Only the highest priority live sources count; equal
    /// priorities combine by `merge`. Returns whether this source contributes.
    pub fn accept(&mut self, universe: u16, data: &[u8], src: UniverseSource) -> bool {
        self.tick += 1;
        let tick = self.tick;
        let frames = self.frames.entry(universe).or_default();
        let n = data.len().min(512);
        match frames.iter_mut().find(|f| f.info.from == src.from && f.info.protocol == src.protocol) {
            Some(f) => {
                for (i, &v) in data[..n].iter().enumerate() {
                    if f.data[i] != v {
                        f.data[i] = v;
                        f.changed[i] = tick;
                    }
                }
                f.info = UniverseSource { packets: f.info.packets + 1, ..src };
            }
            None => {
                // A silent sender gives its place to a new one before anyone is dropped.
                frames.retain(|f| f.info.is_live());
                if frames.len() >= MAX_SOURCES_PER_UNIVERSE {
                    self.dropped += 1;
                    return false;
                }
                let mut d = [0; 512];
                d[..n].copy_from_slice(&data[..n]);
                frames.push(Frame { info: UniverseSource { packets: 1, ..src }, data: d, changed: [tick; 512] });
            }
        }
        self.packets += 1;
        self.last_packet = Some(Instant::now());
        let contributes = Self::top_priority(self.frames.get(&universe)) == Some(src.priority);
        self.remix(universe);
        contributes
    }

    fn remix(&mut self, universe: u16) {
        let Some(frames) = self.frames.get(&universe) else { return };
        let Some(top) = Self::top_priority(Some(frames)) else { return };
        let live: Vec<&Frame> = frames.iter().filter(|f| f.info.is_live() && f.info.priority == top).collect();
        let out = self.universes.entry(universe).or_insert([0; 512]);
        for (ch, slot) in out.iter_mut().enumerate() {
            *slot = match self.merge {
                Merge::Htp => live.iter().map(|f| f.data[ch]).max().unwrap_or(0),
                Merge::Ltp => live.iter().max_by_key(|f| (f.changed[ch], f.info.last)).map_or(0, |f| f.data[ch]),
            };
        }
    }

    /// A source said it stopped (sACN stream terminated): it leaves the mix at once.
    fn release(&mut self, universe: u16, from: SocketAddr) {
        if let Some(frames) = self.frames.get_mut(&universe) {
            frames.retain(|f| f.info.from != from);
            self.remix(universe);
        }
    }
}

/// Background UDP listener for one protocol. Dropping it stops the thread.
pub struct Receiver {
    pub protocol: Protocol,
    pub local_addr: SocketAddr,
    socket: UdpSocket,
    joined: Mutex<BTreeSet<u16>>,
    stop: Arc<AtomicBool>,
}

impl Receiver {
    /// Bind (e.g. "0.0.0.0:6454") and write every accepted frame into `state`.
    pub fn start(protocol: Protocol, bind: &str, state: Arc<Mutex<InputState>>) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(bind)?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let local_addr = socket.local_addr()?;
        let rx = socket.try_clone()?;
        let stop = Arc::new(AtomicBool::new(false));
        let sp = stop.clone();
        std::thread::Builder::new().name(format!("{}-rx", protocol.name())).spawn(move || {
            let mut buf = [0u8; 1500];
            while !sp.load(Ordering::Relaxed) {
                let Ok((n, from)) = rx.recv_from(&mut buf) else { continue };
                let p = &buf[..n];
                let mut s = state.lock().expect("dmx input state poisoned");
                let now = Instant::now();
                match protocol {
                    Protocol::ArtNet => {
                        if let Some(d) = parse(p) {
                            let src =
                                UniverseSource { protocol, from, name: String::new(), priority: ARTNET_PRIORITY, last: now, packets: 0 };
                            s.accept(d.port_address + 1, &d.data, src);
                        } else if let Some(t) = parse_timecode(p) {
                            s.accept_timecode(TimeCodeSource::ArtNet, t, now);
                        } else if let Some(mut r) = discovery::parse_artpollreply(p)
                            && let SocketAddr::V4(src) = from
                            && (s.nodes.len() < 256 || s.nodes.contains_key(src.ip()))
                        {
                            // Trust the sender's address, not the IP written inside the packet:
                            // «Leer estado» and «Abrir su web» connect to it.
                            r.ip = *src.ip();
                            let is_dmxgnome = discovery::is_dmxgnome_reply(&r);
                            s.nodes.insert(r.ip, (discovery::Node { reply: r, is_dmxgnome }, now));
                        }
                    }
                    Protocol::Sacn => match sacn::parse(p) {
                        Some(d) if d.terminated => s.release(d.universe, from),
                        Some(d) if !d.preview => {
                            let src = UniverseSource { protocol, from, name: d.source_name, priority: d.priority, last: now, packets: 0 };
                            s.accept(d.universe, &d.data, src);
                        }
                        _ => {}
                    },
                }
            }
        })?;
        Ok(Self { protocol, local_addr, socket, joined: Mutex::new(BTreeSet::new()), stop })
    }

    /// Art-Net only: broadcast one ArtPoll from the receiving socket. Nodes answer with
    /// ArtPollReply to port 6454 (DMX-GNOME broadcasts it there), which this receiver records in
    /// `InputState::nodes`. A query, never a command: nodes change nothing when polled.
    pub fn poll(&self) -> std::io::Result<()> {
        if self.protocol != Protocol::ArtNet {
            return Ok(());
        }
        self.socket.set_broadcast(true)?;
        let poll = discovery::encode_artpoll();
        let sent = self.socket.send_to(&poll, (Ipv4Addr::BROADCAST, PORT));
        // The DMX-GNOME hotspot network (2.0.0.0/8); fails harmlessly without a route to it.
        let _ = self.socket.send_to(&poll, (Ipv4Addr::new(2, 255, 255, 255), PORT));
        sent.map(|_| ())
    }

    /// sACN arrives by multicast, one group per universe: join the groups of these universes.
    /// No-op for Art-Net (broadcast/unicast). Returns the first join error, if any.
    /// shortcut: joins on the default interface only; add an interface picker for multi-NIC show networks.
    pub fn join(&self, universes: impl IntoIterator<Item = u16>) -> Result<(), String> {
        if self.protocol != Protocol::Sacn {
            return Ok(());
        }
        let mut joined = self.joined.lock().expect("joined poisoned");
        for u in universes {
            if (1..=sacn::MAX_UNIVERSE).contains(&u) && joined.insert(u) {
                self.socket.join_multicast_v4(&sacn::multicast_group(u), &Ipv4Addr::UNSPECIFIED).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(state: &Arc<Mutex<InputState>>, packets: u64) -> InputState {
        let t = Instant::now();
        while state.lock().unwrap().packets < packets && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        state.lock().unwrap().clone()
    }

    #[test]
    fn encode_parse_roundtrip() {
        let data: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();
        let p = encode(0x1234, 7, &data);
        assert_eq!(p.len(), 530);
        assert_eq!(parse(&p), Some(ArtDmx { port_address: 0x1234, sequence: 7, data }));
        assert_eq!(parse(b"Art-Net\0garbage"), None);
    }

    #[test]
    fn receiver_gets_loopback_packets() {
        let state = Arc::new(Mutex::new(InputState::default()));
        let rx = Receiver::start(Protocol::ArtNet, "127.0.0.1:0", state.clone()).unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&encode(0, 1, &[255; 512]), rx.local_addr).unwrap();
        let s = wait_for(&state, 1);
        assert_eq!(s.packets, 1);
        assert_eq!(s.universes[&1][511], 255, "Art-Net universe 0 is GNOM3D universe 1");
        assert!(s.is_live());
    }

    #[test]
    fn sacn_receiver_gets_unicast_and_honours_termination() {
        let state = Arc::new(Mutex::new(InputState::default()));
        let rx = Receiver::start(Protocol::Sacn, "127.0.0.1:0", state.clone()).unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&sacn::encode(7, 100, 1, "desk", false, &[0, 128, 255]), rx.local_addr).unwrap();
        let s = wait_for(&state, 1);
        assert_eq!(s.universes[&7][..3], [0, 128, 255], "sACN universe 7 is GNOM3D universe 7");
        assert_eq!(s.sources(7)[0].name, "desk");
        assert_eq!(s.sources(7)[0].protocol, Protocol::Sacn);
        tx.send_to(&sacn::encode(7, 100, 2, "desk", true, &[0; 3]), rx.local_addr).unwrap();
        let t = Instant::now();
        while !state.lock().unwrap().sources(7).is_empty() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = state.lock().unwrap().clone();
        assert!(s.sources(7).is_empty(), "terminated stream leaves the mix");
        assert_eq!(s.universes[&7][1], 128, "levels hold after the source stops");
    }

    fn src(port: u16, priority: u8) -> UniverseSource {
        UniverseSource {
            protocol: Protocol::Sacn,
            from: SocketAddr::from(([10, 0, 0, 1], port)),
            name: String::new(),
            priority,
            last: Instant::now(),
            packets: 0,
        }
    }

    #[test]
    fn higher_priority_sources_own_the_universe() {
        let mut s = InputState::default();
        assert!(s.accept(1, &[10], src(1, 150)));
        assert!(!s.accept(1, &[20], src(2, 100)), "lower priority is ignored while a higher one is live");
        assert_eq!(s.universes[&1][0], 10);
        // The owner goes silent: the lower priority source takes over.
        s.frames.get_mut(&1).unwrap()[0].info.last = Instant::now() - SOURCE_TIMEOUT * 2;
        assert!(s.accept(1, &[40], src(2, 100)));
        assert_eq!(s.universes[&1][0], 40);
    }

    #[test]
    fn equal_priorities_merge_htp_or_ltp() {
        let mut s = InputState::default();
        s.accept(1, &[200, 0], src(1, 100));
        s.accept(1, &[50, 90], src(2, 100));
        assert_eq!(s.universes[&1][..2], [200, 90], "HTP: highest per channel");
        let mut l = InputState { merge: Merge::Ltp, ..Default::default() };
        l.accept(1, &[200, 0], src(1, 100));
        l.accept(1, &[200, 90], src(2, 100));
        l.accept(1, &[10, 0], src(1, 100)); // source 1 moves channel 1 only
        assert_eq!(l.universes[&1][..2], [10, 90], "LTP: per channel, the latest change wins");
        assert_eq!(l.sources(1).len(), 2);
    }

    #[test]
    fn too_many_senders_are_dropped_and_clear_forgets() {
        let mut s = InputState::default();
        for p in 0..MAX_SOURCES_PER_UNIVERSE as u16 + 3 {
            s.accept(1, &[1], src(p, 100));
        }
        assert_eq!(s.sources(1).len(), MAX_SOURCES_PER_UNIVERSE);
        assert_eq!(s.dropped, 3);
        s.clear();
        assert!(s.universes.is_empty() && s.sources(1).is_empty());
    }

    #[test]
    fn timecode_roundtrips_and_rejects_nonsense() {
        let t = TimeCode { hours: 1, minutes: 2, seconds: 3, frames: 24, kind: 1 };
        let p = encode_timecode(t);
        assert_eq!(p.len(), 19);
        assert_eq!(parse_timecode(&p), Some(t));
        assert_eq!(t.to_string(), "01:02:03:24");
        let mut bad = p.clone();
        bad[15] = 61;
        assert_eq!(parse_timecode(&bad), None);
        assert_eq!(parse_timecode(&p[..18]), None);
        assert_eq!(parse(&p), None, "not DMX");
    }

    #[test]
    fn timecode_source_filters_and_resets_stale_values() {
        let mut s = InputState::default();
        assert_eq!(s.timecode_source, TimeCodeSource::ArtNet);
        let t1 = TimeCode { hours: 1, minutes: 0, seconds: 0, frames: 0, kind: 1 };
        let t2 = TimeCode { hours: 2, minutes: 0, seconds: 0, frames: 0, kind: 1 };
        let now = Instant::now();

        s.accept_timecode(TimeCodeSource::Midi, t2, now);
        assert!(s.timecode.is_none(), "MIDI ignored while Art-Net is selected");
        s.accept_timecode(TimeCodeSource::ArtNet, t1, now);
        assert_eq!(s.timecode.map(|(tc, src, _)| (tc, src)), Some((t1, TimeCodeSource::ArtNet)));

        s.set_timecode_source(TimeCodeSource::Midi);
        assert!(s.timecode.is_none(), "switching source clears previous timecode");
        s.accept_timecode(TimeCodeSource::ArtNet, t1, now);
        assert!(s.timecode.is_none());
        s.accept_timecode(TimeCodeSource::Midi, t2, now);
        assert_eq!(s.timecode.map(|(tc, src, _)| (tc, src)), Some((t2, TimeCodeSource::Midi)));

        s.clear();
        assert_eq!(s.timecode_source, TimeCodeSource::Midi, "clear preserves selected timecode source");
        s.set_timecode_source(TimeCodeSource::None);
        s.accept_timecode(TimeCodeSource::None, t1, now);
        assert!(s.timecode.is_none());
    }
}
