//! Parsing and resolution normalisation for GDTF `Offset` and `DMXValue` fields
//! (DIN SPEC 15800 / GDTF 1.1 & 1.2).

/// Maximum number of DMX bytes supported per channel (8, 16, 24 or 32 bit).
pub(crate) const MAX_CHANNEL_BYTES: usize = 4;

/// Parses a GDTF `DMXChannel` `Offset` attribute into 1-based DMX slot offsets.
///
/// Per the GDTF spec, an omitted attribute, an empty string, or `"None"` denotes
/// a virtual channel that consumes no DMX addresses and returns an empty `Vec`.
pub(crate) fn parse_offsets(raw: Option<&str>) -> Result<Vec<u16>, String> {
    let Some(raw) = raw.map(str::trim) else {
        return Ok(Vec::new());
    };
    if raw.is_empty() || raw == "None" {
        return Ok(Vec::new());
    }

    let mut offsets = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid DMX offset `{raw}`"));
        }
        let slot: u16 = token.parse().map_err(|_| format!("invalid DMX offset `{raw}`"))?;
        if slot == 0 {
            return Err(format!("DMX offset must be 1-based, got 0 in `{raw}`"));
        }
        if offsets.len() >= MAX_CHANNEL_BYTES {
            return Err(format!("DMX channel has more than {MAX_CHANNEL_BYTES} offsets in `{raw}`"));
        }
        offsets.push(slot);
    }

    Ok(offsets)
}

/// Parses a GDTF `DMXValue` string (`"value/bytes"` or `"value/bytess"`) and
/// normalises it to `target_bytes` (1..=4).
///
/// Per DIN SPEC 15800:
/// - Default (`"value/n"`): **byte mirroring** when upscaling, repeating the
///   source big-endian bytes cyclically from MSB to LSB so that `0` maps to `0`
///   and the source maximum (e.g. `255/1`) maps to the target maximum (`65535`
///   in 16-bit).
/// - Byte shifting (`"value/ns"`): shifts the source value into the most
///   significant bytes when upscaling (e.g. `255/1s` -> `65280` in 16-bit).
/// - Downscaling (`target_bytes < src_bytes`): keeps the `target_bytes` most
///   significant bytes (`value >> ((src_bytes - target_bytes) * 8)`).
pub(crate) fn parse_dmx_value(raw: &str, target_bytes: u8) -> Result<u32, String> {
    if !(1..=MAX_CHANNEL_BYTES as u8).contains(&target_bytes) {
        return Err(format!("unsupported target resolution: {target_bytes} bytes"));
    }

    let trimmed = raw.trim();
    let Some((val_str, rhs)) = trimmed.split_once('/') else {
        return Err(format!("invalid DMXValue `{raw}`: expected `value/bytes`"));
    };

    if val_str.is_empty() || !val_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid DMXValue `{raw}`: bad numeric value"));
    }
    let value: u32 = val_str.parse().map_err(|_| format!("invalid DMXValue `{raw}`: value out of range"))?;

    let (bytes_str, byte_shifting) = match rhs.strip_suffix('s') {
        Some(stripped) => (stripped, true),
        None => (rhs, false),
    };
    if bytes_str.is_empty() || !bytes_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid DMXValue `{raw}`: bad byte count"));
    }
    let src_bytes: u8 = bytes_str.parse().map_err(|_| format!("invalid DMXValue `{raw}`: byte count out of range"))?;
    if !(1..=MAX_CHANNEL_BYTES as u8).contains(&src_bytes) {
        return Err(format!("invalid DMXValue `{raw}`: byte count must be 1..={MAX_CHANNEL_BYTES}"));
    }

    let max_src = max_for_bytes(src_bytes);
    if value > max_src {
        return Err(format!("invalid DMXValue `{raw}`: value {value} exceeds {src_bytes}-byte max {max_src}"));
    }

    Ok(normalise_dmx(value, src_bytes, target_bytes, byte_shifting))
}

fn max_for_bytes(bytes: u8) -> u32 {
    match bytes {
        1 => 0x0000_00FF,
        2 => 0x0000_FFFF,
        3 => 0x00FF_FFFF,
        4 => 0xFFFF_FFFF,
        _ => 0,
    }
}

fn normalise_dmx(value: u32, src_bytes: u8, target_bytes: u8, byte_shifting: bool) -> u32 {
    if target_bytes == src_bytes {
        return value;
    }
    if target_bytes < src_bytes {
        return value >> ((src_bytes - target_bytes) * 8);
    }
    if byte_shifting {
        return value << ((target_bytes - src_bytes) * 8);
    }

    // Byte mirroring: repeat source bytes from MSB to LSB across target_bytes.
    let mut out = 0u32;
    for i in 0..target_bytes {
        let src_idx = i % src_bytes;
        let shift = (src_bytes - 1 - src_idx) * 8;
        let byte = (value >> shift) & 0xFF;
        out = (out << 8) | byte;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_8bit_16bit_and_virtual() {
        assert_eq!(parse_offsets(Some("1")).unwrap(), vec![1]);
        assert_eq!(parse_offsets(Some("1,2")).unwrap(), vec![1, 2]);
        assert_eq!(parse_offsets(Some(" 3 , 4 , 5 ")).unwrap(), vec![3, 4, 5]);
        assert_eq!(parse_offsets(Some("None")).unwrap(), Vec::<u16>::new());
        assert_eq!(parse_offsets(Some("")).unwrap(), Vec::<u16>::new());
        assert_eq!(parse_offsets(None).unwrap(), Vec::<u16>::new());
    }

    #[test]
    fn offsets_reject_invalid() {
        assert!(parse_offsets(Some("0")).is_err());
        assert!(parse_offsets(Some("1,0")).is_err());
        assert!(parse_offsets(Some("-1")).is_err());
        assert!(parse_offsets(Some("1,2,3,4,5")).is_err());
        assert!(parse_offsets(Some("1,")).is_err());
        assert!(parse_offsets(Some("abc")).is_err());
    }

    #[test]
    fn dmx_value_mirroring_and_shifting() {
        // Spec examples: 255/1 -> 65535 (mirroring), 255/1s -> 65280 (shifting).
        assert_eq!(parse_dmx_value("255/1", 2).unwrap(), 65535);
        assert_eq!(parse_dmx_value("255/1s", 2).unwrap(), 65280);

        // Same resolution.
        assert_eq!(parse_dmx_value("32/1", 1).unwrap(), 32);
        assert_eq!(parse_dmx_value("128/2", 2).unwrap(), 128);
        assert_eq!(parse_dmx_value("32768/2", 2).unwrap(), 32768);

        // Upscaling via byte mirroring.
        assert_eq!(parse_dmx_value("0/1", 2).unwrap(), 0);
        assert_eq!(parse_dmx_value("32/1", 2).unwrap(), 0x2020);
        assert_eq!(parse_dmx_value("128/1", 2).unwrap(), 0x8080);
        assert_eq!(parse_dmx_value("255/1", 3).unwrap(), 0xFF_FFFF);
        assert_eq!(parse_dmx_value("255/1", 4).unwrap(), u32::MAX);
        // 2 bytes -> 3 bytes preserves MSB pair and mirrors the first byte.
        assert_eq!(parse_dmx_value("4660/2", 3).unwrap(), 0x12_3412); // 0x1234 -> 0x123412

        // Upscaling via byte shifting.
        assert_eq!(parse_dmx_value("32/1s", 2).unwrap(), 0x2000);
        assert_eq!(parse_dmx_value("128/2s", 3).unwrap(), 0x00_8000);

        // Downscaling extracts the most-significant bytes.
        assert_eq!(parse_dmx_value("32768/2", 1).unwrap(), 128);
        assert_eq!(parse_dmx_value("65535/2", 1).unwrap(), 255);
        assert_eq!(parse_dmx_value("128/2", 1).unwrap(), 0);
    }

    #[test]
    fn dmx_value_rejects_malformed() {
        assert!(parse_dmx_value("", 1).is_err());
        assert!(parse_dmx_value("128", 1).is_err());
        assert!(parse_dmx_value("128/", 1).is_err());
        assert!(parse_dmx_value("/1", 1).is_err());
        assert!(parse_dmx_value("128/0", 1).is_err());
        assert!(parse_dmx_value("128/5", 1).is_err());
        assert!(parse_dmx_value("256/1", 1).is_err());
        assert!(parse_dmx_value("65536/2", 2).is_err());
        assert!(parse_dmx_value("-1/1", 1).is_err());
        assert!(parse_dmx_value("10/1x", 1).is_err());
        assert!(parse_dmx_value("abc/1", 1).is_err());
    }
}
