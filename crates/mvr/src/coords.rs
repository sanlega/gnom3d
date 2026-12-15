//! Coordinate conversion and MVR `<Matrix>` parsing/formatting.
//!
//! # Coordinate system mapping
//!
//! - **GNOM3D**: right-handed, metres, `+X` stage-left / house-right, `+Y` up,
//!   `+Z` downstage (towards audience).
//! - **MVR (DIN SPEC 15801)**: right-handed, millimetres, `+X` right,
//!   `+Y` upstage (away from audience), `+Z` up.
//!
//! The orientation change-of-basis `B` from GNOM3D to MVR is a proper +90°
//! rotation around `+X` (`det(B) = +1`):
//!
//! ```text
//! x_mvr =  x_gnom * 1000
//! y_mvr = -z_gnom * 1000
//! z_mvr =  y_gnom * 1000
//! ```
//!
//! And its exact inverse `B⁻¹ = Bᵀ` from MVR to GNOM3D is a -90° rotation
//! around `+X`:
//!
//! ```text
//! x_gnom =  x_mvr / 1000
//! y_gnom =  z_mvr / 1000
//! z_gnom = -y_mvr / 1000
//! ```
//!
//! Rotation matrices transform by similarity (`R_mvr = B · R_gnom · Bᵀ`,
//! `R_gnom = Bᵀ · R_mvr · B`), so identity maps to identity, yaw about the
//! vertical axis (`+Y` in GNOM3D, `+Z` in MVR) preserves angle and sign, and
//! an inverted hung fixture (`180°` pitch about `X`) stays inverted in MVR.
//!
//! In MVR XML, `<Matrix>{u1,u2,u3}{v1,v2,v3}{w1,w2,w3}{o1,o2,o3}</Matrix>`
//! encodes the three local basis vectors `u` (X), `v` (Y), `w` (Z) and the
//! translation offset `o` in millimetres (the four columns of an affine 4×4
//! column-vector matrix).

use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use gnom3d_core::Transform;

const MM_PER_M: f32 = 1000.0;

/// Proper rotation `B` (+90° about +X): maps GNOM3D `(x, y, z)` to MVR `(x, -z, y)`.
const BASIS_GNOM_TO_MVR: Mat3 = Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, -1.0, 0.0));

/// Inverse rotation `Bᵀ` (-90° about +X): maps MVR `(x, y, z)` to GNOM3D `(x, z, -y)`.
const BASIS_MVR_TO_GNOM: Mat3 = Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 1.0, 0.0));

/// Converts a GNOM3D [`Transform`] (metres, Y up) into an MVR 4×4 affine matrix
/// (millimetres, Z up).
pub(crate) fn gnom3d_to_mvr_matrix(transform: &Transform) -> Result<Mat4, String> {
    if !transform.is_finite() {
        return Err("transform contains non-finite values".to_string());
    }
    let rot_gnom = Mat3::from_quat(transform.rotation());
    let rot_mvr = BASIS_GNOM_TO_MVR * rot_gnom * BASIS_MVR_TO_GNOM;
    let offset_mm = (BASIS_GNOM_TO_MVR * transform.position) * MM_PER_M;

    let mat = Mat4::from_cols(rot_mvr.x_axis.extend(0.0), rot_mvr.y_axis.extend(0.0), rot_mvr.z_axis.extend(0.0), offset_mm.extend(1.0));
    if !mat.is_finite() {
        return Err("converted MVR matrix contains non-finite values".to_string());
    }
    Ok(mat)
}

/// Converts a world-space MVR 4×4 affine matrix (millimetres, Z up) into a
/// GNOM3D [`Transform`] (metres, Y up, `YXZ` Euler degrees).
pub(crate) fn mvr_matrix_to_gnom3d(mat: Mat4) -> Result<Transform, String> {
    if !mat.is_finite() {
        return Err("MVR matrix contains non-finite values".to_string());
    }

    let u = mat.x_axis.truncate();
    let v = mat.y_axis.truncate();
    let w = mat.z_axis.truncate();
    let offset_mm = mat.w_axis.truncate();

    let rot_mvr = orthonormalize_right_handed(u, v, w);
    let rot_gnom = BASIS_MVR_TO_GNOM * rot_mvr * BASIS_GNOM_TO_MVR;
    let quat = Quat::from_mat3(&rot_gnom).normalize();
    let (y_rad, x_rad, z_rad) = quat.to_euler(EulerRot::YXZ);

    let position = (BASIS_MVR_TO_GNOM * offset_mm) / MM_PER_M;
    let rotation_deg = Vec3::new(clean_zero(x_rad.to_degrees()), clean_zero(y_rad.to_degrees()), clean_zero(z_rad.to_degrees()));
    let transform = Transform { position: Vec3::new(clean_zero(position.x), clean_zero(position.y), clean_zero(position.z)), rotation_deg };
    if !transform.is_finite() {
        return Err("converted GNOM3D transform contains non-finite values".to_string());
    }
    Ok(transform)
}

/// Extracts a right-handed orthonormal rotation matrix from MVR basis columns,
/// stripping uniform/non-uniform scale and recovering cleanly from degenerate inputs.
fn orthonormalize_right_handed(u: Vec3, v: Vec3, w: Vec3) -> Mat3 {
    let x = u.try_normalize().unwrap_or(Vec3::X);
    let y_proj = v - x * x.dot(v);
    let y = y_proj.try_normalize().unwrap_or_else(|| {
        let fallback = if x.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        fallback.cross(x).normalize()
    });
    let mut z = x.cross(y);
    if z.length_squared() < 1e-12 {
        z = w.try_normalize().unwrap_or(Vec3::Z);
    }
    Mat3::from_cols(x, y, z)
}

fn clean_zero(v: f32) -> f32 {
    if v.abs() < 1e-12 { 0.0 } else { v }
}

/// Formats an MVR 4×4 affine matrix as `{u1,u2,u3}{v1,v2,v3}{w1,w2,w3}{o1,o2,o3}`.
pub(crate) fn format_mvr_matrix(mat: &Mat4) -> String {
    let fmt_vec = |v: Vec3| format!("{{{:.6},{:.6},{:.6}}}", clean_zero(v.x), clean_zero(v.y), clean_zero(v.z));
    format!(
        "{}{}{}{}",
        fmt_vec(mat.x_axis.truncate()),
        fmt_vec(mat.y_axis.truncate()),
        fmt_vec(mat.z_axis.truncate()),
        fmt_vec(mat.w_axis.truncate()),
    )
}

/// Parses an MVR `<Matrix>` text payload `{u1,u2,u3}{v1,v2,v3}{w1,w2,w3}{o1,o2,o3}`.
///
/// An empty/whitespace-only string returns [`Mat4::IDENTITY`] per the MVR default.
/// Any non-empty malformed text or non-finite float returns `Err`.
pub(crate) fn parse_mvr_matrix(raw: &str) -> Result<Mat4, String> {
    let mut rest = raw.trim();
    if rest.is_empty() {
        return Ok(Mat4::IDENTITY);
    }

    let mut cols = [Vec3::ZERO; 4];
    for (idx, col) in cols.iter_mut().enumerate() {
        rest = rest.trim_start();
        let after_open =
            rest.strip_prefix('{').ok_or_else(|| format!("malformed MVR Matrix: expected '{{' for vector {idx} in `{raw}`"))?;
        let close = after_open.find('}').ok_or_else(|| format!("malformed MVR Matrix: missing '}}' for vector {idx} in `{raw}`"))?;
        let inside = &after_open[..close];
        rest = &after_open[close + 1..];

        let mut parts = inside.split(',');
        let a = parse_finite_f32(parts.next(), raw)?;
        let b = parse_finite_f32(parts.next(), raw)?;
        let c = parse_finite_f32(parts.next(), raw)?;
        if parts.next().is_some() {
            return Err(format!("malformed MVR Matrix: too many components in vector {idx} of `{raw}`"));
        }
        *col = Vec3::new(a, b, c);
    }

    if !rest.trim().is_empty() {
        return Err(format!("malformed MVR Matrix: unexpected trailing characters `{}`", rest.trim()));
    }

    let mat = Mat4::from_cols(cols[0].extend(0.0), cols[1].extend(0.0), cols[2].extend(0.0), cols[3].extend(1.0));
    if !mat.is_finite() {
        return Err("MVR Matrix contains non-finite values".to_string());
    }
    Ok(mat)
}

fn parse_finite_f32(token: Option<&str>, full: &str) -> Result<f32, String> {
    let token = token.ok_or_else(|| format!("malformed MVR Matrix: missing component in `{full}`"))?.trim();
    let val: f32 = token.parse().map_err(|_| format!("malformed MVR Matrix: invalid float `{token}`"))?;
    if !val.is_finite() {
        return Err(format!("malformed MVR Matrix: non-finite float `{token}`"));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basis_is_proper_right_handed_rotation() {
        assert!((BASIS_GNOM_TO_MVR.determinant() - 1.0).abs() < 1e-6);
        assert!((BASIS_MVR_TO_GNOM.determinant() - 1.0).abs() < 1e-6);
        let prod = BASIS_MVR_TO_GNOM * BASIS_GNOM_TO_MVR;
        for c in 0..3 {
            assert!((prod.col(c) - Mat3::IDENTITY.col(c)).length() < 1e-6);
        }
    }

    #[test]
    fn axis_mapping_matches_documented_conventions() {
        // GNOM3D (1 m right, 2 m up, 3 m downstage) -> MVR (1000 mm right, -3000 mm upstage, 2000 mm up)
        let t = Transform::at(Vec3::new(1.0, 2.0, 3.0));
        let m = gnom3d_to_mvr_matrix(&t).unwrap();
        let offset = m.w_axis.truncate();
        assert!((offset - Vec3::new(1000.0, -3000.0, 2000.0)).length() < 1e-4);

        // Identity rotation stays identity in MVR.
        assert!((m.x_axis.truncate() - Vec3::X).length() < 1e-6);
        assert!((m.y_axis.truncate() - Vec3::Y).length() < 1e-6);
        assert!((m.z_axis.truncate() - Vec3::Z).length() < 1e-6);

        // Vertical truss tower (rolled +90° around GNOM3D Z so local +X points to +Y up)
        // points along MVR +Z up.
        let tower = Transform { position: Vec3::new(-9.0, 4.5, 4.0), rotation_deg: Vec3::new(0.0, 0.0, 90.0) };
        let m_tower = gnom3d_to_mvr_matrix(&tower).unwrap();
        assert!((m_tower.x_axis.truncate() - Vec3::Z).length() < 1e-5);
    }

    #[test]
    fn transforms_roundtrip_through_mvr_text() {
        let cases = [
            Transform::default(),
            Transform { position: Vec3::new(-5.25, 7.82, 16.0), rotation_deg: Vec3::new(-120.0, 0.0, 0.0) },
            Transform { position: Vec3::new(10.15, 5.4, 0.0), rotation_deg: Vec3::new(0.0, 0.0, 105.0) },
            Transform { position: Vec3::new(-8.0, 4.0, 6.0), rotation_deg: Vec3::new(0.0, 90.0, 0.0) },
            Transform { position: Vec3::new(3.0, 6.0, 12.0), rotation_deg: Vec3::new(-115.0, 8.0, 0.0) },
            Transform { position: Vec3::new(1.5, 2.5, -3.5), rotation_deg: Vec3::new(180.0, 0.0, 0.0) },
            Transform { position: Vec3::new(0.0, 1.0, 0.0), rotation_deg: Vec3::new(90.0, 35.0, -20.0) },
        ];

        for orig in cases {
            let m = gnom3d_to_mvr_matrix(&orig).unwrap();
            let text = format_mvr_matrix(&m);
            let parsed = parse_mvr_matrix(&text).unwrap();
            let back = mvr_matrix_to_gnom3d(parsed).unwrap();

            assert!((back.position - orig.position).length() < 1e-4, "pos mismatch: {orig:?} vs {back:?}");
            let q_dot = orig.rotation().dot(back.rotation()).abs();
            assert!(q_dot > 0.9999, "rot mismatch (dot={q_dot}): {orig:?} vs {back:?}");
        }
    }

    #[test]
    fn rejects_malformed_and_non_finite_matrices() {
        assert_eq!(parse_mvr_matrix("").unwrap(), Mat4::IDENTITY);
        assert!(parse_mvr_matrix("{1,0,0}{0,1,0}{0,0,1}").is_err());
        assert!(parse_mvr_matrix("{1,0,0}{0,1,0}{0,0,1}{0,0,0}{1,2,3}").is_err());
        assert!(parse_mvr_matrix("{1,0}{0,1,0}{0,0,1}{0,0,0}").is_err());
        assert!(parse_mvr_matrix("{1,0,0,0}{0,1,0}{0,0,1}{0,0,0}").is_err());
        assert!(parse_mvr_matrix("{NaN,0,0}{0,1,0}{0,0,1}{0,0,0}").is_err());
        assert!(parse_mvr_matrix("{inf,0,0}{0,1,0}{0,0,1}{0,0,0}").is_err());
        assert!(parse_mvr_matrix("not a matrix").is_err());
    }
}
