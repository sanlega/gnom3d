//! MVR `<Address>` DMX address encoding and decoding (DIN SPEC 15801).
//!
//! Per the MVR specification, an `<Address>` element's text content uses either:
//! - **Absolute integer form**: 1-based continuous DMX channel index where
//!   `absolute = (universe - 1) * 512 + address` (so `1` = Universe 1 channel 1,
//!   `512` = Universe 1 channel 512, `513` = Universe 2 channel 1).
//!   A value of `0` (or empty text) represents an unpatched fixture (`None`).
//! - **Dotted string form (`"u.addr"`)**: 1-based universe and 1..=512 channel
//!   (e.g. `"1.1"`, `"1.001"`, `"2.15"`).

use gnom3d_core::dmx::DmxAddress;

const MAX_UNIVERSE: u32 = 63_999;
const CHANNELS_PER_UNIVERSE: u32 = 512;

/// Encodes a validated GNOM3D [`DmxAddress`] to an MVR 1-based absolute DMX address.
pub(crate) fn encode_absolute(addr: DmxAddress) -> Result<u32, String> {
    addr.validate().map_err(|e| e.0)?;
    Ok(u32::from(addr.universe - 1) * CHANNELS_PER_UNIVERSE + u32::from(addr.address))
}

/// Parses an MVR `<Address>` text payload in either absolute integer or `"u.addr"` form.
///
/// Empty text or `"0"` returns `Ok(None)` (unpatched). Invalid syntax or out-of-range
/// universes (`1..=63999`) / addresses (`1..=512`) return `Err`.
pub(crate) fn parse_mvr_address(raw: &str) -> Result<Option<DmxAddress>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }

    if let Some((uni_str, ch_str)) = trimmed.split_once('.') {
        if ch_str.contains('.') {
            return Err(format!("invalid MVR DMX address `{raw}`: expected `universe.address`"));
        }
        let universe: u16 = uni_str.trim().parse().map_err(|_| format!("invalid universe in MVR DMX address `{raw}`"))?;
        let address: u16 = ch_str.trim().parse().map_err(|_| format!("invalid channel in MVR DMX address `{raw}`"))?;
        let dmx = DmxAddress { universe, address };
        dmx.validate().map_err(|e| format!("invalid MVR DMX address `{raw}`: {e}"))?;
        return Ok(Some(dmx));
    }

    let abs: u32 = trimmed.parse().map_err(|_| format!("invalid absolute MVR DMX address `{raw}`"))?;
    if abs == 0 {
        return Ok(None);
    }
    let universe = ((abs - 1) / CHANNELS_PER_UNIVERSE) + 1;
    let address = ((abs - 1) % CHANNELS_PER_UNIVERSE) + 1;
    if universe > MAX_UNIVERSE {
        return Err(format!("MVR DMX address `{raw}` exceeds maximum universe {MAX_UNIVERSE}"));
    }
    Ok(Some(DmxAddress { universe: universe as u16, address: address as u16 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_absolute_addresses() {
        let cases = [
            (DmxAddress { universe: 1, address: 1 }, 1u32),
            (DmxAddress { universe: 1, address: 512 }, 512),
            (DmxAddress { universe: 2, address: 1 }, 513),
            (DmxAddress { universe: 3, address: 42 }, 1066),
            (DmxAddress { universe: 63_999, address: 512 }, 63_999 * 512),
        ];
        for (addr, expected_abs) in cases {
            let abs = encode_absolute(addr).unwrap();
            assert_eq!(abs, expected_abs);
            assert_eq!(parse_mvr_address(&abs.to_string()).unwrap(), Some(addr));
        }
    }

    #[test]
    fn decodes_dotted_and_unpatched_forms() {
        assert_eq!(parse_mvr_address("").unwrap(), None);
        assert_eq!(parse_mvr_address("   ").unwrap(), None);
        assert_eq!(parse_mvr_address("0").unwrap(), None);
        assert_eq!(parse_mvr_address("1.1").unwrap(), Some(DmxAddress { universe: 1, address: 1 }));
        assert_eq!(parse_mvr_address("1.001").unwrap(), Some(DmxAddress { universe: 1, address: 1 }));
        assert_eq!(parse_mvr_address("2.512").unwrap(), Some(DmxAddress { universe: 2, address: 512 }));
    }

    #[test]
    fn rejects_invalid_addresses() {
        for bad in ["-1", "0.1", "1.0", "1.513", "64000.1", "1.2.3", "abc", "99999999"] {
            assert!(parse_mvr_address(bad).is_err(), "`{bad}` must be rejected");
        }
    }
}
