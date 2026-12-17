//! Native layer proposals. The adjustment reads only coverage. The filter sees
//! straight linear samples at fully selected coordinates and zeros everywhere else.
use super::{Filter, MatteJob, Recipe, Rect, Surface, spill};
use craft_plugin_review::field::{
    adjust::{Channel, Curves},
    filters::Input,
};
use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_doc::{
    Adjustment, Layer, LayerContent, LayerMask, PixelFormat,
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

type Preview = (Layer, [usize; 2], Vec<u8>);

pub(super) fn render(job: &MatteJob, stop: impl Fn() -> bool) -> Result<Preview, String> {
    check(&stop)?;
    let selection = job.selection.as_ref().ok_or("Missing selection.")?;
    let bounds = job.scope.target.bounds;
    let scratch = spill::read_error_generation();
    let (area, mask) = scan(selection, bounds, matches!(job.scope.recipe, Recipe::Filter(_)), &stop)?;
    selection.region_health(bounds)?;
    spill::check_since(scratch)?;
    let (layer, view) = match &job.scope.recipe {
        Recipe::Curves(c) => {
            let mut layer = Layer::new("Curves", LayerContent::Adjustment(adjustment(c)?));
            layer.mask = Some(LayerMask { surface: mask, ..LayerMask::hide_all() });
            (layer, bounds)
        }
        Recipe::Filter(f) => {
            let name = match f {
                Filter::ChromaKey { .. } => "Chroma Key",
                Filter::PixelSort { .. } => "Pixel Sort",
            };
            (Layer::new(name, LayerContent::Raster(filtered(job, *f, selection, area, &stop)?)), area)
        }
        _ => return Err("Expected a native layer tool.".into()),
    };
    let (size, rgba) = thumbnail(&layer, view, job.display.as_deref(), &stop)?;
    spill::check_since(scratch)?;
    check(&stop)?;
    Ok((layer, size, rgba))
}

// Average the actual stored U8 result with alpha weighting. Show alpha as
// a separate grayscale plane so the underlying source cannot obscure a key.
fn thumbnail(layer: &Layer, view: Rect, display: Option<&craft_cms::Transform>, stop: &impl Fn() -> bool) -> Result<([usize; 2], Vec<u8>), String> {
    let (w, h) = (view.width() as usize, view.height() as usize);
    let step = w.max(h).div_ceil(320);
    let (cols, rows) = (w.div_ceil(step), h.div_ceil(step));
    let mut blocks = vec![[0f32; 4]; cols * rows];
    let pixels = layer.surface();
    let plane = pixels.or_else(|| layer.mask.as_ref().map(|m| &m.surface)).ok_or("Missing staged plane.")?;
    plane.region_health(view)?;
    let channels = if pixels.is_some() { 4 } else { 1 };
    for y in 0..h {
        check(stop)?;
        let top = view.y0 + y as i32;
        let row = plane.try_read_region(Rect::new(view.x0, top, view.x1, top + 1)).map_err(|e| e.to_string())?;
        for (x, sample) in row.chunks_exact(channels).enumerate() {
            let block = &mut blocks[y / step * cols + x / step];
            if let &[r, g, b, a] = sample {
                for (sum, v) in block.iter_mut().zip([r, g, b, 1.]) {
                    *sum += v * a;
                }
            } else {
                block[3] += sample[0];
            }
        }
    }
    let mut alpha = Vec::with_capacity(blocks.len() * 4);
    for (i, b) in blocks.iter_mut().enumerate() {
        let total = b[3];
        if total > 0. {
            for c in &mut b[..3] {
                *c /= total;
            }
        }
        let count = (w - i % cols * step).min(step) * (h - i / cols * step).min(step);
        b[3] = total / count as f32;
        let v = (255. * b[3]).round() as u8;
        alpha.extend([v, v, v, 255]);
    }
    if pixels.is_none() {
        return Ok(([cols, rows], alpha));
    }
    let mut rgba = super::super::native_optics::display_bytes(blocks.into_flattened(), display, stop)?;
    rgba.extend(alpha);
    Ok(([cols, rows * 2], rgba))
}

#[cfg(test)]
mod tests;
