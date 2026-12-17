use super::super::native_optics::display_bytes;
use super::{Pattern, PixelFormat, Profile, Rect, Scope, Session, Surface, Target, spill};
use crate::color_cmds::ColorExt;
use craft_cms::{Builtin, Intent, Transform};
use craft_plugin_review::field::pattern::Texel;
use photocraft_color::convert::linear_to_srgb;
use photocraft_doc::{AlphaChannel, Layer, LayerContent, LayerId};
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
    color: Surface,
    data: [Surface; 4],
}

impl Material {
    pub(super) fn check(&self, bounds: Rect) -> Result<(), String> {
        self.color.region_health(bounds)?;
        self.data.iter().try_for_each(|plane| plane.region_health(bounds))
    }

    pub(super) fn apply(self, s: &mut Session, above: LayerId) -> crate::Result<serde_json::Value> {
        s.edit("Seamless pattern", move |doc, active| {
            let layer = Layer::new("Seamless pattern", LayerContent::Raster(self.color));
            let id = doc.insert_above(Some(above), layer);
            let first = doc.channels.len();
            for (plane, label) in self.data.into_iter().zip(["Height", "Normal X right", "Normal Y down", "Normal Z out"]) {
                doc.channels.push(AlphaChannel::new(format!("Pattern #{} · {label}", id.0), plane));
            }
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
    Ok((material, [tw * 2, th * 2], preview))
}

fn encode(colors: &mut [f32]) {
    for pixel in colors.chunks_exact_mut(4) {
        for v in &mut pixel[..3] {
            *v = linear_to_srgb(*v);
        }
    }
}

#[cfg(test)]
mod tests {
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
