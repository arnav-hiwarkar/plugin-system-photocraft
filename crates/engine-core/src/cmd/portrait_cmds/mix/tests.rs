use super::*;
use craft_cms::Builtin;
use craft_plugin_review::{field::mix::Mode, tool::Tool};

fn package(mode: Mode) -> Vec<u8> {
    Tool {
        schema: "craft.tool.1".into(),
        id: "studio.example.blend".into(),
        version: [1, 0, 0],
        title: "Layer blend".into(),
        command: Command::Mix(Mix { mode, strength: 0.5 }),
    }
    .pack()
    .unwrap()
}

fn image(depth: u32, mode: Mode) -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width":3,"height":1,"mode":"rgb","depth":depth})).unwrap();
    s.edit("Prepare blend", |doc, active| {
        let profile = match depth {
            32 => Builtin::LinearSrgb,
            16 => Builtin::DisplayP3,
            _ => Builtin::Srgb,
        };
        doc.icc_profile = Some(profile.profile().to_bytes());
        let format = PixelFormat::RGBA8.with_sample(doc.depth);
        let mut base = Surface::new(format);
        let mut source = Surface::new(format);
        let b = if depth == 32 { [-2., 4., 1., 0.5] } else { [0., 0., 0., 1.] };
        let top = if depth == 32 { [4., -2., 0., 0.5] } else { [1.; 4] };
        base.fill_rect(doc.bounds(), &b);
        source.fill_rect(doc.bounds(), &top);
        source.write_pixel(0, 0, &[1., 0., 0., 0.]);
        let id = doc.insert_above(*active, Layer::new("Base", LayerContent::Raster(base)));
        *active = Some(doc.insert_above(Some(id), Layer::new("Source", LayerContent::Raster(source))));
        let mut selection = Surface::new(PixelFormat::GRAY8);
        selection.write_region(doc.bounds(), &[1., 0., 0.5]);
        doc.selection = Some(selection);
        Ok(())
    })
    .unwrap();
    s.import_plugin_for_review(&package(mode)).unwrap();
    s
}

fn enable(s: &Session) -> Enabled {
    s.review_mix().unwrap().unwrap().enable(s).unwrap()
}

#[test]
fn signed_blend_is_private_until_apply_and_reopens_without_the_tool() {
    let mut s = image(32, Mode::SourceOver);
    let before = s.active().unwrap().history.past_len();
    let originals = s.active().unwrap().doc.layers.clone();
    assert!(s.execute(super::super::ID, json!({})).is_err());
    let mut tool = enable(&s);
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let staged = result.output.clone();
    let (size, rgba) = tool.accept(&s, result).unwrap();
    assert_eq!(size, [3, 1]);
    assert_eq!(s.active().unwrap().history.past_len(), before);
    assert_eq!(s.active().unwrap().doc.layers, originals);
    for x in [0, 1] {
        assert_eq!(staged.rgba(x, 0), [-2., 4., 1., 0.5]);
    }
    let coverage = s.active().unwrap().doc.selection.as_ref().unwrap().sample_channel(2, 0, 0);
    let a = 0.25 * coverage;
    let alpha = a + 0.5 * (1. - a);
    let expected = [(4. * a - (1. - a)) / alpha, (-2. * a + 2. * (1. - a)) / alpha, 0.5 * (1. - a) / alpha, alpha];
    for (got, want) in staged.rgba(2, 0).into_iter().zip(expected) {
        assert!((got - want).abs() < 1e-6);
    }
    assert_eq!(rgba[11], (alpha * 255.).round() as u8);
    tool.apply(&mut s).unwrap();
    s.clear_plugin_review();
    let d = s.active().unwrap();
    assert_eq!(d.history.past_len(), before + 1);
    let id = d.active_layer.unwrap();
    let bytes = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
    let reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
    assert_eq!(reopened.layer(id).unwrap().surface(), Some(&staged));
    for layer in originals.iter().rev().take(2) {
        let saved = reopened.layer(layer.id).unwrap();
        assert!(!saved.visible);
        assert_eq!(saved.surface(), layer.surface());
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers, originals);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(crate::active_layer_of(&s).unwrap().surface(), Some(&staged));
}

#[test]
fn integer_blend_uses_linear_light_and_rejects_overflow() {
    for depth in [8, 16] {
        let mut s = image(depth, Mode::SourceOver);
        s.edit("Deselect", |doc, _| {
            doc.selection = None;
            Ok(())
        })
        .unwrap();
        let result = enable(&s).start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        let pixel = result.output.rgba(1, 0);
        assert!((pixel[0] - photocraft_color::convert::linear_to_srgb(0.5)).abs() < 0.003);
        s.edit("White backdrop", |doc, _| {
            let area = doc.bounds();
            doc.layers.iter_mut().rev().nth(1).unwrap().surface_mut().unwrap().fill_rect(area, &[1.; 4]);
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&package(Mode::Add)).unwrap();
        assert!(enable(&s).start(&s).unwrap().render(&AtomicBool::new(false)).is_err());
    }
}

#[test]
fn cancelled_replaced_and_stale_previews_cannot_commit() {
    let mut s = image(32, Mode::Screen);
    let before = s.active().unwrap().history.past_len();
    let mut tool = enable(&s);
    assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
    let late = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.invalidate();
    assert!(tool.accept(&s, late).is_err());
    let old = tool.start(&s).unwrap();
    let new = tool.start(&s).unwrap();
    assert!(old.render(&AtomicBool::new(false)).is_err());
    let preview = new.render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, preview).unwrap();
    s.import_plugin_for_review(&package(Mode::Screen)).unwrap();
    assert!(tool.apply(&mut s).is_err());
    let mut tool = enable(&s);
    let preview = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let id = s.active().unwrap().doc.id;
    s.color_mut().hdr.entry(id).or_default().exposure = -1.;
    assert!(tool.accept(&s, preview).is_err());
    s.color_mut().hdr.remove(&id);
    assert_eq!(s.active().unwrap().history.past_len(), before);
    let mut tool = enable(&s);
    let preview = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, preview).unwrap();
    s.execute("select.all", json!({})).unwrap();
    assert!(tool.apply(&mut s).is_err());
}

#[test]
fn a_locked_or_masked_backdrop_is_not_a_blend_target() {
    for locked in [true, false] {
        let mut s = image(8, Mode::Multiply);
        let review = s.review_mix().unwrap().unwrap();
        s.edit("Change backdrop", |doc, _| {
            let base = doc.layers.iter_mut().rev().nth(1).unwrap();
            if locked {
                base.locks.pixels = true;
            } else {
                base.mask = Some(photocraft_doc::LayerMask::hide_all());
            }
            Ok(())
        })
        .unwrap();
        assert!(review.enable(&s).is_err());
        assert!(s.review_mix().is_err());
    }
}
