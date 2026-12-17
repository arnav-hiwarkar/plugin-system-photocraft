use super::super::native_optics::display_bytes;
use super::{Pattern, PixelFormat, Profile, Rect, Scope, Session, Surface, Target, spill};
use crate::color_cmds::ColorExt;
use craft_cms::{Builtin, Intent, Transform};
use craft_plugin_review::field::pattern::Texel;
use photocraft_color::convert::linear_to_srgb;
use photocraft_doc::{AlphaChannel, Layer, LayerContent};
mod saved;
pub use saved::PatternRecovery;
pub(super) use saved::{Replacement, Saved, describe};
use serde_json::json;

pub(super) fn validate_period(bounds: Rect, [x, y]: [u32; 2]) -> Result<(), String> {
    if !(1..=bounds.width()).contains(&x) || !(1..=bounds.height()).contains(&y) {
        return Err("Choose a tile between one pixel and the canvas size.".into());
    }
    Ok(())
}

pub(super) fn check(s: &Session, target: &Target, period: [u32; 2]) -> Result<(), String> {
    validate_period(target.bounds, period)?;
    let doc = &s.active().ok_or("Document closed.")?.doc;
    let index = doc.layers.iter().position(|l| l.id == target.layer).ok_or("Choose a top-level layer.")?;
    if doc.layers[index].clipped || doc.layers.get(index + 1).is_some_and(|l| l.clipped) {
        return Err("Choose a layer outside a clipping stack.".into());
    }
    if crate::proof_sim::hdr_active(s.color(), doc) {
        return Err("Reset the 32-bit preview exposure, gamma and highlight compression first.".into());
    }
    if s.color().proof_ref(doc.id).is_some_and(|p| p.enabled || p.gamut_warning) {
        return Err("Turn off proof colors and gamut warnings before generating a pattern.".into());
    }
    Ok(())
}

pub(super) struct Material {
    outputs: [u8; 32],
    color: Surface,
    data: [Surface; 4],
}

impl Material {
    pub(super) fn replace(&self, doc: &mut photocraft_doc::Document, target: photocraft_doc::LayerId, first: usize) -> Result<(), String> {
        if doc.channels.get(first..).is_none_or(|tail| tail.len() < 4) {
            return Err("Missing pattern channels.".into());
        }
        doc.layer_mut(target).ok_or("Missing pattern layer.")?.content = LayerContent::Raster(self.color.clone());
        for (channel, plane) in doc.channels.iter_mut().skip(first).zip(&self.data) {
            channel.surface = plane.clone();
        }
        Ok(())
    }

    pub(super) fn check(&self, bounds: Rect) -> Result<(), String> {
        self.color.region_health(bounds)?;
        self.data.iter().try_for_each(|plane| plane.region_health(bounds))
    }

    pub(super) fn apply(self, s: &mut Session, scope: &Scope) -> crate::Result<serde_json::Value> {
        use super::super::refuse;
        let status = s.plugin_review_status().ok_or_else(|| refuse("Package removed."))?;
        let target = scope.target.layer;
        if let super::Recipe::Pattern(_, _, Some(replacement)) = &scope.recipe {
            replacement.check_update().map_err(refuse)?;
        }
        s.edit("Seamless pattern", move |doc, active| {
            let (id, first) = if let super::Recipe::Pattern(_, _, Some(saved)) = &scope.recipe {
                let first = saved.original.first;
                let packet = Saved::packet(scope, status, target, first, self.outputs).map_err(refuse)?;
                self.replace(doc, target, first).map_err(refuse)?;
                doc.layer_mut(target).ok_or(crate::EngineError::NoLayer(target))?.xmp = Some(packet);
                (target, first)
            } else {
                let mut layer = Layer::new("Seamless pattern", LayerContent::Raster(self.color));
                let first = doc.channels.len();
                layer.xmp = Some(Saved::packet(scope, status, layer.id, first, self.outputs).map_err(refuse)?);
                let id = doc.insert_above(Some(target), layer);
                for (plane, label) in self.data.into_iter().zip(saved::LABELS) {
                    doc.channels.push(AlphaChannel::new(saved::name(id, label), plane));
                }
                (id, first)
            };
            *active = Some(id);
            Ok(json!({"layer":id.0,"height":first,"normal":[first+1,first+2,first+3]}))
        })
    }
}

pub(super) fn render(
    p: &Pattern,
    period: [u32; 2],
    scope: &Scope,
    display: Option<&Transform>,
    cancelled: impl Fn() -> bool,
) -> Result<(Material, [usize; 2], Vec<u8>), String> {
    let bounds = scope.target.bounds;
    let (w, h) = (bounds.width() as usize, bounds.height() as usize);
    let depth = scope.target.format.sample;
    let mut material = Material {
        outputs: [0; 32],
        color: Surface::new(PixelFormat::RGBA8.with_sample(depth)),
        data: std::array::from_fn(|_| Surface::new(PixelFormat::GRAY8.with_sample(depth))),
    };
    let to_p3 = (scope.profile == Profile::DisplayP3)
        .then(|| Transform::new(Builtin::LinearSrgb.profile(), Builtin::DisplayP3.profile(), Intent::RelativeColorimetric, false))
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut row = vec![Texel::default(); w];
    let mut colors = Vec::with_capacity(w * 4);
    let mut values = Vec::with_capacity(w);
    let step = w.max(h).div_ceil(256);
    let (tw, th) = (w.div_ceil(step), h.div_ceil(step));
    let mut blocks = vec![[0_f64; 8]; tw * th];
    let mut samples = Vec::with_capacity(tw * th * 4);
    let mut preview = vec![255; tw * th * 16];
    let scratch = spill::read_error_generation();
    for y in 0..h {
        p.render_row(period, [0, y as i32], &mut row, &cancelled)?;
        let band = Rect::new(0, y as i32, w as i32, y as i32 + 1);
        colors.clear();
        colors.extend(row.iter().flat_map(|t| t.linear_srgba));
        if let Some(t) = &to_p3 {
            t.apply(&mut colors, 4).map_err(|e| e.to_string())?;
        } else if scope.profile == Profile::Srgb {
            encode(&mut colors);
        }
        material.color.try_write_region(band, &colors).map_err(|_| "Cannot stage pattern color.")?;
        for (i, plane) in material.data.iter_mut().enumerate() {
            values.clear();
            values.extend(row.iter().map(|t| if i == 0 { t.height } else { 0.5 + 0.5 * t.normal[i - 1] }));
            plane.try_write_region(band, &values).map_err(|_| "Cannot stage pattern data.")?;
        }
        let blocks = &mut blocks[(y / step) * tw..][..tw];
        material.color.read_region_into(band, &mut colors);
        for (x, pixel) in colors.chunks_exact(4).enumerate() {
            let block = &mut blocks[x / step];
            let alpha = f64::from(pixel[3]);
            for c in 0..3 {
                block[c] += f64::from(pixel[c]) * alpha;
            }
            block[3] += alpha;
        }
        for (i, plane) in material.data.iter().enumerate() {
            plane.read_region_into(band, &mut values);
            for (x, v) in values.iter().enumerate() {
                blocks[x / step][4 + i] += f64::from(*v);
            }
        }
        spill::check_since(scratch)?;
    }
    for (i, block) in blocks.iter().enumerate() {
        let (x, y) = (i % tw, i / tw);
        let count = ((w - x * step).min(step) * (h - y * step).min(step)) as f64;
        let alpha = block[3];
        samples.extend(block[..3].iter().map(|v| if alpha > 0. { (v / alpha) as f32 } else { 0. }));
        samples.push((alpha / count) as f32);
        let byte = |v: f64| ((v / count) as f32 * 255.).round() as u8;
        let at = (y * 2 * tw + x) * 4;
        let coverage = at + tw * 4;
        let height = at + tw * th * 8;
        let normal = height + tw * 4;
        preview[coverage..coverage + 3].fill(byte(alpha));
        preview[height..height + 3].fill(byte(block[4]));
        preview[normal..normal + 3].copy_from_slice(&[byte(block[5]), byte(block[6]), byte(block[7])]);
    }
    if scope.profile == Profile::LinearSrgb {
        encode(&mut samples);
    }
    let color = display_bytes(samples, display, &cancelled)?;
    for (dest, src) in preview.chunks_exact_mut(tw * 8).zip(color.chunks_exact(tw * 4)) {
        dest[..src.len()].copy_from_slice(src);
    }
    material.outputs = saved::fingerprint(scope, &material.color, material.data.iter(), &cancelled)?;
    Ok((material, [tw * 2, th * 2], preview))
}

pub(super) fn encode(colors: &mut [f32]) {
    for pixel in colors.chunks_exact_mut(4) {
        for v in &mut pixel[..3] {
            *v = linear_to_srgb(*v);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    mod recovery;
    use super::*;
    use craft_plugin_review::tool::{Command, Tool};
    use std::sync::atomic::AtomicBool;

    fn mint() -> Pattern {
        Pattern {
            seed: 7319,
            cells: [7, 5],
            detail: 0.72,
            threshold: 0.49,
            feather: 0.09,
            relief: 0.075,
            low_linear_srgba: [0.012, 0.058, 0.092, 0.0],
            high_linear_srgba: [0.23, 0.88, 0.65, 1.0],
        }
    }

    fn package() -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.mint-islands".into(),
            version: [1, 0, 0],
            title: "Mint Islands".into(),
            command: Command::Pattern(mint()),
        }
        .pack()
        .unwrap()
    }

    fn image(depth: u32, profile: Builtin) -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":34,"height":22,"mode":"rgb","depth":depth})).unwrap();
        s.edit("Set profile", |doc, _| {
            doc.icc_profile = Some(profile.profile().to_bytes());
            Ok(())
        })
        .unwrap();
        s
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn library_pattern_repeats_all_planes_and_reopens_without_the_package() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mint.craftplugin");
        std::fs::write(&path, package()).unwrap();
        let catalog = crate::portrait_cmds::library::Catalog::scan(folder.path(), || false).unwrap();
        for (depth, profile) in [(8, Builtin::Srgb), (16, Builtin::DisplayP3), (32, Builtin::LinearSrgb)] {
            let mut s = image(depth, profile);
            s.execute("select.rect", json!({"x":1,"y":1,"width":3,"height":2})).unwrap();
            let original = crate::active_layer_of(&s).unwrap().clone();
            let before = s.active().unwrap().history.past_len();
            assert!(s.import_package_entry(&catalog.entries[0]).unwrap().is_none());
            assert!(s.review_art().unwrap().is_none());
            assert!(!s.plugin_review_status().unwrap().enabled);
            let mut review = s.review_matte().unwrap().unwrap();
            assert!(review.set_pattern_period([0, 11]).is_err());
            assert!(review.set_pattern_period([35, 11]).is_err());
            review.set_pattern_period([17, 11]).unwrap();
            let mut tool = review.enable(&s).unwrap();
            let job = tool.start(&s).unwrap();
            assert!(job.pixels.is_none() && job.selection.is_none() && job.mask.is_none());
            let result = job.render(&AtomicBool::new(false)).unwrap();
            let (size, preview) = tool.accept(&s, result).unwrap();
            assert_eq!(size, [68, 44]);
            assert_eq!(s.active().unwrap().history.past_len(), before);
            assert!(s.active().unwrap().doc.channels.is_empty());
            tool.apply(&mut s).unwrap();
            s.clear_plugin_review();
            let d = s.active().unwrap();
            assert_eq!(d.history.past_len(), before + 1);
            let id = d.active_layer.unwrap();
            let saved = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
            let reopened = photocraft_format::load_from_bytes(&saved).unwrap();
            assert_eq!(reopened.icc_profile, d.doc.icc_profile);
            assert_eq!(reopened.layer(original.id).unwrap().surface(), original.surface());
            assert_eq!(reopened.channels.len(), 4);
            let color = reopened.layer(id).unwrap().surface().unwrap();
            let mut tile = [Texel::default(); 17 * 11];
            mint().render_region([17, 11], [0, 0], [17, 11], &mut tile, || false).unwrap();
            let tolerance = match depth {
                8 => 0.0021,
                16 => 0.00002,
                _ => 0.000001,
            };
            let mut expected: Vec<_> = tile.iter().flat_map(|p| p.linear_srgba).collect();
            match depth {
                8 => encode(&mut expected),
                16 => Transform::new(Builtin::LinearSrgb.profile(), Builtin::DisplayP3.profile(), Intent::RelativeColorimetric, false)
                    .unwrap()
                    .apply(&mut expected, 4)
                    .unwrap(),
                _ => {}
            }
            for y in 0..22usize {
                for x in 0..34usize {
                    let i = y % 11 * 17 + x % 17;
                    let texel = tile[i];
                    let rgba = color.rgba(x as i32, y as i32);
                    for (v, want) in rgba.into_iter().zip(&expected[i * 4..i * 4 + 4]) {
                        assert!((v - want).abs() < tolerance);
                    }
                    assert_eq!(preview[(y * 68 + 34 + x) * 4], (rgba[3] * 255.).round() as u8);
                    let data = std::iter::once(texel.height).chain(texel.normal.map(|v| 0.5 + v * 0.5));
                    for (channel, want) in reopened.channels.iter().zip(data) {
                        assert_eq!(channel.surface.format().sample, d.doc.depth);
                        let v = channel.surface.sample_channel(x as i32, y as i32, 0);
                        assert!((v - want).abs() < tolerance);
                    }
                }
            }
            s.execute("edit.undo", json!({})).unwrap();
            let doc = &s.active().unwrap().doc;
            assert!(doc.layer(id).is_none() && doc.channels.is_empty());
            assert_eq!(doc.layer(original.id).unwrap().surface(), original.surface());
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(s.active().unwrap().doc.channels, reopened.channels);
        }
    }

    fn generated() -> Session {
        let mut s = image(8, Builtin::Srgb);
        s.import_plugin_for_review(&package()).unwrap();
        let mut review = s.review_matte().unwrap().unwrap();
        assert!(review.set_pattern_regeneration(true).is_err());
        review.set_pattern_period([17, 11]).unwrap();
        review.set_pattern_controls(42, 0.25).unwrap();
        let mut tool = review.enable(&s).unwrap();
        let output = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        tool.accept(&s, output).unwrap();
        tool.apply(&mut s).unwrap();
        s
    }

    #[test]
    fn inspect_reopened_pattern_without_import_and_recover_off() {
        let original = generated();
        let id = original.active().unwrap().active_layer;
        let bytes = photocraft_format::save_to_bytes(&original.active().unwrap().doc, &Default::default()).unwrap();
        let mut s = crate::session();
        s.add_document(photocraft_format::load_from_bytes(&bytes).unwrap(), None);
        s.set_active_layer(id);
        let before = s.active().unwrap().doc.clone();
        let hint = s.saved_pattern().unwrap().unwrap();
        assert_eq!(hint.settings(), ([17, 11], 42, 0.25));
        assert!(hint.review(&s).is_err());
        assert!(s.plugin_review_status().is_none());
        let status = s.import_plugin_for_review(&package()).unwrap();
        assert_eq!(hint.package(), (status.id.as_str(), status.version, status.digest.as_str()));
        let review = hint.review(&s).unwrap();
        assert!(review.regenerating_pattern());
        assert_eq!(review.pattern_controls(), Some((42, 0.25)));
        assert!(!s.plugin_review_status().unwrap().enabled);
        assert!(std::sync::Arc::ptr_eq(&before, &s.active().unwrap().doc));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn locate_rejects_missing_and_repacked_files_then_retries_without_enabling() {
        let mut s = generated();
        let hint = s.saved_pattern().unwrap().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mint.craftplugin");
        assert!(hint.locate(&mut s, &path).is_err());
        assert!(s.plugin_review_status().is_none());
        let mut replacement = mint();
        replacement.detail = 0.1;
        let bytes = Tool {
            schema: "craft.tool.1".into(),
            id: hint.package().0.into(),
            version: hint.package().1,
            title: "Mint Islands".into(),
            command: Command::Pattern(replacement),
        }
        .pack()
        .unwrap();
        std::fs::write(&path, bytes).unwrap();
        assert!(hint.locate(&mut s, &path).is_err());
        assert!(s.plugin_review_status().is_none());
        std::fs::write(&path, package()).unwrap();
        assert!(hint.locate(&mut s, &path).unwrap().regenerating_pattern());
        assert!(!s.plugin_review_status().unwrap().enabled);
    }

    #[test]
    fn inspection_rejects_oversize_future_and_unsafe_display_text() {
        let mut s = generated();
        let id = s.active().unwrap().active_layer.unwrap();
        let packet = s.active().unwrap().doc.layer(id).unwrap().xmp.clone().unwrap();
        for bad in [packet.replace("mint-islands", "mint\nislands"), packet.replace(r#""schema":1"#, r#""schema":2"#), format!("{packet}{}", "x".repeat(4096))]
        {
            s.edit("Change metadata", |doc, _| {
                doc.layer_mut(id).unwrap().xmp = Some(bad.into());
                Ok(())
            })
            .unwrap();
            assert!(s.saved_pattern().unwrap().is_err());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn revised(id: &str, version: [u32; 3]) -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: id.into(),
            version,
            title: "Mint Islands".into(),
            command: Command::Pattern(Pattern { detail: 0.1, cells: [3, 4], ..mint() }),
        }
        .pack()
        .unwrap()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn update_previews_the_native_composite_and_undo_restores_the_exact_saved_instance() {
        let mut s = generated();
        let id = s.active().unwrap().active_layer.unwrap();
        s.edit("Appearance", |doc, _| {
            doc.layer_mut(id).unwrap().opacity = 0.5;
            doc.channels[0].opacity = 0.25;
            Ok(())
        })
        .unwrap();
        let before = s.active().unwrap().doc.clone();
        let steps = s.active().unwrap().history.past_len();
        let hint = s.saved_pattern().unwrap().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new.craftplugin");
        std::fs::write(&path, revised(hint.package().0, [1, 1, 0])).unwrap();
        assert!(hint.locate(&mut s, &path).is_err());
        let mut review = hint.choose_update(&mut s, &path).unwrap();
        let status = s.plugin_review_status().unwrap();
        assert!(!status.enabled);
        assert_eq!(review.pattern_update().unwrap().package(), hint.package());
        assert_eq!(review.pattern_controls(), Some((42, 0.25)));
        assert_eq!(review.pattern_period(), Some([17, 11]));
        assert_ne!(review.settings(), hint.description());
        assert_eq!(review.pattern_changes().len(), 2);
        review.set_pattern_controls(7, 0.25).unwrap();
        assert_eq!(review.pattern_changes().len(), 3);
        review.set_pattern_controls(42, 0.25).unwrap();
        assert!(review.set_pattern_regeneration(false).is_err());
        let mut tool = review.enable(&s).unwrap();
        let job = tool.start(&s).unwrap();
        let display = job.display.clone();
        let expected = |doc: &photocraft_doc::Document| {
            let native = photocraft_compose::render(doc, doc.bounds()).into_px();
            display_bytes(native.into_flattened(), display.as_deref(), &|| false).unwrap()
        };
        let result = job.render(&AtomicBool::new(false)).unwrap();
        let (_, after) = tool.accept(&s, result).unwrap();
        assert_eq!(tool.take_comparison().unwrap().before, expected(&before));
        assert!(std::sync::Arc::ptr_eq(&before, &s.active().unwrap().doc));
        tool.apply(&mut s).unwrap();
        let updated = s.active().unwrap();
        assert_eq!(updated.history.past_len(), steps + 1);
        assert_eq!(after, expected(&updated.doc));
        assert_ne!(after, expected(&before));
        assert_eq!(updated.doc.channels[0].opacity, before.channels[0].opacity);
        assert_eq!(updated.doc.layer_count(), before.layer_count());
        let current = s.saved_pattern().unwrap().unwrap();
        assert_eq!(current.package(), (status.id.as_str(), status.version, status.digest.as_str()));
        assert_eq!(current.settings(), hint.settings());
        assert_eq!(current.description(), review.settings());
        assert!(current.locate(&mut s, &path).unwrap().regenerating_pattern());
        std::fs::write(&path, package()).unwrap();
        assert!(current.choose_update(&mut s, &path).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        let restored = &s.active().unwrap().doc;
        assert_eq!(restored.layer(id), before.layer(id));
        assert_eq!(restored.channels, before.channels);
        assert!(s.saved_pattern().unwrap().unwrap() == hint);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn update_refuses_conflicts_stale_consent_changed_files_and_painted_outputs() {
        let mut s = generated();
        let hint = s.saved_pattern().unwrap().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("update.craftplugin");
        let id = hint.package().0;
        let steps = s.active().unwrap().history.past_len();
        for bytes in [package(), revised(id, [1, 0, 0]), revised("studio.example.other", [2, 0, 0])] {
            std::fs::write(&path, bytes).unwrap();
            assert!(hint.choose_update(&mut s, &path).is_err());
            assert!(s.plugin_review_status().is_none());
        }
        std::fs::write(&path, revised(id, [2, 0, 0])).unwrap();
        let stale = hint.choose_update(&mut s, &path).unwrap();
        let review = hint.choose_update(&mut s, &path).unwrap();
        assert!(stale.enable(&s).is_err());
        assert!(review.enable(&s).unwrap().apply(&mut s).is_err());
        let mut tool = review.enable(&s).unwrap();
        let pending = tool.start(&s).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(pending.render(&AtomicBool::new(false)).is_err());
        std::fs::write(&path, revised(id, [2, 0, 0])).unwrap();
        let stale = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        std::fs::write(&path, revised(id, [2, 0, 1])).unwrap();
        assert!(tool.accept(&s, stale).is_err());
        std::fs::write(&path, revised(id, [2, 0, 0])).unwrap();
        let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        tool.accept(&s, result).unwrap();
        std::fs::write(&path, revised(id, [2, 0, 1])).unwrap();
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), steps);
        s.edit("Paint", |doc, _| {
            doc.channels[3].surface.write_region(Rect::new(36, 0, 37, 1), &[1.]);
            Ok(())
        })
        .unwrap();
        let mut tool = hint.choose_update(&mut s, &path).unwrap().enable(&s).unwrap();
        assert!(tool.start(&s).unwrap().render(&AtomicBool::new(false)).is_err());
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), steps + 1);
    }

    #[test]
    fn reopen_regenerate_and_undo_preserve_layer_and_channel_properties() {
        let mut original = generated();
        let id = original.active().unwrap().active_layer.unwrap();
        original
            .edit("Customize", |doc, _| {
                let layer = doc.layer_mut(id).unwrap();
                layer.mask = Some(photocraft_doc::LayerMask::hide_all());
                layer.name = "Custom".into();
                layer.opacity = 0.5;
                doc.channels[1].opacity = 0.25;
                Ok(())
            })
            .unwrap();
        let bytes = photocraft_format::save_to_bytes(&original.active().unwrap().doc, &Default::default()).unwrap();
        let mut s = crate::session();
        s.add_document(photocraft_format::load_from_bytes(&bytes).unwrap(), None);
        s.set_active_layer(Some(id));
        assert!(s.review_matte().unwrap().is_none());
        let before = s.active().unwrap().doc.clone();
        let steps = s.active().unwrap().history.past_len();
        s.import_plugin_for_review(&package()).unwrap();
        let mut review = s.review_matte().unwrap().unwrap();
        assert!(!review.regenerating_pattern());
        review.set_pattern_regeneration(true).unwrap();
        assert_eq!(review.pattern_period(), Some([17, 11]));
        assert_eq!(review.pattern_controls(), Some((42, 0.25)));
        assert!(review.set_pattern_controls(0, f32::NAN).is_err());
        review.set_pattern_controls(123, 0.5).unwrap();
        let mut tool = review.enable(&s).unwrap();
        let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        tool.accept(&s, result).unwrap();
        tool.apply(&mut s).unwrap();
        let after = s.active().unwrap();
        assert_eq!(after.history.past_len(), steps + 1);
        assert_eq!(after.doc.layer_count(), before.layer_count());
        let layer = after.doc.layer(id).unwrap();
        let old = before.layer(id).unwrap();
        assert_ne!(layer.surface(), old.surface());
        assert_eq!(layer.mask, old.mask);
        assert_eq!((&layer.name, layer.opacity), (&old.name, old.opacity));
        assert_eq!(after.doc.channels.len(), 4);
        assert_ne!(after.doc.channels[0].surface, before.channels[0].surface);
        assert_eq!(after.doc.channels[1].opacity, before.channels[1].opacity);
        let mut review = s.review_matte().unwrap().unwrap();
        review.set_pattern_regeneration(true).unwrap();
        assert_eq!(review.pattern_controls(), Some((123, 0.5)));
        s.execute("edit.undo", json!({})).unwrap();
        let restored = &s.active().unwrap().doc;
        assert_eq!(restored.layer(id), before.layer(id));
        assert_eq!(restored.channels, before.channels);
    }

    #[test]
    fn refuse_painted_color_or_data_including_outside_canvas() {
        for index in 0..5 {
            let mut s = generated();
            s.edit("Paint", |doc, active| {
                let area = Rect::new(36, 0, 37, 1);
                if index == 0 {
                    doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap().write_region(area, &[1.; 4]);
                } else {
                    doc.channels[index - 1].surface.write_region(area, &[1.]);
                }
                Ok(())
            })
            .unwrap();
            let mut review = s.review_matte().unwrap().unwrap();
            review.set_pattern_regeneration(true).unwrap();
            let mut tool = review.enable(&s).unwrap();
            assert!(tool.start(&s).unwrap().render(&AtomicBool::new(false)).is_err());
            assert!(tool.apply(&mut s).is_err());
        }
    }

    #[test]
    fn regeneration_requires_the_original_bytes_and_a_current_preview() {
        let mut s = generated();
        let replacement = Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.mint-islands".into(),
            version: [1, 0, 0],
            title: "Different package".into(),
            command: Command::Pattern(mint()),
        }
        .pack()
        .unwrap();
        let hint = s.saved_pattern().unwrap().unwrap();
        s.import_plugin_for_review(&replacement).unwrap();
        assert!(hint.review(&s).is_err());
        assert!(!s.plugin_review_status().unwrap().enabled);
        assert!(s.review_matte().unwrap().unwrap().set_pattern_regeneration(true).is_err());
        for replace_package in [false, true] {
            s.import_plugin_for_review(&package()).unwrap();
            let mut review = s.review_matte().unwrap().unwrap();
            review.set_pattern_regeneration(true).unwrap();
            review.set_pattern_period([3, 4]).unwrap();
            let mut tool = review.enable(&s).unwrap();
            let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
            tool.accept(&s, result).unwrap();
            if replace_package {
                s.import_plugin_for_review(&package()).unwrap();
            } else {
                s.edit("Edit channel overlay", |doc, _| {
                    doc.channels[0].opacity = 0.125;
                    Ok(())
                })
                .unwrap();
            }
            let before = s.active().unwrap().history.past_len();
            assert!(tool.apply(&mut s).is_err());
            assert_eq!(s.active().unwrap().history.past_len(), before);
        }
    }

    #[test]
    fn copied_missing_and_unknown_records_cannot_claim_existing_channels() {
        let mut s = generated();
        let id = s.active().unwrap().active_layer.unwrap();
        let packet = s.active().unwrap().doc.layer(id).unwrap().xmp.clone().unwrap();
        s.edit("Duplicate", |doc, active| {
            let copy = doc.layer(id).unwrap().duplicate();
            *active = Some(doc.insert_above(Some(id), copy));
            Ok(())
        })
        .unwrap();
        assert!(s.review_matte().unwrap().unwrap().set_pattern_regeneration(true).is_err());
        assert!(s.saved_pattern().unwrap().is_err());
        s.set_active_layer(Some(id));
        for value in [
            None,
            Some(packet.replace(r#""schema":1"#, r#""schema":2"#)),
            Some(packet.replace("mint-islands", "different")),
            Some(format!("{packet}{}", "x".repeat(4096))),
        ] {
            s.edit("Change metadata", |doc, _| {
                doc.layer_mut(id).unwrap().xmp = value.map(Into::into);
                Ok(())
            })
            .unwrap();
            assert!(s.review_matte().unwrap().unwrap().set_pattern_regeneration(true).is_err());
        }
        s.edit("Remove data", |doc, _| {
            doc.layer_mut(id).unwrap().xmp = Some(packet);
            doc.channels.pop();
            Ok(())
        })
        .unwrap();
        assert!(s.review_matte().unwrap().unwrap().set_pattern_regeneration(true).is_err());
    }

    #[test]
    fn reduced_preview_includes_partial_edge_blocks_and_all_repeats() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":513,"height":5,"mode":"rgb","depth":8})).unwrap();
        s.edit("Profile", |doc, _| {
            doc.icc_profile = Some(Builtin::Srgb.profile().to_bytes());
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&package()).unwrap();
        let mut review = s.review_matte().unwrap().unwrap();
        review.set_pattern_period([3, 5]).unwrap();
        let mut tool = review.enable(&s).unwrap();
        let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        let ([width, height], preview) = tool.accept(&s, result).unwrap();
        assert_eq!([width, height], [342, 4]);
        tool.apply(&mut s).unwrap();
        let doc = &s.active().unwrap().doc;
        for (y, band) in [(0, Rect::new(0, 0, 3, 3)), (1, Rect::new(0, 3, 3, 5))] {
            let values = doc.channels[0].surface.read_region(band);
            let mean = values.iter().copied().map(f64::from).sum::<f64>() / values.len() as f64;
            let expected = (mean as f32 * 255.).round() as u8;
            for x in 0..width / 2 {
                assert_eq!(preview[((height / 2 + y) * width + x) * 4], expected);
            }
        }
    }

    #[test]
    fn interrupted_replaced_and_stale_patterns_never_land() {
        let mut s = image(8, Builtin::Srgb);
        s.import_plugin_for_review(&package()).unwrap();
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
        let stop = AtomicBool::new(false);
        let late = tool.start(&s).unwrap().render(&stop).unwrap();
        let current = tool.start(&s).unwrap().render(&stop).unwrap();
        assert!(tool.accept(&s, late).is_err());
        tool.accept(&s, current).unwrap();
        s.import_plugin_for_review(&package()).unwrap();
        assert!(tool.apply(&mut s).is_err());
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let result = tool.start(&s).unwrap().render(&stop).unwrap();
        tool.accept(&s, result).unwrap();
        s.execute("select.all", json!({})).unwrap();
        let before = s.active().unwrap().history.past_len();
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), before);
        assert!(s.active().unwrap().doc.channels.is_empty());
    }
}
