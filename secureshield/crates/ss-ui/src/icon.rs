//! Shield icon rendered at runtime (window icon, tray icon in state colours).

/// RGBA pixels of a shield with a check mark, `size`×`size`, in `rgb`.
pub fn shield_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    #[allow(clippy::cast_precision_loss)]
    let s = size as f32;
    let poly = [
        (0.50, 0.06),
        (0.88, 0.20),
        (0.88, 0.48),
        (0.68, 0.80),
        (0.50, 0.94),
        (0.32, 0.80),
        (0.12, 0.48),
        (0.12, 0.20),
    ];
    let inside = |x: f32, y: f32| {
        let mut c = false;
        let mut j = poly.len() - 1;
        for i in 0..poly.len() {
            let (xi, yi) = (poly[i].0 * s, poly[i].1 * s);
            let (xj, yj) = (poly[j].0 * s, poly[j].1 * s);
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                c = !c;
            }
            j = i;
        }
        c
    };
    let seg = |px: f32, py: f32, a: (f32, f32), b: (f32, f32)| {
        let (ax, ay, bx, by) = (a.0 * s, a.1 * s, b.0 * s, b.1 * s);
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    let w = (s * 0.075).max(1.2);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            #[allow(clippy::cast_precision_loss)]
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let check = seg(px, py, (0.33, 0.50), (0.45, 0.62)).min(seg(
                px,
                py,
                (0.45, 0.62),
                (0.68, 0.36),
            )) < w;
            if inside(px, py) {
                if check {
                    out.extend_from_slice(&[255, 255, 255, 255]);
                } else {
                    out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_opaque_and_transparent_pixels() {
        let px = super::shield_rgba(32, [24, 88, 214]);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert!(px.chunks(4).any(|p| p == [24, 88, 214, 255]));
        assert!(px.chunks(4).any(|p| p == [255, 255, 255, 255]));
        assert!(px.chunks(4).any(|p| p[3] == 0));
    }
}
