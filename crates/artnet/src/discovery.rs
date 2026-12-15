//! Read-only Art-Net 4 node discovery (`ArtPoll` / `ArtPollReply`) and DMX-GNOME status polling
//! (`GET /api/status`).
//!
//! Protocol references:
//! - Art-Net 4 Protocol Release V1.4, Document Revision 1.4dp (23/10/2025), Artistic Licence:
//!   - "ArtPoll" (pp. 16–19), "Table 1 - OpCodes" (p. 20)
//!   - "ArtPollReply" (pp. 25–33), "Table 4 - Style Codes" (p. 24)
//! - DMX-GNOME firmware (`firmware/API.md`, `firmware/src/main.cpp`, `firmware/src/config.cpp`,
//!   `firmware/src/api.cpp`, `firmware/lib/espArtnetRDM/espArtNetRDM.cpp`).
//!
//! Safety & security invariants:
//! - Strictly read-only toward devices: sends only `ArtPoll` (UDP) and `GET /api/status` (HTTP).
//!   Never sends `ArtAddress`, `ArtIpProg`, `POST`, or any configuration/control request.
//! - Every network reply (UDP and HTTP) is treated as untrusted data: lengths, port counts,
//!   strings, response sizes, HTTP framing, and JSON types are strictly bounded and validated.

use crate::{ID, Merge, PORT};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// Art-Net 4 protocol revision (`ProtVerHi = 0`, `ProtVerLo = 14`; ArtPoll packet definition, p. 18).
pub const PROTOCOL_VERSION: u16 = 14;

/// `OpPoll` opcode (Art-Net 4, Table 1 - OpCodes, p. 20; transmitted little-endian).
pub const OP_POLL: u16 = 0x2000;

/// `OpPollReply` opcode (Art-Net 4, Table 1 - OpCodes, p. 20; transmitted little-endian).
pub const OP_POLL_REPLY: u16 = 0x2100;

/// Minimum valid `ArtPoll` length in bytes (Art-Net 4, "ArtPoll: Minimum Packet Length", p. 17).
pub const ARTPOLL_MIN_LEN: usize = 14;

/// Minimum valid `ArtPollReply` length in bytes, ending after `MAC Lo`
/// (Art-Net 4, "ArtPollReply: Minimum Packet Length", p. 25).
pub const ARTPOLLREPLY_MIN_LEN: usize = 207;

/// Standard full `ArtPollReply` length in bytes, including optional fields through `Filler[10]`
/// (Art-Net 4, "ArtPollReply packet definition", pp. 25–33).
pub const ARTPOLLREPLY_FULL_LEN: usize = 239;

/// Hard upper bound on HTTP response bytes read from `GET /api/status` (64 KiB).
pub const MAX_HTTP_RESPONSE_BYTES: usize = 64 * 1024;

/// Maximum number of unique nodes collected during a single `discover` call.
const MAX_DISCOVERED_NODES: usize = 256;

/// Maximum number of `port.sources` entries returned by [`NodeStatus::sources`].
/// The DMX-GNOME firmware emits at most 2 sources (`api.cpp`); 16 leaves headroom while bounding untrusted JSON.
const MAX_STATUS_SOURCES: usize = 16;

/// Parsed `ArtPollReply` packet (Art-Net 4, "ArtPollReply packet definition", pp. 25–33).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollReply {
    /// Field 3 (bytes 10..14): Node's IPv4 address.
    pub ip: Ipv4Addr,
    /// Field 4 (bytes 14..16, little-endian): Art-Net UDP port (always `0x1936` = 6454 per spec).
    pub port: u16,
    /// Fields 5–6 (bytes 16..18, big-endian): `VersInfoH`/`VersInfoL` firmware revision number.
    pub firmware_version: u16,
    /// Field 7 (byte 18, low 7 bits): `NetSwitch`, bits 14..8 of the 15-bit Port-Address (`0..=127`).
    pub net: u8,
    /// Field 8 (byte 19, low 4 bits): `SubSwitch`, bits 7..4 of the 15-bit Port-Address (`0..=15`).
    pub subnet: u8,
    /// Fields 9–10 (bytes 20..22, big-endian): `OemHi`/`Oem` product code.
    pub oem: u16,
    /// Field 11 (byte 22): UBEA version (`0` if not programmed).
    pub ubea_version: u8,
    /// Field 12 (byte 23): `Status1` general status register.
    pub status1: u8,
    /// Fields 13–14 (bytes 24..26, little-endian): `EstaManLo`/`EstaManHi` ESTA manufacturer code.
    pub esta_man: u16,
    /// Field 15 (bytes 26..44): `PortName[18]` (formerly `ShortName`), NUL-terminated, max 17 chars + NUL.
    pub short_name: String,
    /// Field 16 (bytes 44..108): `LongName[64]`, NUL-terminated, max 63 chars + NUL.
    pub long_name: String,
    /// Field 17 (bytes 108..172): `NodeReport[64]`, NUL-terminated textual status report.
    pub node_report: String,
    /// Fields 18–19 (bytes 172..174, big-endian): `NumPortsHi`/`NumPortsLo`, validated `0..=4`.
    pub num_ports: u8,
    /// Field 20 (bytes 174..178): `PortTypes[4]` (bit 7 = can output from Art-Net, bit 6 = can input onto Art-Net, bits 5..0 = protocol).
    pub port_types: [u8; 4],
    /// Field 21 (bytes 178..182): `GoodInput[4]` input status bitfield per port.
    pub good_input: [u8; 4],
    /// Field 22 (bytes 182..186): `GoodOutputA[4]` output status bitfield per port.
    pub good_output: [u8; 4],
    /// Field 23 (bytes 186..190, low 4 bits each): `SwIn[4]`, bits 3..0 of each input port's 15-bit Port-Address (`0..=15`).
    pub sw_in: [u8; 4],
    /// Field 24 (bytes 190..194, low 4 bits each): `SwOut[4]`, bits 3..0 of each output port's 15-bit Port-Address (`0..=15`).
    pub sw_out: [u8; 4],
    /// Field 31 (byte 200): `Style` equipment style code (Table 4 - Style Codes, p. 24).
    pub style: u8,
    /// Fields 32–37 (bytes 201..207): Hardware MAC address (`MAC Hi`..`MAC Lo`).
    pub mac: [u8; 6],
    /// Field 38 (bytes 207..211, optional; zero if packet < 211 bytes): `BindIp[4]`.
    pub bind_ip: Ipv4Addr,
    /// Field 39 (byte 211, optional; zero if packet < 212 bytes): `BindIndex`.
    pub bind_index: u8,
    /// Field 40 (byte 212, optional; zero if packet < 213 bytes): `Status2` extended status flags.
    pub status2: u8,
    /// Field 41 (bytes 213..217, optional; zero if packet < 217 bytes): `GoodOutputB[4]`.
    pub good_output_b: [u8; 4],
    /// Field 42 (byte 217, optional; zero if packet < 218 bytes): `Status3` extended status flags.
    pub status3: u8,
}

impl PollReply {
    /// Full 15-bit Art-Net Port-Address (`net << 8 | subnet << 4 | sw_in[port]`) for input port `0..num_ports`
    /// when `port_types[port]` advertises input capability (bit 6 set; Art-Net 4, p. 28).
    pub fn input_port_address(&self, port: usize) -> Option<u16> {
        if port >= self.num_ports as usize || self.port_types[port] & 0x40 == 0 {
            return None;
        }
        Some(((self.net as u16) << 8) | ((self.subnet as u16) << 4) | (self.sw_in[port] as u16))
    }

    /// Full 15-bit Art-Net Port-Address (`net << 8 | subnet << 4 | sw_out[port]`) for output port `0..num_ports`
    /// when `port_types[port]` advertises output capability (bit 7 set; Art-Net 4, p. 28).
    pub fn output_port_address(&self, port: usize) -> Option<u16> {
        if port >= self.num_ports as usize || self.port_types[port] & 0x80 == 0 {
            return None;
        }
        Some(((self.net as u16) << 8) | ((self.subnet as u16) << 4) | (self.sw_out[port] as u16))
    }

    /// `Status1` bit 1: node is capable of RDM (Art-Net 4, p. 27).
    pub fn supports_rdm(&self) -> bool {
        self.status1 & 0x02 != 0
    }

    /// `Status2` bit 0: product supports web browser configuration (Art-Net 4, p. 31).
    pub fn supports_web_config(&self) -> bool {
        self.status2 & 0x01 != 0
    }

    /// `Status2` bit 1: node's IP is DHCP configured (Art-Net 4, p. 31).
    pub fn is_dhcp(&self) -> bool {
        self.status2 & 0x02 != 0
    }

    /// `Status2` bit 3: node supports 15-bit Port-Address (Art-Net 3/4; Art-Net 4, p. 31).
    pub fn supports_15bit_port_address(&self) -> bool {
        self.status2 & 0x08 != 0
    }

    /// `Status2` bit 4: node can switch between Art-Net and sACN (Art-Net 4, p. 31).
    pub fn supports_sacn_switch(&self) -> bool {
        self.status2 & 0x10 != 0
    }
}

/// Discovered Art-Net node returned by [`discover`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub reply: PollReply,
    /// Whether the `ArtPollReply` matches DMX-GNOME firmware evidence.
    ///
    /// Evidence used (from `firmware/src/config.cpp` lines 14–15):
    /// - Default `ShortName` (`cfg.name`): `"DMXgnome-%04X"`
    /// - Default `LongName` (`cfg.longName`): `"DMXgnome WiFi DMX node"`
    ///
    /// This flag is `true` iff `short_name` or `long_name` contains `"dmxgnome"` (ASCII
    /// case-insensitive). The firmware's `ARTNET_OEM` (`0x2BB9`) and `ESTA_MAN` (`0x7D00`) are
    /// deliberately NOT used as standalone proof because `firmware/src/main.cpp` lines 17–19
    /// document that they are inherited from `expanseElectronics` (`soloWiFi`), so matching on
    /// them would misclassify third-party `soloWiFi` nodes.
    pub is_dmxgnome: bool,
}

/// Deduce whether an `ArtPollReply` comes from a DMX-GNOME node using only firmware-emitted
/// name evidence (see [`Node::is_dmxgnome`]).
pub fn is_dmxgnome_reply(reply: &PollReply) -> bool {
    contains_ascii_case_insensitive(&reply.short_name, "dmxgnome") || contains_ascii_case_insensitive(&reply.long_name, "dmxgnome")
}

fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// Encode a minimal Art-Net 4 `ArtPoll` packet (14 bytes).
///
/// Layout per Art-Net 4 Protocol Release V1.4 (Rev 1.4dp, 23/10/2025):
/// - "ArtPoll: Minimum Packet Length" (p. 17): 14 bytes; omitted fields 7–14 are assumed zero.
/// - "ArtPoll packet definition" (pp. 18–19) & "Table 1 - OpCodes" (p. 20):
///   - `0..8`: `ID[8]` = `"Art-Net\0"`
///   - `8..10`: `OpCode` = `0x2000` (`OpPoll`, little-endian)
///   - `10`: `ProtVerHi` = `0`
///   - `11`: `ProtVerLo` = `14`
///   - `12`: `Flags` = `0` (Targeted Mode off, diagnostics off, reply only to poll)
///   - `13`: `DiagPriority` = `0`
pub fn encode_artpoll() -> Vec<u8> {
    let mut p = Vec::with_capacity(ARTPOLL_MIN_LEN);
    p.extend_from_slice(ID); // Field 1: ID[8] (0..8)
    p.extend_from_slice(&OP_POLL.to_le_bytes()); // Field 2: OpCode (8..10, LE)
    p.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes()); // Fields 3–4: ProtVerHi, ProtVerLo (10..12, BE)
    p.push(0); // Field 5: Flags (12)
    p.push(0); // Field 6: DiagPriority (13)
    debug_assert_eq!(p.len(), ARTPOLL_MIN_LEN);
    p
}

/// Parse and validate an Art-Net 4 `ArtPollReply` packet from untrusted UDP bytes.
///
/// Layout per Art-Net 4 Protocol Release V1.4 (Rev 1.4dp, 23/10/2025):
/// - "ArtPollReply: Minimum Packet Length" (p. 25): packets of 207 bytes or larger are accepted;
///   any fields beyond the received length are assumed zero.
/// - "ArtPollReply packet definition" (pp. 25–33):
///   - `0..8`: `ID[8]` = `"Art-Net\0"`
///   - `8..10`: `OpCode` = `0x2100` (`OpPollReply`, little-endian)
///   - `10..14`: `IP Address[4]`
///   - `14..16`: `Port` (little-endian, must be non-zero; standard `0x1936` = 6454)
///   - `16..18`: `VersInfoH`, `VersInfoL` (big-endian)
///   - `18`: `NetSwitch` (bits 6..0)
///   - `19`: `SubSwitch` (bits 3..0)
///   - `20..22`: `OemHi`, `Oem` (big-endian)
///   - `22`: `Ubea Version`
///   - `23`: `Status1`
///   - `24..26`: `EstaManLo`, `EstaManHi` (little-endian)
///   - `26..44`: `PortName[18]` (formerly `ShortName`)
///   - `44..108`: `LongName[64]`
///   - `108..172`: `NodeReport[64]`
///   - `172..174`: `NumPortsHi`, `NumPortsLo` (big-endian, validated `<= 4`)
///   - `174..178`: `PortTypes[4]`
///   - `178..182`: `GoodInput[4]`
///   - `182..186`: `GoodOutputA[4]`
///   - `186..190`: `SwIn[4]` (low nibble per port)
///   - `190..194`: `SwOut[4]` (low nibble per port)
///   - `200`: `Style`
///   - `201..207`: `MAC[6]`
///   - `207..211`: `BindIp[4]` (optional, defaults to `0.0.0.0`)
///   - `211`: `BindIndex` (optional, defaults to `0`)
///   - `212`: `Status2` (optional, defaults to `0`)
///   - `213..217`: `GoodOutputB[4]` (optional, defaults to `[0; 4]`)
///   - `217`: `Status3` (optional, defaults to `0`)
pub fn parse_artpollreply(packet: &[u8]) -> Option<PollReply> {
    if packet.len() < ARTPOLLREPLY_MIN_LEN {
        return None;
    }
    if &packet[0..8] != ID {
        return None;
    }
    if u16::from_le_bytes([packet[8], packet[9]]) != OP_POLL_REPLY {
        return None;
    }

    let ip = Ipv4Addr::new(packet[10], packet[11], packet[12], packet[13]);
    let port = u16::from_le_bytes([packet[14], packet[15]]);
    if port == 0 {
        return None;
    }
    let firmware_version = u16::from_be_bytes([packet[16], packet[17]]);
    let net = packet[18] & 0x7f;
    let subnet = packet[19] & 0x0f;
    let oem = u16::from_be_bytes([packet[20], packet[21]]);
    let ubea_version = packet[22];
    let status1 = packet[23];
    let esta_man = u16::from_le_bytes([packet[24], packet[25]]);

    let short_name = parse_fixed_string(&packet[26..44]);
    let long_name = parse_fixed_string(&packet[44..108]);
    let node_report = parse_fixed_string(&packet[108..172]);

    let num_ports_raw = u16::from_be_bytes([packet[172], packet[173]]);
    if num_ports_raw > 4 {
        return None;
    }
    let num_ports = num_ports_raw as u8;

    let port_types = [packet[174], packet[175], packet[176], packet[177]];
    let good_input = [packet[178], packet[179], packet[180], packet[181]];
    let good_output = [packet[182], packet[183], packet[184], packet[185]];
    let sw_in = [packet[186] & 0x0f, packet[187] & 0x0f, packet[188] & 0x0f, packet[189] & 0x0f];
    let sw_out = [packet[190] & 0x0f, packet[191] & 0x0f, packet[192] & 0x0f, packet[193] & 0x0f];

    let style = packet[200];
    let mac = [packet[201], packet[202], packet[203], packet[204], packet[205], packet[206]];

    // Optional fields after the 207-byte minimum are assumed zero when omitted (Art-Net 4, p. 25).
    let bind_ip =
        if packet.len() >= 211 { Ipv4Addr::new(packet[207], packet[208], packet[209], packet[210]) } else { Ipv4Addr::UNSPECIFIED };
    let bind_index = packet.get(211).copied().unwrap_or(0);
    let status2 = packet.get(212).copied().unwrap_or(0);
    let good_output_b = [
        packet.get(213).copied().unwrap_or(0),
        packet.get(214).copied().unwrap_or(0),
        packet.get(215).copied().unwrap_or(0),
        packet.get(216).copied().unwrap_or(0),
    ];
    let status3 = packet.get(217).copied().unwrap_or(0);

    Some(PollReply {
        ip,
        port,
        firmware_version,
        net,
        subnet,
        oem,
        ubea_version,
        status1,
        esta_man,
        short_name,
        long_name,
        node_report,
        num_ports,
        port_types,
        good_input,
        good_output,
        sw_in,
        sw_out,
        style,
        mac,
        bind_ip,
        bind_index,
        status2,
        good_output_b,
        status3,
    })
}

/// Decode a fixed-width NUL-terminated string field from untrusted packet bytes, stripping control chars.
fn parse_fixed_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).chars().filter(|c| !c.is_control()).collect()
}

fn discovery_targets(bind: Ipv4Addr) -> Vec<SocketAddrV4> {
    let mut targets = Vec::with_capacity(2);
    targets.push(SocketAddrV4::new(Ipv4Addr::BROADCAST, PORT));
    if bind.octets()[0] == 2 {
        targets.push(SocketAddrV4::new(Ipv4Addr::new(2, 255, 255, 255), PORT));
    }
    targets
}

/// Discover Art-Net nodes by broadcasting one `ArtPoll` and collecting `ArtPollReply` packets
/// until `timeout`, on an ephemeral port.
///
/// Only finds nodes that answer to the poll's source port. Nodes that follow Art-Net 4 to the
/// letter, DMX-GNOME included (it broadcasts its reply to port 6454), answer on port 6454: use
/// `Receiver::poll` on the Art-Net receiver, which records them in `InputState::nodes`.
///
/// Sends to `255.255.255.255:6454`, and additionally to `2.255.255.255:6454` when `bind` is in
/// `2.0.0.0/8` (Art-Net 4 primary subnet / DMX-GNOME hotspot network). Replies are deduplicated
/// by the node's reported IPv4 address.
pub fn discover(bind: Ipv4Addr, timeout: Duration) -> io::Result<Vec<Node>> {
    discover_to(bind, &discovery_targets(bind), timeout)
}

fn discover_to(bind: Ipv4Addr, targets: &[SocketAddrV4], timeout: Duration) -> io::Result<Vec<Node>> {
    let socket = UdpSocket::bind(SocketAddrV4::new(bind, 0))?;
    socket.set_broadcast(true)?;

    let poll = encode_artpoll();
    let mut sent_any = false;
    let mut last_err = None;
    for target in targets {
        match socket.send_to(&poll, target) {
            Ok(_) => sent_any = true,
            Err(e) => last_err = Some(e),
        }
    }
    if !sent_any {
        return Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no discovery target")));
    }

    if timeout.is_zero() {
        return Ok(Vec::new());
    }

    let deadline = Instant::now() + timeout;
    let mut nodes: BTreeMap<Ipv4Addr, Node> = BTreeMap::new();
    let mut buf = [0u8; 1024];

    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if remaining.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut buf) {
            Ok((n, _from)) => {
                if let Some(reply) = parse_artpollreply(&buf[..n])
                    && !nodes.contains_key(&reply.ip)
                    && nodes.len() < MAX_DISCOVERED_NODES
                {
                    let is_dmxgnome = is_dmxgnome_reply(&reply);
                    nodes.insert(reply.ip, Node { reply, is_dmxgnome });
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            // Interrupted syscalls and Windows ICMP Port Unreachable (WSAECONNRESET) on UDP sockets
            // should not abort collecting replies from other nodes.
            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::ConnectionReset) => continue,
            Err(e) => return Err(e),
        }
    }

    Ok(nodes.into_values().collect())
}

/// DMX-GNOME port mode documented in `firmware/API.md` (`port.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortMode {
    DmxOut,
    DmxIn,
    Pixels,
}

/// DMX-GNOME active source protocol documented in `firmware/API.md` (`port.sources[].proto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceProto {
    ArtNet,
    Sacn,
    Dmx,
}

/// One active source entry from `GET /api/status` (`port.sources[]` in `firmware/API.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSource {
    pub proto: SourceProto,
    /// Present for `"artnet"` and `"sacn"`; absent (`None`) for wired `"dmx"` input.
    pub ip: Option<Ipv4Addr>,
    /// Milliseconds since the last frame from this source (`age`).
    pub age_ms: u64,
}

/// Parsed JSON body of a DMX-GNOME `GET /api/status` response (`firmware/API.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct NodeStatus {
    pub raw: serde_json::Value,
}

impl NodeStatus {
    /// Raw JSON object returned by `GET /api/status`.
    pub fn raw(&self) -> &serde_json::Value {
        &self.raw
    }

    /// Node short name (`name`).
    pub fn name(&self) -> Option<&str> {
        self.raw.get("name")?.as_str()
    }

    /// Firmware version string (`version`, e.g. `"v0.2.0"`).
    pub fn firmware_version(&self) -> Option<&str> {
        self.raw.get("version")?.as_str()
    }

    /// OTA update base URL (`updateUrl`).
    pub fn update_url(&self) -> Option<&str> {
        self.raw.get("updateUrl")?.as_str()
    }

    /// MAC address string (`mac`, e.g. `"AA:BB:CC:DD:EE:FF"`).
    pub fn mac(&self) -> Option<&str> {
        self.raw.get("mac")?.as_str()
    }

    /// mDNS host name (`host`, e.g. `"dmxgnome-1a2b.local"`).
    pub fn host(&self) -> Option<&str> {
        self.raw.get("host")?.as_str()
    }

    /// Uptime in seconds (`uptime`).
    pub fn uptime_secs(&self) -> Option<u64> {
        self.raw.get("uptime")?.as_u64()
    }

    /// Free ESP8266 heap in bytes (`heap`).
    pub fn heap(&self) -> Option<u64> {
        self.raw.get("heap")?.as_u64()
    }

    /// Whether LEDs are currently flashing in identify mode (`identify`).
    pub fn identify(&self) -> Option<bool> {
        self.raw.get("identify")?.as_bool()
    }

    /// Whether a restart is scheduled (`restarting`).
    pub fn restarting(&self) -> Option<bool> {
        self.raw.get("restarting")?.as_bool()
    }

    /// WiFi mode (`wifi.mode`: `"hotspot"` or `"join"`).
    pub fn wifi_mode(&self) -> Option<&str> {
        match self.raw.get("wifi")?.get("mode")?.as_str()? {
            m @ ("hotspot" | "join") => Some(m),
            _ => None,
        }
    }

    /// Whether the node fell back to its own hotspot (`wifi.fallback`).
    pub fn wifi_fallback(&self) -> Option<bool> {
        self.raw.get("wifi")?.get("fallback")?.as_bool()
    }

    /// Active WiFi SSID (`wifi.ssid`).
    pub fn wifi_ssid(&self) -> Option<&str> {
        self.raw.get("wifi")?.get("ssid")?.as_str()
    }

    /// Reported IPv4 address (`wifi.ip`).
    pub fn wifi_ip(&self) -> Option<Ipv4Addr> {
        self.raw.get("wifi")?.get("ip")?.as_str()?.parse().ok()
    }

    /// Reported IPv4 subnet mask (`wifi.mask`).
    pub fn wifi_mask(&self) -> Option<Ipv4Addr> {
        self.raw.get("wifi")?.get("mask")?.as_str()?.parse().ok()
    }

    /// Active WiFi channel (`wifi.channel`).
    pub fn wifi_channel(&self) -> Option<u8> {
        let ch = self.raw.get("wifi")?.get("channel")?.as_u64()?;
        u8::try_from(ch).ok()
    }

    /// Connected client count in `hotspot` mode (`wifi.clients`).
    pub fn wifi_clients(&self) -> Option<u64> {
        self.raw.get("wifi")?.get("clients")?.as_u64()
    }

    /// WiFi signal strength in dBm in `join` mode (`wifi.rssi`).
    pub fn wifi_rssi(&self) -> Option<i64> {
        self.raw.get("wifi")?.get("rssi")?.as_i64()
    }

    /// Configured DMX port mode (`port.mode`: `"dmx_out"`, `"dmx_in"`, or `"pixels"`).
    pub fn port_mode(&self) -> Option<PortMode> {
        match self.raw.get("port")?.get("mode")?.as_str()? {
            "dmx_out" => Some(PortMode::DmxOut),
            "dmx_in" => Some(PortMode::DmxIn),
            "pixels" => Some(PortMode::Pixels),
            _ => None,
        }
    }

    /// Configured Art-Net 15-bit port-address (`port.universe`, validated `0..=32767`).
    pub fn port_universe(&self) -> Option<u16> {
        let u = self.raw.get("port")?.get("universe")?.as_u64()?;
        (u <= 32_767).then_some(u as u16)
    }

    /// Whether a DMX frame was received or read within the last second (`port.active`).
    pub fn port_active(&self) -> Option<bool> {
        self.raw.get("port")?.get("active")?.as_bool()
    }

    /// Current DMX frame rate (`port.fps`).
    pub fn port_fps(&self) -> Option<u64> {
        self.raw.get("port")?.get("fps")?.as_u64()
    }

    /// Number of discovered RDM devices (`port.rdmDevices`).
    pub fn rdm_devices(&self) -> Option<u64> {
        self.raw.get("port")?.get("rdmDevices")?.as_u64()
    }

    /// Whether the port is holding the last DMX look after signal loss (`port.holding`).
    pub fn holding(&self) -> Option<bool> {
        self.raw.get("port")?.get("holding")?.as_bool()
    }

    /// Whether the stored standalone show is playing (`port.standalone`).
    pub fn standalone(&self) -> Option<bool> {
        self.raw.get("port")?.get("standalone")?.as_bool()
    }

    /// Merge policy on the port (`port.merge`: `"htp"` or `"ltp"`, firmware >= v0.4).
    pub fn merge(&self) -> Option<Merge> {
        match self.raw.get("port")?.get("merge")?.as_str()? {
            "htp" => Some(Merge::Htp),
            "ltp" => Some(Merge::Ltp),
            _ => None,
        }
    }

    /// Whether two sources are currently being merged on the port (`port.merging`, firmware >= v0.4).
    pub fn merging(&self) -> Option<bool> {
        self.raw.get("port")?.get("merging")?.as_bool()
    }

    /// Active sources feeding the port (`port.sources`, firmware >= v0.4).
    /// Malformed entries are skipped and the list is bounded to [`MAX_STATUS_SOURCES`].
    pub fn sources(&self) -> Vec<StatusSource> {
        let Some(items) = self.raw.get("port").and_then(|p| p.get("sources")).and_then(|s| s.as_array()) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(items.len().min(MAX_STATUS_SOURCES));
        for item in items.iter().take(MAX_STATUS_SOURCES) {
            let Some(proto_str) = item.get("proto").and_then(|v| v.as_str()) else { continue };
            let proto = match proto_str {
                "artnet" => SourceProto::ArtNet,
                "sacn" => SourceProto::Sacn,
                "dmx" => SourceProto::Dmx,
                _ => continue,
            };
            let Some(age_ms) = item.get("age").and_then(|v| v.as_u64()) else { continue };
            let ip = match item.get("ip") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => match v.as_str().and_then(|s| s.parse::<Ipv4Addr>().ok()) {
                    Some(addr) => Some(addr),
                    None => continue,
                },
            };
            out.push(StatusSource { proto, ip, age_ms });
        }
        out
    }
}

/// Fetch read-only live status from a DMX-GNOME node via `GET http://<ip>/api/status`.
///
/// Uses a minimal HTTP/1.1 request over `std::net::TcpStream` with read/write timeouts, caps
/// the entire HTTP response at [`MAX_HTTP_RESPONSE_BYTES`] (64 KiB), validates the HTTP status
/// and framing, and parses the JSON object body. Never sends any other HTTP method or path.
pub fn fetch_status(ip: Ipv4Addr, timeout: Duration) -> Result<NodeStatus, String> {
    fetch_status_addr(SocketAddr::V4(SocketAddrV4::new(ip, 80)), timeout)
}

fn fetch_status_addr(addr: SocketAddr, timeout: Duration) -> Result<NodeStatus, String> {
    if timeout.is_zero() {
        return Err("timeout must be non-zero".to_string());
    }

    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect {addr}: {e}"))?;
    stream.set_read_timeout(Some(timeout)).map_err(|e| format!("set read timeout: {e}"))?;
    stream.set_write_timeout(Some(timeout)).map_err(|e| format!("set write timeout: {e}"))?;

    let host = match addr.port() {
        80 => addr.ip().to_string(),
        port => format!("{}:{port}", addr.ip()),
    };
    let req = format!("GET /api/status HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| format!("write request: {e}"))?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "timed out reading /api/status".to_string())?;
        stream.set_read_timeout(Some(remaining)).map_err(|e| format!("set read timeout: {e}"))?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > MAX_HTTP_RESPONSE_BYTES {
                    return Err(format!("response exceeds {MAX_HTTP_RESPONSE_BYTES} byte limit"));
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("read response: {e}")),
        }
    }

    parse_http_json_status(&raw)
}

fn parse_http_json_status(raw: &[u8]) -> Result<NodeStatus, String> {
    let header_end =
        raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| "malformed HTTP response: missing header terminator".to_string())?;
    let head_str = std::str::from_utf8(&raw[..header_end]).map_err(|_| "malformed HTTP response: non-UTF-8 headers".to_string())?;
    let mut lines = head_str.split("\r\n");

    let status_line = lines.next().ok_or_else(|| "malformed HTTP response: empty status line".to_string())?;
    let mut status_parts = status_line.split_ascii_whitespace();
    let version = status_parts.next().unwrap_or("");
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(format!("malformed HTTP version: {version:?}"));
    }
    let code: u16 = status_parts
        .next()
        .and_then(|s| if s.len() == 3 { s.parse().ok() } else { None })
        .ok_or_else(|| "malformed HTTP status code".to_string())?;
    if code != 200 {
        return Err(format!("HTTP status {code}"));
    }

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err("malformed HTTP header line".to_string());
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err("duplicate Content-Length header".to_string());
            }
            let len: usize = value.parse().map_err(|_| "invalid Content-Length header".to_string())?;
            if len > MAX_HTTP_RESPONSE_BYTES {
                return Err(format!("Content-Length {len} exceeds {MAX_HTTP_RESPONSE_BYTES} byte limit"));
            }
            content_length = Some(len);
        } else if name.eq_ignore_ascii_case("transfer-encoding") && value.split(',').any(|t| t.trim().eq_ignore_ascii_case("chunked")) {
            chunked = true;
        }
    }

    if chunked && content_length.is_some() {
        return Err("ambiguous HTTP framing: both Transfer-Encoding: chunked and Content-Length".to_string());
    }

    let body_raw = &raw[header_end + 4..];
    let decoded;
    let body = if chunked {
        decoded = decode_chunked(body_raw)?;
        decoded.as_slice()
    } else if let Some(len) = content_length {
        if body_raw.len() < len {
            return Err(format!("truncated HTTP body: expected {len} bytes, got {}", body_raw.len()));
        }
        &body_raw[..len]
    } else {
        body_raw
    };

    let value: serde_json::Value = serde_json::from_slice(body).map_err(|e| format!("invalid JSON in /api/status: {e}"))?;
    if !value.is_object() {
        return Err("expected JSON object from /api/status".to_string());
    }
    Ok(NodeStatus { raw: value })
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let crlf =
            body.windows(2).position(|w| w == b"\r\n").ok_or_else(|| "malformed chunked body: missing chunk size CRLF".to_string())?;
        let size_line = std::str::from_utf8(&body[..crlf]).map_err(|_| "malformed chunked size".to_string())?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).map_err(|_| "invalid chunk size".to_string())?;
        body = &body[crlf + 2..];
        if chunk_len == 0 {
            if !body.ends_with(b"\r\n") {
                return Err("truncated chunked terminator".to_string());
            }
            return Ok(out);
        }
        if body.len() < chunk_len + 2 || &body[chunk_len..chunk_len + 2] != b"\r\n" {
            return Err("truncated or malformed chunk data".to_string());
        }
        if out.len().saturating_add(chunk_len) > MAX_HTTP_RESPONSE_BYTES {
            return Err(format!("decoded chunked body exceeds {MAX_HTTP_RESPONSE_BYTES} byte limit"));
        }
        out.extend_from_slice(&body[..chunk_len]);
        body = &body[chunk_len + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Build a valid 239-byte Art-Net 4 `ArtPollReply` matching the DMX-GNOME firmware layout.
    #[allow(clippy::too_many_arguments)]
    fn build_poll_reply(
        ip: Ipv4Addr,
        fw: u16,
        net: u8,
        subnet: u8,
        oem: u16,
        esta: u16,
        short_name: &str,
        long_name: &str,
        node_report: &str,
        num_ports: u16,
        port_types: [u8; 4],
        good_input: [u8; 4],
        good_output: [u8; 4],
        sw_in: [u8; 4],
        sw_out: [u8; 4],
        mac: [u8; 6],
        status1: u8,
        status2: u8,
    ) -> Vec<u8> {
        let mut b = vec![0u8; ARTPOLLREPLY_FULL_LEN];
        b[0..8].copy_from_slice(ID);
        b[8..10].copy_from_slice(&OP_POLL_REPLY.to_le_bytes());
        b[10..14].copy_from_slice(&ip.octets());
        b[14..16].copy_from_slice(&PORT.to_le_bytes());
        b[16..18].copy_from_slice(&fw.to_be_bytes());
        b[18] = net;
        b[19] = subnet;
        b[20..22].copy_from_slice(&oem.to_be_bytes());
        b[22] = 0; // UBEA version
        b[23] = status1;
        b[24..26].copy_from_slice(&esta.to_le_bytes());

        let sn = short_name.as_bytes();
        b[26..26 + sn.len().min(17)].copy_from_slice(&sn[..sn.len().min(17)]);
        let ln = long_name.as_bytes();
        b[44..44 + ln.len().min(63)].copy_from_slice(&ln[..ln.len().min(63)]);
        let nr = node_report.as_bytes();
        b[108..108 + nr.len().min(63)].copy_from_slice(&nr[..nr.len().min(63)]);

        b[172..174].copy_from_slice(&num_ports.to_be_bytes());
        b[174..178].copy_from_slice(&port_types);
        b[178..182].copy_from_slice(&good_input);
        b[182..186].copy_from_slice(&good_output);
        b[186..190].copy_from_slice(&sw_in);
        b[190..194].copy_from_slice(&sw_out);
        b[200] = 0x00; // Style: StNode
        b[201..207].copy_from_slice(&mac);
        b[207..211].copy_from_slice(&ip.octets()); // BindIp
        b[211] = 1; // BindIndex
        b[212] = status2;
        b
    }

    #[test]
    fn encode_artpoll_matches_artnet4_spec() {
        let p = encode_artpoll();
        assert_eq!(p.len(), 14);
        assert_eq!(
            p,
            vec![
                b'A', b'r', b't', b'-', b'N', b'e', b't', 0x00, // ID[8]
                0x00, 0x20, // OpCode = OpPoll (0x2000 LE)
                0x00, 0x0e, // ProtVerHi = 0, ProtVerLo = 14
                0x00, // Flags = 0
                0x00, // DiagPriority = 0
            ]
        );
    }

    #[test]
    fn art_net_receiver_records_replies_sent_to_port_6454() {
        // DMX-GNOME broadcasts its ArtPollReply to port 6454: the Art-Net receiver must pick it up.
        let state = std::sync::Arc::new(std::sync::Mutex::new(crate::InputState::default()));
        let rx = crate::Receiver::start(crate::Protocol::ArtNet, "127.0.0.1:0", state.clone()).unwrap();
        let raw = build_poll_reply(
            Ipv4Addr::new(2, 0, 0, 1),
            0x0400,
            0,
            0,
            0x2BB9,
            0x7D00,
            "DMXgnome-1A2B",
            "DMXgnome WiFi DMX node",
            "#0001[0] OK",
            1,
            [0x80, 0, 0, 0],
            [0, 0, 0, 0],
            [0x80, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            0,
            0,
        );
        UdpSocket::bind("127.0.0.1:0").unwrap().send_to(&raw, rx.local_addr).unwrap();
        let t = Instant::now();
        while state.lock().unwrap().nodes.is_empty() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = state.lock().unwrap();
        // The packet claims 2.0.0.1, but the node is recorded at the address it really sent from.
        let (node, _) = &s.nodes[&Ipv4Addr::LOCALHOST];
        assert_eq!(node.reply.ip, Ipv4Addr::LOCALHOST);
        assert!(node.is_dmxgnome);
        assert!(s.universes.is_empty(), "a reply is not DMX");
    }

    #[test]
    fn parse_hand_built_artpollreply_and_reject_bad_inputs() {
        let raw = build_poll_reply(
            Ipv4Addr::new(2, 0, 0, 1),
            0x0400,
            0x03,
            0x05,
            0x2BB9,
            0x7D00,
            "DMXgnome-1A2B",
            "DMXgnome WiFi DMX node",
            "#0001[0] OK: DMX out 42 fps",
            2,
            [0x80, 0x40, 0, 0],
            [0, 0x80, 0, 0],
            [0x81, 0, 0, 0],
            [0, 0x07, 0, 0],
            [0x02, 0, 0, 0],
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            0b1111_0010,
            29,
        );

        let r = parse_artpollreply(&raw).expect("valid ArtPollReply");
        assert_eq!(r.ip, Ipv4Addr::new(2, 0, 0, 1));
        assert_eq!(r.port, 6454);
        assert_eq!(r.firmware_version, 0x0400);
        assert_eq!(r.net, 0x03);
        assert_eq!(r.subnet, 0x05);
        assert_eq!(r.oem, 0x2BB9);
        assert_eq!(r.esta_man, 0x7D00);
        assert_eq!(r.short_name, "DMXgnome-1A2B");
        assert_eq!(r.long_name, "DMXgnome WiFi DMX node");
        assert_eq!(r.node_report, "#0001[0] OK: DMX out 42 fps");
        assert_eq!(r.num_ports, 2);
        assert_eq!(r.port_types, [0x80, 0x40, 0, 0]);
        assert_eq!(r.good_input, [0, 0x80, 0, 0]);
        assert_eq!(r.good_output, [0x81, 0, 0, 0]);
        assert_eq!(r.sw_in, [0, 0x07, 0, 0]);
        assert_eq!(r.sw_out, [0x02, 0, 0, 0]);
        assert_eq!(r.output_port_address(0), Some((0x03 << 8) | (0x05 << 4) | 0x02));
        assert_eq!(r.input_port_address(0), None);
        assert_eq!(r.input_port_address(1), Some((0x03 << 8) | (0x05 << 4) | 0x07));
        assert_eq!(r.output_port_address(2), None);
        assert_eq!(r.mac, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
        assert_eq!(r.status1, 0b1111_0010);
        assert_eq!(r.status2, 29);
        assert!(r.supports_rdm());
        assert!(r.supports_web_config());
        assert!(!r.is_dhcp());
        assert!(r.supports_15bit_port_address());
        assert!(r.supports_sacn_switch());
        assert!(is_dmxgnome_reply(&r));

        // Minimum 207-byte packet is valid per Art-Net 4 (p. 25); trailing fields default to zero.
        let min_reply = parse_artpollreply(&raw[..ARTPOLLREPLY_MIN_LEN]).expect("207-byte minimum");
        assert_eq!(min_reply.bind_ip, Ipv4Addr::UNSPECIFIED);
        assert_eq!(min_reply.status2, 0);
        assert_eq!(min_reply.status3, 0);

        // Truncated below 207 bytes must be rejected.
        assert_eq!(parse_artpollreply(&raw[..ARTPOLLREPLY_MIN_LEN - 1]), None);
        assert_eq!(parse_artpollreply(&[]), None);
        assert_eq!(parse_artpollreply(b"not art-net at all"), None);

        // Wrong opcode (ArtDmx / ArtPoll) must be rejected.
        let mut wrong_op = raw.clone();
        wrong_op[8..10].copy_from_slice(&OP_POLL.to_le_bytes());
        assert_eq!(parse_artpollreply(&wrong_op), None);

        // NumPorts > 4 must be rejected.
        let mut bad_ports = raw.clone();
        bad_ports[172..174].copy_from_slice(&5u16.to_be_bytes());
        assert_eq!(parse_artpollreply(&bad_ports), None);

        // Zero port must be rejected.
        let mut zero_port = raw.clone();
        zero_port[14..16].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_artpollreply(&zero_port), None);

        // Control characters in untrusted string fields are stripped.
        let mut dirty = raw.clone();
        dirty[26..34].copy_from_slice(b"Bad\x1b[31m");
        dirty[34] = 0;
        let cleaned = parse_artpollreply(&dirty).unwrap();
        assert_eq!(cleaned.short_name, "Bad[31m");

        // Third-party node sharing inherited soloWiFi OEM/ESTA codes without DMXgnome name is NOT flagged.
        let third_party = build_poll_reply(
            Ipv4Addr::new(192, 168, 1, 50),
            0x0200,
            0,
            0,
            0x2BB9,
            0x7D00,
            "soloWiFi",
            "expanseElectronics soloWiFi",
            "#0001[0] ok",
            1,
            [0x80, 0, 0, 0],
            [0; 4],
            [0x80, 0, 0, 0],
            [0; 4],
            [0; 4],
            [1, 2, 3, 4, 5, 6],
            0,
            0,
        );
        let tp = parse_artpollreply(&third_party).unwrap();
        assert!(!is_dmxgnome_reply(&tp));
    }

    #[test]
    fn discover_loopback_finds_fake_node_and_dedups_by_ip() {
        let fake = UdpSocket::bind("127.0.0.1:0").unwrap();
        let fake_addr = match fake.local_addr().unwrap() {
            SocketAddr::V4(v4) => v4,
            SocketAddr::V6(_) => unreachable!(),
        };
        fake.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

        let reply_gnome = build_poll_reply(
            Ipv4Addr::new(127, 0, 0, 1),
            0x0400,
            0,
            0,
            0x2BB9,
            0x7D00,
            "DMXgnome-BEEF",
            "DMXgnome WiFi DMX node",
            "#0001[1] OK: DMX out 40 fps",
            1,
            [0x80, 0, 0, 0],
            [0; 4],
            [0x80, 0, 0, 0],
            [0; 4],
            [0x03, 0, 0, 0],
            [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            0b1111_0010,
            31,
        );
        let reply_other = build_poll_reply(
            Ipv4Addr::new(10, 0, 0, 9),
            0x0100,
            0,
            1,
            0x00FF,
            0x0000,
            "Enttec ODE",
            "ODE Mk3 Art-Net node",
            "#0001[0] ok",
            1,
            [0x80, 0, 0, 0],
            [0; 4],
            [0x80, 0, 0, 0],
            [0; 4],
            [0x01, 0, 0, 0],
            [0xAA, 0x00, 0x00, 0x00, 0x00, 0x01],
            0,
            0,
        );

        let server = std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let (n, from) = fake.recv_from(&mut buf).expect("receive ArtPoll");
            assert_eq!(&buf[..n], encode_artpoll().as_slice());
            // Send garbage, then gnome twice (to verify dedup), then a third-party node.
            fake.send_to(b"garbage", from).unwrap();
            fake.send_to(&reply_gnome, from).unwrap();
            fake.send_to(&reply_gnome, from).unwrap();
            fake.send_to(&reply_other, from).unwrap();
        });

        let found = discover_to(Ipv4Addr::LOCALHOST, &[fake_addr], Duration::from_millis(250)).unwrap();
        server.join().unwrap();

        assert_eq!(found.len(), 2, "duplicates by IP and garbage packets are filtered");
        let other = found.iter().find(|n| n.reply.ip == Ipv4Addr::new(10, 0, 0, 9)).expect("third-party node");
        assert!(!other.is_dmxgnome);
        assert_eq!(other.reply.short_name, "Enttec ODE");

        let gnome = found.iter().find(|n| n.reply.ip == Ipv4Addr::LOCALHOST).expect("DMXgnome node");
        assert!(gnome.is_dmxgnome);
        assert_eq!(gnome.reply.short_name, "DMXgnome-BEEF");
        assert_eq!(gnome.reply.output_port_address(0), Some(3));

        // Verify broadcast target selection for normal vs 2.0.0.0/8 binds.
        assert_eq!(discovery_targets(Ipv4Addr::UNSPECIFIED), vec![SocketAddrV4::new(Ipv4Addr::BROADCAST, PORT)]);
        assert_eq!(
            discovery_targets(Ipv4Addr::new(2, 0, 0, 10)),
            vec![SocketAddrV4::new(Ipv4Addr::BROADCAST, PORT), SocketAddrV4::new(Ipv4Addr::new(2, 255, 255, 255), PORT)]
        );
    }

    fn serve_once(response: Vec<u8>) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut req_buf = [0u8; 1024];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            String::from_utf8_lossy(&req_buf[..n]).into_owned()
        });
        (addr, handle)
    }

    #[test]
    fn fetch_status_parses_api_md_sample() {
        // Sample JSON copied verbatim from firmware/API.md (GET /api/status).
        let body = r#"{
  "name": "DMXgnome-1A2B", "version": "v0.2.0", "updateUrl": "https://sanlega.github.io/dmxgnome/",
  "mac": "AA:BB:CC:DD:EE:FF", "host": "dmxgnome-1a2b.local", "uptime": 3720, "heap": 31000,
  "identify": false, "restarting": false,
  "wifi": { "mode": "hotspot", "fallback": false, "ssid": "DMXgnome-1A2B", "ip": "2.0.0.1", "mask": "255.0.0.0", "channel": 6, "clients": 1 },
  "port": { "mode": "dmx_out", "universe": 0, "active": true, "fps": 42, "rdmDevices": 2, "holding": false, "standalone": false,
            "merge": "htp", "merging": true,
            "sources": [ { "proto": "artnet", "ip": "192.168.1.20", "age": 12 }, { "proto": "sacn", "ip": "192.168.1.30", "age": 30 } ] }
}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (addr, server) = serve_once(resp.into_bytes());

        let status = fetch_status_addr(addr, Duration::from_secs(2)).expect("valid status");
        let req = server.join().unwrap();
        assert!(req.starts_with("GET /api/status HTTP/1.1\r\n"), "must only send GET /api/status: {req:?}");

        assert_eq!(status.name(), Some("DMXgnome-1A2B"));
        assert_eq!(status.firmware_version(), Some("v0.2.0"));
        assert_eq!(status.mac(), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!(status.host(), Some("dmxgnome-1a2b.local"));
        assert_eq!(status.uptime_secs(), Some(3720));
        assert_eq!(status.heap(), Some(31000));
        assert_eq!(status.identify(), Some(false));
        assert_eq!(status.restarting(), Some(false));
        assert_eq!(status.wifi_mode(), Some("hotspot"));
        assert_eq!(status.wifi_fallback(), Some(false));
        assert_eq!(status.wifi_ssid(), Some("DMXgnome-1A2B"));
        assert_eq!(status.wifi_ip(), Some(Ipv4Addr::new(2, 0, 0, 1)));
        assert_eq!(status.wifi_mask(), Some(Ipv4Addr::new(255, 0, 0, 0)));
        assert_eq!(status.wifi_channel(), Some(6));
        assert_eq!(status.wifi_clients(), Some(1));
        assert_eq!(status.wifi_rssi(), None);
        assert_eq!(status.update_url(), Some("https://sanlega.github.io/dmxgnome/"));
        assert_eq!(status.port_mode(), Some(PortMode::DmxOut));
        assert_eq!(status.port_universe(), Some(0));
        assert_eq!(status.port_active(), Some(true));
        assert_eq!(status.port_fps(), Some(42));
        assert_eq!(status.rdm_devices(), Some(2));
        assert_eq!(status.holding(), Some(false));
        assert_eq!(status.standalone(), Some(false));
        assert_eq!(status.merge(), Some(Merge::Htp));
        assert_eq!(status.merging(), Some(true));
        assert_eq!(
            status.sources(),
            vec![
                StatusSource { proto: SourceProto::ArtNet, ip: Some(Ipv4Addr::new(192, 168, 1, 20)), age_ms: 12 },
                StatusSource { proto: SourceProto::Sacn, ip: Some(Ipv4Addr::new(192, 168, 1, 30)), age_ms: 30 },
            ]
        );
        assert_eq!(status.raw()["updateUrl"], "https://sanlega.github.io/dmxgnome/");
    }

    #[test]
    fn fetch_status_supports_chunked_and_wired_dmx_source() {
        let body = r#"{"version":"v0.4.0","port":{"mode":"dmx_in","merge":"ltp","holding":true,"sources":[{"proto":"dmx","age":5}]}}"#;
        let resp = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n", body.len(), body);
        let (addr, server) = serve_once(resp.into_bytes());

        let status = fetch_status_addr(addr, Duration::from_secs(2)).expect("chunked status");
        server.join().unwrap();
        assert_eq!(status.firmware_version(), Some("v0.4.0"));
        assert_eq!(status.port_mode(), Some(PortMode::DmxIn));
        assert_eq!(status.merge(), Some(Merge::Ltp));
        assert_eq!(status.holding(), Some(true));
        assert_eq!(status.sources(), vec![StatusSource { proto: SourceProto::Dmx, ip: None, age_ms: 5 }]);
    }

    #[test]
    fn fetch_status_rejects_oversized_and_malformed_responses() {
        // Oversized (> 64 KiB) response must be rejected cleanly.
        let mut oversized = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n".to_vec();
        oversized.extend(std::iter::repeat_n(b' ', MAX_HTTP_RESPONSE_BYTES + 128));
        let (addr, server) = serve_once(oversized);
        let err = fetch_status_addr(addr, Duration::from_secs(2)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("limit"), "expected size limit error, got: {err}");

        // Malformed HTTP (no header terminator).
        let (addr, server) = serve_once(b"NOT HTTP AT ALL".to_vec());
        assert!(fetch_status_addr(addr, Duration::from_secs(2)).is_err());
        let _ = server.join();

        // Non-200 HTTP status.
        let (addr, server) = serve_once(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\n\r\n{}".to_vec());
        let err = fetch_status_addr(addr, Duration::from_secs(2)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("500"), "expected HTTP 500 error, got: {err}");

        // Invalid JSON body.
        let (addr, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n{broken".to_vec());
        assert!(fetch_status_addr(addr, Duration::from_secs(2)).is_err());
        let _ = server.join();

        // Non-object JSON body.
        let (addr, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n[1,2]".to_vec());
        assert!(fetch_status_addr(addr, Duration::from_secs(2)).is_err());
        let _ = server.join();
    }
}
