// Procedural app icon: two overlapping rounded "windows".
// Self-contained so build.rs can `include!` it to produce the .ico resource.

#[allow(dead_code)]
pub fn render_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    const SS: u32 = 4; // supersampling
    // (x0, y0, x1, y1, radius, rgb, alpha)
    let back = (0.05f32, 0.08f32, 0.68f32, 0.64f32, 0.12f32);
    let front = (0.32f32, 0.36f32, 0.95f32, 0.92f32, 0.12f32);
    let ring = 0.045f32;
    fn inside(px: f32, py: f32, r: (f32, f32, f32, f32, f32), grow: f32) -> bool {
        let (x0, y0, x1, y1, rad) = (r.0 - grow, r.1 - grow, r.2 + grow, r.3 + grow, r.4 + grow);
        if px < x0 || px > x1 || py < y0 || py > y1 {
            return false;
        }
        let cx = px.clamp(x0 + rad, x1 - rad);
        let cy = py.clamp(y0 + rad, y1 - rad);
        let (dx, dy) = (px - cx, py - cy);
        dx * dx + dy * dy <= rad * rad
    }
    for y in 0..size {
        for x in 0..size {
            let (mut r, mut g, mut b, mut a) = (0f32, 0f32, 0f32, 0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = (x as f32 + (sx as f32 + 0.5) / SS as f32) / s;
                    let py = (y as f32 + (sy as f32 + 0.5) / SS as f32) / s;
                    let c: Option<(f32, f32, f32)> = if inside(px, py, front, 0.0) {
                        // title bar stripe
                        if py > front.1 + 0.07 && py < front.1 + 0.14 && px > front.0 + 0.08 && px < front.2 - 0.08 {
                            Some((235.0, 244.0, 255.0))
                        } else {
                            Some((0.0, 103.0, 214.0))
                        }
                    } else if inside(px, py, front, ring) {
                        None // transparent gap ring separating the two windows
                    } else if inside(px, py, back, 0.0) {
                        Some((96.0, 176.0, 255.0))
                    } else {
                        None
                    };
                    if let Some((cr, cg, cb)) = c {
                        r += cr;
                        g += cg;
                        b += cb;
                        a += 1.0;
                    }
                }
            }
            let n = (SS * SS) as f32;
            let i = ((y * size + x) * 4) as usize;
            if a > 0.0 {
                out[i] = (r / a) as u8;
                out[i + 1] = (g / a) as u8;
                out[i + 2] = (b / a) as u8;
                out[i + 3] = (a / n * 255.0) as u8;
            }
        }
    }
    out
}

/// Encode a multi-size .ico (32-bit BMP entries).
#[allow(dead_code)]
pub fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<Vec<u8>> = Vec::new();
    for &sz in sizes {
        let rgba = render_icon_rgba(sz);
        let mut img = Vec::new();
        let and_row = ((sz + 31) / 32 * 4) as usize;
        // BITMAPINFOHEADER
        img.extend_from_slice(&40u32.to_le_bytes());
        img.extend_from_slice(&(sz as i32).to_le_bytes());
        img.extend_from_slice(&((sz * 2) as i32).to_le_bytes());
        img.extend_from_slice(&1u16.to_le_bytes());
        img.extend_from_slice(&32u16.to_le_bytes());
        img.extend_from_slice(&0u32.to_le_bytes());
        img.extend_from_slice(&((sz * sz * 4) as u32 + (and_row as u32 * sz)).to_le_bytes());
        img.extend_from_slice(&[0u8; 16]);
        for y in (0..sz).rev() {
            for x in 0..sz {
                let i = ((y * sz + x) * 4) as usize;
                img.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        img.extend(std::iter::repeat(0u8).take(and_row * sz as usize));
        images.push(img);
    }
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (i, &sz) in sizes.iter().enumerate() {
        let d = if sz >= 256 { 0u8 } else { sz as u8 };
        ico.extend_from_slice(&[d, d, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(images[i].len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += images[i].len() as u32;
    }
    for img in images {
        ico.extend(img);
    }
    ico
}
