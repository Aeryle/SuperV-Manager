//! The application icon, drawn procedurally so that no binary asset has to
//! be shipped. Shared by the window (at run time) and the executable's
//! resources (at build time, see `build.rs`); it must only depend on `std`.

/// Renders the icon as straight-alpha RGBA, `size` x `size` pixels.
///
/// A blue rounded tile holding a white frame with a block inside it: a
/// machine within a machine.
pub fn icon_rgba(size: usize) -> Vec<u8> {
    // Signed-distance test for a rounded square centered in the unit square.
    fn inside(x: f32, y: f32, min: f32, max: f32, radius: f32) -> bool {
        let cx = x.clamp(min + radius, max - radius);
        let cy = y.clamp(min + radius, max - radius);
        (x - cx).powi(2) + (y - cy).powi(2) <= radius * radius
    }
    const SAMPLES: usize = 4;
    let mut rgba = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            // Accumulate premultiplied color over a grid of sub-samples.
            let mut sum = [0.0f32; 4];
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    if !inside(x, y, 0.03, 0.97, 0.22) {
                        continue;
                    }
                    let frame = inside(x, y, 0.21, 0.79, 0.13) && !inside(x, y, 0.31, 0.69, 0.07);
                    let core = inside(x, y, 0.41, 0.59, 0.035);
                    let color = if frame || core {
                        [1.0, 1.0, 1.0]
                    } else {
                        // Vertical gradient from a lighter to a deeper blue.
                        let t = y;
                        [
                            (0x5c as f32 + (0x2b as f32 - 0x5c as f32) * t) / 255.0,
                            (0x9e as f32 + (0x6c as f32 - 0x9e as f32) * t) / 255.0,
                            (0xff as f32 + (0xe3 as f32 - 0xff as f32) * t) / 255.0,
                        ]
                    };
                    sum[0] += color[0];
                    sum[1] += color[1];
                    sum[2] += color[2];
                    sum[3] += 1.0;
                }
            }
            if sum[3] > 0.0 {
                let i = (py * size + px) * 4;
                for c in 0..3 {
                    rgba[i + c] = (sum[c] / sum[3] * 255.0).round() as u8;
                }
                rgba[i + 3] = (sum[3] / (SAMPLES * SAMPLES) as f32 * 255.0).round() as u8;
            }
        }
    }
    rgba
}
