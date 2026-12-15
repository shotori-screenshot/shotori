//! Shared opaque RGB and RGBA parsing after format-specific prefix handling.

pub(crate) fn opaque_hex(digits: &str) -> Result<u32, String> {
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{digits:?}: expected 6 or 8 hex digits"));
    }
    let value = u32::from_str_radix(digits, 16).map_err(|e| e.to_string())?;
    match digits.len() {
        6 => Ok(value << 8 | 255),
        _ if value & 255 == 255 => Ok(value),
        _ => Err(format!("{digits:?}: use an opaque color (alpha FF)")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_opaque_hex_digits_are_valid() {
        for digits in ["AbC123", "abc123FF"] {
            assert_eq!(super::opaque_hex(digits), Ok(0xABC123FF));
        }
        for digits in ["+12345", "abc12300", "123", "GG8899", "éabcd"] {
            assert!(super::opaque_hex(digits).is_err());
        }
    }
}
