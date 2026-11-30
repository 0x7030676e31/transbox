//! The window and tray icon: traffic leaving an open box. Drawn in code so every
//! size is rendered directly, without image files or a decoder.

const TILE: [u8; 3] = [19, 24, 32];
const GLYPH: [u8; 3] = [104, 218, 191];
const RING: [u8; 3] = [255, 255, 255];

/// Coordinates use a 64 by 64 canvas. The first path is the box, with rounded
/// corners approximated by short segments; the others form the arrow.
const PATHS: [&[(f32, f32)]; 3] = [
    &[
        (35.0, 17.0),
        (21.0, 17.0),
        (19.0, 17.54),
        (17.54, 19.0),
        (17.0, 21.0),
        (17.0, 43.0),
        (17.54, 45.0),
        (19.0, 46.46),
        (21.0, 47.0),
        (35.0, 47.0),
    ],
    &[(27.0, 32.0), (49.0, 32.0)],
    &[(41.0, 24.0), (49.0, 32.0), (41.0, 40.0)],
];

/// Straight (not premultiplied) RGBA pixels. `weight` is the line width on the
/// 64-unit canvas; `dot` adds a status mark in the lower right corner.
pub fn render(size: u32, weight: f32, dot: Option<[u8; 3]>) -> Vec<u8> {
    let unit = 64.0 / size as f32;
    // Coverage of a shape from its signed distance, antialiased over one pixel.
    let cover = |distance: f32| (0.5 - distance / unit).clamp(0.0, 1.0);
    // The symbol moves up and left to make room for the status mark.
    let (shift, scale) = if dot.is_some() {
        (2.0, 0.82)
    } else {
        (0.0, 1.0)
    };
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        for column in 0..size {
            let (x, y) = ((column as f32 + 0.5) * unit, (row as f32 + 0.5) * unit);
            let tile = cover(rounded_square(x, y, 30.0, 14.0));
            let (local_x, local_y) = ((x - shift) / scale, (y - shift) / scale);
            let line = PATHS
                .iter()
                .flat_map(|path| path.windows(2))
                .map(|pair| segment(local_x, local_y, pair[0], pair[1]))
                .fold(f32::MAX, f32::min);
            let mut color = mix(TILE, GLYPH, cover((line - weight / 2.0) * scale));
            let mut alpha = tile;
            if let Some(dot) = dot {
                let distance = (x - 50.0).hypot(y - 50.0);
                let ring = cover(distance - 13.0);
                color = mix(color, RING, ring);
                color = mix(color, dot, cover(distance - 10.0));
                alpha = alpha.max(ring);
            }
            pixels.extend(color);
            pixels.push((alpha * 255.0).round() as u8);
        }
    }
    pixels
}

fn mix(from: [u8; 3], to: [u8; 3], amount: f32) -> [u8; 3] {
    std::array::from_fn(|i| {
        (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * amount).round() as u8
    })
}

/// Signed distance to a centred rounded square with the given half width.
fn rounded_square(x: f32, y: f32, half: f32, radius: f32) -> f32 {
    let qx = (x - 32.0).abs() - half + radius;
    let qy = (y - 32.0).abs() - half + radius;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

fn segment(x: f32, y: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let along = (((x - from.0) * dx + (y - from.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - from.0 - along * dx).hypot(y - from.1 - along * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let start = ((y * size + x) * 4) as usize;
        pixels[start..start + 4].try_into().unwrap()
    }

    #[test]
    fn draws_the_symbol_on_a_rounded_tile_with_an_optional_status_mark() {
        let plain = render(64, 3.6, None);
        assert_eq!(plain.len(), 64 * 64 * 4);
        assert_eq!(pixel(&plain, 64, 0, 0)[3], 0, "corners stay transparent");
        assert_eq!(pixel(&plain, 64, 38, 31), [104, 218, 191, 255], "arrow");
        assert_eq!(pixel(&plain, 64, 25, 24), [19, 24, 32, 255], "inside");
        let marked = render(64, 3.6, Some([1, 2, 3]));
        assert_eq!(pixel(&marked, 64, 50, 50), [1, 2, 3, 255]);
        assert_eq!(pixel(&marked, 64, 61, 50), [255, 255, 255, 255], "ring");
    }
}
