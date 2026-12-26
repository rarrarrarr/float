//! Draws float's icon. `build.rs` uses this too, for the icon that Explorer shows, so
//! nothing here can depend on the rest of float.

/// What the tray icon looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    Casting,
    Idle,
    Problem,
}

/// The color and opacity of each pixel, from the top left.
pub fn pixels(look: Look, size: u32) -> Vec<u8> {
    // Each pixel is the average of a grid of points, which smooths the edges.
    const POINTS: u32 = 4;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0);
            for point in 0..POINTS * POINTS {
                let at = |pixel: u32, part: u32| {
                    (pixel as f32 + (part as f32 + 0.5) / POINTS as f32) / size as f32
                };
                if let Some(color) = color_at(look, at(x, point % POINTS), at(y, point / POINTS)) {
                    hits += 1;
                    for (total, part) in sum.iter_mut().zip(color) {
                        *total += u32::from(part);
                    }
                }
            }
            rgba.extend(sum.map(|total| total.checked_div(hits).unwrap_or(0) as u8));
            rgba.push((hits * 255 / (POINTS * POINTS)) as u8);
        }
    }
    rgba
}

/// Draws a TV: filled in while casting, with a "!" if there's a problem, and otherwise
/// empty. `x` and `y` go from 0 to 1, and None is see-through.
fn color_at(look: Look, x: f32, y: f32) -> Option<[u8; 3]> {
    // Shows up on both a light and a dark taskbar.
    const FRAME: [u8; 3] = [140, 140, 140];
    const GREEN: [u8; 3] = [46, 170, 80];
    const RED: [u8; 3] = [220, 60, 50];
    const WHITE: [u8; 3] = [255, 255, 255];
    let within = |left: f32, top: f32, right: f32, bottom: f32| {
        (left..right).contains(&x) && (top..bottom).contains(&y)
    };

    if within(0.125, 0.1875, 0.875, 0.6875) {
        let mark = within(0.4375, 0.25, 0.5625, 0.5) || within(0.4375, 0.5625, 0.5625, 0.625);
        match look {
            Look::Casting => Some(GREEN),
            Look::Problem if mark => Some(WHITE),
            Look::Problem => Some(RED),
            Look::Idle => None,
        }
    } else if within(0.0, 0.0625, 1.0, 0.8125) || within(0.25, 0.875, 0.75, 1.0) {
        Some(FRAME)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_look_is_different_at_any_size() {
        for size in [16, 20, 24, 32] {
            let [casting, idle, problem] =
                [Look::Casting, Look::Idle, Look::Problem].map(|look| pixels(look, size));
            assert_eq!(casting.len(), (size * size * 4) as usize);
            assert!(casting != idle && idle != problem && casting != problem);
        }
    }
}
