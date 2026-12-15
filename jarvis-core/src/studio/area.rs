//! Changing one thing in a picture and nothing else. An editing model redraws the whole
//! picture and alters a little everywhere; so only the place that was meant is taken from
//! its answer and pasted on the original, with a soft edge. Everything outside that place
//! keeps its exact pixels.

use image::imageops::{self, FilterType};
use image::{GrayImage, Luma, RgbImage};

/// Differences are judged by squares of this many pixels: a lone noisy pixel is no change.
const CELL: u32 = 16;
/// Mean difference (of 255) that makes a square a changed one.
const CHANGED: f64 = 30.0;
/// A changed place this much weaker than the strongest is the model's own drift.
const WEAK: f64 = 0.35;
/// Above this share of the picture the change is not in one place.
const EVERYWHERE: f64 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The smallest rectangle around what is marked (white).
pub fn bounds(mask: &GrayImage) -> Option<Rect> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel[0] >= 128 {
            (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x), bottom.max(y));
        }
    }
    (left != u32::MAX).then(|| Rect { x: left, y: top, width: right - left + 1, height: bottom - top + 1 })
}

/// The marked place with some of the picture around it, so the model sees where it is.
pub fn surroundings(place: Rect, width: u32, height: u32) -> Rect {
    let grow = |start: u32, length: u32, whole: u32| {
        let wanted = (length * 2).max(256).min(whole);
        let from = (start + length / 2).saturating_sub(wanted / 2).min(whole - wanted);
        (from, wanted)
    };
    let ((x, w), (y, h)) = (grow(place.x, place.width, width), grow(place.y, place.height, height));
    Rect { x, y, width: w, height: h }
}

/// Where the two pictures (same size) really differ. None = nowhere; a mask that is all
/// white = nearly everywhere.
pub fn changed_place(before: &RgbImage, after: &RgbImage) -> Option<GrayImage> {
    let (width, height) = before.dimensions();
    let (columns, rows) = (width.div_ceil(CELL) as usize, height.div_ceil(CELL) as usize);
    let (mut sums, mut counts) = (vec![0f64; columns * rows], vec![0f64; columns * rows]);
    for (x, y, pixel) in before.enumerate_pixels() {
        let other = after.get_pixel(x, y);
        let cell = (y / CELL) as usize * columns + (x / CELL) as usize;
        sums[cell] += (0..3).map(|c| f64::from(pixel[c].abs_diff(other[c]))).fold(0.0, f64::max);
        counts[cell] += 1.0;
    }
    let heat: Vec<f64> = sums.iter().zip(&counts).map(|(s, n)| s / n).collect();

    let places = connected(&heat, columns, rows);
    let strongest = places.iter().map(|p| p.1).fold(0.0, f64::max);
    let kept: Vec<usize> = places.into_iter().filter(|p| p.1 >= strongest * WEAK).flat_map(|p| p.0).collect();
    if kept.is_empty() {
        return None;
    }
    if kept.len() as f64 > EVERYWHERE * heat.len() as f64 {
        return Some(GrayImage::from_pixel(width, height, Luma([255])));
    }
    // One square more on every side: the edge of a thing differs less than its middle.
    let mut mask = GrayImage::new(width, height);
    for cell in kept {
        let (column, row) = ((cell % columns) as u32, (cell / columns) as u32);
        for y in (row.saturating_sub(1) * CELL)..((row + 2) * CELL).min(height) {
            for x in (column.saturating_sub(1) * CELL)..((column + 2) * CELL).min(width) {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
    }
    Some(mask)
}

/// Groups of changed squares that touch, each with how much it changed in all.
fn connected(heat: &[f64], columns: usize, rows: usize) -> Vec<(Vec<usize>, f64)> {
    let mut seen = vec![false; heat.len()];
    let mut places = vec![];
    for start in 0..heat.len() {
        if seen[start] || heat[start] < CHANGED {
            continue;
        }
        seen[start] = true;
        let (mut place, mut open, mut weight) = (vec![], vec![start], 0.0);
        while let Some(cell) = open.pop() {
            place.push(cell);
            weight += heat[cell];
            let (column, row) = (cell % columns, cell / columns);
            for y in row.saturating_sub(1)..(row + 2).min(rows) {
                for x in column.saturating_sub(1)..(column + 2).min(columns) {
                    let next = y * columns + x;
                    if !seen[next] && heat[next] >= CHANGED {
                        seen[next] = true;
                        open.push(next);
                    }
                }
            }
        }
        places.push((place, weight));
    }
    places
}

/// The mask with an edge that fades inwards: nothing outside the marked place is touched.
fn soften(mask: &GrayImage) -> GrayImage {
    let Some(place) = bounds(mask) else { return GrayImage::new(mask.width(), mask.height()) };
    let sigma = (place.width.min(place.height) as f32 / 16.0).clamp(0.8, 8.0);
    let blurred = imageops::blur(mask, sigma);
    let mut soft = GrayImage::new(mask.width(), mask.height());
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel[0] >= 128 {
            // Half at a straight edge, whole inside: stretched to nothing … whole.
            let inside = (f32::from(blurred.get_pixel(x, y)[0]) / 255.0 - 0.5).max(0.0) * 2.0;
            soft.put_pixel(x, y, Luma([(inside * 255.0).round() as u8]));
        }
    }
    soft
}

/// `original` with the marked place taken from `changed`, which shows the part `at` of it
/// (in any size). `mask` is as large as `original`.
pub fn paste(original: &RgbImage, changed: &RgbImage, at: Rect, mask: &GrayImage) -> RgbImage {
    let changed = fit(changed, at.width, at.height);
    let soft = soften(mask);
    let mut out = original.clone();
    for (x, y, pixel) in changed.enumerate_pixels() {
        let (to_x, to_y) = (at.x + x, at.y + y);
        let share = u32::from(soft.get_pixel(to_x, to_y)[0]);
        if share == 0 {
            continue;
        }
        let under = out.get_pixel_mut(to_x, to_y);
        for c in 0..3 {
            under[c] = ((u32::from(under[c]) * (255 - share) + u32::from(pixel[c]) * share + 127) / 255) as u8;
        }
    }
    out
}

pub fn fit(picture: &RgbImage, width: u32, height: u32) -> RgbImage {
    if picture.dimensions() == (width, height) {
        return picture.clone();
    }
    imageops::resize(picture, width, height, FilterType::Lanczos3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn scene() -> RgbImage {
        RgbImage::from_fn(400, 300, |x, y| Rgb([(x % 200) as u8, (y % 200) as u8, 90]))
    }

    /// The scene as a model gives it back: a red thing at 300,40 and drift everywhere.
    fn edited() -> RgbImage {
        let mut after = scene();
        for (x, y, pixel) in after.enumerate_pixels_mut() {
            pixel[2] += ((x * 7 + y * 3) % 12) as u8;
            if (300..350).contains(&x) && (40..80).contains(&y) {
                *pixel = Rgb([250, 20, 20]);
            }
        }
        after
    }

    #[test]
    fn everything_outside_the_place_keeps_its_pixels() {
        let (before, after) = (scene(), edited());
        let mask = changed_place(&before, &after).unwrap();
        let whole = Rect { x: 0, y: 0, width: 400, height: 300 };
        let out = paste(&before, &after, whole, &mask);
        assert_eq!(*out.get_pixel(325, 60), Rgb([250, 20, 20]));
        let mut same = 0;
        for (x, y, pixel) in out.enumerate_pixels() {
            if mask.get_pixel(x, y)[0] == 0 {
                assert_eq!(pixel, before.get_pixel(x, y), "{x},{y}");
                same += 1;
            }
        }
        assert!(same > 100_000, "the place is too large: {same} pixels kept");
    }

    #[test]
    fn no_change_and_a_change_everywhere_are_told_apart() {
        let before = scene();
        assert!(changed_place(&before, &before).is_none());
        let night = RgbImage::from_pixel(400, 300, Rgb([255, 255, 255]));
        assert!(changed_place(&before, &night).unwrap().pixels().all(|p| p[0] == 255));
    }

    #[test]
    fn a_part_is_pasted_where_it_came_from() {
        let before = scene();
        let mut mask = GrayImage::new(400, 300);
        for y in 10..60 {
            for x in 340..400 {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
        let place = bounds(&mask).unwrap();
        assert_eq!(place, Rect { x: 340, y: 10, width: 60, height: 50 });
        let part = surroundings(place, 400, 300);
        assert!(part.x + part.width <= 400 && part.y + part.height <= 300 && part.width == 256);
        // The model worked on the part in another size.
        let out = paste(&before, &RgbImage::from_pixel(512, 512, Rgb([0, 255, 0])), part, &mask);
        assert_eq!(*out.get_pixel(370, 35), Rgb([0, 255, 0]));
        assert!(out.enumerate_pixels().all(|(x, y, p)| mask.get_pixel(x, y)[0] > 0 || p == before.get_pixel(x, y)));
        assert_eq!(surroundings(Rect { x: 0, y: 0, width: 90, height: 90 }, 100, 100), Rect { x: 0, y: 0, width: 100, height: 100 });
    }
}
