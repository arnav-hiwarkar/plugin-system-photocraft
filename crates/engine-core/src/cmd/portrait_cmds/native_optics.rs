use super::{Parity, PreviewBackend, RenderMode, Replacement};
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
    pub display: Option<Arc<craft_cms::Transform>>,
    pub hdr: Option<crate::proof_sim::HdrPreview>,
    pub area: Rect,
    pub selection: Option<&'a Surface>,
    pub paint: Option<&'a Mask>,
    pub space: Primaries,
    pub stack: &'a Stack,
}

pub(super) struct Samples {
    source: Vec<[f32; 4]>,
    weights: Option<Vec<f32>>,
    full: Option<Box<FullStrength>>,
}

struct FullStrength {
    stack: Stack,
    last_strength: f32,
    pixels: Vec<[f32; 4]>,
}

struct Frame {
    pixels: Vec<[f32; 4]>,
    backend: PreviewBackend,
    parity: Option<Parity>,
    correction: bool,
}

pub(super) struct Output {
    pub highlights: Option<HighlightReview>,
    pub range_proof: Option<RangeProof>,
    pub samples: Samples,
    pub replacement: Replacement,
    pub backend: PreviewBackend,
    pub parity: Option<Parity>,
    pub touched: usize,
    pub changed: usize,
    pub size: [usize; 2],
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub closeup: Option<([usize; 2], Vec<u8>)>,
    pub change: Option<super::NativeChange>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearRange {
    pub below_black: usize,
    pub above_white: usize,
    pub extrema: Option<[f32; 2]>,
    blocks: Vec<[f32; 2]>,
}

impl LinearRange {
    fn new(len: usize) -> Self {
        Self { below_black: 0, above_white: 0, extrema: None, blocks: vec![[f32::INFINITY, f32::NEG_INFINITY]; len] }
    }

    fn record(&mut self, index: usize, [r, g, b, _]: [f32; 4]) -> f32 {
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        self.below_black += usize::from(low < 0.0);
        self.above_white += usize::from(high > 1.0);
        let bounds = self.extrema.get_or_insert([low, high]);
        bounds[0] = bounds[0].min(low);
        bounds[1] = bounds[1].max(high);
        let block = &mut self.blocks[index];
        block[0] = block[0].min(low);
        block[1] = block[1].max(high);
        high
    }

    pub fn blocks(&self) -> impl Iterator<Item = Option<[f32; 2]>> + '_ {
        self.blocks.iter().map(|&bounds| (bounds[0] <= bounds[1]).then_some(bounds))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RangeProof {
    pub size: [usize; 2],
    pub block_side: usize,
    pub pixels: usize,
    pub before: LinearRange,
    pub after: LinearRange,
}

impl RangeProof {
    fn new(w: usize, h: usize) -> Self {
        let block_side = w.max(h).div_ceil(256);
        let size = [w.div_ceil(block_side), h.div_ceil(block_side)];
        let len = size[0] * size[1];
        Self { size, block_side, pixels: 0, before: LinearRange::new(len), after: LinearRange::new(len) }
    }

    fn record(&mut self, x: usize, y: usize, original: [f32; 4], result: [f32; 4]) -> f32 {
        let index = (y / self.block_side) * self.size[0] + x / self.block_side;
        self.pixels += 1;
        self.before.record(index, original).max(self.after.record(index, result))
    }
}

pub struct HighlightReview {
    pub position: [i32; 2],
    pub size: [usize; 2],
    pair: Vec<[f32; 4]>,
    display: Option<Arc<craft_cms::Transform>>,
}

impl HighlightReview {
    pub fn rgba(&self, stops: f32, rolloff: bool, stop: impl Fn() -> bool) -> Result<Vec<u8>, String> {
        if !(-16.0..=16.0).contains(&stops) {
            return Err("Highlight exposure must be between -16 and 16 EV.".into());
        }
        let gain = stops.exp2();
        let mut samples = Vec::with_capacity(self.pair.len() * 4);
        for chunk in self.pair.chunks(1024) {
            if stop() {
                return Err("Preview cancelled.".into());
            }
            for &[r, g, b, a] in chunk {
                let peak = r.max(g).max(b);
                let scale = if rolloff && peak > 0.5 / gain { (1.0 - 0.25 / (peak * gain)) / peak } else { gain };
                let encode = |v: f32| linear_to_srgb((v * scale).clamp(0.0, 1.0));
                samples.extend_from_slice(&[encode(r), encode(g), encode(b), a]);
            }
        }
        display_bytes(samples, self.display.as_deref(), &stop)
    }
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

pub(super) fn thumbnail([r, g, b, a]: [f32; 4], linear: bool, hdr: Option<crate::proof_sim::HdrPreview>) -> [f32; 4] {
    if a == 0.0 {
        return [0.0; 4];
    }
    let color = |v| {
        let encoded = if linear { linear_to_srgb(v) } else { v };
        hdr.map_or(encoded, |view| view.apply(encoded))
    };
    [color(r), color(g), color(b), a]
}

pub(super) fn display_bytes(mut samples: Vec<f32>, transform: Option<&craft_cms::Transform>, stop: &impl Fn() -> bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(samples.len());
    for chunk in samples.chunks_mut(4096) {
        if stop() {
            return Err("Preview cancelled.".into());
        }
        if let Some(t) = transform {
            t.apply(chunk, 4).map_err(|e| e.to_string())?;
        }
        for pixel in chunk.chunks_exact(4) {
            if pixel[3] == 0.0 {
                out.extend_from_slice(&[0; 4]);
            } else {
                out.extend(pixel.iter().map(|v| (255.0 * v.clamp(0.0, 1.0)).round() as u8));
            }
        }
    }
    Ok(out)
}

fn compare_linear(candidate: &[[f32; 4]], cpu: &[[f32; 4]], detailed: bool, stop: &impl Fn() -> bool) -> Result<Parity, String> {
    if candidate.len() != cpu.len() {
        return Err("Optical draft size changed.".into());
    }
    let mut differing = 0;
    let mut peak = 0.0_f32;
    for (a, b) in candidate.chunks(4096).zip(cpu.chunks(4096)) {
        if stop() {
            return Err("Preview cancelled.".into());
        }
        for (p, q) in a.iter().zip(b) {
            if p != q {
                if !detailed {
                    return Ok(Parity::Mismatch);
                }
                differing += 1;
                for (x, y) in p.iter().zip(q) {
                    peak = peak.max((x - y).abs());
                }
            }
        }
    }
    Ok(Parity::Linear { differing, peak })
}

impl Crop<'_> {
    fn read(&self, check: impl Fn() -> Result<(), &'static str>) -> Result<Samples, String> {
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        if self.selection.is_some_and(|s| s.format().channels() != 1) || self.paint.is_some_and(|m| m.width() != w || m.data().len() != w * h) {
            return Err("Invalid optical selection.".into());
        }
        let memory = "Insufficient memory for high-depth optics.";
        let mut weights = if self.selection.is_some() || self.paint.is_some() {
            let mut values = Vec::<f32>::new();
            values.try_reserve_exact(w * h).map_err(|_| memory)?;
            Some(values)
        } else {
            None
        };
        let mut source = Vec::new();
        source.try_reserve_exact(w * h).map_err(|_| memory)?;
        source.resize(w * h, [0.0; 4]);
        let scratch = photocraft_raster::spill::read_error_generation();
        for first in (0..h).step_by(32) {
            check()?;
            let end = (first + 32).min(h);
            let band = Rect::new(area.x0, area.y0 + first as i32, area.x1, area.y0 + end as i32);
            let Some(weights) = &mut weights else {
                self.surface.read_rgba_into(band, &mut source[first * w..end * w]);
                continue;
            };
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
        Ok(Samples { source, weights, full: None })
    }

    pub(super) fn render(
        self,
        cached: Option<Samples>,
        mode: RenderMode,
        draft: Option<Vec<[f32; 4]>>,
        values: Vec<f32>,
        stop: impl Fn() -> bool,
    ) -> Result<Output, String> {
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        let check = || if stop() { Err("Preview cancelled.") } else { Ok(()) };
        check()?;
        let Samples { source, weights, full } = match cached {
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
        let cpu = || self.stack.render_indexed_checked([w, h], 1.0, self.space, associated, &stop, None);
        let stack = self.stack.clone().with_strength(1.0)?;
        let mut full = full.filter(|prior| {
            draft.is_none() && prior.stack == stack && (mode == RenderMode::Cpu || (mode == RenderMode::Tune && prior.last_strength != self.stack.strength()))
        });
        let reused = full.is_some();
        let (mut frame, accelerated) = if reused || (mode == RenderMode::Cpu && source.len() <= 1_048_576) {
            let mut plane = match full {
                Some(plane) => plane,
                None => Box::new(FullStrength {
                    pixels: stack.render_indexed_checked([w, h], 1.0, self.space, associated, &stop, None)?,
                    stack,
                    last_strength: self.stack.strength(),
                }),
            };
            let mut mixed = Vec::new();
            mixed.try_reserve_exact(source.len()).map_err(|_| "Insufficient memory for high-depth optics.")?;
            plane.last_strength = self.stack.strength();
            for (block, pixels) in plane.pixels.chunks(65536).enumerate() {
                check()?;
                if self.stack.strength() == 1.0 {
                    mixed.extend_from_slice(pixels);
                } else {
                    let start = block * 65536;
                    mixed.extend((start..start + pixels.len()).map(associated));
                }
            }
            if self.stack.strength() != 1.0 {
                self.stack.mix_rendered(&mut mixed, &plane.pixels, &stop)?;
            }
            full = Some(plane);
            (mixed, false)
        } else if mode == RenderMode::Cpu {
            (cpu()?, false)
        } else {
            #[cfg(all(feature = "plugin-gpu", not(target_arch = "wasm32")))]
            {
                use craft_plugin_lab::portrait::PixelAccelerator;
                self.stack.render_indexed_using([w, h], 1.0, self.space, associated, &stop, |passes, luma, input| {
                    craft_pixel_gpu::Gpu.optics(passes, luma, w, input, &stop)
                })?
            }
            #[cfg(any(not(feature = "plugin-gpu"), target_arch = "wasm32"))]
            (cpu()?, false)
        };
        check()?;
        let verifying = draft.is_some();
        let mut parity = None;
        let backend = if reused {
            PreviewBackend::CpuRemix
        } else if accelerated && mode == RenderMode::Tune {
            PreviewBackend::Provisional
        } else if accelerated || verifying {
            let candidate = match draft {
                Some(previous) => previous,
                None => std::mem::replace(&mut frame, cpu()?),
            };
            let result = compare_linear(&candidate, &frame, verifying || mode == RenderMode::Compare, &stop)?;
            parity = Some(result);
            if matches!(result, Parity::Linear { differing: 0, .. }) { PreviewBackend::Gpu } else { PreviewBackend::CpuFallback }
        } else if mode == RenderMode::Cpu {
            PreviewBackend::Cpu
        } else {
            PreviewBackend::CpuFallback
        };
        let frame = Frame { pixels: frame, backend, parity, correction: verifying && backend == PreviewBackend::CpuFallback };
        self.review(Samples { source, weights, full }, frame, values, stop)
    }

    fn review(self, samples: Samples, result: Frame, values: Vec<f32>, stop: impl Fn() -> bool) -> Result<Output, String> {
        let Frame { pixels: mut frame, backend, parity, correction } = result;
        let provisional = backend == PreviewBackend::Provisional;
        let Samples { source, weights, full } = samples;
        let area = self.area;
        let (w, h) = (area.width() as usize, area.height() as usize);
        let check = || if stop() { Err("Preview cancelled.") } else { Ok(()) };
        let linear = self.surface.format().sample == SampleType::F32;
        let decode = decoder(linear, source.len());
        let convert = |i: usize, mut p: [f32; 4]| -> Result<[f32; 4], &'static str> {
            let original = source[i];
            let alpha = original[3];
            if alpha > 0.0 {
                let weight = weights.as_ref().map_or(1.0, |values| values[i]);
                for c in 0..3 {
                    let from = decode(original[c]);
                    if p[c] == from * alpha {
                        p[c] = original[c];
                        continue;
                    }
                    let to = p[c] / alpha;
                    let value = if weight == 1.0 { to } else { from + (to - from) * weight };
                    if !value.is_finite() {
                        return Err("Optical result exceeds the raster range.");
                    }
                    p[c] = if linear { value } else { f32::from(code16(linear_to_srgb(value))) / 65535.0 };
                }
            }
            Ok(p)
        };
        let thumbnail = |pixel| thumbnail(pixel, linear, self.hdr);
        let mut touched = 0;
        let mut range_proof = linear.then(|| RangeProof::new(w, h));
        let mut changed = 0;
        let mut brightest = None;
        let mut peak = f32::NEG_INFINITY;
        let mut focus = None;
        let mut strongest = 0.0;
        let step = w.max(h).div_ceil(512);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut before = Vec::with_capacity(size[0] * size[1] * 4);
        let mut after = Vec::with_capacity(size[0] * size[1] * 4);
        for (y, row) in frame.chunks_exact_mut(w).enumerate() {
            check()?;
            let sample_row = y % step == 0;
            for (x, raw) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let original = source[i];
                let alpha = original[3];
                let p = convert(i, *raw)?;
                if !provisional {
                    *raw = p;
                }
                if alpha > 0.0 {
                    touched += 1;
                    if let Some(proof) = &mut range_proof {
                        let high = proof.record(x, y, original, p);
                        if high > peak {
                            peak = high;
                            brightest = Some((x, y));
                        }
                    }
                    if p != original {
                        changed += 1;
                        let difference = (0..3).map(|c| (p[c] - original[c]).abs()).fold(0.0, f32::max) * alpha;
                        if focus.is_none() || difference > strongest {
                            strongest = difference;
                            focus = Some((x, y));
                        }
                    }
                }
                if sample_row && x % step == 0 {
                    let input = thumbnail(original);
                    before.extend_from_slice(&input);
                    after.extend_from_slice(&if p == original { input } else { thumbnail(p) });
                }
            }
        }
        let reviewed = |i: usize| if provisional { convert(i, frame[i]) } else { Ok(frame[i]) };
        let change = if let Some((x, y)) = focus {
            let i = y * w + x;
            Some(super::NativeChange { position: [area.x0 + x as i32, area.y0 + y as i32], before: source[i], after: reviewed(i)? })
        } else {
            None
        };
        let window = |(x, y): (usize, usize)| {
            let (cw, ch) = (w.min(92), h.min(92));
            let left = x.saturating_sub(cw / 2).min(w - cw);
            let top = y.saturating_sub(ch / 2).min(h - ch);
            (left, top, cw, ch)
        };
        let pair_at = |position| -> Result<_, String> {
            let (left, top, cw, ch) = window(position);
            let mut pair = Vec::with_capacity(cw * ch * 2);
            for row in top..top + ch {
                check()?;
                let start = row * w + left;
                pair.extend_from_slice(&source[start..start + cw]);
                for i in start..start + cw {
                    pair.push(reviewed(i)?);
                }
            }
            Ok(([cw * 2, ch], pair))
        };
        let before = display_bytes(before, self.display.as_deref(), &stop)?;
        let after = if changed == 0 { before.clone() } else { display_bytes(after, self.display.as_deref(), &stop)? };
        let closeup = if let Some(position) = focus {
            let (size, mut pair) = pair_at(position)?;
            for pixel in &mut pair {
                *pixel = thumbnail(*pixel);
            }
            Some((size, display_bytes(pair.into_flattened(), self.display.as_deref(), &stop)?))
        } else {
            None
        };
        let highlights = if let Some((x, y)) = brightest {
            let (size, pair) = pair_at((x, y))?;
            Some(HighlightReview { position: [area.x0 + x as i32, area.y0 + y as i32], size, pair, display: self.display.clone() })
        } else {
            None
        };
        let replacement = if provisional {
            Replacement::NativeDraft { linear: frame, values }
        } else {
            let staged = if changed == 0 { self.surface.snapshot_tiles(Rect::EMPTY) } else { self.stage(&source, &frame, changed, check)? };
            if correction { Replacement::Correction(staged) } else { Replacement::Pixels(staged) }
        };
        Ok(Output {
            highlights,
            range_proof,
            samples: Samples { source, weights, full },
            replacement,
            backend,
            parity,
            touched,
            changed,
            size,
            before,
            after,
            closeup,
            change,
        })
    }

    fn stage(&self, source: &[[f32; 4]], frame: &[[f32; 4]], changed: usize, check: impl Fn() -> Result<(), &'static str>) -> Result<Surface, String> {
        let area = self.area;
        let w = area.width() as usize;
        let mut staged = self.surface.snapshot_tiles(Rect::EMPTY);
        let format = self.surface.format();
        let stride = format.bytes_per_pixel();
        let offset = |x: i32, y: i32| (y - area.y0) as usize * w + (x - area.x0) as usize;
        let dense = changed == frame.len();
        let differs = |i: usize| dense || (source[i][3] > 0.0 && source[i] != frame[i]);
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
        Ok(staged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_optics_reuses_only_matching_cpu_passes_and_matches_direct_strength() {
        use craft_plugin_review::recipe::optics::{Optics, Pass};
        use photocraft_doc::PixelFormat;
        let bind = |gain, strength| {
            Optics { version: 1, passes: vec![Pass::Bloom { radius: 2, threshold: 0., knee: 0., gain, tint: [1.; 3] }] }.bind(None, 1.1, 0.9, strength).unwrap()
        };
        for format in [PixelFormat::RGBA16, PixelFormat::RGBA32F] {
            let area = Rect::new(252, 7, 268, 11);
            let mut surface = Surface::new(format);
            surface.fill_rect(area, &[0.25, 0.5, 0.75, 0.5]);
            if format.sample == SampleType::F32 {
                surface.write_pixel(258, 8, &[3.2, -0.125, 0.5, 0.8]);
            }
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.fill_rect(area, &[0.6]);
            selection.write_pixel(253, 8, &[0.0]);
            let mut cached = None;
            for (gain, strength, mode, expected) in [
                (0.25, 0.37, RenderMode::Cpu, PreviewBackend::Cpu),
                (0.25, 0.81, RenderMode::Tune, PreviewBackend::CpuRemix),
                (0.25, 1., RenderMode::Cpu, PreviewBackend::CpuRemix),
                (0.75, 0.81, RenderMode::Cpu, PreviewBackend::Cpu),
            ] {
                let stack = bind(gain, strength);
                let crop = || Crop {
                    surface: &surface,
                    display: None,
                    hdr: None,
                    area,
                    selection: Some(&selection),
                    paint: None,
                    space: Primaries::Rec709,
                    stack: &stack,
                };
                let result = crop().render(cached, mode, None, vec![], || false).unwrap();
                assert_eq!(result.backend, expected);
                let samples = crop().read(|| Ok(())).unwrap();
                let decode = decoder(format.sample == SampleType::F32, samples.source.len());
                let pixels = stack
                    .render_indexed_checked(
                        [16, 4],
                        1.,
                        Primaries::Rec709,
                        |i| {
                            let [r, g, b, a] = samples.source[i];
                            [decode(r) * a, decode(g) * a, decode(b) * a, a]
                        },
                        || false,
                        None,
                    )
                    .unwrap();
                let direct = crop().review(samples, Frame { pixels, backend: PreviewBackend::Cpu, parity: None, correction: false }, vec![], || false).unwrap();
                assert_eq!(result.after, direct.after);
                assert_eq!(result.range_proof, direct.range_proof);
                let (Replacement::Pixels(actual), Replacement::Pixels(reference)) = (result.replacement, direct.replacement) else { panic!() };
                assert_eq!(actual.read_region(area), reference.read_region(area));
                cached = Some(result.samples);
            }
        }
    }

    #[test]
    fn native_optics_draft_reuses_linear_frame_and_matches_staged_proofs() {
        use craft_plugin_review::recipe::optics::{Optics, Pass};
        use photocraft_doc::PixelFormat;

        let stack =
            Optics { version: 1, passes: vec![Pass::Bloom { radius: 2, threshold: 0., knee: 0., gain: 0.25, tint: [1.; 3] }] }.bind(None, 1., 1., 1.).unwrap();
        for format in [PixelFormat::RGBA16, PixelFormat::RGBA32F] {
            let mut surface = Surface::new(format);
            let area = Rect::new(252, 7, 356, 9);
            surface.fill_rect(area, &[0.25, 0.5, 0.75, 0.5]);
            let crop = || Crop { surface: &surface, display: None, hdr: None, area, selection: None, paint: None, space: Primaries::Rec709, stack: &stack };
            let samples = || Samples { source: vec![[0.25, 0.5, 0.75, 0.5]; 208], weights: Some(vec![0.25; 208]), full: None };
            let mut pixels = vec![[0.25, 0.125, 0.375, 0.5]; 208];
            pixels[207] = [4.0, -0.5, 0.25, 0.5];
            let original = pixels.clone();
            let allocation = pixels.as_ptr();
            let review = |pixels, backend| crop().review(samples(), Frame { pixels, backend, parity: None, correction: false }, vec![], || false).unwrap();
            let draft = review(pixels, PreviewBackend::Provisional);
            let Replacement::NativeDraft { linear, .. } = draft.replacement else { panic!() };
            assert_eq!(linear.as_ptr(), allocation);
            assert_eq!(linear, original);
            let staged = review(original, PreviewBackend::Cpu);
            assert_eq!(staged.changed, linear.len());
            let Replacement::Pixels(ref output) = staged.replacement else { panic!() };
            let output = output.read_region(area);
            let input = surface.read_region(area);
            for (before, after) in input.chunks_exact(4).zip(output.chunks_exact(4)) {
                assert_eq!(before[3], after[3]);
                assert_ne!(before[..3], after[..3]);
            }
            assert_eq!(draft.before, staged.before);
            assert_eq!(draft.after, staged.after);
            assert_eq!(draft.closeup, staged.closeup);
            assert_eq!(draft.range_proof, staged.range_proof);
            assert_eq!(draft.change.unwrap().after, staged.change.unwrap().after);
            if format.sample == SampleType::F32 {
                let highlights = draft.highlights.unwrap();
                assert_eq!(highlights.position, [355, 8]);
                assert_eq!(highlights.pair, staged.highlights.unwrap().pair);
                assert_eq!(highlights.pair.last(), Some(&[2.1875, 0.125, 0.6875, 0.5]));
            }
        }
    }

    #[test]
    fn native_optics_verification_reports_one_ulp_even_when_display_clips() {
        let cpu = vec![[4.0, -0.25, 0.125, 0.5]; 4097];
        let mut draft = cpu.clone();
        draft[4096][0] = 4.0_f32.next_up();
        assert_eq!(thumbnail(cpu[4096], true, None).map(code16), thumbnail(draft[4096], true, None).map(code16));
        let Parity::Linear { differing, peak } = compare_linear(&draft, &cpu, true, &|| false).unwrap() else { panic!() };
        assert_eq!(differing, 1);
        assert_eq!(peak, draft[4096][0] - cpu[4096][0]);
        let calls = std::cell::Cell::new(0);
        assert!(compare_linear(&draft, &cpu, true, &|| calls.replace(calls.get() + 1) > 0).is_err());
    }

    #[test]
    fn native_optics_display_p3_transforms_before_rounding_to_bytes() {
        use craft_cms::{Builtin, Transform};
        let transform =
            Transform::new(Builtin::DisplayP3.profile(), Builtin::Srgb.profile(), crate::display_color::DISPLAY_INTENT, crate::display_color::DISPLAY_BPC)
                .unwrap();
        let mut ramp = Vec::new();
        for i in 0..1024 {
            ramp.extend(thumbnail([i as f32 / 1023.0, 0.347, 0.596, 0.75], false, None));
        }
        let rounded = display_bytes(ramp.clone(), None, &|| false).unwrap().into_iter().map(|v| f32::from(v) / 255.0).collect();
        let early = display_bytes(rounded, Some(&transform), &|| false).unwrap();
        let actual = display_bytes(ramp.clone(), Some(&transform), &|| false).unwrap();
        transform.apply(&mut ramp, 4).unwrap();
        assert_eq!(actual, display_bytes(ramp, None, &|| false).unwrap());
        assert_ne!(actual, early);
    }

    #[test]
    fn native_optics_highlights_keep_midtones_and_apply_display_after_linear_rolloff() {
        use craft_cms::{Builtin, Transform};
        let mut review = HighlightReview { position: [0, 0], size: [2, 1], pair: vec![[0.5, 0.25, 0.125, 1.0], [4.0, 2.0, 1.0, 0.5]], display: None };
        let clipped = review.rgba(0.0, false, || false).unwrap();
        let rolled = review.rgba(0.0, true, || false).unwrap();
        assert_eq!(&rolled[..4], &clipped[..4]);
        assert!(rolled[0] < rolled[4] && rolled[4] < 255);
        let transform =
            Transform::new(Builtin::Srgb.profile(), Builtin::DisplayP3.profile(), crate::display_color::DISPLAY_INTENT, crate::display_color::DISPLAY_BPC)
                .unwrap();
        let mut expected = thumbnail([0.5, 0.25, 0.125, 1.0], true, None).to_vec();
        expected.extend(thumbnail([0.9375, 0.46875, 0.234375, 0.5], true, None));
        transform.apply(&mut expected, 4).unwrap();
        review.display = Some(Arc::new(transform));
        let converted = review.rgba(0.0, true, || false).unwrap();
        assert_eq!(converted, display_bytes(expected, None, &|| false).unwrap());
        assert_ne!(converted, rolled);
    }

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
