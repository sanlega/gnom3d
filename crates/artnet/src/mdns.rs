//! Read-only mDNS discovery of DMX-GNOME nodes. The firmware advertises `_dmxgnome._tcp` with a
//! TXT `version` and host `<name>.local` (DMX-GNOME `firmware/API.md`, `firmware/src/main.cpp`).
//! Only mDNS queries go out; nothing is ever sent to a node. Answers are untrusted and bounded.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent};

/// Service type the DMX-GNOME firmware registers (`MDNS.addService("dmxgnome", "tcp", 80)`).
pub const SERVICE: &str = "_dmxgnome._tcp.local.";
const MAX_NODES: usize = 256;

/// A DMX-GNOME node that answered on mDNS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdnsNode {
    pub name: String,
    pub host: String,
    pub ip: Ipv4Addr,
    /// Firmware version from the TXT record (empty if missing).
    pub version: String,
}

fn bounded(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Node from one resolved answer; `None` without an IPv4 address.
pub fn node_from(fullname: &str, host: &str, ips: impl IntoIterator<Item = Ipv4Addr>, version: Option<&str>) -> Option<MdnsNode> {
    // A spoofed answer must not point the status read or the browser at this machine or a group.
    let ip = ips.into_iter().filter(|ip| !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())).min()?;
    let name = fullname.strip_suffix(SERVICE).unwrap_or(fullname).trim_end_matches('.');
    Some(MdnsNode {
        name: bounded(name, 63),
        host: bounded(host.trim_end_matches('.'), 253),
        ip,
        version: bounded(version.unwrap_or(""), 32),
    })
}

/// Browses for DMX-GNOME nodes for `timeout`, one entry per IP.
pub fn browse(timeout: Duration) -> Result<Vec<MdnsNode>, String> {
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    let rx = daemon.browse(SERVICE).map_err(|e| format!("mDNS: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut found = BTreeMap::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(ServiceEvent::ServiceResolved(s)) if found.len() < MAX_NODES => {
                let node = node_from(s.get_fullname(), s.get_hostname(), s.get_addresses_v4(), s.get_property_val_str("version"));
                if let Some(n) = node {
                    found.insert(n.ip, n);
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = daemon.shutdown();
    Ok(found.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_bounded_nodes() {
        let ips = [Ipv4Addr::new(192, 168, 1, 40), Ipv4Addr::new(10, 0, 0, 2)];
        let n = node_from("DMXgnome-1A2B._dmxgnome._tcp.local.", "dmxgnome-1a2b.local.", ips, Some("v0.4.0")).unwrap();
        assert_eq!(
            n,
            MdnsNode {
                name: "DMXgnome-1A2B".into(),
                host: "dmxgnome-1a2b.local".into(),
                ip: Ipv4Addr::new(10, 0, 0, 2),
                version: "v0.4.0".into()
            }
        );
        assert!(node_from("x._dmxgnome._tcp.local.", "x.local.", [], None).is_none(), "no IPv4, no node");
        let odd = [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr::new(224, 0, 0, 251)];
        assert!(node_from("x._dmxgnome._tcp.local.", "x.local.", odd, None).is_none(), "loopback and groups are ignored");
        let long = node_from(&"\u{7}a".repeat(500), "h", ips, Some(&"9".repeat(100))).unwrap();
        assert_eq!((long.name.chars().count(), long.version.len()), (63, 32));
        assert!(!long.name.contains('\u{7}'));
    }

    /// Needs multicast on the machine's network: `cargo test -p gnom3d-artnet -- --ignored`.
    #[test]
    #[ignore]
    fn finds_a_node_advertised_like_the_firmware() {
        let daemon = ServiceDaemon::new().unwrap();
        let ip = local_ip();
        let info = mdns_sd::ServiceInfo::new(
            SERVICE,
            "DMXgnome-TEST",
            "dmxgnome-test.local.",
            std::net::IpAddr::V4(ip),
            80,
            &[("version", "v0.4.0")][..],
        )
        .unwrap();
        daemon.register(info).unwrap();
        let nodes = browse(Duration::from_secs(4)).unwrap();
        let _ = daemon.shutdown();
        assert!(nodes.iter().any(|n| n.name == "DMXgnome-TEST" && n.version == "v0.4.0" && n.ip == ip), "{nodes:?}");
    }

    fn local_ip() -> Ipv4Addr {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        s.connect("192.0.2.1:9").unwrap(); // no packet sent: just picks the outgoing interface
        match s.local_addr().unwrap().ip() {
            std::net::IpAddr::V4(v) => v,
            _ => unreachable!(),
        }
    }
}
