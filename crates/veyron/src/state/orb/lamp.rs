//! The magic lamp: a panel unrolls out of a point (the sphere) and rolls
//! back into it, like KDE Plasma's Magic Lamp. Drawn on the CPU, one source
//! row at a time: rows near the point leave first, each row narrows as it
//! nears the point, and the panel is pulled along a curve towards it.

use crate::ui::Canvas;

/// How much later the far end of the panel follows the near one (0: all
/// rows together).
const LAG: f64 = 0.65;

/// Where the warped picture goes on screen and how big it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One row's place: its progress along the way out of the point.
fn row_progress(progress: f64, v: f64) -> f64 {
    smooth(progress * (1.0 + LAG) - LAG * v)
}

/// Draw `source` (the panel as it is fully open, its top-left corner at
/// `at` on screen) as it looks `progress` (0 inside the point, 1 open) of
/// the way out of `origin`. Returns the picture and where it goes.
pub fn genie(
    source: &Canvas,
    at: (f64, f64),
    origin: (f64, f64),
    progress: f64,
) -> (Canvas, Frame) {
    let (w, h) = (f64::from(source.width), f64::from(source.height));
    // The picture spans the panel and the point.
    let x0 = at.0.min(origin.0).floor();
    let y0 = at.1.min(origin.1).floor();
    let x1 = (at.0 + w).max(origin.0).ceil();
    let y1 = (at.1 + h).max(origin.1).ceil();
    let mut canvas = Canvas::new((x1 - x0) as i32 + 1, (y1 - y0) as i32 + 1);
    let frame = Frame { x: x0, y: y0 };
    if progress <= 0.0 {
        return (canvas, frame);
    }

    // Where a source row (0 top, 1 bottom) lands: its top edge and centre,
    // and how wide it is.
    let place = |row: f64| {
        let v = (row / h).clamp(0.0, 1.0);
        let e = row_progress(progress, v);
        let top = origin.1 + (at.1 + row - origin.1) * e;
        let center = origin.0 + (at.0 + w / 2.0 - origin.0) * e;
        let width = w * (0.04 + 0.96 * e.powf(0.8));
        (top, center, width, e)
    };

    for row in 0..source.height {
        let (top, center, width, e) = place(f64::from(row));
        let (bottom, _, _, _) = place(f64::from(row + 1));
        if e <= 0.0 {
            continue;
        }
        let fade = (e * 1.6).min(1.0) as f32;
        let first = (top - y0).floor() as i32;
        let last = ((bottom - y0).ceil() as i32 - 1).max(first);
        let left = center - width / 2.0;
        let scale = width / w;
        for y in first..=last {
            let start = (left - x0).floor() as i32;
            let end = (left + width - x0).ceil() as i32;
            for x in start..end {
                // The source pixel under this one.
                let sx = ((f64::from(x) + x0 + 0.5 - left) / scale).floor() as i32;
                if sx < 0 || sx >= source.width {
                    continue;
                }
                let index = ((row * source.width + sx) * 4) as usize;
                let pixel = &source.pixels[index..index + 4];
                let alpha = f32::from(pixel[3]) / 255.0;
                if alpha <= 0.0 {
                    continue;
                }
                // The source is premultiplied; `blend` takes straight colour.
                let color = [
                    f32::from(pixel[2]) / 255.0 / alpha,
                    f32::from(pixel[1]) / 255.0 / alpha,
                    f32::from(pixel[0]) / 255.0 / alpha,
                    alpha,
                ];
                canvas.blend(x, y, color, fade);
            }
        }
    }
    (canvas, frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: i32, height: i32) -> Canvas {
        let mut canvas = Canvas::new(width, height);
        for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[255, 255, 255, 255]);
        }
        canvas
    }

    fn coverage(canvas: &Canvas) -> usize {
        canvas
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count()
    }

    #[test]
    fn open_it_is_the_panel_and_closed_it_is_nothing() {
        let source = solid(40, 100);
        let (open, frame) = genie(&source, (10.0, 50.0), (20.0, 20.0), 1.0);
        assert_eq!(frame, Frame { x: 10.0, y: 20.0 });
        // Fully open: every panel pixel, in place.
        let at = |x: i32, y: i32| open.pixels[((y * open.width + x) * 4 + 3) as usize];
        assert_eq!(at(0, 30), 255);
        assert_eq!(at(39, 129), 255);
        assert_eq!(at(20, 10), 0, "nothing above the panel");
        assert!((coverage(&open) as i32 - 40 * 100).abs() <= 120);
        let (closed, _) = genie(&source, (10.0, 50.0), (20.0, 20.0), 0.0);
        assert_eq!(coverage(&closed), 0);
    }

    #[test]
    fn half_way_the_near_end_is_out_and_the_far_end_still_in_the_point() {
        let source = solid(40, 100);
        let (half, _) = genie(&source, (10.0, 50.0), (20.0, 20.0), 0.5);
        let covered = coverage(&half);
        assert!(covered > 0 && covered < 40 * 100, "{covered}");
        // The bottom of the panel's place is still empty: the far rows
        // have not come out yet.
        let bottom_row = 129;
        let row: usize = (0..half.width)
            .filter(|&x| half.pixels[((bottom_row * half.width + x) * 4 + 3) as usize] > 0)
            .count();
        assert_eq!(row, 0);
        // Rows near the point are narrower than the panel.
        let near = (0..half.width)
            .filter(|&x| half.pixels[((12 * half.width + x) * 4 + 3) as usize] > 0)
            .count();
        assert!(near < 40, "{near}");
    }
}
