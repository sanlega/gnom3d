//! sACN (ANSI E1.31-2016) data packets: root layer, framing layer, DMP layer. Only the null start
//! code (dimmer data) is used; sync and discovery packets are ignored.

use std::net::Ipv4Addr;

pub const PORT: u16 = 5568;
pub const MAX_UNIVERSE: u16 = 63999;
const ACN_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";
const VECTOR_ROOT_DATA: u32 = 0x0000_0004;
const VECTOR_FRAMING_DATA: u32 = 0x0000_0002;
const VECTOR_DMP_SET_PROPERTY: u8 = 0x02;
/// Offset of the DMX start code; levels follow it.
const START_CODE: usize = 125;

#[derive(Debug, PartialEq)]
pub struct SacnDmx {
    pub universe: u16,
    pub priority: u8,
    pub sequence: u8,
    pub source_name: String,
    /// Preview data is for visualisers only (E1.31 §6.2.6); a live view ignores it.
    pub preview: bool,
    pub terminated: bool,
    pub data: Vec<u8>,
}

/// Multicast group of a universe: 239.255.hi.lo.
pub fn multicast_group(universe: u16) -> Ipv4Addr {
    let [hi, lo] = universe.to_be_bytes();
    Ipv4Addr::new(239, 255, hi, lo)
}

fn be32(p: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}

pub fn parse(p: &[u8]) -> Option<SacnDmx> {
    if p.len() <= START_CODE
        || p[4..16] != *ACN_ID
        || be32(p, 18) != VECTOR_ROOT_DATA
        || be32(p, 40) != VECTOR_FRAMING_DATA
        || p[117] != VECTOR_DMP_SET_PROPERTY
    {
        return None;
    }
    let universe = u16::from_be_bytes([p[113], p[114]]);
    // Property value count includes the start code.
    let count = u16::from_be_bytes([p[123], p[124]]) as usize;
    if !(1..=MAX_UNIVERSE).contains(&universe) || !(1..=513).contains(&count) || p.len() < START_CODE + count || p[START_CODE] != 0 {
        return None;
    }
    let name = &p[44..108];
    let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
    Some(SacnDmx {
        universe,
        priority: p[108].min(200),
        sequence: p[111],
        source_name: String::from_utf8_lossy(name).into_owned(),
        preview: p[112] & 0x80 != 0,
        terminated: p[112] & 0x40 != 0,
        data: p[START_CODE + 1..START_CODE + count].to_vec(),
    })
}

/// A data packet (for the virtual test source and tests). `terminated` sets Stream_Terminated.
pub fn encode(universe: u16, priority: u8, sequence: u8, source_name: &str, terminated: bool, data: &[u8]) -> Vec<u8> {
    let data = &data[..data.len().min(512)];
    let total = START_CODE + 1 + data.len();
    let flags_len = |from: usize| (0x7000 | (total - from) as u16).to_be_bytes();
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x00, 0x10, 0x00, 0x00]); // preamble / postamble size
    p.extend_from_slice(ACN_ID);
    p.extend_from_slice(&flags_len(16));
    p.extend_from_slice(&VECTOR_ROOT_DATA.to_be_bytes());
    p.extend_from_slice(b"GNOM3D-virtual\0\0"); // CID: fixed 16 bytes identifying the test source
    p.extend_from_slice(&flags_len(38));
    p.extend_from_slice(&VECTOR_FRAMING_DATA.to_be_bytes());
    let mut name = [0u8; 64];
    let n = source_name.len().min(63);
    name[..n].copy_from_slice(&source_name.as_bytes()[..n]);
    p.extend_from_slice(&name);
    p.push(priority.min(200));
    p.extend_from_slice(&[0, 0]); // synchronization address: none
    p.push(sequence);
    p.push(if terminated { 0x40 } else { 0 });
    p.extend_from_slice(&universe.to_be_bytes());
    p.extend_from_slice(&flags_len(115));
    p.push(VECTOR_DMP_SET_PROPERTY);
    p.push(0xa1); // address type & data type
    p.extend_from_slice(&[0, 0, 0, 1]); // first property address 0, increment 1
    p.extend_from_slice(&((data.len() + 1) as u16).to_be_bytes());
    p.push(0); // null start code
    p.extend_from_slice(data);
    debug_assert_eq!(p.len(), total);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_parse_roundtrip_and_layout() {
        let data: Vec<u8> = (0..512).map(|i| (i * 7 % 256) as u8).collect();
        let p = encode(300, 150, 9, "FOH desk", false, &data);
        assert_eq!(p.len(), 638, "a full universe is 638 bytes");
        assert_eq!(u16::from_be_bytes([p[16], p[17]]), 0x7000 | 622, "root layer length");
        assert_eq!(u16::from_be_bytes([p[115], p[116]]), 0x7000 | 523, "DMP layer length");
        let d = parse(&p).unwrap();
        assert_eq!((d.universe, d.priority, d.sequence, d.source_name.as_str()), (300, 150, 9, "FOH desk"));
        assert!(!d.preview && !d.terminated);
        assert_eq!(d.data, data);
    }

    #[test]
    fn rejects_foreign_and_non_dimmer_packets() {
        let mut p = encode(1, 100, 0, "x", false, &[1, 2, 3]);
        assert!(parse(&p).is_some());
        p[START_CODE] = 0xdd; // per-address priority start code
        assert!(parse(&p).is_none());
        assert!(parse(&crate::encode(0, 1, &[0; 512])).is_none(), "Art-Net is not sACN");
        assert!(parse(&encode(0, 100, 0, "x", false, &[1])).is_none(), "universe 0 is invalid");
        assert_eq!(multicast_group(0x0102), Ipv4Addr::new(239, 255, 1, 2));
    }
}
