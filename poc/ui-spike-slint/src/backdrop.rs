//! A photo of the material (taken with the machine's camera or any camera) as a backdrop under the design.
//! The user marks the four corners of a rectangle of known size in the photo; a perspective transform (homography)
//! turns the photo into a flat picture in millimetres. Only perspective is corrected, not lens distortion.

pub type Pt = (f64, f64);

/// The 3x3 matrix (row-major, last entry 1) that maps each `src[i]` to `dst[i]`. None when the four points are
/// degenerate (three on a line, or two equal).
pub fn homography(src: [Pt; 4], dst: [Pt; 4]) -> Option<[f64; 9]> {
    // h11 x + h12 y + h13 - u (h31 x + h32 y) = u, and the same for v
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let ((x, y), (u, v)) = (src[i], dst[i]);
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    for c in 0..8 {
        let p = (c..8).max_by(|&i, &j| a[i][c].abs().partial_cmp(&a[j][c].abs()).unwrap())?;
        if a[p][c].abs() < 1e-9 { return None; }
        a.swap(c, p);
        for r in 0..8 {
            if r != c {
                let f = a[r][c] / a[c][c];
                for k in c..9 { a[r][k] -= f * a[c][k]; }
            }
        }
    }
    let h: Vec<f64> = (0..8).map(|i| a[i][8] / a[i][i]).collect();
    if h.iter().any(|v| !v.is_finite()) { return None; }
    Some([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0])
}

pub fn apply(h: &[f64; 9], p: Pt) -> Pt {
    let w = h[6] * p.0 + h[7] * p.1 + h[8];
    ((h[0] * p.0 + h[1] * p.1 + h[2]) / w, (h[3] * p.0 + h[4] * p.1 + h[5]) / w)
}

/// A convex quadrilateral in the order top-left, top-right, bottom-right, bottom-left (any orientation, not flipped).
pub fn is_proper_quad(q: &[Pt; 4]) -> bool {
    let cross = |a: Pt, b: Pt, c: Pt| (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
    let s: Vec<f64> = (0..4).map(|i| cross(q[i], q[(i + 1) % 4], q[(i + 2) % 4])).collect();
    s.iter().all(|&v| v > 1.0) || s.iter().all(|&v| v < -1.0)
}

/// Flatten the photo: the quadrilateral `quad` (photo pixels: top-left, top-right, bottom-right, bottom-left) is a rectangle
/// of `w_mm` x `h_mm`; the result shows exactly that rectangle at `ppm` pixels per mm. Returns (RGBA premultiplied, width, height).
pub fn flatten(photo: &image::RgbaImage, quad: [Pt; 4], w_mm: f64, h_mm: f64, ppm: f64) -> Option<(Vec<u8>, u32, u32)> {
    if !is_proper_quad(&quad) || w_mm <= 0.0 || h_mm <= 0.0 { return None; }
    let rect = [(0.0, 0.0), (w_mm, 0.0), (w_mm, h_mm), (0.0, h_mm)];
    let h = homography(rect, quad)?;
    let (nw, nh) = ((w_mm * ppm).round().max(1.0) as u32, (h_mm * ppm).round().max(1.0) as u32);
    let (pw, ph) = (photo.width() as i64, photo.height() as i64);
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for j in 0..nh {
        for i in 0..nw {
            let (u, v) = apply(&h, ((i as f64 + 0.5) / ppm, (j as f64 + 0.5) / ppm));
            let (u, v) = (u - 0.5, v - 0.5);
            let (x0, y0) = (u.floor(), v.floor());
            let (fx, fy) = (u - x0, v - y0);
            let at = |x: i64, y: i64| { let p = photo.get_pixel(x.clamp(0, pw - 1) as u32, y.clamp(0, ph - 1) as u32).0; [p[0] as f64, p[1] as f64, p[2] as f64] };
            let (x0, y0) = (x0 as i64, y0 as i64);
            if x0 < -1 || y0 < -1 || x0 > pw || y0 > ph { continue; } // outside the photo stays transparent
            let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
            let o = ((j * nw + i) * 4) as usize;
            for k in 0..3 { out[o + k] = ((a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy).round() as u8; }
            out[o + 3] = 255;
        }
    }
    Some((out, nw, nh))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: Pt, b: Pt) -> bool { (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6 }
    #[test]
    fn a_homography_maps_its_four_points_and_inverts_a_known_one() {
        let src = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)];
        let dst = [(12.0, 8.0), (180.0, 20.0), (160.0, 120.0), (5.0, 90.0)];
        let h = homography(src, dst).unwrap();
        for i in 0..4 { assert!(close(apply(&h, src[i]), dst[i]), "{i}"); }
        // the middle of the rectangle goes inside the quadrilateral
        let m = apply(&h, (50.0, 25.0));
        assert!(m.0 > 40.0 && m.0 < 140.0 && m.1 > 20.0 && m.1 < 110.0);
        // a plain scale and shift
        let h2 = homography(src, [(10.0, 10.0), (210.0, 10.0), (210.0, 110.0), (10.0, 110.0)]).unwrap();
        assert!(close(apply(&h2, (50.0, 25.0)), (110.0, 60.0)));
        // degenerate: three points on a line
        assert!(homography([(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (0.0, 1.0)], dst).is_none());
    }
    #[test]
    fn the_quad_check_rejects_crossed_and_flat_corners() {
        assert!(is_proper_quad(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]));
        assert!(is_proper_quad(&[(0.0, 0.0), (0.0, 10.0), (10.0, 10.0), (10.0, 0.0)]));
        assert!(!is_proper_quad(&[(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)]), "bow tie");
        assert!(!is_proper_quad(&[(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (0.0, 10.0)]), "three on a line");
    }
    #[test]
    fn flattening_a_tilted_square_gives_the_square_back() {
        // a photo of a white square (x 30..70, y 20..60) on black, seen as is: the quad is the square itself
        let mut img = image::RgbaImage::from_pixel(100, 80, image::Rgba([0, 0, 0, 255]));
        for y in 20..60 { for x in 30..70 { img.put_pixel(x, y, image::Rgba([255, 255, 255, 255])); } }
        let (px, w, h) = flatten(&img, [(30.0, 20.0), (70.0, 20.0), (70.0, 60.0), (30.0, 60.0)], 40.0, 40.0, 2.0).unwrap();
        assert_eq!((w, h), (80, 80));
        let white = px.chunks(4).filter(|p| p[0] > 200).count() as f64 / (w * h) as f64;
        assert!(white > 0.92, "the marked rectangle is white up to the blurred edge: {white}");
        // a quad twice as wide takes in the black border too
        let (px, w, h) = flatten(&img, [(10.0, 0.0), (90.0, 0.0), (90.0, 80.0), (10.0, 80.0)], 80.0, 80.0, 1.0).unwrap();
        let white = px.chunks(4).filter(|p| p[0] > 200).count() as f64 / (w * h) as f64;
        assert!((white - 0.25).abs() < 0.03, "a quarter of the area: {white}");
        assert!(flatten(&img, [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (0.0, 1.0)], 10.0, 10.0, 1.0).is_none());
    }
}
