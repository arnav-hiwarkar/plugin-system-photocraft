//! Area filter straight native RGBA before proof/display conversion and quantization.
//! Keep only one accumulating output row across compositor band boundaries.
use super::super::native_optics::{display_bytes, thumbnail};
use crate::proof_sim::HdrPreview;
use craft_cms::Transform;

const EDGE: usize = 720;

pub(super) struct Thumbnail {
    linear: bool,
    hdr: Option<HdrPreview>,
    width: usize,
    height: usize,
    size: [usize; 2],
    y: usize,
    row: Vec<[f64; 4]>,
    image: Vec<u8>,
}

impl Thumbnail {
    pub(super) fn new(width: usize, height: usize, linear: bool, hdr: Option<HdrPreview>) -> Result<Self, String> {
        let longest = width.max(height);
        if width == 0 || height == 0 || longest > 8192 {
            return Err("Invalid preview dimensions.".into());
        }
        let scale = |n: usize| ((n * EDGE.min(longest) + longest / 2) / longest).max(1);
        let size = [scale(width), scale(height)];
        let mut image = Vec::new();
        image.try_reserve_exact(size[0] * size[1] * 4).map_err(|_| "Not enough memory for this preview.")?;
        Ok(Self { linear, hdr, width, height, size, y: 0, row: vec![[0.; 4]; size[0]], image })
    }

    pub(super) fn push(&mut self, pixels: &[[f32; 4]], transform: Option<&Transform>, stop: &impl Fn() -> bool) -> Result<(), String> {
        let [w, h] = self.size;
        if !pixels.len().is_multiple_of(self.width) || pixels.len() / self.width > self.height - self.y {
            return Err("Unexpected preview band.".into());
        }
        for src in pixels.chunks_exact(self.width) {
            if stop() {
                return Err("Preview cancelled.".into());
            }
            // In these integer units each source pixel spans w × h and each
            // output pixel spans width × height. Split boundary pixels exactly.
            let mut top = self.y * h;
            self.y += 1;
            while top < self.y * h {
                let bottom = (top / self.height + 1) * self.height;
                let end_y = bottom.min(self.y * h);
                for (x, &[r, g, b, a]) in src.iter().enumerate() {
                    if a <= 0.0 {
                        continue;
                    }
                    let mut left = x * w;
                    while left < (x + 1) * w {
                        let col = left / self.width;
                        let end_x = ((col + 1) * self.width).min((x + 1) * w);
                        let weight = ((end_x - left) * (end_y - top)) as f64 * f64::from(a);
                        let sum = &mut self.row[col];
                        sum[0] += f64::from(r) * weight;
                        sum[1] += f64::from(g) * weight;
                        sum[2] += f64::from(b) * weight;
                        sum[3] += weight;
                        left = end_x;
                    }
                }
                if end_y == bottom {
                    let area = (self.width * self.height) as f64;
                    let samples = self
                        .row
                        .iter()
                        .flat_map(|&[r, g, b, a]| {
                            if a > 0. { thumbnail([(r / a) as f32, (g / a) as f32, (b / a) as f32, (a / area) as f32], self.linear, self.hdr) } else { [0.; 4] }
                        })
                        .collect();
                    self.image.extend(display_bytes(samples, transform, stop)?);
                    self.row.fill([0.; 4]);
                }
                top = end_y;
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<([usize; 2], Vec<u8>), String> {
        if self.y != self.height || self.image.len() != self.size[0] * self.size[1] * 4 {
            return Err("Incomplete document preview.".into());
        }
        Ok((self.size, self.image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_cms::Builtin;

    #[test]
    fn area_filter_crosses_bands_and_converts_native_color_before_rounding() {
        let transform =
            Transform::new(Builtin::DisplayP3.profile(), Builtin::Srgb.profile(), crate::display_color::DISPLAY_INTENT, crate::display_color::DISPLAY_BPC)
                .unwrap();
        let mut thumb = Thumbnail::new(EDGE * 2, 4, false, None).unwrap();
        let row = |pixel| vec![pixel; EDGE * 2];
        // Hidden red contributes nothing. Above-white and signed samples must
        // survive until the opacity-weighted average is complete.
        let mut first = row([1.0, 0.0, 0.0, 0.0]);
        first[0] = [1.5, 0.347, 0.596, 1.0];
        let mut second = row([0.; 4]);
        second[1] = [-0.5, 0.347, 0.596, 1.0];
        for band in [first, second, row([0.; 4]), row([0.; 4])] {
            thumb.push(&band, Some(&transform), &|| false).unwrap();
        }
        let (size, image) = thumb.finish().unwrap();
        assert_eq!(size, [EDGE, 2]);
        let mut expected = [0.5, 0.347, 0.596, 0.5];
        transform.apply(&mut expected, 4).unwrap();
        assert_eq!(&image[..4], display_bytes(expected.to_vec(), None, &|| false).unwrap());
        assert!(image[4..].iter().all(|&b| b == 0));
    }

    #[test]
    fn fractional_edges_conserve_constant_color_and_reject_partial_or_stopped_renders() {
        let width = EDGE + 1;
        let band = vec![[0.25, 0.5, 1., 1.]; width];
        let mut thumb = Thumbnail::new(width, 3, false, None).unwrap();
        for _ in 0..3 {
            thumb.push(&band, None, &|| false).unwrap();
        }
        let (size, image) = thumb.finish().unwrap();
        assert_eq!(size, [EDGE, 3]);
        assert!(image.chunks_exact(4).all(|p| p == [64, 128, 255, 255]));
        let mut partial = Thumbnail::new(width, 3, false, None).unwrap();
        partial.push(&band, None, &|| false).unwrap();
        assert!(partial.push(&band, None, &|| true).is_err());
        assert!(partial.finish().is_err());
    }

    #[test]
    fn linear_light_is_reduced_before_encoding_and_exposure() {
        let hdr = HdrPreview { exposure: -1., ..Default::default() };
        let mut thumb = Thumbnail::new(EDGE * 2, 1, true, Some(hdr)).unwrap();
        let mut row = vec![[0., 0., 0., 1.]; EDGE * 2];
        row[0] = [1.; 4];
        thumb.push(&row, None, &|| false).unwrap();
        let (_, image) = thumb.finish().unwrap();
        let expected = (photocraft_color::convert::linear_to_srgb(0.25) * 255.).round() as u8;
        assert_eq!(&image[..4], &[expected, expected, expected, 255]);
    }
}
