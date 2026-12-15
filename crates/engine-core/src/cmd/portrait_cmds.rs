use craft_brush_pack::{EXAMPLE_PACK, Pack, StrokePoint};
use craft_plugin_lab::portrait::Pass;
use craft_plugin_review::{Cancellation, Capabilities, Grant, Offer, recipe::Grade, reference::Reference};
pub use craft_plugin_review::{Control, PreviewTask, Settings};
use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::{DocId, LayerContent, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// The command id.
pub const ID: &str = "filter.plugins.portraitRetouch";
/// The history state and dialog name.
const NAME: &str = "Portrait Retouch";
/// Brush presets the host offers to the pack: PhotoCraft paints masks and reads pen pressure.
const HOST: [&str; 2] = ["mask.paint", "input.pressure"];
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
    brush: Option<String>,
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

fn request(p: &Value, settings: Settings) -> Result<Request> {
    let (radius, detail_gain, tone_gain) = match settings {
        Settings::Portrait { radius, detail_gain, tone_gain } if p.get("strength").is_none() => (radius, detail_gain, tone_gain),
        Settings::Grade { .. } if ["detail", "tone", "radius"].iter().all(|key| p.get(*key).is_none()) => (1, 1.0, 1.0),
        _ => return Err(refuse("use the controls for the reviewed package")),
    };
    let detail = number(p, "detail", f64::from(detail_gain) * 100.0, 0.0, 200.0)? as f32 / 100.0;
    let tone = number(p, "tone", f64::from(tone_gain) * 100.0, 0.0, 200.0)? as f32 / 100.0;
    let radius = number(p, "radius", radius as f64, 1.0, 8.0)?.round() as usize;
    let brush = match p.get("brush") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.chars().count() <= 48 => Some(s.clone()),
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

fn brush_refusal(e: craft_brush_pack::Refusal) -> EngineError {
    match e {
        craft_brush_pack::Refusal::NoSuchBrush(name) => bad(format!("unknown brush preset {name:?}")),
        other => refuse(format!("the brush stroke was refused: {other:?}")),
    }
}

/// Menu state: one 8-bit RGB pixel layer whose pixels may change, edited through its composite.
fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if crate::float_cmds::floating(d).is_some() {
        return Err("drop the floating selection before retouching".into());
    }
    if d.doc.quick_mask.is_some() {
        return Err("leave Quick Mask first: what you painted there becomes the selection Portrait Retouch uses".into());
    }
    if d.channel_view.target != crate::channel_cmds::ChannelTarget::Composite || crate::mask_view_cmds::current(d).is_some() {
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

#[derive(Debug, PartialEq)]
struct Target {
    doc: DocId,
    layer: LayerId,
    bounds: Rect,
    revision: u64,
    active_changes: u64,
    pixels: u64,
    selection: Option<u64>,
}

fn target(s: &Session) -> Result<Target> {
    enabled(s).map_err(refuse)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let layer = crate::active_layer_of(s).map_err(refuse)?;
    Ok(Target {
        doc: d.doc.id,
        layer: layer.id,
        bounds: d.doc.bounds(),
        revision: d.revision,
        active_changes: s.active_layer_changes(),
        pixels: layer.surface().ok_or_else(|| refuse("select a pixel layer"))?.generation(),
        selection: d.doc.selection.as_ref().map(|mask| mask.generation()),
    })
}

pub struct Review {
    offer: Offer,
    target: Target,
    pub label: String,
}

pub struct Enabled {
    grant: Grant<Target>,
    preview: Option<Preview>,
    pending: Option<Arc<()>>,
    pack: Pack,
    custom: Vec<Control>,
}

pub struct Job {
    layer: LayerId,
    bounds: Rect,
    params: Value,
    pass: Pass,
    grade: Option<Grade>,
    surface: Surface,
    selection: Option<Surface>,
    brush: craft_brush_pack::Brush,
    strokes: Vec<Vec<StrokePoint>>,
    cancellation: Cancellation,
    request: Arc<()>,
}

impl Job {
    pub fn render(self) -> std::result::Result<Preview, String> {
        let Self { layer, bounds, params, pass, grade, surface, selection, brush, strokes, cancellation, request } = self;
        let cancelled = || cancellation.is_cancelled();
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let scratch = photocraft_raster::spill::read_error_generation();
        let solid = selection.as_ref().and_then(Surface::known_solid_selection);
        let wanted = match &selection {
            Some(sel) => {
                sel.scratch_health()?;
                solid.unwrap_or_else(|| sel.content_bounds())
            }
            None => stroke_bounds(&strokes),
        };
        let area = wanted.intersect(&bounds);
        if area.is_empty() {
            return Err("The selection is outside the image.".into());
        }
        let (w, h) = (area.width() as usize, area.height() as usize);
        pass.admit(w, h)?;
        let paint = if strokes.is_empty() {
            None
        } else {
            Some(brush.coverage_until(w, h, &strokes, [area.x0 as f32, area.y0 as f32], cancelled).map_err(|e| brush_refusal(e).to_string())?)
        };
        let mut coverage = Vec::new();
        let mut pixels = Vec::new();
        let memory = "Not enough memory for a private preview. Choose a smaller area.";
        coverage.try_reserve_exact(w * h).map_err(|_| memory)?;
        pixels.try_reserve_exact(w * h).map_err(|_| memory)?;
        let mask = selection.as_ref().filter(|_| solid.is_none());
        for first in (0..h).step_by(64) {
            if cancelled() {
                return Err("Preview cancelled.".into());
            }
            let end = (first + 64).min(h);
            let rect = Rect::new(area.x0, area.y0 + first as i32, area.x1, area.y0 + end as i32);
            if let Some(sel) = mask {
                if sel.format().channels() != 1 {
                    return Err("Expected a single-channel selection.".into());
                }
                if sel.format().sample == SampleType::U8 {
                    let bytes = sel.try_to_interleaved(rect).map_err(|e| format!("Cannot read the selection. {e}"))?;
                    coverage.extend_from_slice(&bytes);
                } else {
                    let values = sel.try_read_region(rect).map_err(|e| format!("Cannot read the selection. {e}"))?;
                    coverage.extend(values.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                }
            } else {
                coverage.resize(w * end, 255);
            }
            pixels.resize(w * end, [0; 4]);
            surface.read_rgba8_into(rect, &mut pixels[w * first..]);
        }
        surface.region_health(area)?;
        photocraft_raster::spill::check_since(scratch)?;
        let output = pass.render_color(w, &pixels, &coverage, paint.as_ref(), grade.as_ref(), cancelled)?;
        Ok(Preview { layer, area, params, request, touched: output.touched, rgb: output.rgb, size: output.size, rgba: output.thumbnail })
    }
}

pub struct Preview {
    request: Arc<()>,
    layer: LayerId,
    area: Rect,
    touched: usize,
    rgb: Vec<[u8; 3]>,
    params: Value,
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

impl Preview {
    pub fn extent(&self) -> [f32; 4] {
        [self.area.x0 as f32, self.area.y0 as f32, self.area.width() as f32, self.area.height() as f32]
    }
}

pub(crate) struct Apply(Grant<Target>, Preview);

impl Review {
    pub fn package(&self) -> &Offer {
        &self.offer
    }

    pub fn enable(self, s: &Session) -> Result<Enabled> {
        let current = target(s)?;
        if current != self.target {
            return Err(refuse("the target changed. Import again to review the current selection"));
        }
        let grant = s.plugin_review.enable(&self.offer, current).map_err(refuse)?;
        let brushes = match self.offer.settings {
            Settings::Portrait { .. } => grant.portrait(&s.plugin_review, &self.target).map_err(refuse)?.brushes,
            Settings::Grade { .. } => None,
            _ => return Err(refuse("choose a Portrait or Grade package")),
        };
        let pack = match brushes {
            Some(pack) => pack,
            None => Pack::load(EXAMPLE_PACK, &HOST).map_err(brush_refusal)?,
        };
        Ok(Enabled { grant, preview: None, pending: None, pack, custom: self.offer.controls })
    }
}

impl Session {
    pub fn import_bundled_grade(&mut self) -> std::result::Result<Review, String> {
        self.plugin_review.import(Reference::Grade.bundled())?;
        self.review_portrait()
    }

    pub fn import_bundled_portrait(&mut self) -> std::result::Result<Review, String> {
        self.plugin_review.import(Reference::Portrait.bundled())?;
        self.review_portrait()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_portrait_file(&mut self, path: &std::path::Path) -> std::result::Result<Review, String> {
        self.plugin_review.import_file(path)?;
        self.review_portrait()
    }

    pub fn review_portrait(&self) -> std::result::Result<Review, String> {
        let offer = self.plugin_review.offer_one_of(&[Reference::Portrait, Reference::Grade], Capabilities::ALL)?;
        let target = target(self).map_err(|e| e.to_string())?;
        let d = self.active().ok_or("no document open")?;
        let label = format!("{} · {} · revision {}", d.doc.name, crate::active_layer_of(self)?.name, d.revision);
        Ok(Review { offer, target, label })
    }
}

impl Enabled {
    pub fn controls(&self, s: &Session) -> Result<Settings> {
        let current = target(s).inspect_err(|_| self.grant.cancel())?;
        self.grant.check(&s.plugin_review, &current).map_err(refuse)
    }

    pub fn brushes(&self) -> impl Iterator<Item = &str> {
        self.pack.brushes().iter().map(|b| b.name())
    }

    pub fn preview(&mut self, s: &Session, p: &Value) -> Result<&Preview> {
        let rendered = self.start(s, p)?.render().map_err(refuse)?;
        self.accept(s, rendered)
    }

    pub fn accept(&mut self, s: &Session, rendered: Preview) -> Result<&Preview> {
        if !self.pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, &rendered.request)) {
            return Err(refuse("preview request changed. Preview again"));
        }
        self.pending = None;
        self.grant.check(&s.plugin_review, &target(s)?).map_err(refuse)?;
        Ok(self.preview.insert(rendered))
    }

    pub fn package_controls(&self) -> &[Control] {
        &self.custom
    }

    pub fn start(&mut self, s: &Session, p: &Value) -> Result<Job> {
        let defaults: Vec<_> = self.custom.iter().map(|control| control.default).collect();
        self.start_with(s, p, &defaults)
    }

    pub fn start_with(&mut self, s: &Session, p: &Value, values: &[f32]) -> Result<Job> {
        self.preview = None;
        self.pending = None;
        if p.as_object().is_none_or(|fields| fields.keys().any(|key| !matches!(key.as_str(), "detail" | "tone" | "radius" | "strength" | "strokes" | "brush")))
        {
            return Err(bad("use only the package settings, brush and strokes for this selection"));
        }
        let current = target(s)?;
        let settings = self.grant.check(&s.plugin_review, &current).map_err(refuse)?;
        let req = request(p, settings)?;
        let layer = current.layer;
        let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
        let brush = match req.brush.as_deref() {
            Some(name) => self.pack.brush(name).map_err(brush_refusal)?,
            None => self.pack.brushes().first().ok_or_else(|| refuse("the pack contains no brushes"))?,
        };
        let (field, grade) = match settings {
            Settings::Grade { contrast, saturation, strength } => {
                let strength = number(p, "strength", f64::from(strength), 0.0, 1.0)? as f32;
                let table = self.grant.grade(&s.plugin_review, &current, values, Settings::Grade { contrast, saturation, strength }).map_err(refuse)?;
                (None, Some(table))
            }
            _ => (self.grant.field_with(&s.plugin_review, &current, values).map_err(refuse)?, None),
        };
        let pass = Pass { radius: req.radius, detail_gain: req.detail, tone_gain: req.tone, field };

        if doc.selection.is_none() && req.strokes.is_empty() {
            return Err(refuse("select the pixels first, or paint it in Quick Mask"));
        }
        let l = doc.layer(layer).ok_or(EngineError::NoLayer(layer))?;
        let name = &l.name;
        let LayerContent::Raster(surf) = &l.content else {
            return Err(refuse(format!("\"{name}\" is not a pixel layer: rasterize it first")));
        };
        let format = surf.format();
        if format.mode != ColorMode::Rgb || format.sample != SampleType::U8 {
            return Err(refuse(format!("\"{name}\" does not hold 8-bit RGB pixels")));
        }
        let request = Arc::new(());
        self.pending = Some(request.clone());
        Ok(Job {
            layer,
            bounds: doc.bounds(),
            params: p.clone(),
            pass,
            grade,
            surface: surf.clone(),
            selection: doc.selection.clone(),
            brush: brush.clone(),
            strokes: req.strokes,
            cancellation: self.grant.cancellation(),
            request,
        })
    }

    pub fn apply(self, s: &mut Session) -> Result<Value> {
        let preview = self.preview.ok_or_else(|| refuse("preview the current settings first"))?;
        let params = preview.params.clone();
        s.portrait_apply = Some(Apply(self.grant, preview));
        let result = s.execute(ID, params);
        s.portrait_apply = None;
        result
    }
}

pub(crate) fn preflight(s: &Session) -> Result<()> {
    let current = target(s)?;
    let Apply(grant, _) = s.portrait_apply.as_ref().ok_or_else(|| refuse("open Portrait Retouch, import a package and click Enable for this selection"))?;
    grant.check(&s.plugin_review, &current).map_err(refuse)?;
    Ok(())
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let Apply(grant, Preview { layer, area, touched, rgb, params, .. }) =
        s.portrait_apply.take().ok_or_else(|| refuse("enable and preview Portrait Retouch first"))?;
    if p != &params {
        return Err(refuse("settings changed. Preview again"));
    }
    let current = target(s)?;
    let label = if matches!(grant.check(&s.plugin_review, &current).map_err(refuse)?, Settings::Grade { .. }) { "Color Grade" } else { NAME };
    grant.finish(&s.plugin_review, &current).map_err(refuse)?;
    s.edit(label, move |doc, _| {
        let surf = doc.layer_mut(layer).and_then(|l| l.surface_mut()).ok_or(EngineError::NoLayer(layer))?;
        let n = surf.format().channels();
        let w = area.width() as usize;
        surf.try_write_rows_with(area, |y, x, dst| {
            let first = (y - area.y0) as usize * w + (x - area.x0) as usize;
            for (pixel, color) in dst.chunks_exact_mut(n).zip(&rgb[first..]) {
                pixel[..3].copy_from_slice(color);
            }
        })
        .map_err(|e| refuse(format!("cannot write the preview. {e}")))?;
        Ok(json!({ "layer": layer.0, "area": [area.x0, area.y0, area.x1, area.y1], "maskedPixels": touched }))
    })
}

/// The command spec.
pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Portrait Retouch or Color Grade…",
        menu: &["Filter", "Plugins"],
        shortcut: None,
        params: r##"{"detail":0..200=40,"tone":0..200=100,"radius":1..8=3,"strength":0..1?,"brush":string?,"strokes":json?}"##,
        enabled,
        run,
        journal: false,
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

    fn retouch(s: &mut Session, p: Value) -> Result<Value> {
        let mut enabled = s.import_bundled_portrait().map_err(refuse)?.enable(s)?;
        enabled.preview(s, &p)?;
        enabled.apply(s)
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
        retouch(&mut s, json!({"detail": 10})).unwrap();
        assert!(!s.journal.iter().any(|(id, _)| id == ID));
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
        retouch(&mut s, json!({"detail": 0, "brush": "hard-liner", "strokes": [[[5, 15, 1.0], [35, 15, 1.0]]]})).unwrap();
        let after = pixels(&s);
        assert!(roughness(&after, Rect::new(5, 14, 35, 17)) < roughness(&before, Rect::new(5, 14, 35, 17)));
        assert_eq!(after[..3 * W as usize * 5], before[..3 * W as usize * 5], "rows far from the stroke stay");
    }

    #[test]
    fn selection_undo_and_reimport_retire_private_previews() {
        let mut s = session(8);
        s.execute("select.all", json!({})).unwrap();
        let before = pixels(&s);
        assert!(s.execute(ID, json!({})).is_err());
        for reimport in [false, true] {
            let mut enabled = s.import_bundled_portrait().unwrap().enable(&s).unwrap();
            enabled.preview(&s, &json!({})).unwrap();
            assert_eq!(pixels(&s), before);
            if reimport {
                s.import_bundled_portrait().unwrap();
            } else {
                s.execute("select.rect", json!({"x":1,"y":1,"width":10,"height":10})).unwrap();
                s.execute("edit.undo", json!({})).unwrap();
            }
            assert!(enabled.apply(&mut s).is_err());
            assert_eq!(pixels(&s), before);
        }
    }

    #[test]
    fn unsupported_inputs_are_refused_with_a_reason() {
        let mut s = session(8);
        let err = retouch(&mut s, json!({})).unwrap_err().to_string();
        assert!(err.contains("select"), "{err}");
        let err = retouch(&mut s, json!({"strokes": [[[5, 5, 1.0]]], "brush": "sponge"})).unwrap_err().to_string();
        assert!(err.contains("sponge"), "{err}");
        let mut s = session(16);
        s.execute("select.all", json!({})).unwrap();
        let err = retouch(&mut s, json!({})).unwrap_err().to_string();
        assert!(err.contains("8-bit RGB"), "{err}");
    }
}
