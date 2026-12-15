//! Filter › Plugins › Portrait Retouch (`filter.plugins.portraitRetouch`): the bundled reference
//! plugin. It smooths or brings out skin detail and lifts or lowers tone inside a mask, leaving
//! everything else exactly as it was.
//!
//! The algorithm is the Craft extension kit's (`craft_plugin_lab::portrait::Retouch`: a box
//! low/high frequency split recomposed with per-pixel gains) and stroke masks are painted with the
//! kit's procedural brush presets (`craft_brush_pack`). PhotoCraft only gathers the input: the
//! selected pixels of one 8-bit RGB pixel layer and a mask from the selection, pressure strokes or
//! both (strokes are clipped to the selection, as painting is). It is trusted, compiled-in code:
//! nothing is imported or loaded at run time.
//!
//! It runs as a filter dialog command, so the dialog's Preview box runs it on a private scratch copy
//! of the document (`filter_dialog::preview_document_for_target`) and OK applies it as one history
//! step. What the kit can't take is refused with the reason instead of being approximated: other
//! colour modes and depths, smart objects and other non-pixel layers, masks and channels as targets,
//! and areas outside the kit's side and pixel limits.

use craft_brush_pack::{EXAMPLE_PACK, Pack, StrokePoint};
use craft_plugin_lab::portrait::{Refusal, Retouch};
use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::LayerContent;
use photocraft_geom::Rect;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// The command id.
pub const ID: &str = "filter.plugins.portraitRetouch";
/// The history state and dialog name.
const NAME: &str = "Portrait Retouch";
/// Brush presets the host offers to the pack: PhotoCraft paints masks and reads pen pressure.
const HOST: [&str; 2] = ["mask.paint", "input.pressure"];
/// The kit's limits on one side of the retouched area, in pixels.
const MIN_SIDE: u32 = 2;
const MAX_SIDE: u32 = craft_brush_pack::MAX_MASK_SIDE as u32;
/// Most strokes one run takes.
const MAX_STROKES: usize = 64;

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: ID.into(), msg: msg.into() }
}

fn refuse(msg: impl Into<String>) -> EngineError {
    EngineError::Other(format!("{NAME}: {}", msg.into()))
}

/// The validated values of one run.
struct Request {
    detail: f32,
    tone: f32,
    radius: usize,
    brush: String,
    strokes: Vec<Vec<StrokePoint>>,
}

fn number(p: &Value, key: &str, default: f64, lo: f64, hi: f64) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => match v.as_f64() {
            Some(x) if x.is_finite() && (lo..=hi).contains(&x) => Ok(x),
            _ => Err(bad(format!("`{key}` must be a number in {lo}..{hi}"))),
        },
    }
}

fn point(v: &Value) -> Option<StrokePoint> {
    let a = v.as_array().filter(|a| (2..=3).contains(&a.len()))?;
    let n = |i: usize, d: f64| a.get(i).map_or(Some(d), Value::as_f64).map(|x| x as f32);
    let point = StrokePoint { x: n(0, f64::NAN)?, y: n(1, f64::NAN)?, pressure: n(2, 1.0)? };
    (point.x.abs() <= 16_777_216.0 && point.y.abs() <= 16_777_216.0 && (0.0..=1.0).contains(&point.pressure)).then_some(point)
}

fn request(p: &Value) -> Result<Request> {
    if !p.is_object() {
        return Err(bad("params must be a JSON object"));
    }
    let detail = number(p, "detail", 40.0, 0.0, 200.0)? as f32 / 100.0;
    let tone = number(p, "tone", 100.0, 0.0, 200.0)? as f32 / 100.0;
    let radius = number(p, "radius", 3.0, 1.0, 8.0)?.round() as usize;
    let brush = match p.get("brush") {
        None | Some(Value::Null) => "soft-airbrush".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(bad("`brush` must be a preset name")),
    };
    let strokes = match p.get("strokes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) if list.len() <= MAX_STROKES => list
            .iter()
            .map(|stroke| {
                stroke
                    .as_array()
                    .filter(|pts| (1..=craft_brush_pack::MAX_POINTS).contains(&pts.len()))
                    .and_then(|pts| pts.iter().map(point).collect::<Option<Vec<_>>>())
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("`strokes` must be a list of strokes, each a list of [x, y, pressure] points in document pixels"))?,
        Some(_) => return Err(bad(format!("`strokes` must be a list of at most {MAX_STROKES} strokes"))),
    };
    Ok(Request { detail, tone, radius, brush, strokes })
}

fn kit_refusal(e: Refusal) -> EngineError {
    match e {
        Refusal::Layout => refuse(format!("the area must be {MIN_SIDE}–{MAX_SIDE} pixels on each side")),
        Refusal::Radius => bad("`radius` must be 1..8"),
        Refusal::Gain => bad("`detail` and `tone` must be 0..200"),
        Refusal::Mask => refuse("the mask does not match the area"),
    }
}

fn brush_refusal(e: craft_brush_pack::Refusal) -> EngineError {
    match e {
        craft_brush_pack::Refusal::NoSuchBrush(name) => bad(format!("unknown brush preset {name:?} (soft-airbrush or hard-liner)")),
        other => refuse(format!("the brush stroke was refused: {other:?}")),
    }
}

/// Menu state: one 8-bit RGB pixel layer whose pixels may change, edited through its composite.
fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.doc.quick_mask.is_some() {
        return Err("leave Quick Mask first: what you painted there becomes the selection Portrait Retouch uses".into());
    }
    if crate::channel_cmds::edits_channel(s) {
        return Err("Portrait Retouch edits layer pixels, not a mask or channel".into());
    }
    if d.doc.mode != ColorMode::Rgb || d.doc.depth != SampleType::U8 {
        return Err(format!("Portrait Retouch works on 8-bit RGB images (this one is {:?} {:?})", d.doc.mode, d.doc.depth));
    }
    let l = crate::active_layer_of(s)?;
    if !matches!(l.content, LayerContent::Raster(_)) {
        return Err(format!("\"{}\" is not a pixel layer: rasterize it first", l.name));
    }
    let locks = d.doc.effective_locks(l.id);
    if locks.pixels || locks.all {
        return Err(format!("the layer \"{}\" is locked", l.name));
    }
    Ok(())
}

/// The area the strokes can touch: their points grown by the largest dab.
fn stroke_bounds(strokes: &[Vec<StrokePoint>]) -> Rect {
    let reach = 64.0;
    let mut r: Option<Rect> = None;
    for p in strokes.iter().flatten() {
        let b = Rect::new((p.x - reach).floor() as i32, (p.y - reach).floor() as i32, (p.x + reach).ceil() as i32 + 1, (p.y + reach).ceil() as i32 + 1);
        r = Some(r.map_or(b, |r| r.union(&b)));
    }
    r.unwrap_or(Rect::new(0, 0, 0, 0))
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let req = request(p)?;
    if p.get("target").is_some_and(|t| !t.is_null()) {
        return Err(refuse("it edits layer pixels, not a mask or channel"));
    }
    enabled(s).map_err(|e| EngineError::Disabled(ID.into(), e))?;
    let layer = crate::commands::layer_param(s, p)?;
    if layer != crate::active_layer_of(s).map_err(refuse)?.id {
        return Err(refuse("select the target pixel layer before retouching it"));
    }
    let pack = Pack::load(EXAMPLE_PACK, &HOST).map_err(brush_refusal)?;
    let brush = pack.brush(&req.brush).map_err(brush_refusal)?.clone();
    s.edit(NAME, move |doc, _| {
        if doc.mode != ColorMode::Rgb || doc.depth != SampleType::U8 {
            return Err(refuse("it works on 8-bit RGB images"));
        }
        let selection = doc.selection.clone();
        let wanted = match &selection {
            Some(sel) => sel.content_bounds(),
            None if !req.strokes.is_empty() => stroke_bounds(&req.strokes),
            None => return Err(refuse("select the skin to retouch first, or paint it in Quick Mask")),
        };
        let area = wanted.intersect(&doc.bounds());
        if area.is_empty() {
            return Err(refuse("the selection is outside the image"));
        }
        let (w, h) = (area.width(), area.height());
        if !(MIN_SIDE..=MAX_SIDE).contains(&w) || !(MIN_SIDE..=MAX_SIDE).contains(&h) {
            return Err(refuse(format!("it retouches areas of {MIN_SIDE}–{MAX_SIDE} pixels a side; this one is {w} × {h}. Select a smaller area")));
        }
        let (w, h) = (w as usize, h as usize);
        if w * h > craft_brush_pack::MAX_MASK_PIXELS {
            return Err(refuse(format!("the {w} × {h} area exceeds the plugin pixel limit. Select a smaller area")));
        }
        // Coverage: the selection, the strokes, or the strokes clipped to the selection.
        let mut cover: Vec<u8> = match &selection {
            Some(sel) => sel.read_region(area).iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect(),
            None => vec![255; w * h],
        };
        if !req.strokes.is_empty() {
            let mut mask = craft_brush_pack::Mask::new(w, h).map_err(brush_refusal)?;
            for stroke in &req.strokes {
                let local: Vec<StrokePoint> =
                    stroke.iter().map(|q| StrokePoint { x: q.x - area.x0 as f32, y: q.y - area.y0 as f32, pressure: q.pressure }).collect();
                brush.paint(&mut mask, &local).map_err(brush_refusal)?;
            }
            for (c, m) in cover.iter_mut().zip(mask.data()) {
                *c = ((u16::from(*c) * u16::from(*m) + 127) / 255) as u8;
            }
        }
        let l = doc.layer_mut(layer).ok_or(EngineError::NoLayer(layer))?;
        let name = l.name.clone();
        let LayerContent::Raster(surf) = &mut l.content else {
            return Err(refuse(format!("\"{name}\" is not a pixel layer: rasterize it first")));
        };
        let format = surf.format();
        if format.mode != ColorMode::Rgb || format.sample != SampleType::U8 {
            return Err(refuse(format!("\"{name}\" does not hold 8-bit RGB pixels")));
        }
        let n = format.channels();
        let mut samples = surf.read_region(area);
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rgb: Vec<[u8; 3]> = samples.chunks_exact(n).map(|px| [byte(px[0]), byte(px[1]), byte(px[2])]).collect();
        // Transparent pixels have no colour to retouch; real alpha is never written.
        let alpha = format.alpha.then(|| samples.chunks_exact(n).map(|px| byte(px[3])).collect::<Vec<_>>());
        if let Some(alpha) = &alpha {
            for (c, &a) in cover.iter_mut().zip(alpha) {
                if a == 0 {
                    *c = 0;
                }
            }
        }
        let touched = cover.iter().filter(|&&c| c > 0).count();
        if touched == 0 {
            return Err(refuse("the mask covers no visible pixels"));
        }
        let mut edit = Retouch::separate_with_alpha(w, &rgb, alpha.as_deref(), req.radius).map_err(kit_refusal)?;
        edit.set_mask(&cover).map_err(kit_refusal)?;
        edit.set_gains(req.detail, req.tone).map_err(kit_refusal)?;
        let out = edit.recompose();
        for ((px, new), old) in samples.chunks_exact_mut(n).zip(&out).zip(&rgb) {
            for c in 0..3 {
                if new[c] != old[c] {
                    px[c] = f32::from(new[c]) / 255.0;
                }
            }
        }
        surf.write_region(area, &samples);
        Ok(json!({ "layer": layer.0, "area": [area.x0, area.y0, area.x1, area.y1], "maskedPixels": touched }))
    })
}

/// The command spec.
pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Portrait Retouch…",
        menu: &["Filter", "Plugins"],
        shortcut: None,
        params: r##"{"detail":0..200=40,"tone":0..200=100,"radius":1..8=3,"brush":"soft-airbrush|hard-liner"="soft-airbrush","strokes":json?}"##,
        enabled,
        run,
        journal: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 40;
    const H: i32 = 30;

    /// An RGB document whose Background has a fine checker grain over a warm base.
    fn session(depth: u32) -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width": W, "height": H, "depth": depth, "mode": "rgb"})).unwrap();
        s.edit("grain", |doc, active| {
            let surf = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
            for y in 0..H {
                for x in 0..W {
                    let g = if (x + y) % 2 == 0 { 0.08 } else { -0.08 };
                    surf.fill_rect(Rect::new(x, y, x + 1, y + 1), &photocraft_raster::from_rgba(&surf.format(), [0.7 + g, 0.5 + g, 0.4 + g, 1.0]));
                }
            }
            Ok(())
        })
        .unwrap();
        s
    }

    fn pixels(s: &Session) -> Vec<f32> {
        let d = s.active().unwrap();
        d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(Rect::new(0, 0, W, H))
    }

    fn roughness(px: &[f32], r: Rect) -> f32 {
        let mut sum = 0.0;
        for y in r.y0..r.y1 {
            for x in r.x0 + 1..r.x1 {
                let (a, b) = (((y * W + x) * 3) as usize, ((y * W + x - 1) * 3) as usize);
                sum += (px[a] - px[b]).abs();
            }
        }
        sum
    }

    #[test]
    fn smooths_inside_the_selection_only_and_undoes_in_one_step() {
        let mut s = session(8);
        let before = pixels(&s);
        let inside = Rect::new(10, 8, 30, 22);
        s.execute("select.rect", json!({"x": inside.x0, "y": inside.y0, "width": inside.width(), "height": inside.height()})).unwrap();
        s.execute(ID, json!({"detail": 10})).unwrap();
        let after = pixels(&s);
        assert!(roughness(&after, inside) < roughness(&before, inside));
        for y in 0..H {
            for x in 0..W {
                if !(inside.x0 - 1..inside.x1 + 1).contains(&x) || !(inside.y0 - 1..inside.y1 + 1).contains(&y) {
                    let i = ((y * W + x) * 3) as usize;
                    assert_eq!(after[i..i + 3], before[i..i + 3], "({x},{y}) is outside the selection");
                }
            }
        }
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pixels(&s), before);
    }

    #[test]
    fn pressure_strokes_mask_without_a_selection() {
        let mut s = session(8);
        let before = pixels(&s);
        s.execute(ID, json!({"detail": 0, "brush": "hard-liner", "strokes": [[[5, 15, 1.0], [35, 15, 1.0]]]})).unwrap();
        let after = pixels(&s);
        assert!(roughness(&after, Rect::new(5, 14, 35, 17)) < roughness(&before, Rect::new(5, 14, 35, 17)));
        assert_eq!(after[..3 * W as usize * 5], before[..3 * W as usize * 5], "rows far from the stroke stay");
    }

    #[test]
    fn unsupported_inputs_are_refused_with_a_reason() {
        let mut s = session(8);
        let err = s.execute(ID, json!({})).unwrap_err().to_string();
        assert!(err.contains("select"), "{err}");
        let err = s.execute(ID, json!({"strokes": [[[5, 5, 1.0]]], "brush": "sponge"})).unwrap_err().to_string();
        assert!(err.contains("sponge"), "{err}");
        let mut s = session(16);
        s.execute("select.all", json!({})).unwrap();
        let err = s.execute(ID, json!({})).unwrap_err().to_string();
        assert!(err.contains("8-bit RGB"), "{err}");
    }
}
