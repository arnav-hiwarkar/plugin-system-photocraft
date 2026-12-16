use craft_brush_pack::Mask;
use craft_plugin_review::recipe::optics::{Primaries, Stack};
use photocraft_color::{
    SampleType,
    convert::{linear_to_srgb, srgb_to_linear},
};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use std::sync::Arc;

pub(super) struct Crop<'a> {
    pub surface: &'a Surface,
    pub hdr: Option<crate::proof_sim::HdrPreview>,
    pub area: Rect,
    pub selection: Option<&'a Surface>,
    pub paint: Option<&'a Mask>,
    pub space: Primaries,
    pub stack: &'a Stack,
}

pub(super) struct Output {
    pub staged: Surface,
    pub touched: usize,
    pub changed: usize,
    pub size: [usize; 2],
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub closeup: Option<([usize; 2], Vec<u8>)>,
}

fn code16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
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
    pub(super) fn render(self, stop: impl Fn() -> bool) -> Result<Output, String> {
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        if self.selection.is_some_and(|s| s.format().channels() != 1) || self.paint.is_some_and(|m| m.width() != w || m.data().len() != w * h) {
            return Err("Invalid optical selection.".into());
        }
        let check = || if stop() { Err("Preview cancelled.") } else { Ok(()) };
        check()?;
        let memory = "Insufficient memory for high-depth optics.";
        let mut weights = Vec::<f32>::new();
        weights.try_reserve_exact(w * h).map_err(|_| memory)?;
        let mut source = Vec::new();
        source.try_reserve_exact(w * h).map_err(|_| memory)?;
        source.resize(w * h, [0.0; 4]);
        let linear = self.surface.format().sample == SampleType::F32;
        for y in 0..h {
            check()?;
            let row = area.y0 + y as i32;
            if let Some(mask) = self.selection {
                weights.extend(mask.try_read_region(Rect::new(area.x0, row, area.x1, row + 1)).map_err(|e| e.to_string())?);
            } else {
                weights.resize((y + 1) * w, 1.0);
            }
            let span = &mut weights[y * w..];
            for (x, weight) in span.iter_mut().enumerate() {
                if !weight.is_finite() {
                    return Err("Invalid selection coverage.".into());
                }
                *weight = weight.clamp(0.0, 1.0) * self.paint.map_or(1.0, |m| f32::from(m.data()[y * w + x]) / 255.0);
            }
            let mut start = 0;
            for run in span.chunk_by(|a, b| (*a > 0.0) == (*b > 0.0)) {
                let end = start + run.len();
                if run[0] > 0.0 {
                    let rect = Rect::new(area.x0 + start as i32, row, area.x0 + end as i32, row + 1);
                    self.surface.read_rgba_into(rect, &mut source[y * w + start..y * w + end]);
                }
                start = end;
            }
        }
        self.surface.region_health(area)?;
        let decode = |v| if linear { v } else { srgb_to_linear(v) };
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
                        focus.get_or_insert((x, y));
                    }
                }
                if y % step == 0 && x % step == 0 {
                    before.extend_from_slice(&thumbnail(original));
                    after.extend_from_slice(&thumbnail(*p));
                }
            }
        }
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
        Ok(Output { staged, touched, changed, size, before, after, closeup })
    }
}
