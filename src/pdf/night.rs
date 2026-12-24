//! What a page keeps from the day in the night mode: its photos and what was already dark.

use super::Pixels;

/// More parts than this in a page are not photos to look at.
const MAX_PARTS: usize = 64;

/// A picture or a shape, as fractions of the page: left, top, right and bottom.
pub(super) struct Part {
    pub photo: bool,
    pub area: [f32; 4],
}

#[derive(Debug, Default)]
pub(super) struct NightPage {
    kept: Vec<[f32; 4]>,
}

/// How much of an area is light and how much is dark, from 0 to 1.
fn tones(sample: &Pixels, area: [f32; 4]) -> (f32, f32) {
    let (width, height) = (sample.width as usize, sample.height as usize);
    let range = |from: f32, to: f32, size: usize| {
        let first = ((from * size as f32) as usize).min(size.saturating_sub(1));
        first..((to * size as f32).ceil() as usize).clamp(first + 1, size.max(first + 1))
    };
    let (mut light, mut dark, mut all) = (0, 0, 0);
    for y in range(area[1], area[3], height) {
        for x in range(area[0], area[2], width) {
            let at = (y * width + x) * 4;
            let Some(&[blue, green, red]) = sample.bgra.get(at..at + 3) else {
                continue;
            };
            let bright = (u32::from(red) * 54 + u32::from(green) * 183 + u32::from(blue) * 19) >> 8;
            all += 1;
            light += u32::from(red.min(green).min(blue) > 205);
            dark += u32::from(bright < 110);
        }
    }
    let all = all.max(1) as f32;
    (light as f32 / all, dark as f32 / all)
}

impl NightPage {
    /// `sample` is a small picture of the whole page.
    pub fn new(sample: &Pixels, parts: impl Iterator<Item = Part>) -> Self {
        let page = [0.0, 0.0, 1.0, 1.0];
        if tones(sample, page).1 > 0.6 {
            return Self { kept: vec![page] };
        }
        let kept = parts
            .filter_map(|part| {
                let area = part.area.map(|value| value.clamp(0.0, 1.0));
                let (width, height) = (area[2] - area[0], area[3] - area[1]);
                // Written as positive conditions, so sizes that are not numbers stay out.
                let large = if part.photo {
                    width > 0.02 && height > 0.02
                } else {
                    // Bands and backgrounds, but not the bars of a chart.
                    width > 0.5 && height > 0.015
                };
                if !large {
                    return None;
                }
                let (light, dark) = tones(sample, area);
                // Scans and diagrams are ink over paper, like the rest of the page.
                let keep = if part.photo { light < 0.5 } else { dark > 0.6 };
                keep.then_some(area)
            })
            .take(MAX_PARTS)
            .collect();
        Self { kept }
    }

    /// The same parts in the pixels of an image that starts at `origin` of a page of size `full`.
    pub fn kept(
        &self,
        full: (u32, u32),
        origin: (u32, u32),
        size: (u32, u32),
        quarters: u16,
    ) -> Vec<[i32; 4]> {
        self.kept
            .iter()
            .filter_map(|&area| {
                let [left, top, right, bottom] = (0..quarters % 4)
                    .fold(area, |[left, top, right, bottom], _| {
                        [1.0 - bottom, left, 1.0 - top, right]
                    });
                // The outer pixels can be half paper.
                let part = [
                    (left * full.0 as f32).floor() as i32 - origin.0 as i32,
                    (top * full.1 as f32).floor() as i32 - origin.1 as i32,
                    (right * full.0 as f32).ceil() as i32 - origin.0 as i32,
                    (bottom * full.1 as f32).ceil() as i32 - origin.1 as i32,
                ];
                let visible = part[0] < size.0 as i32
                    && part[1] < size.1 as i32
                    && part[2] > 0
                    && part[3] > 0;
                visible.then_some(part)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// White page of 100 by 100 with some parts in other colors.
    fn page(parts: &[([usize; 4], [u8; 3])]) -> Pixels {
        let mut bgra = vec![255; 100 * 100 * 4];
        for (area, color) in parts {
            for y in area[1]..area[3] {
                for x in area[0]..area[2] {
                    bgra[(y * 100 + x) * 4..][..3].copy_from_slice(color);
                }
            }
        }
        Pixels {
            width: 100,
            height: 100,
            bgra,
        }
    }

    fn part(photo: bool, area: [f32; 4]) -> Part {
        Part { photo, area }
    }

    #[test]
    fn photos_and_dark_parts_stay_and_diagrams_do_not() {
        let sample = page(&[
            ([10, 10, 50, 40], [90, 140, 180]),
            ([0, 80, 100, 90], [60, 30, 20]),
        ]);
        let photo = [0.1, 0.1, 0.5, 0.4];
        let band = [0.0, 0.8, 1.0, 0.9];
        let night = NightPage::new(
            &sample,
            [
                part(true, photo),
                part(true, [0.5, 0.4, 1.0, 0.8]),
                part(false, band),
                part(false, [0.0, 0.82, 0.1, 0.88]),
                part(true, [f32::NAN; 4]),
            ]
            .into_iter(),
        );
        assert_eq!(night.kept, [photo, band]);
        // A cover that was already dark does not become light.
        let cover = NightPage::new(&page(&[([0, 0, 100, 90], [80, 40, 20])]), [].into_iter());
        assert_eq!(cover.kept((50, 60), (0, 0), (50, 60), 1), [[0, 0, 50, 60]]);
        assert!(NightPage::new(&page(&[]), [].into_iter()).kept.is_empty());
    }

    #[test]
    fn parts_follow_the_rotation_and_the_visible_region() {
        let night = NightPage {
            kept: vec![[0.0, 0.0, 0.5, 0.25]],
        };
        let kept = |quarters| night.kept((100, 200), (0, 0), (100, 200), quarters);
        assert_eq!(kept(0), [[0, 0, 50, 50]]);
        assert_eq!(kept(1), [[75, 0, 100, 100]]);
        assert_eq!(kept(2), [[50, 150, 100, 200]]);
        assert_eq!(kept(3), [[0, 100, 25, 200]]);
        assert_eq!(
            night.kept((100, 200), (40, 30), (30, 60), 0),
            [[-40, -30, 10, 20]]
        );
        assert!(night.kept((100, 200), (60, 60), (30, 60), 0).is_empty());
    }
}
