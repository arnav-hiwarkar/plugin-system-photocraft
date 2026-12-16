use craft_brush_pack::Mask;
use craft_plugin_review::recipe::optics::{Primaries, Stack};
use photocraft_color::{
    SampleType,
    convert::{linear_to_srgb, srgb_to_linear},
};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use std::sync::{Arc, LazyLock};

pub(super) struct Crop<'a> {
    pub surface: &'a Surface,
    pub hdr: Option<crate::proof_sim::HdrPreview>,
    pub area: Rect,
    pub selection: Option<&'a Surface>,
    pub paint: Option<&'a Mask>,
    pub space: Primaries,
    pub stack: &'a Stack,
}

pub(super) struct Samples {
    source: Vec<[f32; 4]>,
    weights: Vec<f32>,
}

pub(super) struct Output {
    pub samples: Samples,
    pub staged: Surface,
    pub touched: usize,
    pub changed: usize,
    pub size: [usize; 2],
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub closeup: Option<([usize; 2], Vec<u8>)>,
    pub change: Option<super::NativeChange>,
}

fn code16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
}

static LINEAR16: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=u16::MAX).map(|v| srgb_to_linear(f32::from(v) / 65535.0)).collect());

fn decoder(linear: bool, pixels: usize) -> impl Fn(f32) -> f32 + Sync {
    let table = (!linear && pixels >= 65536).then(|| LINEAR16.as_slice());
    move |v| {
        if let Some(table) = table {
            table[usize::from(code16(v))]
        } else if linear {
            v
        } else {
            srgb_to_linear(v)
        }
    }
}

fn thumbnail([r, g, b, a]: [f32; 4], linear: bool, hdr: Option<crate::proof_sim::HdrPreview>) -> [u8; 4] {
    if a == 0.0 {
        return [0; 4];
    }
    let byte = |v: f32| (255.0 * v.clamp(0.0, 1.0)).round() as u8;
    let color = |v| {
        let encoded = if linear { linear_to_srgb(v) } else { v };
        byte(hdr.map_or(encoded, |view| view.apply(encoded)))
    };
    [color(r), color(g), color(b), byte(a)]
}

impl Crop<'_> {
    fn read(&self, check: impl Fn() -> Result<(), &'static str>) -> Result<Samples, String> {
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        if self.selection.is_some_and(|s| s.format().channels() != 1) || self.paint.is_some_and(|m| m.width() != w || m.data().len() != w * h) {
            return Err("Invalid optical selection.".into());
        }
        let memory = "Insufficient memory for high-depth optics.";
        let mut weights = Vec::<f32>::new();
        weights.try_reserve_exact(w * h).map_err(|_| memory)?;
        let mut source = Vec::new();
        source.try_reserve_exact(w * h).map_err(|_| memory)?;
        source.resize(w * h, [0.0; 4]);
        let scratch = photocraft_raster::spill::read_error_generation();
        for first in (0..h).step_by(32) {
            check()?;
            let end = (first + 32).min(h);
            let band = Rect::new(area.x0, area.y0 + first as i32, area.x1, area.y0 + end as i32);
            if let Some(mask) = self.selection {
                weights.extend(mask.try_read_region(band).map_err(|e| e.to_string())?);
            } else {
                weights.resize(end * w, 1.0);
            }
            let span = &mut weights[first * w..end * w];
            for (i, weight) in span.iter_mut().enumerate() {
                if !weight.is_finite() {
                    return Err("Invalid selection coverage.".into());
                }
                *weight = weight.clamp(0.0, 1.0) * self.paint.map_or(1.0, |m| f32::from(m.data()[first * w + i]) / 255.0);
            }
            if span.iter().all(|weight| *weight > 0.0) {
                self.surface.read_rgba_into(band, &mut source[first * w..end * w]);
                continue;
            }
            for (y, row) in span.chunks_exact(w).enumerate() {
                check()?;
                let top = band.y0 + y as i32;
                let base = (first + y) * w;
                let mut start = 0;
                for run in row.chunk_by(|a, b| (*a > 0.0) == (*b > 0.0)) {
                    let right = start + run.len();
                    if run[0] > 0.0 {
                        let rect = Rect::new(area.x0 + start as i32, top, area.x0 + right as i32, top + 1);
                        self.surface.read_rgba_into(rect, &mut source[base + start..base + right]);
                    }
                    start = right;
                }
            }
        }
        self.surface.region_health(area)?;
        photocraft_raster::spill::check_since(scratch)?;
        for pixel in &mut source {
            if pixel[3] == 0.0 {
                *pixel = [0.0; 4];
            }
        }
        Ok(Samples { source, weights })
    }

    pub(super) fn render(self, cached: Option<Samples>, stop: impl Fn() -> bool) -> Result<Output, String> {
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        let check = || if stop() { Err("Preview cancelled.") } else { Ok(()) };
        check()?;
        let Samples { source, weights } = match cached {
            Some(samples) => samples,
            None => self.read(check)?,
        };
        let linear = self.surface.format().sample == SampleType::F32;
        let decode = decoder(linear, source.len());
        let associated = |i: usize| {
            let [r, g, b, a] = source[i];
            if a == 0.0 {
                return [0.0; 4];
            }
            [decode(r) * a, decode(g) * a, decode(b) * a, a]
        };
        let mut frame = self.stack.render_indexed_checked([w, h], 1.0, self.space, associated, &stop, None)?;
        let thumbnail = |pixel| thumbnail(pixel, linear, self.hdr);
        let mut touched = 0;
        let mut changed = 0;
        let mut focus = None;
        let mut strongest = 0.0;
        let step = w.max(h).div_ceil(512);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut before = Vec::with_capacity(size[0] * size[1] * 4);
        let mut after = Vec::with_capacity(size[0] * size[1] * 4);
        for (y, row) in frame.chunks_exact_mut(w).enumerate() {
            check()?;
            for (x, p) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let original = source[i];
                let alpha = original[3];
                if alpha > 0.0 {
                    touched += 1;
                    for c in 0..3 {
                        let from = decode(original[c]);
                        if p[c] == from * alpha {
                            p[c] = original[c];
                            continue;
                        }
                        let to = p[c] / alpha;
                        let value = if weights[i] == 1.0 { to } else { from + (to - from) * weights[i] };
                        if !value.is_finite() {
                            return Err("Optical result exceeds the raster range.".into());
                        }
                        p[c] = if linear { value } else { f32::from(code16(linear_to_srgb(value))) / 65535.0 };
                    }
                    if *p != original {
                        changed += 1;
                        let difference = (0..3).map(|c| (p[c] - original[c]).abs()).fold(0.0, f32::max) * alpha;
                        if focus.is_none() || difference > strongest {
                            strongest = difference;
                            focus = Some((x, y));
                        }
                    }
                }
                if y % step == 0 && x % step == 0 {
                    before.extend_from_slice(&thumbnail(original));
                    after.extend_from_slice(&thumbnail(*p));
                }
            }
        }
        let change = focus.map(|(x, y)| {
            let i = y * w + x;
            super::NativeChange { position: [area.x0 + x as i32, area.y0 + y as i32], before: source[i], after: frame[i] }
        });
        let closeup = focus.map(|(x, y)| {
            let (cw, ch) = (w.min(92), h.min(92));
            let left = x.saturating_sub(cw / 2).min(w - cw);
            let top = y.saturating_sub(ch / 2).min(h - ch);
            let mut pair = Vec::with_capacity(cw * ch * 8);
            for row in top..top + ch {
                let start = row * w + left;
                for plane in [&source, &frame] {
                    for &pixel in &plane[start..start + cw] {
                        pair.extend_from_slice(&thumbnail(pixel));
                    }
                }
            }
            ([cw * 2, ch], pair)
        });
        let mut staged = self.surface.snapshot_tiles(Rect::EMPTY);
        let format = self.surface.format();
        let stride = format.bytes_per_pixel();
        let offset = |x: i32, y: i32| (y - area.y0) as usize * w + (x - area.x0) as usize;
        let differs = |i: usize| source[i][3] > 0.0 && source[i] != frame[i];
        for key in area.tiles() {
            check()?;
            let rect = area.intersect(&key.rect());
            if !(rect.y0..rect.y1).any(|y| (offset(rect.x0, y)..offset(rect.x1, y)).any(differs)) {
                continue;
            }
            if let Some(tile) = self.surface.tile(key) {
                staged.put_tiles(std::iter::once((key, Arc::clone(tile))));
            }
            staged
                .try_write_rows_with(rect, |y, x, bytes| {
                    for (j, pixel) in bytes.chunks_exact_mut(stride).enumerate() {
                        let i = offset(x, y) + j;
                        if !differs(i) {
                            continue;
                        }
                        for (c, &v) in frame[i][..3].iter().enumerate() {
                            photocraft_color::write_sample(pixel, format.sample, c, v);
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        staged.region_health(area)?;
        Ok(Output { samples: Samples { source, weights }, staged, touched, changed, size, before, after, closeup, change })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_optics_large_and_small_crops_decode_every_16_bit_code_identically() {
        let direct = decoder(false, 1);
        let large = decoder(false, 2_097_152);
        for code in 0..=u16::MAX {
            let sample = f32::from(code) / 65535.0;
            assert_eq!(large(sample).to_bits(), direct(sample).to_bits(), "code {code}");
        }
    }
}
