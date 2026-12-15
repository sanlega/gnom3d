//! Pictures and clips on LED screens. A clip is a sequence of PNG frames (export a video with
//! e.g. `ffmpeg -i clip.mp4 -vf fps=25 f%05d.png`), scaled once to the screen's pixel grid and kept
//! in the project. It plays, looping, until DMX reaches the screen. Visual only.

use std::io::Cursor;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::scene::{ObjectKind, Scene};

/// Largest clip kept in a project (RGB bytes): about 2 min at 25 fps on a full 64 × 36 screen.
pub const MAX_MEDIA_BYTES: usize = 24 << 20;
/// Largest side of a PNG frame accepted on import (it is scaled down to the screen anyway).
pub const MAX_FRAME_SIDE: u32 = 4096;
/// Largest PNG file read from disk for one frame.
pub const MAX_PNG_FILE_BYTES: u64 = 64 << 20;

/// Frames for one LED screen at its pixel grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenMedia {
    pub fps: f32,
    /// Pixel grid (x, y) the frames were scaled to: another grid would scramble them.
    pub grid: [u16; 2],
    /// RGB8 frames, each row-major top to bottom, one after another (`Arc`: undo copies are cheap).
    #[serde(with = "b64")]
    pub rgb: Arc<Vec<u8>>,
}

impl ScreenMedia {
    /// Number of whole frames for a `px` × `py` screen (0 if the data does not fit that grid).
    pub fn frames(&self, px: u16, py: u16) -> usize {
        let frame = px as usize * py as usize * 3;
        if self.grid != [px, py] || frame == 0 || !self.rgb.len().is_multiple_of(frame) { 0 } else { self.rgb.len() / frame }
    }

    /// RGB of the frame shown `t` seconds into the loop.
    pub fn frame_at(&self, px: u16, py: u16, t: f64) -> Option<&[u8]> {
        let n = self.frames(px, py);
        if n == 0 {
            return None;
        }
        let i =
            if n == 1 || self.fps.is_nan() || self.fps <= 0.0 { 0 } else { ((t.max(0.0) * self.fps as f64) as u64 % n as u64) as usize };
        let frame = px as usize * py as usize * 3;
        Some(&self.rgb[i * frame..(i + 1) * frame])
    }

    /// Checks untrusted media against its screen.
    pub fn validate(&self, px: u16, py: u16) -> Result<(), String> {
        if !(self.fps.is_finite() && (0.0..=120.0).contains(&self.fps)) {
            return Err("media fps must be within 0..120".into());
        }
        if self.rgb.len() > MAX_MEDIA_BYTES {
            return Err(format!("media larger than {} MiB", MAX_MEDIA_BYTES >> 20));
        }
        if self.frames(px, py) == 0 {
            return Err(format!("media frames do not match the {px}×{py} pixel grid"));
        }
        Ok(())
    }
}

/// Builds media from PNG files (one per frame, in order), scaled to `px` × `py`.
pub fn from_pngs(pngs: &[Vec<u8>], px: u16, py: u16, fps: f32) -> Result<ScreenMedia, String> {
    let frame = px as usize * py as usize * 3;
    if pngs.is_empty() || frame == 0 {
        return Err("no frames".into());
    }
    if pngs.len().saturating_mul(frame) > MAX_MEDIA_BYTES {
        return Err(format!(
            "{} frames of {px}×{py} px pass {} MiB (at most {} frames)",
            pngs.len(),
            MAX_MEDIA_BYTES >> 20,
            MAX_MEDIA_BYTES / frame
        ));
    }
    let mut rgb = Vec::with_capacity(pngs.len() * frame);
    for (i, bytes) in pngs.iter().enumerate() {
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_FRAME_SIDE);
        limits.max_image_height = Some(MAX_FRAME_SIDE);
        reader.limits(limits);
        let img = reader.decode().map_err(|e| format!("frame {}: {e}", i + 1))?.to_rgb8();
        rgb.extend(image::imageops::resize(&img, px as u32, py as u32, image::imageops::FilterType::Triangle).into_raw());
    }
    let media = ScreenMedia { fps, grid: [px, py], rgb: Arc::new(rgb) };
    media.validate(px, py)?;
    Ok(media)
}

/// Reads PNG files (in play order) and builds media, checking sizes before reading anything big.
pub fn from_png_files(paths: &[std::path::PathBuf], px: u16, py: u16, fps: f32) -> Result<ScreenMedia, String> {
    let frame = (px as usize * py as usize * 3).max(1);
    if paths.len().saturating_mul(frame) > MAX_MEDIA_BYTES {
        return Err(format!(
            "{} frames of {px}×{py} px pass {} MiB (at most {} frames)",
            paths.len(),
            MAX_MEDIA_BYTES >> 20,
            MAX_MEDIA_BYTES / frame
        ));
    }
    let pngs = paths
        .iter()
        .map(|p| {
            let len = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?.len();
            if len > MAX_PNG_FILE_BYTES {
                return Err(format!("{}: larger than {} MiB", p.display(), MAX_PNG_FILE_BYTES >> 20));
            }
            std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
        })
        .collect::<Result<Vec<_>, String>>()?;
    from_pngs(&pngs, px, py, fps)
}

/// Shows each screen's media frame for time `t` where no DMX filled its pixels this frame.
pub fn apply(scene: &mut Scene, t: f64) {
    for o in &mut scene.objects {
        let ObjectKind::LedScreen { pixels_x, pixels_y, pixels, media: Some(m), .. } = &mut o.kind else { continue };
        if !pixels.is_empty() {
            continue; // live DMX wins
        }
        if let Some(rgb) = m.frame_at(*pixels_x, *pixels_y, t) {
            pixels.extend(rgb.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]));
        }
    }
}

/// Base64 (RFC 4648, padded) so media stays a compact string in the JSON project.
mod b64 {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for c in bytes.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 {
                out.push(if k <= c.len() { ABC[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    pub fn decode(s: &str) -> Result<Vec<u8>, String> {
        let s = s.as_bytes();
        if !s.len().is_multiple_of(4) {
            return Err("base64 length is not a multiple of 4".into());
        }
        let mut inv = [u8::MAX; 256];
        for (i, &c) in ABC.iter().enumerate() {
            inv[c as usize] = i as u8;
        }
        let val = |c: u8| (inv[c as usize] != u8::MAX).then_some(inv[c as usize] as u32);
        let mut out = Vec::with_capacity(s.len() / 4 * 3);
        for (q, quad) in s.chunks(4).enumerate() {
            let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
            if pad > 2 || (pad > 0 && q + 1 != s.len() / 4) {
                return Err("bad base64 padding".into());
            }
            let mut n = 0;
            for &c in &quad[..4 - pad] {
                n = n << 6 | val(c).ok_or("bad base64 character")?;
            }
            n <<= 6 * pad as u32;
            out.extend(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
        }
        Ok(out)
    }

    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() > super::MAX_MEDIA_BYTES / 3 * 4 + 4 {
            return Err(serde::de::Error::custom("media too large"));
        }
        decode(&s).map(Arc::new).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        for n in 0..10usize {
            let bytes: Vec<u8> = (0..n as u8).map(|b| b.wrapping_mul(37)).collect();
            assert_eq!(b64::decode(&b64::encode(&bytes)).unwrap(), bytes);
        }
        assert_eq!(b64::encode(b"Man"), "TWFu");
        assert_eq!(b64::encode(b"Ma"), "TWE=");
        assert!(b64::decode("TWE").is_err() && b64::decode("T*E=").is_err() && b64::decode("TW==TWFu").is_err());
    }

    fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(w, h, image::Rgb(rgb)).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn clips_are_scaled_to_the_screen_and_loop_unless_dmx_arrives() {
        let m = from_pngs(&[png(64, 32, [255, 0, 0]), png(10, 10, [0, 0, 255])], 4, 2, 2.0).unwrap();
        assert_eq!(m.frames(4, 2), 2);
        assert_eq!(m.frame_at(4, 2, 0.1).unwrap()[..3], [255, 0, 0]);
        assert_eq!(m.frame_at(4, 2, 0.6).unwrap()[..3], [0, 0, 255], "second frame after 0.5 s at 2 fps");
        assert_eq!(m.frame_at(4, 2, 1.1).unwrap()[..3], [255, 0, 0], "loops");
        assert!(m.validate(8, 8).is_err(), "another grid");
        assert_eq!(m.frames(2, 4), 0, "same byte count, other grid: not a scrambled clip");
        assert!(from_pngs(&[b"not a png".to_vec()], 4, 2, 25.0).is_err());

        let mut scene = Scene::default();
        let kind =
            ObjectKind::LedScreen { width: 2.0, height: 1.0, pixels_x: 4, pixels_y: 2, patch: None, pixels: Vec::new(), media: Some(m) };
        scene.objects.push(crate::SceneObject::new("Screen", crate::Transform::default(), kind));
        let mut shown = scene.clone();
        apply(&mut shown, 0.0);
        let ObjectKind::LedScreen { pixels, .. } = &shown.objects[0].kind else { unreachable!() };
        assert_eq!(pixels[..4], [255, 0, 0, 255]);
        let json = serde_json::to_string(&scene).unwrap();
        assert_eq!(serde_json::from_str::<Scene>(&json).unwrap(), scene, "media survives the project file");
    }
}
