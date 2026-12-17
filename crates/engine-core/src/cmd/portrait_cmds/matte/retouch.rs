use super::super::native_optics::display_bytes;
use super::{BrushSpec, MatteJob, PackFile, PixelFormat, Rect, Retouch, Session, StrokeGuide, StrokeStyle, Surface, spill};
use crate::color_cmds::ColorExt;
use craft_plugin_review::field::retouch::Input;
use std::sync::Arc;

pub(super) const RADIUS: f32 = 16.;

pub(super) fn display(s: &Session) -> Result<Option<Arc<craft_cms::Transform>>, String> {
    let doc = &s.active().ok_or("Document closed.")?.doc;
    let canvas = s.color().canvas_display(doc).map_err(|e| e.to_string())?;
    if canvas.encode_srgb {
        return Err("Choose an encoded sRGB or Display P3 document.".into());
    }
    Ok(canvas.transform.clone())
}

pub(super) fn guide(s: &Session, area: Rect) -> Result<StrokeGuide, String> {
    let transform = display(s)?;
    let selection = s.active().and_then(|d| d.doc.selection.as_ref()).ok_or("Missing selection.")?;
    let source = crate::active_layer_of(s)?.surface().ok_or("Missing pixels.")?;
    let (w, h) = (area.width() as usize, area.height() as usize);
    let step = w.max(h).div_ceil(320);
    let size = [w.div_ceil(step), h.div_ceil(step)];
    let mut samples = Vec::with_capacity(size[0] * size[1] * 4);
    let scratch = spill::read_error_generation();
    for y in 0..size[1] {
        for x in 0..size[0] {
            let at = |i: usize, n: usize, len: usize| ((2 * i + 1) * len / (2 * n)) as i32;
            let x = area.x0 + at(x, size[0], w);
            let y = area.y0 + at(y, size[1], h);
            let a = selection.sample_channel(x, y, 0);
            let mut p = if a > 0. { source.rgba(x, y) } else { [0.; 4] };
            p[3] *= a;
            samples.extend(p);
        }
    }
    spill::check_since(scratch)?;
    source.region_health(area)?;
    selection.region_health(area)?;
    Ok(StrokeGuide {
        size,
        rgba: display_bytes(samples, transform.as_deref(), &|| false)?,
        origin: [area.x0 as f32, area.y0 as f32],
        extent: [w as f32, h as f32],
        pressure: false,
        tilt: false,
    })
}

pub(super) struct Staged {
    pub comparison: super::PaintComparison,
    pub pixels: Surface,
    pub mask: Surface,
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// Read only nonzero selection runs. Clear gaps even when reusing a row buffer.
pub(super) fn read_selected(pixels: &Surface, band: Rect, weights: &[u8], out: &mut [[u8; 4]]) {
    let mut x = 0;
    for run in weights.chunk_by(|a, b| (*a == 0) == (*b == 0)) {
        let dst = &mut out[x..x + run.len()];
        if run[0] == 0 {
            dst.fill([0; 4]);
        } else {
            let left = band.x0 + x as i32;
            pixels.read_rgba8_into(Rect::new(left, band.y0, left + run.len() as i32, band.y1), dst);
        }
        x += run.len();
    }
}

pub(super) fn render(job: &MatteJob, settings: &Retouch, area: Rect, cancelled: impl Fn() -> bool) -> Result<Staged, String> {
    let (width, height) = (area.width() as usize, area.height() as usize);
    let n = settings.cost(width, height)?.pixels;
    let brush_error = |e| format!("Cannot paint the correction mask: {e:?}");
    let mut brush = BrushSpec::round("Round", RADIUS);
    job.configure_brush(&mut brush)?;
    let file = PackFile::new("Retouch", vec![brush]).map_err(brush_error)?;
    let pack = file.bind(&["mask.paint"]).map_err(brush_error)?;
    let paint = StrokeStyle::default()
        .coverage_until(pack.brush("Round").map_err(brush_error)?, width, height, &job.strokes, [area.x0 as f32, area.y0 as f32], &cancelled)
        .map_err(brush_error)?;
    let pixels = job.pixels.as_ref().ok_or("Missing retouch pixels.")?;
    let selected = job.selection.as_ref().ok_or("Missing selection.")?;
    let mut selection = Vec::new();
    let mut source = Vec::new();
    selection.try_reserve_exact(n).map_err(|_| "Cannot allocate selection.")?;
    source.try_reserve_exact(n).map_err(|_| "Cannot allocate retouch input.")?;
    source.resize(n, [0; 4]);
    let row = |y: usize| Rect::new(area.x0, area.y0 + y as i32, area.x1, area.y0 + y as i32 + 1);
    let scratch = spill::read_error_generation();
    for y in 0..height {
        if cancelled() {
            return Err("Retouch cancelled.".into());
        }
        let band = row(y);
        selection.extend(selected.try_read_region(band).map_err(|e| e.to_string())?.into_iter().map(|v| (v * 255.).round() as u8));
        read_selected(pixels, band, &selection[y * width..], &mut source[y * width..(y + 1) * width]);
    }
    spill::check_since(scratch)?;
    pixels.region_health(area)?;
    let input = Input { width, height, source: &source, selection: &selection, mask: paint.data() };
    let mut pixels = Surface::new(PixelFormat::RGBA8);
    let mut mask = Surface::new(PixelFormat::GRAY8);
    let mut colors = Vec::with_capacity(width * 4);
    let mut values = Vec::with_capacity(width);
    let step = width.max(height).div_ceil(384);
    let size = [width.div_ceil(step), height.div_ceil(step)];
    let mut thumbnail = vec![[0_f32; 4]; size[0] * size[1]];
    let mut before = thumbnail.clone();
    let mut weights = vec![0_f32; thumbnail.len()];
    let mut painted = false;
    settings.render(input, &cancelled, |y, corrected, coverage| {
        colors.clear();
        values.clear();
        for (x, (&p, &amount)) in corrected.iter().zip(coverage).enumerate() {
            let i = y * width + x;
            let ceiling = if p[3] == 0 { 0 } else { selection[i] };
            let normalized = if ceiling == 0 { 0. } else { (255. * f32::from(amount) / f32::from(ceiling)).round() / 255. };
            painted |= amount != 0;
            let scale = |v: u8| f32::from(v) / 255.;
            colors.extend([scale(p[0]), scale(p[1]), scale(p[2]), scale(ceiling)]);
            values.push(normalized);
            let mix = scale(ceiling) * normalized;
            let alpha = scale(p[3]);
            let index = y / step * size[0] + x / step;
            weights[index] += mix;
            let block = &mut thumbnail[index];
            before[index][3] += alpha;
            for c in 0..3 {
                before[index][c] += alpha * scale(source[i][c]);
                block[c] += alpha * (scale(source[i][c]) * (1. - mix) + scale(p[c]) * mix);
            }
            block[3] += alpha;
        }
        pixels.try_write_region(row(y), &colors).map_err(|_| "Cannot stage retouch pixels.")?;
        mask.try_write_region(row(y), &values).map_err(|_| "Cannot stage the editable mask.")?;
        Ok(())
    })?;
    if !painted {
        return Err("Paint over visible selected pixels first.".into());
    }
    spill::check_since(scratch)?;
    pixels.region_health(area)?;
    mask.region_health(area)?;
    let mut coverage = Vec::with_capacity(weights.len() * 4);
    for (i, block) in thumbnail.iter_mut().enumerate() {
        let count = (width - i % size[0] * step).min(step) * (height - i / size[0] * step).min(step);
        let byte = (weights[i] * 255. / count as f32).round() as u8;
        coverage.extend_from_slice(&[byte, byte, byte, 255]);
        let a = block[3];
        if a > 0. {
            for v in &mut block[..3] {
                *v /= a;
            }
            for v in &mut before[i][..3] {
                *v /= a;
            }
            before[i][3] /= count as f32;
            block[3] /= count as f32;
        }
    }
    let rgba = display_bytes(thumbnail.into_flattened(), job.display.as_deref(), &cancelled)?;
    let before = display_bytes(before.into_flattened(), job.display.as_deref(), &cancelled)?;
    Ok(Staged { pixels, mask, size, rgba, comparison: super::PaintComparison { before, coverage: Some(coverage) } })
}

#[cfg(test)]
mod tests {
    use super::super::PenSample;
    use super::*;
    use craft_cms::Builtin;
    use craft_plugin_review::tool::{Command, Tool};
    use photocraft_doc::LayerContent;
    use serde_json::json;
    use std::sync::atomic::AtomicBool;

    fn package() -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.retouch".into(),
            title: "Tone and texture".into(),
            version: [1, 0, 0],
            command: Command::Retouch(Retouch { texture_gain: 0., tone_smoothing: 0., ..Default::default() }),
        }
        .pack()
        .unwrap()
    }

    fn image() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":6,"height":1,"mode":"rgb","depth":8})).unwrap();
        s.edit("Selection", |doc, active| {
            let id = active.unwrap();
            crate::extra_cmds::background_to_layer_for_mask(doc, id);
            doc.icc_profile = Some(Builtin::Srgb.profile().to_bytes());
            let mut source = Surface::new(PixelFormat::RGBA8);
            source.write_pixel(1, 0, &[1., 0., 0., 0.5]);
            source.write_pixel(2, 0, &[0., 1., 0., 1.]);
            source.write_pixel(3, 0, &[0., 0., 1., 1.]);
            doc.layer_mut(id).unwrap().content = LayerContent::Raster(source);
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.write_region(doc.bounds(), &[0., 0.5, 0., 1., 1., 0.]);
            doc.selection = Some(selection);
            Ok(())
        })
        .unwrap();
        s
    }

    fn paint() -> Vec<Vec<PenSample>> {
        vec![vec![PenSample { x: 1.5, y: 0.5, pressure: None, tilt: None }]]
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clipped_retouch_survives_reopen_and_mask_repainting_preserves_source_alpha() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("tone.craftplugin");
        std::fs::write(&path, package()).unwrap();
        let catalog = crate::portrait_cmds::library::Catalog::scan(folder.path(), || false).unwrap();
        let mut s = image();
        let original = crate::active_layer_of(&s).unwrap().clone();
        let before = s.active().unwrap().history.past_len();
        assert!(s.import_package_file(&path).unwrap().is_none());
        assert!(s.review_art().unwrap().is_none());
        let mut first = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let job = first.start_strokes(&s, &paint()).unwrap();
        assert!(s.import_package_entry(&catalog.entries[0]).unwrap().is_none());
        assert!(job.render(&AtomicBool::new(false)).is_err());
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let guide = tool.stroke_guide(&s).unwrap().unwrap();
        assert_eq!(guide.origin, [1., 0.]);
        assert_eq!(&guide.rgba[4..8], &[0; 4]);
        let result = tool.start_strokes(&s, &paint()).unwrap().render(&AtomicBool::new(false)).unwrap();
        let (_, preview) = tool.accept(&s, result).unwrap();
        assert_eq!(s.active().unwrap().history.past_len(), before);
        tool.apply(&mut s).unwrap();
        let output = crate::active_layer_of(&s).unwrap().id;
        let d = s.active().unwrap();
        assert_eq!(d.history.past_len(), before + 1);
        assert_eq!(d.doc.layer(original.id).unwrap().surface(), original.surface());
        let composite = photocraft_compose::flatten(&d.doc);
        assert!(composite.px[1][2] > 0. && composite.px[1][2] < 0.51);
        assert_eq!(composite.px[1][1], 0.);
        assert_eq!(composite.px[1][3], original.surface().unwrap().rgba(1, 0)[3]);
        assert_eq!(composite.px[2], [0., 1., 0., 1.]);
        assert_eq!(composite.px[4][3], 0.);
        assert_eq!(&preview[..4], &composite.to_rgba8().pixels[4..8]);
        let bytes = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
        let mut reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
        assert!(reopened.layer(output).unwrap().clipped);
        assert_eq!(photocraft_compose::flatten(&reopened).px, composite.px);
        let mask = reopened.layer_mut(output).unwrap().mask.as_mut().unwrap();
        mask.surface.write_pixel(1, 0, &[0.]);
        assert_eq!(photocraft_compose::flatten(&reopened).px[1], original.surface().unwrap().rgba(1, 0));
        reopened.layer_mut(output).unwrap().mask.as_mut().unwrap().surface.fill_rect(Rect::new(0, 0, 6, 1), &[1.]);
        assert_eq!(photocraft_compose::flatten(&reopened).px, composite.px);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.layer(output).is_none());
        assert_eq!(s.active().unwrap().history.past_len(), before);
    }

    #[test]
    fn p3_guide_uses_canvas_colors_and_selection_changes_revoke_the_job() {
        let mut s = image();
        s.edit("P3", |doc, active| {
            doc.icc_profile = Some(Builtin::DisplayP3.profile().to_bytes());
            doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap().write_pixel(3, 0, &[0.75, 0.35, 0.45, 1.]);
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&package()).unwrap();
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let guide = tool.stroke_guide(&s).unwrap().unwrap();
        let doc = &s.active().unwrap().doc;
        let canvas = s.color().canvas_display(doc).unwrap().to_rgba8(&photocraft_compose::flatten(doc));
        assert_eq!(&guide.rgba[8..12], &canvas.pixels[12..16]);
        let result = tool.start_strokes(&s, &paint()).unwrap().render(&AtomicBool::new(false)).unwrap();
        s.edit("Change coverage", |doc, _| {
            doc.selection.as_mut().unwrap().write_pixel(1, 0, &[1.]);
            Ok(())
        })
        .unwrap();
        assert!(tool.accept(&s, result).is_err());
        assert!(tool.apply(&mut s).is_err());
    }

    #[test]
    fn edits_retire_completed_and_accepted_jobs_and_preserve_selection_gaps() {
        let mut s = image();
        s.import_plugin_for_review(&package()).unwrap();
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let defaults = tool.paint_controls().unwrap();
        let render = |tool: &mut super::super::EnabledMatte| tool.start_strokes(&s, &paint()).unwrap().render(&AtomicBool::new(false)).unwrap();
        let old = render(&mut tool);
        let mut edit = defaults.clone();
        edit.flow = 0.5;
        edit.retouch.as_mut().unwrap().texture_gain = 1.;
        tool.set_paint_controls(edit).unwrap();
        assert!(tool.accept(&s, old).is_err());
        let current = render(&mut tool);
        let (_, after) = tool.accept(&s, current).unwrap();
        let views = tool.take_comparison().unwrap();
        assert_eq!(views.before, after);
        assert_eq!(&after[4..8], &[0; 4]);
        let mask = views.coverage.unwrap();
        assert!(mask[0] > 0 && mask[0] < mask[8]);
        assert_eq!(mask[4], 0);
        tool.set_paint_controls(defaults).unwrap();
        let restored = render(&mut tool);
        assert_ne!(tool.accept(&s, restored).unwrap().1, after);
        let mut invalid = tool.paint_controls().unwrap();
        invalid.retouch.as_mut().unwrap().tone_radius = 1;
        assert!(tool.set_paint_controls(invalid).is_err());
        assert!(tool.apply(&mut s).is_err());
    }

    #[test]
    fn requires_paint_and_rejects_interrupted_superseded_or_stale_proposals() {
        let mut s = image();
        s.import_plugin_for_review(&package()).unwrap();
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        assert!(tool.start(&s).is_err());
        let mut outside = paint();
        outside[0][0].x = 50.;
        assert!(tool.start_strokes(&s, &outside).unwrap().render(&AtomicBool::new(false)).is_err());
        assert!(tool.start_strokes(&s, &paint()).unwrap().render(&AtomicBool::new(true)).is_err());
        let old = tool.start_strokes(&s, &paint()).unwrap().render(&AtomicBool::new(false)).unwrap();
        let job = tool.start_strokes(&s, &paint()).unwrap();
        assert!(tool.accept(&s, old).is_err());
        tool.accept(&s, job.render(&AtomicBool::new(false)).unwrap()).unwrap();
        s.edit("Reassign profile", |doc, _| {
            doc.icc_profile = Some(Builtin::DisplayP3.profile().to_bytes());
            Ok(())
        })
        .unwrap();
        let before = s.active().unwrap().history.past_len();
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), before);
        s.edit("Clear selection", |doc, _| {
            doc.selection = None;
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&package()).unwrap();
        assert!(s.review_matte().is_err());
    }
}
