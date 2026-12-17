//! One selected-pixel pass and one native proposal. The source mask is never a destination.
use super::{Curves, Matte, MatteJob, PixelFormat, Rect, Retouch, Session, Span, Surface, native, spill};
use craft_plugin_review::{field::retouch::Input, finish::Finish};
use photocraft_doc::{Layer, LayerContent, LayerMask};

#[derive(Clone, PartialEq)]
pub(super) struct Plan {
    pub matte: Matte,
    correction: Option<(String, Retouch)>,
    pub rows: Vec<(String, Curves)>,
}

impl Plan {
    pub fn new(s: &Session, finish: &Finish) -> Result<Self, String> {
        finish.validate()?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        native::check_budget(doc, finish.adjustments.len() + usize::from(finish.retouch.is_some()))?;
        let correction = finish.retouch.as_ref().map(|r| {
            let name = crate::presets::unique_name_by("Tone and texture", |name| doc.walk().into_iter().any(|(_, _, layer)| layer.name == name));
            (name, r.clone())
        });
        Ok(Self { matte: finish.matte, correction, rows: native::named_curves(doc, &finish.adjustments) })
    }

    pub fn describe(&self, settings: &mut String) {
        settings.push_str("\nApply from bottom to top");
        if let Some((name, r)) = &self.correction {
            settings.push_str(&format!(
                "\n{name} · detail {} px · tone {} px · smoothing {} · texture gain {}",
                r.detail_radius, r.tone_radius, r.tone_smoothing, r.texture_gain
            ));
        }
        for (name, c) in &self.rows {
            settings.push_str(&format!("\n{name} · input → output (0–255) · RGB {:?} · red {:?} · green {:?} · blue {:?}", c.master, c.red, c.green, c.blue));
        }
    }

    pub fn stage(&self, job: &MatteJob, area: Rect, mask: &mut Surface, layers: &mut Vec<Layer>, stop: &impl Fn() -> bool) -> Result<(), String> {
        let pixels = job.pixels.as_ref().ok_or("Missing source pixels.")?;
        let (width, height) = (area.width() as usize, area.height() as usize);
        let mut source = Vec::new();
        let mut selection = Vec::new();
        if let Some((_, r)) = &self.correction {
            let n = r.cost(width, height)?.pixels;
            source.try_reserve_exact(n).map_err(|_| "Cannot allocate retouch input.")?;
            selection.try_reserve_exact(n).map_err(|_| "Cannot allocate selection.")?;
        }
        let mut samples = vec![[0; 4]; width];
        let mut weights8 = vec![0; width];
        let mut visible = false;
        let row = |y: usize| Rect::new(area.x0, area.y0 + y as i32, area.x1, area.y0 + y as i32 + 1);
        let mut rgba = vec![[0.; 4]; width];
        let zeros = vec![0.; width];
        let mut output = vec![0.; width];
        let scratch = spill::read_error_generation();
        for y in 0..height {
            if stop() {
                return Err("Preview cancelled.".into());
            }
            let band = row(y);
            let weights = mask.try_read_region(band).map_err(|e| e.to_string())?;
            for (v, &weight) in weights8.iter_mut().zip(&weights) {
                *v = (weight * 255.).round() as u8;
            }
            super::retouch::read_selected(pixels, band, &weights8, &mut samples);
            for (p, sample) in rgba.iter_mut().zip(&samples) {
                *p = sample.map(|v| f32::from(v) / 255.);
            }
            if self.correction.is_some() {
                source.extend_from_slice(&samples);
                selection.extend_from_slice(&weights8);
            }
            // Replace against black so a soft selection scales coverage exactly once.
            self.matte.process(Span { profile: job.scope.profile, rgba: &rgba, mask: Some(&zeros), selection: Some(&weights) }, &mut output, stop)?;
            visible |= output.iter().zip(&rgba).any(|(&v, p)| (v * 255.).round() > 0. && p[3] > 0.);
            mask.try_write_region(band, &output).map_err(|_| "Cannot stage the editable mask.")?;
        }
        spill::check_since(scratch)?;
        pixels.region_health(area)?;
        mask.region_health(area)?;
        if !visible {
            return Err("The mask covers no visible selected pixels.".into());
        }

        if let Some((name, r)) = &self.correction {
            let mut correction = Surface::new(PixelFormat::RGBA8);
            let mut colors = Vec::with_capacity(width * 4);
            let paint = vec![255; selection.len()];
            let input = Input { width, height, source: &source, selection: &selection, mask: &paint };
            r.render(input, stop, |y, corrected, coverage| {
                colors.clear();
                for (&p, &amount) in corrected.iter().zip(coverage) {
                    // Clipping preserves source alpha. Soft selection is already in the mask.
                    if amount == 0 || p[3] == 0 {
                        colors.extend([0.; 4]);
                    } else {
                        colors.extend([f32::from(p[0]) / 255., f32::from(p[1]) / 255., f32::from(p[2]) / 255., 1.]);
                    }
                }
                correction.try_write_region(row(y), &colors).map_err(|_| "Cannot stage retouch pixels.")?;
                Ok(())
            })?;
            correction.region_health(area)?;
            let mut layer = Layer::new(name.clone(), LayerContent::Raster(correction));
            layer.clipped = true;
            layer.mask = Some(LayerMask { surface: mask.clone(), ..LayerMask::hide_all() });
            layers.push(layer);
        }
        Ok(())
    }
}
