//! Pose math for placing overlays: OpenVR's 3x4 row-major matrices (rotation + translation).

pub use vrclc_core::overlay_protocol::Transform;

#[cfg(test)]
pub const IDENTITY: Transform = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

/// Rotation about the X axis by `deg`, then a translation.
pub fn rotate_x_then_move(deg: f32, x: f32, y: f32, z: f32) -> Transform {
    let (s, c) = deg.to_radians().sin_cos();
    [[1.0, 0.0, 0.0, x], [0.0, c, -s, y], [0.0, s, c, z]]
}

/// The wrist panel as a watch face on the left wrist, relative to the controller: lying on
/// top of the wrist, text running along the forearm toward the fingers (-Z), its top away
/// from you, tilted `tilt_deg` toward your eyes; then moved to (x, y, z).
pub fn watch_face(tilt_deg: f32, x: f32, y: f32, z: f32) -> Transform {
    let (s, c) = tilt_deg.to_radians().sin_cos();
    // Columns: the panel's right (along the arm), up (across it, away from you), front (up,
    // tipped toward you).
    [[0.0, -c, s, x], [0.0, s, c, y], [-1.0, 0.0, 0.0, z]]
}

/// `a` then `b` applied in `a`'s frame: a * b.
pub fn mul(a: &Transform, b: &Transform) -> Transform {
    let mut out = [[0.0; 4]; 3];
    for r in 0..3 {
        for c in 0..4 {
            let mut v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            if c == 3 {
                v += a[r][3];
            }
            out[r][c] = v;
        }
    }
    out
}

/// The inverse of a rigid transform (rotation + translation).
pub fn inverse(m: &Transform) -> Transform {
    let mut out = [[0.0; 4]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = m[c][r];
        }
        out[r][3] = -(out[r][0] * m[0][3] + out[r][1] * m[1][3] + out[r][2] * m[2][3]);
    }
    out
}

/// The same placement on the other hand: mirrored left-right (S * m * S, S = diag(-1, 1, 1)).
pub fn mirror_x(m: &Transform) -> Transform {
    let mut out = *m;
    for r in 0..3 {
        for c in 0..4 {
            let sign = if (r == 0) != (c == 0) { -1.0 } else { 1.0 };
            // Translation's x flips; rotation entries flip when exactly one index is x.
            out[r][c] = m[r][c] * if c == 3 { if r == 0 { -1.0 } else { 1.0 } } else { sign };
        }
    }
    out
}

/// A pose at `(x, y, z)` relative to the eyes, turned to face them (an overlay shows its
/// front toward +Z, so +Z points back at the head).
pub fn facing_origin(x: f32, y: f32, z: f32) -> Transform {
    let len = (x * x + y * y + z * z).sqrt().max(1e-6);
    let zaxis = [-x / len, -y / len, -z / len];
    // x = up × z, then y = z × x.
    let up = [0.0, 1.0, 0.0];
    let mut xaxis = cross(up, zaxis);
    let xl = (xaxis[0] * xaxis[0] + xaxis[1] * xaxis[1] + xaxis[2] * xaxis[2]).sqrt().max(1e-6);
    xaxis = [xaxis[0] / xl, xaxis[1] / xl, xaxis[2] / xl];
    let yaxis = cross(zaxis, xaxis);
    [[xaxis[0], yaxis[0], zaxis[0], x], [xaxis[1], yaxis[1], zaxis[1], y], [xaxis[2], yaxis[2], zaxis[2], z]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A flat beam from `start` along unit `dir` for `len` metres, turned about its own axis to
/// face `eye` (an overlay quad's X axis runs along the beam, its front toward the eye).
pub fn beam(start: [f32; 3], dir: [f32; 3], len: f32, eye: [f32; 3]) -> Transform {
    let mid = [start[0] + dir[0] * len / 2.0, start[1] + dir[1] * len / 2.0, start[2] + dir[2] * len / 2.0];
    let to_eye = [eye[0] - mid[0], eye[1] - mid[1], eye[2] - mid[2]];
    let along = to_eye[0] * dir[0] + to_eye[1] * dir[1] + to_eye[2] * dir[2];
    let mut n = [to_eye[0] - along * dir[0], to_eye[1] - along * dir[1], to_eye[2] - along * dir[2]];
    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if nl < 1e-5 {
        // Looking straight down the beam: any side will do.
        n = cross(dir, if dir[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] });
    } else {
        n = [n[0] / nl, n[1] / nl, n[2] / nl];
    }
    let y = cross(n, dir);
    [[dir[0], y[0], n[0], mid[0]], [dir[1], y[1], n[1], mid[1]], [dir[2], y[2], n[2], mid[2]]]
}

/// `m`'s rotation with its position moved to `p`.
pub fn moved_to(m: &Transform, p: [f32; 3]) -> Transform {
    let mut out = *m;
    for (r, v) in p.iter().enumerate() {
        out[r][3] = *v;
    }
    out
}

pub fn position(m: &Transform) -> [f32; 3] {
    [m[0][3], m[1][3], m[2][3]]
}

/// A point in `m`'s own frame (m⁻¹ · p).
pub fn to_local(m: &Transform, p: [f32; 3]) -> [f32; 3] {
    let d = [p[0] - m[0][3], p[1] - m[1][3], p[2] - m[2][3]];
    [
        m[0][0] * d[0] + m[1][0] * d[1] + m[2][0] * d[2],
        m[0][1] * d[0] + m[1][1] * d[1] + m[2][1] * d[2],
        m[0][2] * d[0] + m[1][2] * d[1] + m[2][2] * d[2],
    ]
}

/// The direction a controller points (its -Z axis), in the space its pose is in.
pub fn forward(m: &Transform) -> [f32; 3] {
    [-m[0][2], -m[1][2], -m[2][2]]
}

/// A pose as a rotation quaternion (x, y, z, w) and a position: the OpenXR form.
pub fn to_quat_pos(m: &Transform) -> ([f32; 4], [f32; 3]) {
    let (m00, m11, m22) = (m[0][0], m[1][1], m[2][2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s, (m[2][1] - m[1][2]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s, (m[0][2] - m[2][0]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s, (m[1][0] - m[0][1]) / s]
    };
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    ([q[0] / n, q[1] / n, q[2] / n, q[3] / n], position(m))
}

/// The matrix for a rotation quaternion (x, y, z, w) and a position.
pub fn from_quat_pos(q: [f32; 4], p: [f32; 3]) -> Transform {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), p[0]],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), p[1]],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), p[2]],
    ]
}

/// Where a ray meets a flat rectangle `width` x `height` centred on `m`'s origin in its XY
/// plane (from either side): (u, v from the top-left, distance, point).
pub fn ray_rect(m: &Transform, width: f32, height: f32, from: [f32; 3], dir: [f32; 3]) -> Option<(f32, f32, f32, [f32; 3])> {
    let o = to_local(m, from);
    // The direction in the rectangle's frame (rotation only).
    let d = [
        m[0][0] * dir[0] + m[1][0] * dir[1] + m[2][0] * dir[2],
        m[0][1] * dir[0] + m[1][1] * dir[1] + m[2][1] * dir[2],
        m[0][2] * dir[0] + m[1][2] * dir[1] + m[2][2] * dir[2],
    ];
    if d[2].abs() < 1e-6 {
        return None;
    }
    let t = -o[2] / d[2];
    if t < 0.0 {
        return None;
    }
    let (x, y) = (o[0] + d[0] * t, o[1] + d[1] * t);
    let (u, v) = (x / width + 0.5, 0.5 - y / height);
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    Some((u, v, t * len, [from[0] + dir[0] * t, from[1] + dir[1] * t, from[2] + dir[2] * t]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Transform, b: &Transform) -> bool {
        a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn inverse_undoes() {
        let m = mul(&rotate_x_then_move(-60.0, 0.1, 0.03, 0.12), &rotate_x_then_move(25.0, -0.2, 0.0, 0.4));
        assert!(close(&mul(&m, &inverse(&m)), &IDENTITY));
        assert!(close(&mul(&inverse(&m), &m), &IDENTITY));
    }

    #[test]
    fn mirroring() {
        let m = rotate_x_then_move(-60.0, 0.05, 0.03, 0.12);
        let mm = mirror_x(&m);
        assert!((mm[0][3] + 0.05).abs() < 1e-6, "x flips");
        assert!(close(&mirror_x(&mm), &m), "twice is the same");
        // A rotation about X is unchanged by a left-right mirror.
        assert!(close(&[[m[0][0], m[0][1], m[0][2], 0.0], [m[1][0], m[1][1], m[1][2], 0.0], [m[2][0], m[2][1], m[2][2], 0.0]], &[[mm[0][0], mm[0][1], mm[0][2], 0.0], [mm[1][0], mm[1][1], mm[1][2], 0.0], [mm[2][0], mm[2][1], mm[2][2], 0.0]]));
    }

    #[test]
    fn facing() {
        // Straight ahead: no rotation.
        assert!(close(&facing_origin(0.0, 0.0, -1.0), &[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0]]));
        // Off to the right: its front (+Z) points back at the eyes.
        let m = facing_origin(0.5, -0.2, -0.9);
        let front = [m[0][2], m[1][2], m[2][2]];
        let p = position(&m);
        let dot = -(front[0] * p[0] + front[1] * p[1] + front[2] * p[2]);
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        assert!((dot - len).abs() < 1e-4);
    }

    #[test]
    fn beams_run_along_and_face_the_eye() {
        let b = beam([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], 0.4, [0.0, 1.5, 0.0]);
        assert!(close(&[[b[0][0], 0.0, 0.0, 0.0], [b[1][0], 0.0, 0.0, 0.0], [b[2][0], 0.0, 0.0, 0.0]], &[[0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0]]), "x along the beam");
        assert!((b[2][3] + 0.2).abs() < 1e-6, "centred halfway");
        assert!((b[1][2] - 1.0).abs() < 1e-6, "front faces up toward the eye");
    }

    #[test]
    fn local_points() {
        let m = rotate_x_then_move(90.0, 1.0, 2.0, 3.0);
        let local = [0.1, 0.2, 0.3];
        let world = {
            let t = mul(&m, &[[1.0, 0.0, 0.0, local[0]], [0.0, 1.0, 0.0, local[1]], [0.0, 0.0, 1.0, local[2]]]);
            position(&t)
        };
        let back = to_local(&m, world);
        assert!(back.iter().zip(local).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn quaternions_round_trip() {
        for m in [
            IDENTITY,
            rotate_x_then_move(-60.0, 0.1, 0.03, 0.12),
            mul(&rotate_x_then_move(170.0, 0.0, 1.0, 0.0), &facing_origin(0.5, -0.2, -0.9)),
            // (beams take a unit direction)
            beam([0.0, 1.0, 0.0], [0.6, 0.0, -0.8], 0.4, [0.0, 1.5, 0.0]),
        ] {
            let (q, p) = to_quat_pos(&m);
            assert!(close(&from_quat_pos(q, p), &m), "{m:?}");
        }
    }

    #[test]
    fn rays_meet_rectangles() {
        // A 0.4 x 0.2 rectangle 1 m ahead, facing back at us.
        let m = rotate_x_then_move(0.0, 0.0, 0.0, -1.0);
        let (u, v, dist, p) = ray_rect(&m, 0.4, 0.2, [0.1, 0.05, 0.0], [0.0, 0.0, -1.0]).unwrap();
        assert!((u - 0.75).abs() < 1e-5 && (v - 0.25).abs() < 1e-5, "right of centre, near the top");
        assert!((dist - 1.0).abs() < 1e-5 && (p[2] + 1.0).abs() < 1e-5);
        assert!(ray_rect(&m, 0.4, 0.2, [0.3, 0.0, 0.0], [0.0, 0.0, -1.0]).is_none(), "misses to the side");
        assert!(ray_rect(&m, 0.4, 0.2, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]).is_none(), "points away");
    }

    #[test]
    fn watch_faces_read_along_the_arm() {
        let m = watch_face(30.0, 0.0, 0.035, 0.13);
        // A proper rotation: its quaternion round trip gives it back.
        let (q, p) = to_quat_pos(&m);
        assert!(close(&from_quat_pos(q, p), &m));
        assert_eq!([m[0][0], m[1][0], m[2][0]], [0.0, 0.0, -1.0], "text runs toward the fingers");
        assert!(m[1][2] > 0.8, "faces up");
        // On the right wrist (mirrored) the arm points the other way across you, so reading
        // left to right runs toward the elbow (+Z).
        assert_eq!(mirror_x(&m)[2][0], 1.0);
    }
}
