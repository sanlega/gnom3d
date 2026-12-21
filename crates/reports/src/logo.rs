//! The user's logo on the printed paperwork. It is kept once, in the app's config folder, so every
//! show (desktop, CLI and MCP exports) prints it without storing it in each `.g3d`.

use std::path::{Path, PathBuf};

use gnom3d_i18n::{t, tf};

const MAX_BYTES: u64 = 4 << 20;

/// A validated PNG, JPEG or SVG image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logo {
    mime: &'static str,
    data: Vec<u8>,
}

impl Logo {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self, String> {
        if data.len() as u64 > MAX_BYTES {
            return Err(t!("the logo is larger than 4 MiB").to_owned());
        }
        let head = String::from_utf8_lossy(&data[..data.len().min(4096)]).to_ascii_lowercase();
        let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "image/jpeg"
        } else if head.trim_start().starts_with('<') && head.contains("<svg") {
            "image/svg+xml"
        } else {
            return Err(t!("the logo must be PNG, JPEG or SVG").to_owned());
        };
        Ok(Self { mime, data })
    }

    /// An SVG `<image>` scaled to fit the box, keeping its proportions; `align` is a
    /// `preserveAspectRatio` alignment such as `xMinYMid`.
    pub(crate) fn svg_image(&self, x: f32, y: f32, w: f32, h: f32, align: &str) -> String {
        format!(
            "<image x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" preserveAspectRatio=\"{align} meet\" href=\"data:{};base64,{}\"/>",
            self.mime,
            base64(&self.data)
        )
    }
}

/// Where the logo is kept: `%APPDATA%\GNOM3D\logo` on Windows, `~/.config/GNOM3D/logo` elsewhere.
pub fn logo_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("GNOM3D").join("logo"))
}

/// The saved logo, if there is a valid one.
pub fn saved_logo() -> Option<Logo> {
    let logo = Logo::from_bytes(std::fs::read(logo_path()?).ok()?).ok()?;
    crate::pdf::check_logo(&logo).is_ok().then_some(logo)
}

/// Checks `file` and keeps a copy as the logo for every report.
pub fn save_logo(file: &Path) -> Result<(), String> {
    let size = std::fs::metadata(file).map_err(|e| tf!("could not read the logo: {e}", e = e))?.len();
    if size > MAX_BYTES {
        return Err(t!("the logo is larger than 4 MiB").to_owned());
    }
    let logo = Logo::from_bytes(std::fs::read(file).map_err(|e| tf!("could not read the logo: {e}", e = e))?)?;
    crate::pdf::check_logo(&logo)?;
    let dest = logo_path().ok_or(t!("there is no configuration folder (APPDATA/HOME)"))?;
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| tf!("could not create {path}: {e}", path = dir.display(), e = e))?;
    }
    std::fs::write(&dest, &logo.data).map_err(|e| tf!("could not save the logo: {e}", e = e))
}

/// Forgets the saved logo.
pub fn remove_logo() -> Result<(), String> {
    match logo_path() {
        Some(p) if p.exists() => std::fs::remove_file(p).map_err(|e| tf!("could not remove the logo: {e}", e = e)),
        _ => Ok(()),
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_like_rfc4648() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn only_images_are_accepted() {
        assert!(Logo::from_bytes(b"\x89PNG\r\n\x1a\nrest".to_vec()).is_ok());
        assert!(Logo::from_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0]).is_ok());
        assert!(Logo::from_bytes(b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec()).is_ok());
        assert!(Logo::from_bytes(b"MZ\x90\x00 not an image".to_vec()).is_err());
        assert!(Logo::from_bytes(vec![0; (MAX_BYTES + 1) as usize]).is_err());
    }
}
