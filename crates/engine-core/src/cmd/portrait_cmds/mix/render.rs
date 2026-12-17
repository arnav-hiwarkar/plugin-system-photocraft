use super::{Bounds, Job, Preview};
use craft_plugin_review::field::mix::Plane;
use photocraft_color::{
    SampleType,
    convert::{linear_to_srgb, srgb_to_linear},
};
use photocraft_geom::Rect;
use photocraft_raster::{Surface, spill};
use std::sync::atomic::{AtomicBool, Ordering};

fn decode(mut pixel: [f32; 4], linear: bool) -> Result<[f32; 4], String> {
    let alpha = pixel[3];
    if !(0.0..=1.0).contains(&alpha) || !pixel[..3].iter().all(|v| v.is_finite()) {
        return Err("Invalid blend input. Check RGB and alpha.".into());
    }
    for v in &mut pixel[..3] {
        if !linear {
            *v = srgb_to_linear(*v);
        }
        *v *= alpha;
    }
    Ok(pixel)
}

fn encode(mut pixel: [f32; 4], linear: bool) -> Result<[f32; 4], String> {
    let alpha = pixel[3];
    for v in &mut pixel[..3] {
        if alpha == 0.0 {
            if *v != 0.0 {
                return Err("A straight RGBA layer cannot store emission at zero alpha.".into());
            }
            continue;
        }
        *v /= alpha;
        if !v.is_finite() {
            return Err("The blend exceeds the straight RGB range.".into());
        }
        if !linear {
            if !(0.0..=1.0).contains(&*v) {
                return Err("This blend requires a 32-bit linear document to preserve its range.".into());
            }
            *v = linear_to_srgb(*v);
        }
    }
    Ok(pixel)
}

impl Job {
    pub fn render(self, interrupt: &AtomicBool) -> Result<Preview, String> {
        let cancelled = || interrupt.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        let area = self.scope.target.bounds;
        let (w, h) = (area.width() as usize, area.height() as usize);
        let linear = self.scope.target.format.sample == SampleType::F32;
        let mut output = Surface::new(self.scope.target.format);
        let step = w.max(h).div_ceil(384);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut blocks = vec![[0.0_f64; 4]; size[0] * size[1]];
        let scratch = spill::read_error_generation();
        let mut result = vec![[0.; 4]; w];
        let mut b = result.clone();
        let mut s = result.clone();
        let mut covered = self.selection.is_none();
        for y in 0..h {
            if cancelled() {
                return Err("Blend cancelled.".into());
            }
            let band = Rect::new(0, y as i32, w as i32, y as i32 + 1);
            let bounds = Bounds { origin: [0, y as i32], size: [w as u32, 1] };
            let read = |surface: &Surface| surface.try_read_region(band).map_err(|e| e.to_string());
            let original = read(&self.base)?;
            let source = read(&self.source)?;
            let mask = self.selection.as_ref().map(read).transpose()?;
            if let Some(values) = &mask {
                covered |= values.iter().any(|v| *v > 0.);
            }
            let original = original.as_chunks::<4>().0;
            let source = source.as_chunks::<4>().0;
            for x in 0..w {
                b[x] = decode(original[x], linear)?;
                s[x] = decode(source[x], linear)?;
            }
            self.recipe.process(
                bounds,
                Plane { bounds, samples: &b },
                Plane { bounds, samples: &s },
                mask.as_deref().map(|samples| Plane { bounds, samples }),
                &mut result,
                cancelled,
            )?;
            for x in 0..w {
                // Preserve hidden straight color and avoid a round trip at zero weight.
                result[x] = if result[x] == b[x] { original[x] } else { encode(result[x], linear)? };
            }
            output.try_write_region(band, result.as_flattened()).map_err(|_| "Cannot stage the blended layer.")?;
            // Average the actual stored samples in premultiplied linear light.
            for (x, p) in read(&output)?.as_chunks::<4>().0.iter().enumerate() {
                let pixel = decode(*p, linear)?;
                let sum = &mut blocks[(y / step) * size[0] + x / step];
                for c in 0..4 {
                    sum[c] += f64::from(pixel[c]);
                }
            }
            spill::check_since(scratch)?;
        }
        if !covered {
            return Err("Select pixels inside the canvas or deselect.".into());
        }
        output.region_health(area)?;
        let mut samples = Vec::with_capacity(blocks.len() * 4);
        for (i, p) in blocks.into_iter().enumerate() {
            let x = i % size[0] * step;
            let y = i / size[0] * step;
            let count = ((w - x).min(step) * (h - y).min(step)) as f64;
            for v in &p[..3] {
                let straight = if p[3] > 0. { (*v / p[3]) as f32 } else { 0. };
                samples.push(linear_to_srgb(straight.clamp(0., 1.)));
            }
            samples.push((p[3] / count) as f32);
        }
        let rgba = super::super::native_optics::display_bytes(samples, self.display.as_deref(), &cancelled)?;
        Ok(Preview { output, size, rgba, ticket: self.ticket, stop: self.stop })
    }
}
