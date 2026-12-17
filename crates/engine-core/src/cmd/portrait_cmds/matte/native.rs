//! Native layer proposals. Only the host compositor sees the document. The filter sees
//! straight linear samples at fully selected coordinates and zeros everywhere else.
use super::{Filter, MatteJob, Recipe, Rect, Surface, spill};
use craft_plugin_review::field::{
    adjust::{Channel, Curves},
    filters::Input,
};
use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_doc::{
    Adjustment, Document, Layer, LayerContent, LayerId, LayerMask, PixelFormat,
    adjust::{CurvePoint, ToneSpace},
};

pub(super) fn settings(filter: Filter) -> String {
    match filter {
        Filter::ChromaKey { screen, tolerance, softness, refine, despill } => {
            format!("Linear sRGB screen {screen:?} · tolerance {tolerance} · softness {softness} · refinement {refine} · despill {despill}")
        }
        Filter::PixelSort { direction, luminance, max_run } => format!("Sort {direction:?} · linear luminance {luminance:?} · maximum run {max_run} px"),
    }
}

fn adjustment(c: &Curves) -> Result<Adjustment, String> {
    let row =
        |channel| -> Result<Vec<CurvePoint>, String> { Ok(c.normalized(channel)?.into_iter().map(|[input, output]| CurvePoint { input, output }).collect()) };
    Ok(Adjustment::Curves {
        master: row(Channel::Master)?,
        per_channel: [row(Channel::Red)?, row(Channel::Green)?, row(Channel::Blue)?],
        space: ToneSpace::Rgb,
        black: Vec::new(),
        pencil: false,
    })
}

fn check(stop: &impl Fn() -> bool) -> Result<(), String> {
    if stop() {
        return Err("Layer preview cancelled.".into());
    }
    Ok(())
}

fn scan(selection: &Surface, bounds: Rect, filter: bool, stop: &impl Fn() -> bool) -> Result<(Rect, Surface), String> {
    let mut area = Rect::EMPTY;
    let mut mask = Surface::new(PixelFormat::GRAY8);
    for y in bounds.y0..bounds.y1 {
        check(stop)?;
        let band = Rect::new(bounds.x0, y, bounds.x1, y + 1);
        let values = selection.try_read_region(band).map_err(|e| e.to_string())?;
        let included = |&v: &f32| if filter { v == 1. } else { v > 0. };
        if let (Some(first), Some(last)) = (values.iter().position(included), values.iter().rposition(included)) {
            let span = Rect::new(bounds.x0 + first as i32, y, bounds.x0 + last as i32 + 1, y + 1);
            area = area.union(&span);
            if !filter {
                mask.try_write_region(band, &values).map_err(|e| e.to_string())?;
            }
        }
    }
    if area.is_empty() {
        return Err(if filter { "Fully select at least one pixel." } else { "Select pixels inside the canvas." }.into());
    }
    Ok((area, mask))
}

fn filtered(job: &MatteJob, filter: Filter, selection: &Surface, area: Rect, stop: &impl Fn() -> bool) -> Result<Surface, String> {
    let pixels = job.pixels.as_ref().ok_or("Missing filter source.")?;
    let (width, height) = (area.width() as usize, area.height() as usize);
    let n = filter.cost(width, height)?.pixels;
    let mut source = Vec::new();
    let mut mask = Vec::new();
    let mut output = Vec::new();
    source.try_reserve_exact(n).map_err(|_| "Cannot allocate filter input.")?;
    mask.try_reserve_exact(n).map_err(|_| "Cannot allocate filter mask.")?;
    output.try_reserve_exact(n).map_err(|_| "Cannot allocate filter output.")?;
    for y in area.y0..area.y1 {
        check(stop)?;
        let row = selection.try_read_region(Rect::new(area.x0, y, area.x1, y + 1)).map_err(|e| e.to_string())?;
        for (x, v) in row.into_iter().enumerate() {
            if x % 256 == 0 {
                check(stop)?;
            }
            let p = if v == 1. {
                let [r, g, b, a] = pixels.rgba(area.x0 + x as i32, y);
                [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), a]
            } else {
                [0.; 4]
            };
            source.push(p);
            mask.push(if v == 1. { 255 } else { 0 });
            output.push([0.; 4]);
        }
    }
    pixels.region_health(area)?;
    filter.render(Input { width, height, source: &source, mask: &mask }, &mut output, stop)?;
    drop(source);
    let mut surface = Surface::new(PixelFormat::RGBA8);
    let mut row = Vec::with_capacity(width * 4);
    let mut visible = false;
    for (y, line) in output.chunks_exact(width).enumerate() {
        check(stop)?;
        row.clear();
        for (x, &[r, g, b, a]) in line.iter().enumerate() {
            if mask[y * width + x] == 255 && (a * 255.).round() > 0. {
                visible = true;
                let encode = |v: f32| linear_to_srgb(v.clamp(0., 1.));
                row.extend([encode(r), encode(g), encode(b), a]);
            } else {
                row.extend([0.; 4]);
            }
        }
        let top = area.y0 + y as i32;
        surface.try_write_region(Rect::new(area.x0, top, area.x1, top + 1), &row).map_err(|e| e.to_string())?;
    }
    if !visible {
        return Err("The filtered selection is completely transparent.".into());
    }
    Ok(surface)
}

pub(super) fn check_budget(doc: &Document, added: usize) -> Result<(), String> {
    super::check_canvas(doc.size)?;
    let count = doc.layer_count().saturating_add(added);
    let pixels = doc.size.width as usize * doc.size.height as usize;
    if count > 512 || count.saturating_mul(pixels) > 268_435_456 {
        return Err("Reduce the layer count or canvas size before previewing the composite.".into());
    }
    Ok(())
}

pub(super) fn curves(s: &crate::Session, rows: &[Curves], plan: Option<Box<super::develop::Plan>>) -> Result<Recipe, String> {
    let doc = &s.active().ok_or("Document closed.")?.doc;
    check_budget(doc, rows.len())?;
    Ok(Recipe::Curves(named_curves(doc, rows), plan))
}

pub(super) fn named_curves(doc: &Document, rows: &[Curves]) -> Vec<(String, Curves)> {
    let mut taken: std::collections::HashSet<String> = doc.walk().into_iter().map(|(_, _, l)| l.name.clone()).collect();
    let mut effects = Vec::with_capacity(rows.len());
    for row in rows {
        let name = crate::presets::unique_name_by("Curves", |name| taken.contains(name));
        taken.insert(name.clone());
        effects.push((name, row.clone()));
    }
    effects
}

// Both paths insert each next adjustment above the previous one.
pub(super) fn insert(doc: &mut Document, source: LayerId, layers: impl IntoIterator<Item = Layer>) -> LayerId {
    layers.into_iter().fold(source, |below, layer| doc.insert_above(Some(below), layer))
}

type Preview = (Vec<Layer>, [usize; 2], Vec<u8>, Option<String>);

pub(super) fn render(job: &MatteJob, stop: impl Fn() -> bool) -> Result<Preview, String> {
    check(&stop)?;
    let bounds = job.scope.target.bounds;
    let scratch = spill::read_error_generation();
    let mut proposal = None;
    let (layers, preview) = match &job.scope.recipe {
        Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) => {
            let source = job.scope.composite.as_ref().and_then(|c| c.0.upgrade()).ok_or("Document changed.")?;
            source.scratch_health()?;
            let (area, mut mask) = if let Recipe::Curves(_, Some(plan)) = &job.scope.recipe {
                (bounds, plan.coverage(&source, bounds, &stop)?)
            } else {
                let selection = job.selection.as_ref().ok_or("Missing selection.")?;
                let (area, mask) = scan(selection, bounds, false, &stop)?;
                selection.region_health(bounds)?;
                (area, mask)
            };
            spill::check_since(scratch)?;
            let mut layers = Vec::new();
            let matched;
            let rows = match &job.scope.recipe {
                Recipe::Finish(plan) => {
                    plan.stage(job, area, &mut mask, &mut layers, &stop)?;
                    plan.rows.as_slice()
                }
                Recipe::Curves(rows, _) => rows.as_slice(),
                Recipe::Match(transfer, Some(reference)) => {
                    let estimate = super::matching::estimate(&source, [*reference, job.scope.target.layer], area, &mask, transfer, &stop)?;
                    let c = estimate.curves;
                    let name = crate::presets::unique_name_by("Curves", |name| source.walk().into_iter().any(|(_, _, layer)| layer.name == name));
                    proposal = Some(format!(
                        "{name} · sample confidence {:.1}% · input → output (0–255)\nRed {:?}\nGreen {:?}\nBlue {:?}",
                        estimate.confidence * 100.,
                        c.red,
                        c.green,
                        c.blue
                    ));
                    matched = [(name, c)];
                    &matched[..]
                }
                _ => return Err("Missing Curves inputs.".into()),
            };
            let mut doc = (*source).clone();
            for (name, c) in rows {
                check(&stop)?;
                let mut layer = Layer::new(name.clone(), LayerContent::Adjustment(adjustment(c)?));
                layer.clipped = matches!(job.scope.recipe, Recipe::Match(..) | Recipe::Finish(_));
                // Surface clones share the immutable coverage tiles until edited.
                layer.mask = Some(LayerMask { surface: mask.clone(), ..LayerMask::hide_all() });
                layers.push(layer);
            }
            insert(&mut doc, job.scope.target.layer, layers.iter().cloned());
            let mut preview = Thumbnail::new(bounds);
            check(&stop)?;
            photocraft_compose::try_render_bands(&doc, bounds, 64, |band| {
                for (dy, row) in band.px.chunks_exact(bounds.width() as usize).enumerate() {
                    check(&stop)?;
                    let y = band.rect.y0 + dy as i32;
                    let coverage = mask.try_read_region(Rect::new(bounds.x0, y, bounds.x1, y + 1)).map_err(|e| e.to_string())?;
                    for (x, (&pixel, value)) in row.iter().zip(coverage).enumerate() {
                        preview.add(x, y, pixel, value);
                    }
                }
                Ok::<_, String>(())
            })
            .map_err(|error| match error {
                photocraft_compose::RenderBandsError::Sink(message) => message,
                photocraft_compose::RenderBandsError::Allocation(_) => "Cannot allocate the Curves preview.".to_string(),
            })?;
            doc.scratch_health()?;
            (layers, preview)
        }
        Recipe::Filter(f) => {
            let name = match f {
                Filter::ChromaKey { .. } => "Chroma Key",
                Filter::PixelSort { .. } => "Pixel Sort",
            };
            let selection = job.selection.as_ref().ok_or("Missing selection.")?;
            let (area, _) = scan(selection, bounds, true, &stop)?;
            selection.region_health(bounds)?;
            spill::check_since(scratch)?;
            let pixels = filtered(job, *f, selection, area, &stop)?;
            pixels.region_health(area)?;
            let mut preview = Thumbnail::new(area);
            for y in area.y0..area.y1 {
                check(&stop)?;
                let row = pixels.try_read_region(Rect::new(area.x0, y, area.x1, y + 1)).map_err(|e| e.to_string())?;
                for (x, p) in row.chunks_exact(4).enumerate() {
                    preview.add(x, y, [p[0], p[1], p[2], p[3]], p[3]);
                }
            }
            (vec![Layer::new(name, LayerContent::Raster(pixels))], preview)
        }
        _ => return Err("Expected a native layer tool.".into()),
    };
    let (size, rgba) = preview.finish(job.display.as_deref(), &stop)?;
    spill::check_since(scratch)?;
    check(&stop)?;
    Ok((layers, size, rgba, proposal))
}

pub(super) fn pattern_composite(
    doc: &Document,
    bounds: Rect,
    profile: super::Profile,
    display: Option<&craft_cms::Transform>,
    stop: &impl Fn() -> bool,
) -> Result<([usize; 2], Vec<u8>), String> {
    check(stop)?;
    let scratch = spill::read_error_generation();
    doc.scratch_health()?;
    let mut preview = Thumbnail::new(bounds);
    photocraft_compose::try_render_bands(doc, bounds, 64, |band| {
        for (dy, row) in band.px.chunks_exact(bounds.width() as usize).enumerate() {
            check(stop)?;
            for (x, &pixel) in row.iter().enumerate() {
                preview.add(x, band.rect.y0 + dy as i32, pixel, 0.);
            }
        }
        Ok::<_, String>(())
    })
    .map_err(|error| match error {
        photocraft_compose::RenderBandsError::Sink(message) => message,
        photocraft_compose::RenderBandsError::Allocation(_) => "Cannot allocate the pattern preview.".to_string(),
    })?;
    doc.scratch_health()?;
    spill::check_since(scratch)?;
    preview.image(display, stop, Some(profile))
}

// Alpha-weight straight color and average the independent mask (filter alpha
// for raster results) over exactly the same full-resolution samples.
struct Thumbnail {
    view: Rect,
    step: usize,
    cols: usize,
    blocks: Vec<[f32; 4]>,
    coverage: Vec<f32>,
}

impl Thumbnail {
    fn new(view: Rect) -> Self {
        let (w, h) = (view.width() as usize, view.height() as usize);
        let step = w.max(h).div_ceil(320);
        let cols = w.div_ceil(step);
        let n = cols * h.div_ceil(step);
        Self { view, step, cols, blocks: vec![[0.; 4]; n], coverage: vec![0.; n] }
    }

    fn add(&mut self, x: usize, y: i32, [r, g, b, a]: [f32; 4], value: f32) {
        let i = (y - self.view.y0) as usize / self.step * self.cols + x / self.step;
        for (sum, v) in self.blocks[i].iter_mut().zip([r, g, b, 1.]) {
            *sum += v * a;
        }
        self.coverage[i] += value;
    }

    fn finish(self, display: Option<&craft_cms::Transform>, stop: &impl Fn() -> bool) -> Result<([usize; 2], Vec<u8>), String> {
        self.image(display, stop, None)
    }

    fn image(
        self,
        display: Option<&craft_cms::Transform>,
        stop: &impl Fn() -> bool,
        composite: Option<super::Profile>,
    ) -> Result<([usize; 2], Vec<u8>), String> {
        let Self { view, step, cols, mut blocks, coverage } = self;
        let (w, h) = (view.width() as usize, view.height() as usize);
        let mut plane = Vec::with_capacity(blocks.len() * 4);
        for (i, b) in blocks.iter_mut().enumerate() {
            let total = b[3];
            if total > 0. {
                for c in &mut b[..3] {
                    *c /= total;
                }
            }
            let count = (w - i % cols * step).min(step) * (h - i / cols * step).min(step);
            b[3] = total / count as f32;
            if composite.is_none() {
                let v = (255. * coverage[i] / count as f32).round() as u8;
                plane.extend([v, v, v, 255]);
            }
        }
        let mut samples = blocks.into_flattened();
        if composite == Some(super::Profile::LinearSrgb) {
            super::pattern::encode(&mut samples);
        }
        let mut rgba = super::super::native_optics::display_bytes(samples, display, stop)?;
        if composite.is_some() {
            return Ok(([cols, h.div_ceil(step)], rgba));
        }
        rgba.extend(plane);
        Ok(([cols, h.div_ceil(step) * 2], rgba))
    }
}

#[cfg(test)]
mod tests;
