//! Art-Net (Art-Net 4, ArtDmx only). Receiving is passive and safe; it feeds the digital twin.
//! Sending exists only for the virtual test device and defaults to loopback.
//!
//! Art-Net port-address `n` (0-based, 15 bit) maps to GNOM3D universe `n + 1`.

use gnom3d_core::dmx::{Universe, Universes};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 6454;
const ID: &[u8; 8] = b"Art-Net\0";
const OP_DMX: u16 = 0x5000;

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

#[derive(Debug, Default, Clone)]
pub struct InputState {
    pub universes: Universes,
    pub packets: u64,
    pub last_packet: Option<Instant>,
    pub last_source: Option<SocketAddr>,
}

impl InputState {
    /// True if data arrived recently (DMX refresh is at least ~1 Hz on any sane source).
    pub fn is_live(&self) -> bool {
        self.last_packet.is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }
}

/// Background UDP listener. Dropping it stops the thread.
pub struct Receiver {
    pub state: Arc<Mutex<InputState>>,
    stop: Arc<AtomicBool>,
    pub local_addr: SocketAddr,
}

impl Receiver {
    /// Bind and start listening (e.g. "0.0.0.0:6454"). Multiple sources: last packet wins.
    pub fn start(bind: &str) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(bind)?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let local_addr = socket.local_addr()?;
        let state = Arc::new(Mutex::new(InputState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::Builder::new().name("artnet-rx".into()).spawn(move || {
            let mut buf = [0u8; 1024];
            while !sp.load(Ordering::Relaxed) {
                let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
                let Some(p) = parse(&buf[..n]) else { continue };
                let mut s = st.lock().expect("artnet state poisoned");
                let uni: &mut Universe = s.universes.entry(p.port_address + 1).or_insert([0; 512]);
                uni[..p.data.len()].copy_from_slice(&p.data);
                s.packets += 1;
                s.last_packet = Some(Instant::now());
                s.last_source = Some(from);
            }
        })?;
        Ok(Self { state, stop, local_addr })
    }

    pub fn snapshot(&self) -> InputState {
        self.state.lock().expect("artnet state poisoned").clone()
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
        let rx = Receiver::start("127.0.0.1:0").unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&encode(0, 1, &[255; 512]), rx.local_addr).unwrap();
        let t = Instant::now();
        while rx.snapshot().packets == 0 && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = rx.snapshot();
        assert_eq!(s.packets, 1);
        assert_eq!(s.universes[&1][511], 255, "Art-Net universe 0 is GNOM3D universe 1");
        assert!(s.is_live());
    }
}
