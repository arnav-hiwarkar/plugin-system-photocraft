#[cfg(not(target_arch = "wasm32"))]
pub mod art;
pub mod card;
pub mod fusion;
pub mod guides;
#[cfg(not(target_arch = "wasm32"))]
pub mod inspection;
pub mod matte;
pub mod mix;
mod native_optics;
#[cfg(not(target_arch = "wasm32"))]
pub mod place;
pub use native_optics::{HighlightReview, LinearRange, RangeProof};

use crate::color_cmds::ColorExt;
use craft_brush_pack::{EXAMPLE_PACK, Pack, StrokePoint};
use craft_plugin_lab::optics::Primaries;
use craft_plugin_lab::{
    mend::{Mend, Sample},
    portrait::{Output as ColorOutput, Pass, Selection},
};
use craft_plugin_review::{Adapter, BoundProgram, Cancellation, Grant, Offer, reference::Reference};
pub use craft_plugin_review::{Control, PreviewTask, Settings, color_panel, control_panel, control_widget, preference_panel};
#[cfg(not(target_arch = "wasm32"))]
pub use craft_plugin_review::{
    library, library_panel,
    output::Destination as StrokeDestination,
    preferences::files::{Files as PresetFiles, Picker as PresetPicker},
    preset_files,
};
use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::{BlendMode, DocId, Layer, LayerContent, LayerId, PixelFormat};
use photocraft_geom::{Rect, TILE_SIZE, TileCoord};
use photocraft_raster::Surface;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    if !matches!(settings, Settings::Mend { .. }) && (p.get("reach").is_some() || p.get("texture").is_some()) {
        return Err(bad("reach and texture require Mend"));
    }
    let (radius, detail_gain, tone_gain) = match settings {
        Settings::Portrait { radius, detail_gain, tone_gain } if p.get("strength").is_none() => (radius, detail_gain, tone_gain),
        Settings::Grade { .. } | Settings::Mend { .. } if ["detail", "tone", "radius"].iter().all(|key| p.get(*key).is_none()) => (1, 1.0, 1.0),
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

/// Menu state for package review on an editable RGB raster.
fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if crate::float_cmds::floating(d).is_some() {
        return Err("drop the floating selection before retouching".into());
    }
    if d.doc.quick_mask.is_some() {
        return Err("leave Quick Mask first: what you painted there becomes the selection this package uses".into());
    }
    if d.channel_view.target != crate::channel_cmds::ChannelTarget::Composite || crate::mask_view_cmds::current(d).is_some() {
        return Err("Select the composite pixel layer for plugins".into());
    }
    if d.doc.mode != ColorMode::Rgb {
        return Err("Choose an RGB image for plugins.".into());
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

#[derive(Clone, Debug, PartialEq)]
struct Target {
    format: PixelFormat,
    doc: DocId,
    profile: Option<OpticalProfile>,
    layer: LayerId,
    bounds: Rect,
    revision: u64,
    active_changes: u64,
    pixels: u64,
    selection: Option<u64>,
    chosen: [Option<(LayerId, u64)>; 2],
}

fn plain_rgb(layer: &Layer) -> Result<&Surface> {
    if let LayerContent::Raster(surface) = &layer.content
        && surface.format().mode == ColorMode::Rgb
        && surface.format().sample == SampleType::U8
    {
        return Ok(surface);
    }
    Err(refuse("Choose a plain 8-bit RGB pixel layer."))
}

#[derive(Clone, Debug, PartialEq)]
enum OpticalProfile {
    Embedded(Arc<Vec<u8>>),
    Working(craft_cms::Builtin),
}

impl OpticalProfile {
    fn primaries(&self, depth: SampleType) -> Result<Primaries> {
        use craft_cms::Builtin;
        let parsed;
        let profile = match self {
            Self::Embedded(bytes) => {
                parsed = crate::color_cmds::profile_from_bytes(bytes).map_err(|_| refuse("The embedded RGB profile could not be read."))?;
                parsed.as_ref()
            }
            Self::Working(space) => space.profile(),
        };
        if depth == SampleType::F32 {
            if matches!(self, Self::Embedded(_)) && profile.same_colors(Builtin::LinearSrgb.profile()) {
                return Ok(Primaries::Rec709);
            }
            return Err(refuse("32-bit optics requires an embedded linear sRGB profile."));
        }
        if profile.same_colors(Builtin::Srgb.profile()) {
            Ok(Primaries::Rec709)
        } else if profile.same_colors(Builtin::DisplayP3.profile()) {
            Ok(Primaries::DisplayP3)
        } else {
            Err(refuse("Use an sRGB or Display P3 document for optics."))
        }
    }
}

fn target(s: &Session, references: [Option<LayerId>; 2], optics: bool) -> Result<Target> {
    enabled(s).map_err(refuse)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let layer = crate::active_layer_of(s).map_err(refuse)?;
    let format = layer.surface().ok_or_else(|| refuse("Select a pixel layer."))?.format();
    if format.mode != ColorMode::Rgb || format.sample != d.doc.depth {
        return Err(refuse("Choose an RGB raster matching the document depth."));
    }
    if format.sample != SampleType::U8 && !optics {
        return Err(refuse("This package requires 8-bit RGB. Use an optical Grade for higher depths."));
    }
    let mut chosen = [None; 2];
    if references[1].is_some() && (references[0].is_none() || references[0] == references[1]) {
        return Err(refuse("Choose two different reference layers."));
    }
    if references[0].is_some() {
        flat_target(s, layer.id)?;
        plain_rgb(layer)?;
    }
    for (slot, id) in chosen.iter_mut().zip(references) {
        let Some(id) = id else { continue };
        if id == layer.id {
            return Err(refuse("Choose a different reference layer."));
        }
        flat_target(s, id)?;
        let source = d.doc.layer(id).ok_or(EngineError::NoLayer(id))?;
        *slot = Some((id, plain_rgb(source)?.generation()));
    }
    let profile = if !optics {
        None
    } else if let Some(bytes) = &d.doc.icc_profile {
        Some(OpticalProfile::Embedded(bytes.clone()))
    } else if format.sample == SampleType::F32 {
        return Err(refuse("32-bit optics requires an embedded linear sRGB profile."));
    } else {
        let space = s
            .color()
            .working_space_spec(ColorMode::Rgb)
            .and_then(craft_cms::Builtin::from_id)
            .ok_or_else(|| refuse("For untagged optics, choose built-in sRGB or Display P3 as the RGB working space."))?;
        Some(OpticalProfile::Working(space))
    };
    Ok(Target {
        format,
        profile,
        chosen,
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
    space: Option<Primaries>,
    offer: Offer,
    target: Target,
    pub label: String,
    copy_allowed: bool,
    references: Vec<(LayerId, u64, String)>,
}

pub struct Enabled {
    depth: SampleType,
    space: Option<Primaries>,
    grant: Grant<Target>,
    references: [Option<LayerId>; 2],
    preview: Option<Preview>,
    pending: Option<Arc<AtomicBool>>,
    display_key: Option<u64>,
    pack: Pack,
    offer: Offer,
    copy: bool,
}

enum Operation {
    Color(Pass, Option<BoundProgram>),
    Repair(Mend),
}

enum Replacement {
    NativeDraft { linear: Vec<[f32; 4]>, values: Vec<f32> },
    Draft { rgb: Vec<[u8; 3]>, values: Vec<f32> },
    Correction(Surface),
    Pixels(Surface),
    Repair(Surface),
}

fn flat_target(s: &Session, id: LayerId) -> Result<()> {
    require_selection(s)?;
    visible_target(s, id)
}

fn require_selection(s: &Session) -> Result<()> {
    if s.active().ok_or(EngineError::NoDocument)?.doc.selection.is_none() {
        return Err(refuse("Make a selection first."));
    }
    Ok(())
}

fn visible_target(s: &Session, id: LayerId) -> Result<()> {
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    let Some(index) = doc.layers.iter().position(|layer| layer.id == id) else {
        return Err(refuse("Choose a layer outside groups and frames"));
    };
    if !plain_visible(&doc.layers[index], doc.layers.get(index + 1)) {
        return Err(refuse("Choose a visible, unmasked Normal pixel layer at full opacity, without clipping or layer styles"));
    }
    Ok(())
}

fn reference_layers(doc: &photocraft_doc::Document, target: LayerId) -> Vec<(LayerId, u64, String)> {
    let mut references = Vec::new();
    for (index, layer) in doc.layers.iter().enumerate().rev() {
        if layer.id != target
            && plain_visible(layer, doc.layers.get(index + 1))
            && let Ok(surface) = plain_rgb(layer)
        {
            references.push((layer.id, surface.generation(), format!("{} (#{})", layer.name, layer.id.0)));
        }
    }
    references
}

fn plain_visible(layer: &Layer, above: Option<&Layer>) -> bool {
    layer.visible
        && !layer.clipped
        && !above.is_some_and(|above| above.clipped)
        && layer.mask.is_none()
        && layer.vector_mask.is_none()
        && layer.frame.is_none()
        && layer.video.is_none()
        && layer.blend == BlendMode::Normal
        && layer.opacity == 1.0
        && layer.fill_opacity == 1.0
        && layer.excluded_channels == 0
        && layer.blend_if == Default::default()
        && layer.advanced == Default::default()
        && !(layer.effects.enabled && !layer.effects.items.is_empty())
}

fn copy_target(s: &Session, id: LayerId) -> Result<()> {
    require_selection(s)?;
    unlinked_target(s, id)
}

fn unlinked_target(s: &Session, id: LayerId) -> Result<()> {
    visible_target(s, id)?;
    let layer = crate::active_layer_of(s).map_err(refuse)?;
    if layer.id != id || layer.link_group.is_some() {
        return Err(refuse("Choose an unlinked pixel layer to make a separate copy."));
    }
    Ok(())
}

fn color_surface(source: &Surface, area: Rect, output: &ColorOutput, cancelled: impl Fn() -> bool) -> std::result::Result<Surface, String> {
    let mut surface = source.snapshot_tiles(Rect::EMPTY);
    let rgb = &output.rgb;
    let channels = surface.format().channels();
    let width = area.width() as usize;
    if channels < 3 || rgb.len() != width * area.height() as usize {
        return Err("Invalid RGB result.".into());
    }
    if output.changed == 0 {
        return Ok(surface);
    }
    let mut runs: Vec<Rect> = Vec::new();
    for key in area.tiles() {
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let tile = key.rect();
        let rect = tile.intersect(&area);
        let left = (rect.x0 - area.x0) as usize;
        let right = (rect.x1 - area.x0) as usize;
        let original = source.tile(key);
        let mut bytes = None;
        let mut changed = false;
        for y in rect.y0..rect.y1 {
            let row = (y - area.y0) as usize;
            let Some(span) = output.changed_columns(row..row + 1) else { continue };
            if span.end <= left || span.start >= right {
                continue;
            }
            if span.start >= left || span.end <= right {
                changed = true;
                break;
            }
            let colors = &rgb[row * width + left..row * width + right];
            changed = if let Some(original) = original {
                if bytes.is_none() {
                    bytes = Some(original.try_bytes()?);
                }
                let offset = ((y - tile.y0) * TILE_SIZE + (rect.x0 - tile.x0)) as usize * channels;
                bytes.as_deref().is_some_and(|data| data[offset..].chunks_exact(channels).zip(colors).any(|(pixel, color)| pixel[..3] != color[..]))
            } else {
                colors.iter().any(|color| source.default_bytes()[..3] != color[..])
            };
            if changed {
                break;
            }
        }
        if changed {
            if let Some(last) = runs.last_mut()
                && last.y0 == rect.y0
                && last.x1 == rect.x0
            {
                last.x1 = rect.x1;
            } else {
                runs.push(rect);
            }
        }
    }
    for rect in runs {
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        surface.put_tiles(rect.tiles().filter_map(|key| source.tile(key).map(|tile| (key, Arc::clone(tile)))));
        surface
            .try_write_rows_with(rect, |y, x, dst| {
                let row = (y - area.y0) as usize;
                let Some(columns) = output.changed_columns(row..row + 1) else { return };
                let offset = (x - area.x0) as usize;
                let start = offset.max(columns.start);
                let stop = (offset + dst.len() / channels).min(columns.end);
                if start >= stop {
                    return;
                }
                let pixels = &mut dst[(start - offset) * channels..(stop - offset) * channels];
                for (pixel, color) in pixels.chunks_exact_mut(channels).zip(&rgb[row * width + start..]) {
                    pixel[..3].copy_from_slice(color);
                }
            })
            .map_err(|e| format!("Cannot stage the preview. {e}"))?;
    }
    surface.region_health(area)?;
    Ok(surface)
}

fn repair_surface(area: Rect, samples: &[Sample], cancelled: impl Fn() -> bool) -> std::result::Result<Surface, String> {
    let mut surface = Surface::new(PixelFormat::RGBA8);
    let coord = |sample: &Sample| TileCoord::containing(area.x0 + i32::from(sample.x), area.y0 + i32::from(sample.y));
    let mut tiles = 0;
    for group in samples.chunk_by(|a, b| coord(a) == coord(b)) {
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let key = coord(&group[0]);
        if surface.tile(key).is_none() {
            tiles += 1;
            if tiles > 384 {
                return Err("The repair spans too many tiles. Paint a smaller area.".into());
            }
        }
        let tile = surface.try_tile_mut(key).map_err(|e| format!("Cannot prepare the Mend layer. {e}"))?;
        let mut bytes = tile.bytes_mut();
        let rect = key.rect();
        for sample in group {
            let x = area.x0 + i32::from(sample.x) - rect.x0;
            let y = area.y0 + i32::from(sample.y) - rect.y0;
            let at = 4 * (y * TILE_SIZE + x) as usize;
            bytes[at..at + 4].copy_from_slice(&sample.rgba);
        }
    }
    surface.region_health(area)?;
    Ok(surface)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    Cpu,
    Tune,
    TryGpu,
    Compare,
}

#[derive(Clone, Copy, Debug)]
pub enum Parity {
    CpuOnlyForSize,
    Mismatch,
    Linear { differing: usize, peak: f32 },
    Compared { differing: usize, max_delta: u8 },
}

fn compare_rgb(gpu: &[[u8; 3]], cpu: &[[u8; 3]], detailed: bool, cancelled: impl Fn() -> bool) -> std::result::Result<Parity, String> {
    if gpu.len() != cpu.len() {
        return Ok(Parity::Mismatch);
    }
    let mut differing = 0;
    let mut max_delta = 0;
    for (a, b) in gpu.chunks(4096).zip(cpu.chunks(4096)) {
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        if a.as_flattened() == b.as_flattened() {
            continue;
        }
        if !detailed {
            return Ok(Parity::Mismatch);
        }
        for (a, b) in a.iter().zip(b) {
            if a != b {
                differing += 1;
                for (left, right) in a.iter().zip(b) {
                    max_delta = max_delta.max(left.abs_diff(*right));
                }
            }
        }
    }
    Ok(Parity::Compared { differing, max_delta })
}

#[derive(Clone)]
pub struct ReferencePreview {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

fn reference_preview(pixels: &[[u8; 4]], width: usize, height: usize) -> ReferencePreview {
    let step = width.max(height).div_ceil(144);
    let size = [width.div_ceil(step), height.div_ceil(step)];
    let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
    for row in pixels.chunks_exact(width).step_by(step) {
        for pixel in row.iter().step_by(step) {
            rgba.extend_from_slice(pixel);
        }
    }
    ReferencePreview { size, rgba }
}

enum Input {
    Native(native_optics::Samples),
    Color(Box<Selection>),
    Repair { pixels: Vec<[u8; 4]>, coverage: Vec<u8> },
}

struct Frozen {
    area: Rect,
    input: Input,
    donors: Vec<ReferencePreview>,
    paint: Option<Paint>,
}

struct Paint {
    brush: craft_brush_pack::Brush,
    strokes: Vec<Vec<StrokePoint>>,
    mask: craft_brush_pack::Mask,
}

pub struct Job {
    hdr: Option<crate::proof_sim::HdrPreview>,
    space: Option<Primaries>,
    budget: Option<craft_plugin_review::PortraitBudget>,
    mode: RenderMode,
    values: Vec<f32>,
    draft: Option<Vec<[u8; 3]>>,
    native_draft: Option<Vec<[f32; 4]>>,
    display: Option<Arc<craft_cms::Transform>>,
    layer: LayerId,
    bounds: Rect,
    params: Value,
    operation: Operation,
    frozen: Option<Frozen>,
    surface: Surface,
    references: [Option<Surface>; 2],
    donor_count: usize,
    selection: Option<Surface>,
    solid: Option<Rect>,
    brush: craft_brush_pack::Brush,
    strokes: Vec<Vec<StrokePoint>>,
    cancellation: Cancellation,
    request: Arc<AtomicBool>,
}

impl Job {
    pub fn use_native_display(&mut self, transform: &mut Option<Arc<craft_cms::Transform>>) {
        if self.surface.format().sample != SampleType::U8 {
            self.display = transform.take();
        }
    }

    #[must_use]
    pub fn with_gpu_preview(mut self) -> Self {
        if self.draft.is_none()
            && self.native_draft.is_none()
            && matches!(&self.operation, Operation::Color(pass, grade) if pass.field.is_some() || grade.is_some())
        {
            self.mode = RenderMode::TryGpu;
        }
        self
    }

    #[must_use]
    pub fn with_gpu_draft(self) -> Self {
        let mut job = self.with_gpu_preview();
        if job.mode == RenderMode::TryGpu {
            job.mode = RenderMode::Tune;
        }
        job
    }

    #[must_use]
    pub fn with_gpu_comparison(self) -> Self {
        let mut job = self.with_gpu_preview();
        if job.mode == RenderMode::TryGpu {
            job.mode = RenderMode::Compare;
        }
        job
    }

    pub fn render_interruptible(mut self, stop: Arc<AtomicBool>) -> std::result::Result<Preview, String> {
        self.cancellation = self.cancellation.for_request(stop)?;
        self.render()
    }

    pub fn render(self) -> std::result::Result<Preview, String> {
        let Self {
            hdr,
            space,
            budget,
            layer,
            bounds,
            params,
            operation,
            frozen,
            surface,
            references,
            donor_count,
            selection,
            solid,
            brush,
            strokes,
            cancellation,
            request,
            mode,
            values,
            draft,
            native_draft,
            display,
        } = self;
        let cancelled = || request.load(Ordering::Acquire) || cancellation.is_cancelled();
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let scratch = photocraft_raster::spill::read_error_generation();
        let wanted = match (&frozen, &selection) {
            (Some(cached), _) => cached.area,
            (None, Some(sel)) => {
                sel.scratch_health()?;
                sel.content_bounds()
            }
            (None, None) => solid.unwrap_or_else(|| stroke_bounds(&strokes)),
        };
        let area = wanted.intersect(&bounds);
        if area.is_empty() {
            return Err("The selection is outside the image.".into());
        }
        let (w, h) = (area.width() as usize, area.height() as usize);
        if let Some(budget) = budget {
            let estimate = budget.estimate([w as u32, h as u32])?;
            if !estimate.fits() {
                return Err(estimate.to_string());
            }
        }
        if donor_count == 2 && w.checked_mul(h).is_none_or(|n| n > 2_097_152) {
            return Err("Choose a selection with a bounding rectangle of at most 2,097,152 pixels for two reference layers.".into());
        }
        if donor_count > 0 && w.checked_mul(h).is_none_or(|n| n > 4_194_304) {
            return Err("Choose a selection with a bounding rectangle of at most 4,194,304 pixels for a reference layer.".into());
        }
        match &operation {
            Operation::Color(pass, program) => {
                pass.admit(w, h)?;
                if program.as_ref().and_then(BoundProgram::optics).is_some() {
                    craft_plugin_lab::optics::Stack::admit(w, h)?;
                    if surface.format().sample != SampleType::U8 && (w * h > 2_097_152 || area.tile_count() > 128) {
                        return Err("Choose at most 2,097,152 pixels across at most 128 tiles for high-depth optics.".into());
                    }
                }
            }
            Operation::Repair(mend) => mend.admit(w, h)?,
        }
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let (mut input, mut donors, previous_paint) = match frozen {
            Some(cached) => (Some(cached.input), cached.donors, cached.paint),
            None => (None, Vec::new(), None),
        };
        let mut paint = if strokes.is_empty() {
            None
        } else if let Some(previous) = previous_paint.filter(|p| p.brush == brush && p.strokes == strokes) {
            Some(previous.mask)
        } else {
            Some(brush.coverage_until(w, h, &strokes, [area.x0 as f32, area.y0 as f32], cancelled).map_err(|e| brush_refusal(e).to_string())?)
        };
        if surface.format().sample != SampleType::U8 {
            let Operation::Color(_, Some(program)) = &operation else {
                return Err("Higher depths require an optical Grade.".into());
            };
            let cached = match input {
                Some(Input::Native(samples)) => Some(samples),
                None => None,
                _ => return Err("Preview operation changed.".into()),
            };
            let native = native_optics::Crop {
                surface: &surface,
                display,
                hdr,
                area,
                selection: selection.as_ref(),
                paint: paint.as_ref(),
                space: space.ok_or("Review the optical profile.")?,
                stack: program.optics().ok_or("Higher depths require an optical Grade.")?,
            }
            .render(cached, mode, native_draft, values, cancelled)?;
            photocraft_raster::spill::check_since(scratch)?;
            if cancelled() {
                return Err("Preview cancelled.".into());
            }
            return Ok(Preview {
                layer,
                area,
                params,
                request,
                cancellation,
                touched: native.touched,
                changed: native.changed,
                replacement: native.replacement,
                size: native.size,
                rgba: native.after,
                before: native.before,
                closeup: native.closeup,
                native_change: native.change,
                range_proof: native.range_proof,
                highlights: native.highlights,
                frozen: Some(Input::Native(native.samples)),
                paint: paint.map(|mask| Paint { brush, strokes, mask }),
                backend: native.backend,
                parity: native.parity,
                donors,
            });
        }
        let mut coverage = Vec::new();
        let mut pixels = Vec::new();
        let mut samples = references.each_ref().map(|source| source.as_ref().map(|_| Vec::new()));
        if input.is_none() {
            let memory = "Not enough memory for a private preview. Choose a smaller area.";
            coverage.try_reserve_exact(w * h).map_err(|_| memory)?;
            pixels.try_reserve_exact(w * h).map_err(|_| memory)?;
            for samples in samples.iter_mut().flatten() {
                samples.try_reserve_exact(w * h).map_err(|_| memory)?;
            }
            let mask = selection.as_ref();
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
                        sel.try_append_interleaved(rect, &mut coverage).map_err(|e| format!("Cannot read the selection. {e}"))?;
                    } else {
                        let values = sel.try_read_region(rect).map_err(|e| format!("Cannot read the selection. {e}"))?;
                        coverage.extend(values.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                    }
                } else {
                    coverage.resize(w * end, 255);
                }
                if cancelled() {
                    return Err("Preview cancelled.".into());
                }
                pixels.resize(w * end, [0; 4]);
                surface.read_rgba8_into(rect, &mut pixels[w * first..]);
                for (source, samples) in references.iter().zip(&mut samples) {
                    let (Some(source), Some(samples)) = (source, samples) else { continue };
                    if cancelled() {
                        return Err("Preview cancelled.".into());
                    }
                    samples.resize(w * end, [0; 4]);
                    let band = &mut samples[w * first..];
                    source.read_rgba8_into(rect, band);
                    for (sample, &weight) in band.iter_mut().zip(&coverage[w * first..]) {
                        if weight == 0 || sample[3] == 0 {
                            *sample = [0; 4];
                        }
                    }
                }
            }
            surface.region_health(area)?;
            photocraft_raster::spill::check_since(scratch)?;
        }
        for source in references.iter().flatten() {
            if cancelled() {
                return Err("Preview cancelled.".into());
            }
            source.region_health(area)?;
            photocraft_raster::spill::check_since(scratch)?;
        }
        drop((selection, references));
        let mut before = Vec::new();
        let mut backend = PreviewBackend::Cpu;
        let mut parity = None;
        let mut closeup = None;
        let (touched, changed, replacement, size, rgba) = match operation {
            Operation::Color(pass, program) => {
                let optics = program.as_ref().and_then(BoundProgram::optics);
                let grade = program.as_ref().filter(|_| optics.is_none()).map(BoundProgram::grade).transpose()?;
                let mut selection = match input.take() {
                    Some(Input::Color(cached)) => cached,
                    Some(Input::Native(_) | Input::Repair { .. }) => return Err("Preview operation changed.".into()),
                    None => {
                        let mut selection = Selection::from_rgba8(w, pixels, coverage)?;
                        for donor in samples.iter().flatten() {
                            if cancelled() {
                                return Err("Preview cancelled.".into());
                            }
                            donors.push(reference_preview(donor, w, h));
                        }
                        let [first, second] = samples;
                        if let Some(pixels) = first {
                            selection = selection.with_reference(pixels)?;
                        }
                        if let Some(pixels) = second {
                            selection = selection.with_second_reference(pixels)?;
                        }
                        Box::new(selection)
                    }
                };
                let optical = match optics {
                    Some(stack) => Some((stack, space.ok_or("Review the document profile for optics.")?)),
                    None => None,
                };
                let cpu_render = |selection: &mut Selection| match optical {
                    Some((stack, space)) => selection.render_optics_masked(stack, paint.as_ref(), space, cancelled),
                    None => selection.render(&pass, paint.as_ref(), grade.as_ref(), cancelled),
                };
                let mut output = if mode == RenderMode::Cpu {
                    cpu_render(&mut selection)?
                } else if w * h > 2_097_152 {
                    parity = Some(Parity::CpuOnlyForSize);
                    cpu_render(&mut selection)?
                } else {
                    backend = PreviewBackend::CpuFallback;
                    #[cfg(all(feature = "plugin-gpu", not(target_arch = "wasm32")))]
                    {
                        let gpu = &craft_pixel_gpu::Gpu;
                        let attempt = match optical {
                            Some((stack, space)) => selection.render_optics_using(stack, paint.as_ref(), space, Some(gpu), cancelled),
                            None => selection.render_using(&pass, paint.as_ref(), grade.as_ref(), Some(gpu), cancelled),
                        };
                        match attempt {
                            Ok(output) => output,
                            Err(_) if cancelled() => return Err("Preview cancelled.".into()),
                            Err(_) => cpu_render(&mut selection)?,
                        }
                    }
                    #[cfg(any(not(feature = "plugin-gpu"), target_arch = "wasm32"))]
                    cpu_render(&mut selection)?
                };
                if cancelled() {
                    return Err("Preview cancelled.".into());
                }
                let verifying = draft.is_some();
                let provisional = output.accelerated && mode == RenderMode::Tune;
                if provisional {
                    backend = PreviewBackend::Provisional;
                } else if output.accelerated {
                    backend = PreviewBackend::Gpu;
                    let cpu = cpu_render(&mut selection)?;
                    let comparison = compare_rgb(&output.rgb, &cpu.rgb, mode == RenderMode::Compare, cancelled)?;
                    if !matches!(comparison, Parity::Compared { differing: 0, .. }) {
                        backend = PreviewBackend::CpuFallback;
                    }
                    output = cpu;
                    parity = Some(comparison);
                } else if mode == RenderMode::Cpu
                    && let Some(rgb) = draft
                {
                    let comparison = compare_rgb(&rgb, &output.rgb, true, cancelled)?;
                    backend = if matches!(comparison, Parity::Compared { differing: 0, .. }) { PreviewBackend::Gpu } else { PreviewBackend::CpuFallback };
                    parity = Some(comparison);
                }
                closeup = selection.comparison(&output, 92);
                if selection.reusable() {
                    input = Some(Input::Color(selection));
                } else {
                    drop(selection);
                }
                let replacement = if provisional {
                    Replacement::Draft { rgb: output.rgb, values }
                } else {
                    let staged = color_surface(&surface, area, &output, cancelled)?;
                    if verifying && backend == PreviewBackend::CpuFallback { Replacement::Correction(staged) } else { Replacement::Pixels(staged) }
                };
                before = output.before;
                photocraft_raster::spill::check_since(scratch)?;
                (output.touched, output.changed, replacement, output.size, output.thumbnail)
            }
            Operation::Repair(mend) => {
                drop(surface);
                match input.take() {
                    Some(Input::Repair { pixels: original, coverage: mask }) => (pixels, coverage) = (original, mask),
                    Some(Input::Native(_) | Input::Color(_)) => return Err("Preview operation changed.".into()),
                    None => {}
                }
                let patch = mend.render(w, &pixels, &coverage, paint.as_ref(), cancelled)?;
                if cancelled() {
                    return Err("Preview cancelled.".into());
                }
                if let Some(point) = strokes.last().and_then(|stroke| stroke.last()) {
                    closeup = comparison(area, &pixels, &coverage, &patch.samples, *point);
                }
                if pixels.capacity().max(coverage.capacity()) <= 1_048_576 {
                    input = Some(Input::Repair { pixels, coverage });
                } else {
                    drop((pixels, coverage, paint.take()));
                }
                let repair = repair_surface(area, &patch.samples, cancelled)?;
                photocraft_raster::spill::check_since(scratch)?;
                (patch.samples.len(), patch.samples.len(), Replacement::Repair(repair), patch.size, patch.thumbnail)
            }
        };
        if cancelled() {
            return Err("Preview cancelled.".into());
        }
        let paint = paint.filter(|_| input.is_some()).map(|mask| Paint { brush, strokes, mask });
        Ok(Preview {
            layer,
            area,
            params,
            request,
            cancellation,
            touched,
            changed,
            replacement,
            size,
            rgba,
            before,
            closeup,
            native_change: None,
            range_proof: None,
            highlights: None,
            frozen: input,
            paint,
            backend,
            parity,
            donors,
        })
    }
}

fn comparison(area: Rect, pixels: &[[u8; 4]], mask: &[u8], samples: &[Sample], focus: StrokePoint) -> Option<([usize; 2], Vec<u8>)> {
    let width = area.width() as usize;
    let height = area.height() as usize;
    let (w, h) = (width.min(92), height.min(92));
    let x = (focus.x - area.x0 as f32) as usize;
    let y = (focus.y - area.y0 as f32) as usize;
    let mark = samples.iter().min_by_key(|s| x.abs_diff(s.x as usize) + y.abs_diff(s.y as usize))?;
    let left = (mark.x as usize).saturating_sub(w / 2).min(width - w);
    let top = (mark.y as usize).saturating_sub(h / 2).min(height - h);
    let mut result = vec![0u8; w * h * 8];
    for row in 0..h {
        for col in 0..w {
            let i = (top + row) * width + left + col;
            if mask[i] == 0 {
                continue;
            }
            let at = 4 * (row * 2 * w + col);
            result[at..at + 4].copy_from_slice(&pixels[i]);
            result[at + 4 * w..at + 4 * w + 4].copy_from_slice(&pixels[i]);
        }
    }
    let first = samples.partition_point(|s| (s.y as usize) < top);
    for sample in samples[first..].iter().take_while(|s| (s.y as usize) < top + h) {
        let col = sample.x as usize;
        if !(left..left + w).contains(&col) {
            continue;
        }
        let at = 4 * ((sample.y as usize - top) * 2 * w + w + col - left);
        let alpha = u16::from(sample.rgba[3]);
        for (channel, &value) in result[at..at + 3].iter_mut().zip(&sample.rgba) {
            *channel = ((u16::from(*channel) * (255 - alpha) + u16::from(value) * alpha + 127) / 255) as u8;
        }
    }
    Some(([2 * w, h], result))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewBackend {
    CpuRemix,
    Provisional,
    Cpu,
    Gpu,
    CpuFallback,
}

#[derive(Clone, Copy)]
pub struct NativeChange {
    pub position: [i32; 2],
    pub before: [f32; 4],
    pub after: [f32; 4],
}

pub struct Preview {
    cancellation: Cancellation,
    pub highlights: Option<HighlightReview>,
    pub range_proof: Option<RangeProof>,
    pub native_change: Option<NativeChange>,
    pub donors: Vec<ReferencePreview>,
    pub backend: PreviewBackend,
    pub parity: Option<Parity>,
    request: Arc<AtomicBool>,
    layer: LayerId,
    area: Rect,
    touched: usize,
    pub changed: usize,
    replacement: Replacement,
    params: Value,
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    pub before: Vec<u8>,
    frozen: Option<Input>,
    paint: Option<Paint>,
    pub closeup: Option<([usize; 2], Vec<u8>)>,
}

impl Preview {
    pub fn is_provisional(&self) -> bool {
        matches!(self.replacement, Replacement::Draft { .. } | Replacement::NativeDraft { .. })
    }

    pub fn needs_review(&self) -> bool {
        matches!(self.replacement, Replacement::Correction(_))
    }

    pub fn extent(&self) -> [f32; 4] {
        [self.area.x0 as f32, self.area.y0 as f32, self.area.width() as f32, self.area.height() as f32]
    }
}

pub(crate) struct Apply(Grant<Target>, Preview, bool, [Option<LayerId>; 2], bool);

impl Review {
    pub fn package(&self) -> &Offer {
        &self.offer
    }

    pub fn references(&self) -> impl Iterator<Item = &str> {
        self.references.iter().map(|(_, _, label)| label.as_str())
    }

    pub fn choose_reference(&mut self, index: usize) -> Result<()> {
        self.choose(0, index)
    }

    pub fn choose_second_reference(&mut self, index: usize) -> Result<()> {
        self.choose(1, index)
    }

    fn choose(&mut self, slot: usize, index: usize) -> Result<()> {
        self.target.chosen[slot] = None;
        if ![self.offer.required.reference, self.offer.required.second_reference][slot] {
            return Err(refuse("This package did not request that reference."));
        }
        let &(id, generation, _) = self.references.get(index).ok_or_else(|| refuse("Choose a listed reference layer."))?;
        if self.target.chosen.iter().flatten().any(|&(other, _)| other == id) {
            return Err(refuse("Choose two different reference layers."));
        }
        self.target.chosen[slot] = Some((id, generation));
        Ok(())
    }

    pub fn can_copy(&self) -> bool {
        self.copy_allowed
    }

    pub fn enable(self, s: &Session) -> Result<Enabled> {
        self.enable_for(s, false)
    }

    pub fn enable_for(self, s: &Session, copy: bool) -> Result<Enabled> {
        if copy {
            if !self.copy_allowed {
                return Err(refuse("Review an eligible layer before requesting a copy."));
            }
            copy_target(s, self.target.layer)?;
        }
        let references = self.target.chosen.map(|choice| choice.map(|(id, _)| id));
        if [self.offer.required.reference, self.offer.required.second_reference] != references.map(|id| id.is_some()) {
            return Err(refuse("Choose each requested reference layer before enabling."));
        }
        let current = target(s, references, self.offer.required.optics)?;
        if current != self.target {
            return Err(refuse("the target changed. Import again to review the current selection"));
        }
        let grant = s.plugin_review.enable(&self.offer, current).map_err(refuse)?;
        let brushes = match self.offer.settings {
            Settings::Portrait { .. } | Settings::Mend { .. } => grant.portrait(&s.plugin_review, &self.target).map_err(refuse)?.brushes,
            Settings::Grade { .. } => None,
            _ => return Err(refuse("choose a Portrait, Mend or Grade package")),
        };
        let pack = match brushes {
            Some(pack) => pack,
            None => Pack::load(EXAMPLE_PACK, &HOST).map_err(brush_refusal)?,
        };
        Ok(Enabled {
            depth: self.target.format.sample,
            space: self.space,
            grant,
            references,
            copy,
            preview: None,
            pending: None,
            display_key: None,
            pack,
            offer: self.offer,
        })
    }
}

impl Session {
    pub fn import_bundled_mend(&mut self) -> std::result::Result<Review, String> {
        self.plugin_review.import(Reference::Mend.bundled())?;
        self.review_portrait()
    }

    pub fn import_bundled_diffusion(&mut self) -> std::result::Result<Review, String> {
        use craft_plugin_review::recipe::{
            Recipe,
            optics::{Optics, Pass},
        };
        let mut recipe = Recipe::new("org.photocraft.diffusion", [1, 0, 0], Settings::Grade { contrast: 1.0, saturation: 1.0, strength: 0.75 })?;
        recipe.optics = Some(Optics {
            version: 4,
            passes: vec![Pass::Diffusion { radius: 12, threshold: 0.15, knee: 0.08, gain: 0.6, tint: [1.0, 0.85, 0.65], perceptual: false }],
        });
        self.plugin_review.import(&recipe.pack()?)?;
        self.review_portrait()
    }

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
        let offer = self.plugin_review.offer_for(Adapter::PhotoSelectionV17)?;
        let target = target(self, [None; 2], offer.required.optics).map_err(|e| e.to_string())?;
        let space = target.profile.as_ref().map(|p| p.primaries(target.format.sample)).transpose().map_err(|e| e.to_string())?;
        if matches!(offer.settings, Settings::Mend { .. }) {
            flat_target(self, target.layer).map_err(|e| e.to_string())?;
        }
        let d = self.active().ok_or("no document open")?;
        let mut label = format!("{} · {} (#{}) · revision {}", d.doc.name, crate::active_layer_of(self)?.name, target.layer.0, d.revision);
        if let Some(space) = space {
            label.push_str(match space {
                Primaries::Rec709 if target.format.sample == SampleType::F32 => " · linear sRGB",
                Primaries::Rec709 => " · sRGB",
                Primaries::DisplayP3 => " · Display P3",
                _ => return Err("Unsupported optical profile.".into()),
            });
            label.push_str(match target.format.sample {
                SampleType::U8 => " · 8-bit",
                SampleType::U16 => " · 16-bit CPU",
                SampleType::F32 => " · 32-bit float CPU",
            });
        }
        let mut references = Vec::new();
        if offer.required.reference {
            if !matches!(offer.settings, Settings::Portrait { .. }) {
                return Err("Only Portrait can use a reference layer.".into());
            }
            flat_target(self, target.layer).map_err(|e| e.to_string())?;
            plain_rgb(crate::active_layer_of(self)?).map_err(|e| e.to_string())?;
            references = reference_layers(&d.doc, target.layer);
        }
        let copy_allowed = !offer.required.reference
            && matches!(offer.settings, Settings::Portrait { .. } | Settings::Grade { .. })
            && copy_target(self, target.layer).is_ok();
        Ok(Review { space, offer, target, label, copy_allowed, references })
    }
}

impl Enabled {
    pub fn offers_gpu_preview(&self) -> bool {
        cfg!(all(feature = "plugin-gpu", not(target_arch = "wasm32")))
            && (matches!(self.offer.settings, Settings::Grade { .. })
                || (self.depth == SampleType::U8 && matches!(self.offer.settings, Settings::Portrait { .. }) && self.offer.field.is_some()))
    }

    pub fn controls(&self, s: &Session) -> Result<Settings> {
        let current = target(s, self.references, self.offer.required.optics).inspect_err(|_| self.grant.cancel())?;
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
        if rendered.cancellation.is_cancelled() {
            return Err(refuse("Preview cancelled."));
        }
        self.controls(s)?;
        self.check_display(s)?;
        Ok(self.preview.insert(rendered))
    }

    pub fn package(&self) -> &Offer {
        &self.offer
    }

    pub fn package_controls(&self) -> &[Control] {
        &self.offer.controls
    }

    pub fn start(&mut self, s: &Session, p: &Value) -> Result<Job> {
        let defaults = self.offer.defaults();
        self.start_with(s, p, &defaults)
    }

    pub fn cancel_pending(&mut self) {
        if let Some(previous) = self.pending.take() {
            previous.store(true, Ordering::Release);
        }
    }

    fn check_display(&self, s: &Session) -> Result<()> {
        let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
        if self.display_key != Some(s.color().display_signature(doc)) {
            return Err(refuse("Display, proof or HDR settings changed. Preview again."));
        }
        Ok(())
    }

    pub fn verify_draft(&mut self, s: &Session) -> Result<Job> {
        self.check_display(s)?;
        let Some(Preview { replacement, params, .. }) = &mut self.preview else {
            return Err(refuse("Preview a GPU draft first."));
        };
        let (values, rgb, linear) = match replacement {
            Replacement::Draft { values, rgb } => (values.clone(), Some(std::mem::take(rgb)), None),
            Replacement::NativeDraft { values, linear } => (values.clone(), None, Some(std::mem::take(linear))),
            _ => return Err(refuse("Preview a GPU draft first.")),
        };
        let params = params.clone();
        let mut job = self.start_with(s, &params, &values)?;
        job.draft = rgb;
        job.native_draft = linear;
        Ok(job)
    }

    pub fn start_with(&mut self, s: &Session, p: &Value, values: &[f32]) -> Result<Job> {
        self.cancel_pending();
        let previous = self.preview.take();
        if p.as_object().is_none_or(|fields| {
            fields.keys().any(|key| !matches!(key.as_str(), "detail" | "tone" | "radius" | "strength" | "reach" | "texture" | "strokes" | "brush"))
        }) {
            return Err(bad("use only the package settings, brush and strokes for this selection"));
        }
        let current = target(s, self.references, self.offer.required.optics).inspect_err(|_| self.grant.cancel())?;
        let settings = self.grant.check(&s.plugin_review, &current).map_err(refuse)?;
        let req = request(p, settings)?;
        let layer = current.layer;
        let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
        let brush = match req.brush.as_deref() {
            Some(name) => self.pack.brush(name).map_err(brush_refusal)?,
            None => self.pack.brushes().first().ok_or_else(|| refuse("the pack contains no brushes"))?,
        };
        let color = |field, grade| Operation::Color(Pass { radius: req.radius, detail_gain: req.detail, tone_gain: req.tone, field }, grade);
        let operation = match settings {
            Settings::Mend { reach, texture, strength } => {
                flat_target(s, layer)?;
                let reach = number(p, "reach", reach as f64, 1.0, 128.0)?.round() as usize;
                let texture = number(p, "texture", f64::from(texture), 0.0, 1.0)? as f32;
                let strength = number(p, "strength", f64::from(strength), 0.0, 1.0)? as f32;
                let field = self.grant.field_with(&s.plugin_review, &current, values).map_err(refuse)?;
                Operation::Repair(Mend { reach, texture, strength, field })
            }
            Settings::Grade { contrast, saturation, strength } => {
                let strength = number(p, "strength", f64::from(strength), 0.0, 1.0)? as f32;
                let program = self.grant.program(&s.plugin_review, &current, values, Settings::Grade { contrast, saturation, strength }).map_err(refuse)?;
                color(None, Some(program))
            }
            _ => color(self.grant.field_with(&s.plugin_review, &current, values).map_err(refuse)?, None),
        };

        if doc.selection.is_none() && req.strokes.is_empty() {
            return Err(refuse("select the pixels first, or paint it in Quick Mask"));
        }
        let l = doc.layer(layer).ok_or(EngineError::NoLayer(layer))?;
        let name = &l.name;
        let LayerContent::Raster(surf) = &l.content else {
            return Err(refuse(format!("\"{name}\" is not a pixel layer: rasterize it first")));
        };
        let frozen = previous.and_then(|Preview { area, frozen, donors, paint, .. }| {
            if matches!(&frozen, Some(Input::Native(_))) {
                let same_mask = match &paint {
                    None => req.strokes.is_empty(),
                    Some(previous) => &previous.brush == brush && previous.strokes == req.strokes,
                };
                if !same_mask {
                    return None;
                }
            }
            frozen.filter(|_| doc.selection.is_some() || stroke_bounds(&req.strokes).intersect(&current.bounds) == area).map(|input| Frozen {
                area,
                input,
                donors,
                paint,
            })
        });
        let solid = doc.selection.as_ref().and_then(Surface::known_solid_selection);
        let selection = if let Some(cached) = &frozen {
            if let Some(mask) = &doc.selection {
                mask.scratch_health().map_err(refuse)?;
            }
            surf.region_health(cached.area).map_err(refuse)?;
            None
        } else {
            doc.selection.as_ref().filter(|_| solid.is_none()).cloned()
        };
        let region = frozen
            .as_ref()
            .map(|cached| cached.area)
            .or(solid)
            .unwrap_or_else(|| selection.as_ref().map_or_else(|| stroke_bounds(&req.strokes), Surface::tile_bounds))
            .intersect(&current.bounds);
        let mut references = [None, None];
        for (source, id) in references.iter_mut().zip(self.references) {
            if let Some(id) = id {
                let donor = plain_rgb(doc.layer(id).ok_or(EngineError::NoLayer(id))?)?;
                if let Some(cached) = &frozen {
                    donor.region_health(cached.area).map_err(refuse)?;
                } else {
                    *source = Some(donor.snapshot_tiles(region));
                }
            }
        }
        let surface = if matches!(frozen.as_ref().map(|f| &f.input), Some(Input::Repair { .. })) {
            surf.snapshot_tiles(Rect::EMPTY)
        } else {
            surf.snapshot_tiles(region)
        };
        let request = Arc::new(AtomicBool::new(false));
        self.pending = Some(request.clone());
        self.display_key = Some(s.color().display_signature(doc));
        Ok(Job {
            hdr: s.color().hdr_preview(doc),
            space: self.space,
            budget: self.offer.portrait_budget(),
            mode: RenderMode::Cpu,
            values: values.to_vec(),
            draft: None,
            native_draft: None,
            display: None,
            layer,
            bounds: doc.bounds(),
            params: p.clone(),
            operation,
            frozen,
            surface,
            references,
            donor_count: self.references.iter().flatten().count(),
            selection,
            solid,
            brush: brush.clone(),
            strokes: req.strokes,
            cancellation: self.grant.cancellation(),
            request,
        })
    }

    pub fn acknowledge_correction(&mut self) {
        if let Some(preview) = self.preview.take() {
            self.preview = Some(match preview.replacement {
                Replacement::Correction(surface) => Preview { replacement: Replacement::Pixels(surface), ..preview },
                _ => preview,
            });
        }
    }

    pub fn apply(mut self, s: &mut Session) -> Result<Value> {
        let mut preview = self.preview.take().ok_or_else(|| refuse("preview the current settings first"))?;
        self.check_display(s)?;
        if preview.needs_review() {
            return Err(refuse("Review the corrected CPU preview before applying."));
        }
        if preview.is_provisional() {
            return Err(refuse("Verify the GPU draft on CPU before applying."));
        }
        if preview.changed == 0 && !self.copy && matches!(&preview.replacement, Replacement::Pixels(_)) {
            return Err(refuse("The preview matches the source. Change a control and preview again."));
        }
        preview.frozen = None;
        preview.paint = None;
        let params = preview.params.clone();
        s.portrait_apply = Some(Apply(self.grant, preview, self.copy, self.references, self.offer.required.optics));
        let result = s.execute(ID, params);
        s.portrait_apply = None;
        result
    }
}

pub(crate) fn preflight(s: &Session) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(art) = &s.art_apply {
        return art.check(s).map_err(refuse);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(place) = &s.place_apply {
        return place.check(s).map_err(refuse);
    }
    if let Some(guides) = &s.guide_apply {
        return guides.check(s).map_err(refuse);
    }
    if let Some(fusion) = &s.fusion_apply {
        return fusion.check(s).map_err(refuse);
    }
    if let Some(mix) = &s.mix_apply {
        return mix.check(s).map_err(refuse);
    }
    if let Some(matte) = &s.matte_apply {
        return matte.check(s).map_err(refuse);
    }
    if let Some(card) = &s.card_apply {
        return card.check(s).map_err(refuse);
    }
    let Apply(grant, _, _, references, optics) =
        s.portrait_apply.as_ref().ok_or_else(|| refuse("open Plugin Package, import a package and click Enable for this selection"))?;
    grant.check(&s.plugin_review, &target(s, *references, *optics)?).map_err(refuse)?;
    Ok(())
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(art) = s.art_apply.take() {
        return art.commit(s);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(place) = s.place_apply.take() {
        return place.commit(s);
    }
    if let Some(guides) = s.guide_apply.take() {
        return guides.commit(s);
    }
    if let Some(fusion) = s.fusion_apply.take() {
        return fusion.commit(s);
    }
    if let Some(mix) = s.mix_apply.take() {
        return mix.commit(s);
    }
    if let Some(matte) = s.matte_apply.take() {
        return matte.commit(s);
    }
    if let Some(card) = s.card_apply.take() {
        return card.commit(s);
    }
    let Apply(grant, Preview { layer, area, touched, changed, replacement, params, .. }, copy, references, optics) =
        s.portrait_apply.take().ok_or_else(|| refuse("enable and preview the package first"))?;
    if p != &params {
        return Err(refuse("settings changed. Preview again"));
    }
    let current = target(s, references, optics)?;
    let settings = grant.check(&s.plugin_review, &current).map_err(refuse)?;
    let (label, staged) = match (settings, replacement) {
        (Settings::Mend { .. }, Replacement::Repair(surface)) => {
            if touched == 0 {
                return Err(refuse("paint a repair and preview it first"));
            }
            flat_target(s, layer)?;
            let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
            plain_rgb(doc.layer(layer).ok_or(EngineError::NoLayer(layer))?)?.region_health(area).map_err(refuse)?;
            surface.region_health(area).map_err(refuse)?;
            grant.finish(&s.plugin_review, &current).map_err(refuse)?;
            return s.edit("Mend", move |doc, active| {
                let repair = Layer::new("Mend", LayerContent::Raster(surface));
                let id = doc.insert_above(Some(layer), repair);
                *active = Some(id);
                Ok(json!({"layer":id.0,"source":layer.0,"maskedPixels":touched}))
            });
        }
        (Settings::Portrait { .. }, Replacement::Pixels(surface)) => (NAME, surface),
        (Settings::Grade { .. }, Replacement::Pixels(surface)) => ("Color Grade", surface),
        _ => return Err(refuse("preview does not match the reviewed operation")),
    };
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    if staged.format() != current.format {
        return Err(refuse("Raster format changed. Review again."));
    }
    doc.layer(layer).and_then(Layer::surface).ok_or(EngineError::NoLayer(layer))?.region_health(area).map_err(refuse)?;
    staged.region_health(area).map_err(refuse)?;
    for id in references.into_iter().flatten() {
        plain_rgb(doc.layer(id).ok_or(EngineError::NoLayer(id))?)?.region_health(area).map_err(refuse)?;
    }
    if copy {
        copy_target(s, layer)?;
    }
    grant.finish(&s.plugin_review, &current).map_err(refuse)?;
    s.edit(label, move |doc, active| {
        let tiles = staged.tiles().map(|(&key, tile)| (key, Arc::clone(tile)));
        let destination = if copy {
            let source = doc.layer_mut(layer).ok_or(EngineError::NoLayer(layer))?;
            let mut result = source.surface().ok_or(EngineError::NoLayer(layer))?.clone();
            result.put_tiles(tiles);
            source.visible = false;
            let name = format!("{} · {label}", source.name);
            let id = doc.insert_above(Some(layer), Layer::new(name, LayerContent::Raster(result)));
            *active = Some(id);
            id
        } else {
            let surf = doc.layer_mut(layer).and_then(|l| l.surface_mut()).ok_or(EngineError::NoLayer(layer))?;
            surf.put_tiles(tiles);
            layer
        };
        Ok(json!({ "layer": destination.0, "area": [area.x0, area.y0, area.x1, area.y1], "maskedPixels": touched, "changedPixels": changed }))
    })
}

/// The command spec.
pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Plugin Package…",
        menu: &["Filter", "Plugins"],
        shortcut: None,
        params: r##"{"detail":0..200=40,"tone":0..200=100,"radius":1..8=3,"strength":0..1?,"reach":1..128?,"texture":0..1?,"brush":string?,"strokes":json?}"##,
        enabled: |s| {
            #[cfg(target_arch = "wasm32")]
            if s.active().is_none_or(|d| d.doc.variables.defs.is_empty()) {
                return enabled(s);
            }
            // Desktop guide layouts need only a document. Each package checks its own targets.
            s.active().map(|_| ()).ok_or_else(|| "Open a document first.".into())
        },
        run,
        journal: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    // A busy renderer deliberately falls back. Keep competing fixtures out of the
    // hardware assertion without serializing unrelated tests or real previews.
    static GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

    fn stride(px: &[f32]) -> usize {
        let count = (W * H) as usize;
        assert_eq!(px.len() % count, 0);
        let channels = px.len() / count;
        assert!(matches!(channels, 3 | 4));
        channels
    }

    fn roughness(px: &[f32], r: Rect) -> f32 {
        let channels = stride(px);
        let mut sum = 0.0;
        for y in r.y0..r.y1 {
            for x in r.x0 + 1..r.x1 {
                let a = (y * W + x) as usize * channels;
                let b = a - channels;
                sum += (px[a] - px[b]).abs();
            }
        }
        sum
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn replaced_library_file_revokes_staged_selection_even_when_replacement_is_valid() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("selection.craftplugin");
        std::fs::write(&path, Reference::Portrait.bundled()).unwrap();
        let catalog = library::Catalog::scan(folder.path(), || false).unwrap();
        let entry = &catalog.entries[0];
        let mut s = session(8);
        s.execute("select.all", json!({})).unwrap();
        let before = pixels(&s);
        let history = s.active().unwrap().history.past_len();
        assert!(s.import_package_entry(entry).unwrap().is_none());
        assert!(!s.plugin_review_status().unwrap().enabled);
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        enabled.preview(&s, &json!({"detail":10})).unwrap();
        std::fs::write(path, Reference::Grade.bundled()).unwrap();
        assert!(s.import_package_entry(entry).is_err());
        assert!(s.plugin_review_status().is_none());
        assert!(enabled.apply(&mut s).is_err());
        assert_eq!(pixels(&s), before);
        assert_eq!(s.active().unwrap().history.past_len(), history);
    }

    #[test]
    fn smooths_inside_the_selection_only_and_undoes_in_one_step() {
        let mut s = session(8);
        let before = pixels(&s);
        let channels = stride(&before);
        let inside = Rect::new(10, 8, 30, 22);
        s.execute("select.rect", json!({"x": inside.x0, "y": inside.y0, "width": inside.width(), "height": inside.height()})).unwrap();
        retouch(&mut s, json!({"detail": 10})).unwrap();
        assert!(!s.journal.iter().any(|(id, _)| id == ID));
        let after = pixels(&s);
        assert!(roughness(&after, inside) < roughness(&before, inside));
        for y in 0..H {
            for x in 0..W {
                if !(inside.x0 - 1..inside.x1 + 1).contains(&x) || !(inside.y0 - 1..inside.y1 + 1).contains(&y) {
                    let i = (y * W + x) as usize * channels;
                    assert_eq!(after[i..i + channels], before[i..i + channels], "({x},{y}) is outside the selection");
                }
            }
        }
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pixels(&s), before);
    }

    #[test]
    fn cancelled_requests_cannot_render_or_deliver_late_pixels() {
        let mut s = session(8);
        s.execute("select.all", json!({})).unwrap();
        let mut enabled = s.import_bundled_grade().unwrap().enable(&s).unwrap();
        let first = enabled.start(&s, &json!({})).unwrap();
        enabled.cancel_pending();
        assert!(first.render().is_err());
        let late = enabled.start(&s, &json!({})).unwrap().render().unwrap();
        enabled.cancel_pending();
        assert!(enabled.accept(&s, late).is_err());
        let stop = Arc::new(AtomicBool::new(false));
        let delivered = enabled.start(&s, &json!({})).unwrap().render_interruptible(stop.clone()).unwrap();
        stop.store(true, Ordering::Release);
        assert!(enabled.accept(&s, delivered).is_err());
        assert!(enabled.apply(&mut s).is_err());
    }

    #[test]
    fn live_grade_returns_only_a_draft_or_an_exact_fallback() {
        let mut s = session(8);
        s.execute("select.all", json!({})).unwrap();
        let before = pixels(&s);
        let mut enabled = s.import_bundled_grade().unwrap().enable(&s).unwrap();
        let params = json!({"strength":0.75});
        let expected = enabled.preview(&s, &params).unwrap().rgba.clone();
        let guard = GPU_TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let rendered = enabled.start(&s, &params).unwrap().with_gpu_draft().render().unwrap();
        drop(guard);
        let result = enabled.accept(&s, rendered).unwrap();
        assert!(result.parity.is_none());
        if std::env::var_os("PHOTOCRAFT_REQUIRE_PLUGIN_GPU").is_some() {
            assert!(result.is_provisional(), "Expected a real GPU draft before the CPU verification pass");
        }
        if result.is_provisional() {
            assert_eq!(result.backend, PreviewBackend::Provisional);
            let exact = enabled.verify_draft(&s).unwrap().with_gpu_draft().render().unwrap();
            assert!(!exact.is_provisional());
            assert!(exact.parity.is_some());
            assert_eq!(enabled.accept(&s, exact).unwrap().rgba, expected);
        } else {
            assert_eq!(result.backend, PreviewBackend::CpuFallback);
            assert_eq!(result.rgba, expected);
            assert!(enabled.verify_draft(&s).is_err());
        }
        assert_eq!(pixels(&s), before);
    }

    #[test]
    fn draft_verification_reuses_the_mask_and_requires_review_of_corrected_pixels() {
        for (verify, mismatch, acknowledge) in [(false, false, false), (true, false, false), (true, true, false), (true, true, true)] {
            let mut s = session(8);
            s.execute("select.all", json!({})).unwrap();
            let before = pixels(&s);
            let mut enabled = s.import_bundled_portrait().unwrap().enable(&s).unwrap();
            let params = json!({"detail": 0, "brush":"hard-liner", "strokes":[[[5,15,1.0],[35,15,1.0]]]});
            let mut preview = enabled.start(&s, &params).unwrap().render().unwrap();
            let exact = preview.rgba.clone();
            let mut rgb: Vec<_> = exact.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect();
            if mismatch {
                rgb[15 * W as usize + 10][0] ^= 1;
            }
            preview.replacement = Replacement::Draft { rgb, values: enabled.package().defaults() };
            preview.backend = PreviewBackend::Provisional;
            assert!(enabled.accept(&s, preview).unwrap().is_provisional());
            if verify {
                let job = enabled.verify_draft(&s).unwrap();
                assert!(job.frozen.as_ref().unwrap().paint.is_some());
                let corrected = job.render().unwrap();
                let result = enabled.accept(&s, corrected).unwrap();
                assert_eq!(result.rgba, exact);
                assert_eq!(result.needs_review(), mismatch);
                assert!(matches!(result.parity, Some(Parity::Compared { differing, .. }) if differing == usize::from(mismatch)));
                if acknowledge {
                    enabled.acknowledge_correction();
                }
            }
            assert_eq!(pixels(&s), before);
            if !verify || (mismatch && !acknowledge) {
                assert!(enabled.apply(&mut s).is_err());
            } else {
                enabled.apply(&mut s).unwrap();
                assert_ne!(pixels(&s), before);
                s.execute("edit.undo", json!({})).unwrap();
            }
            assert_eq!(pixels(&s), before);
        }
    }

    #[test]
    fn pressure_strokes_mask_without_a_selection() {
        let mut s = session(8);
        let before = pixels(&s);
        retouch(&mut s, json!({"detail": 0, "brush": "hard-liner", "strokes": [[[5, 15, 1.0], [35, 15, 1.0]]]})).unwrap();
        let after = pixels(&s);
        assert!(roughness(&after, Rect::new(5, 14, 35, 17)) < roughness(&before, Rect::new(5, 14, 35, 17)));
        let edge = stride(&before) * W as usize * 5;
        assert_eq!(after[..edge], before[..edge], "rows far from the stroke stay");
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
    fn both_donors_are_required_and_only_the_approved_target_changes() {
        use craft_plugin_review::recipe::{Field, Node, Recipe};
        let mut s = session(8);
        let target = s.active().unwrap().active_layer.unwrap();
        let mut donors = Vec::new();
        for (name, rgba) in [("Red", [1.0, 0.0, 0.0, 1.0]), ("Blue", [0.0, 0.0, 1.0, 1.0])] {
            s.execute("layer.new.layer", json!({"name":name})).unwrap();
            s.edit("Fill donor", |doc, active| {
                let surf = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
                surf.fill_rect(Rect::new(0, 0, W, H), &photocraft_raster::from_rgba(&surf.format(), rgba));
                Ok(())
            })
            .unwrap();
            donors.push((s.active().unwrap().active_layer.unwrap(), pixels(&s)));
        }
        s.execute("layer.select", json!({"layer":target.0})).unwrap();
        s.execute("select.rect", json!({"x":6,"y":4,"width":20,"height":18})).unwrap();
        let original = pixels(&s);
        let mut recipe = Recipe::new("org.example.pair", [1, 0, 0], Settings::Portrait { radius: 1, detail_gain: 1.0, tone_gain: 1.0 }).unwrap();
        recipe.field = Some(Field { version: 12, nodes: vec![Node::Reference, Node::SecondReference, Node::Constant([0.5; 3]), Node::Mix(0, 1, 2)] });
        s.import_plugin_for_review(&recipe.pack().unwrap()).unwrap();
        assert!(s.review_portrait().unwrap().enable(&s).is_err());
        let mut missing = s.review_portrait().unwrap();
        missing.choose_reference(0).unwrap();
        assert!(missing.choose_second_reference(0).is_err());
        assert!(missing.enable(&s).is_err());
        let mut reviewed = s.review_portrait().unwrap();
        reviewed.choose_reference(0).unwrap();
        reviewed.choose_second_reference(1).unwrap();
        let mut enabled = reviewed.enable(&s).unwrap();
        let stale = enabled.start(&s, &json!({})).unwrap().render().unwrap();
        let job = enabled.start(&s, &json!({})).unwrap();
        assert!(enabled.accept(&s, stale).is_err());
        let guard = GPU_TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = job.with_gpu_comparison().render().unwrap();
        drop(guard);
        assert_eq!(current.donors.len(), 2);
        let thumbnails: Vec<_> = current.donors.iter().map(|d| d.rgba.clone()).collect();
        assert_ne!(thumbnails[0], thumbnails[1]);
        let exact = current.rgba.clone();
        enabled.accept(&s, current).unwrap();
        let warm = enabled.start(&s, &json!({})).unwrap();
        assert!(warm.references.iter().all(Option::is_none));
        let repeated = warm.render().unwrap();
        assert_eq!(repeated.rgba, exact);
        assert!(repeated.donors.iter().map(|d| &d.rgba).eq(&thumbnails));
        enabled.accept(&s, repeated).unwrap();
        assert_eq!(pixels(&s), original);
        enabled.apply(&mut s).unwrap();
        let result = pixels(&s);
        let channels = stride(&result);
        for (i, (a, b)) in original.chunks_exact(channels).zip(result.chunks_exact(channels)).enumerate() {
            let x = i % W as usize;
            let y = i / W as usize;
            if (6..26).contains(&x) && (4..22).contains(&y) {
                assert!(b[1] == 0.0 && (b[0] - 0.5).abs() < 0.005 && (b[2] - 0.5).abs() < 0.005, "{x} {y} {b:?}");
            } else {
                assert_eq!(a, b, "outside {x} {y}");
            }
            assert_eq!(&a[3..], &b[3..]);
        }
        for (id, expected) in donors {
            let donor = s.active().unwrap().doc.layer(id).unwrap().surface().unwrap();
            assert_eq!(donor.read_region(Rect::new(0, 0, W, H)), expected);
        }
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pixels(&s), original);
    }

    fn optical_package(version: u8) -> Vec<u8> {
        use craft_plugin_review::recipe::{
            Recipe,
            optics::{Optics, Pass},
        };
        let mut recipe = Recipe::new("org.example.optics", [1, 0, 0], Settings::Grade { contrast: 1.0, saturation: 1.0, strength: 1.0 }).unwrap();
        let passes = if version == 7 {
            vec![Pass::Aperture { radius: 8, threshold: 0.1, knee: 0.01, gain: 1.2, tint: [1.0, 0.75, 0.3], blades: 5, angle: 23., aspect: 0.7 }]
        } else if version == 6 {
            vec![
                Pass::Contour {
                    threshold: 0.05,
                    softness: 0.1,
                    gain: 1.4,
                    colors: [[1., 0.1, 0.], [0.1, 1., 0.2], [0.2, 0.3, 1.]],
                    vertical: true,
                    alpha_edges: false,
                    background: 1.0,
                },
                Pass::Bloom { radius: 3, threshold: 0., knee: 0., gain: 0.7, tint: [1.; 3] },
            ]
        } else if version == 5 {
            vec![Pass::Lens { bend: 0.16, fringe: 0.31, shade: 0.4 }, Pass::Bloom { radius: 3, threshold: 0., knee: 0., gain: 1.0, tint: [1.; 3] }]
        } else if version == 4 {
            vec![Pass::Diffusion { radius: 8, threshold: 0.2, knee: 0.01, gain: 1.2, tint: [1.0, 0.75, 0.3], perceptual: true }]
        } else if version == 3 {
            vec![
                Pass::SoftGlow { radius: 3, threshold: 0.0, knee: 0.04, gain: 0.5, tint: [1.0; 3] },
                Pass::Raster { lines: 3, depth: 0.05, phase: 0.1, gain: 1.0 },
            ]
        } else {
            vec![Pass::Bloom { radius: 2, threshold: 0.0, knee: 0.0, gain: 0.25, tint: [1.0; 3] }]
        };
        recipe.optics = Some(Optics { version, passes });
        recipe.pack().unwrap()
    }

    #[test]
    fn native_optics_gpu_draft_verifies_masked_p3_and_linear_before_undo() {
        for (depth, format, profile) in [(16, PixelFormat::RGBA16, craft_cms::Builtin::DisplayP3), (32, PixelFormat::RGBA32F, craft_cms::Builtin::LinearSrgb)] {
            let mut s = session(depth);
            let bounds = Rect::new(0, 0, W, H);
            s.edit("Highlights", |doc, active| {
                doc.icc_profile = Some(profile.profile().to_bytes());
                let mut source = Surface::new(format);
                source.fill_rect(bounds, &[if depth == 32 { 1.4 } else { 0.513 }, 0.3421, 0.121, 0.45678]);
                *active = Some(doc.insert_above(*active, Layer::new("Highlights", LayerContent::Raster(source))));
                Ok(())
            })
            .unwrap();
            s.execute("select.rect", json!({"x":4,"y":4,"width":30,"height":22})).unwrap();
            let original = pixels(&s);
            s.import_plugin_for_review(&optical_package(1)).unwrap();
            let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
            let params = json!({"strength":0.75, "brush":"hard-liner", "strokes":[[[8,15,1.0],[28,15,0.7]]]});
            let expected = enabled.preview(&s, &params).unwrap();
            let Replacement::Pixels(staged) = &expected.replacement else { panic!() };
            let expected = staged.read_region(bounds);
            let guard = GPU_TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let rendered = enabled.start(&s, &params).unwrap().with_gpu_draft().render().unwrap();
            drop(guard);
            let result = enabled.accept(&s, rendered).unwrap();
            if std::env::var_os("PHOTOCRAFT_REQUIRE_PLUGIN_GPU").is_some() {
                assert!(result.is_provisional(), "Expected a real {depth}-bit optical GPU draft");
            }
            if result.is_provisional() {
                let job = enabled.verify_draft(&s).unwrap().with_gpu_draft();
                assert!(job.frozen.as_ref().unwrap().paint.is_some());
                let exact = enabled.accept(&s, job.render().unwrap()).unwrap();
                assert!(!exact.is_provisional());
                let Some(Parity::Linear { differing, .. }) = exact.parity else { panic!() };
                assert_eq!(exact.needs_review(), differing != 0);
                enabled.acknowledge_correction();
            } else {
                assert_eq!(result.backend, PreviewBackend::CpuFallback);
            }
            assert_eq!(pixels(&s), original);
            enabled.apply(&mut s).unwrap();
            assert_eq!(pixels(&s), expected);
            assert_ne!(original, expected);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(pixels(&s), original);
        }
    }

    #[test]
    fn native_optics_draft_blocks_apply_and_requires_review_even_with_identical_thumbnails() {
        for verify in [false, true] {
            let mut s = session(16);
            s.execute("select.all", json!({})).unwrap();
            let original = pixels(&s);
            let mut enabled = s.import_bundled_diffusion().unwrap().enable(&s).unwrap();
            let mut preview = enabled.start(&s, &json!({})).unwrap().render().unwrap();
            let thumbnail = preview.rgba.clone();
            preview.replacement = Replacement::NativeDraft { linear: vec![[0.0; 4]; (W * H) as usize], values: enabled.package().defaults() };
            assert!(enabled.accept(&s, preview).unwrap().is_provisional());
            if verify {
                let job = enabled.verify_draft(&s).unwrap();
                let corrected = enabled.accept(&s, job.render().unwrap()).unwrap();
                assert_eq!(corrected.rgba, thumbnail);
                assert!(corrected.needs_review());
            }
            assert!(enabled.apply(&mut s).is_err());
            assert_eq!(pixels(&s), original);
        }
    }

    #[test]
    fn native_optics_solid_crop_matches_explicit_full_coverage_after_retuning() {
        let render = |explicit: bool| {
            let mut s = session(32);
            s.edit("Linear source", |doc, active| {
                doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
                let mut source = Surface::new(PixelFormat::RGBA32F);
                source.fill_rect(doc.bounds(), &[1.7, 0.4, 0.1, 0.625]);
                source.write_pixel(3, 4, &[2.5, 0.3, 0.1, 0.0]);
                *active = Some(doc.insert_above(*active, Layer::new("Highlights", LayerContent::Raster(source))));
                let mut mask = Surface::new(PixelFormat::GRAY8);
                mask.fill_rect(doc.bounds(), &[1.0]);
                if explicit {
                    mask.write_pixel(0, 0, &[1.0]);
                }
                assert_eq!(mask.known_solid_selection().is_none(), explicit);
                doc.selection = Some(mask);
                Ok(())
            })
            .unwrap();
            let original = pixels(&s);
            s.import_plugin_for_review(&optical_package(1)).unwrap();
            let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
            enabled.preview(&s, &json!({})).unwrap();
            let preview = enabled.preview(&s, &json!({"strength":0.6})).unwrap();
            let display = (preview.before.clone(), preview.rgba.clone(), preview.range_proof.clone());
            enabled.apply(&mut s).unwrap();
            let applied = pixels(&s);
            assert_ne!(applied, original);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(pixels(&s), original);
            (display, applied.into_iter().map(f32::to_bits).collect::<Vec<_>>())
        };
        assert_eq!(render(false), render(true));
    }

    #[test]
    fn native_optics_applies_the_staged_samples_and_roundtrips_without_losing_alpha() {
        for version in [1, 3, 4, 5, 6, 7] {
            check_staged_optics(version);
        }
    }

    fn check_staged_optics(version: u8) {
        for (depth, format, profile) in [(16, PixelFormat::RGBA16, craft_cms::Builtin::DisplayP3), (32, PixelFormat::RGBA32F, craft_cms::Builtin::LinearSrgb)] {
            let mut s = session(depth);
            let bounds = Rect::new(0, 0, W, H);
            s.edit("source", |doc, active| {
                doc.icc_profile = Some(profile.profile().to_bytes());
                let mut source = Surface::new(format);
                source.fill_rect(bounds, &[if depth == 32 { 1.4 } else { 0.513 }, 0.3421, 0.121, 0.45678]);
                source.fill_rect(Rect::new(8, 8, 9, 9), &[0.6, 0.5, 0.4, 0.0]);
                *active = Some(doc.insert_above(*active, Layer::new("source", LayerContent::Raster(source))));
                Ok(())
            })
            .unwrap();
            s.execute("select.rect", json!({"x":4,"y":4,"width":20,"height":16})).unwrap();
            let original = pixels(&s);
            s.import_plugin_for_review(&optical_package(version)).unwrap();
            let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
            assert_eq!(enabled.offers_gpu_preview(), cfg!(all(feature = "plugin-gpu", not(target_arch = "wasm32"))));
            let preview = enabled.preview(&s, &json!({})).unwrap();
            assert!(preview.changed > 0);
            let Replacement::Pixels(staged) = &preview.replacement else { panic!() };
            let expected = staged.read_region(bounds);
            let change = preview.native_change.unwrap();
            let [x, y] = change.position;
            let offset = ((y * W + x) * 4) as usize;
            assert_eq!(&change.before[..], &original[offset..offset + 4]);
            assert_eq!(&change.after[..], &expected[offset..offset + 4]);
            assert_ne!(change.before, change.after);
            if depth == 32 {
                assert!(change.before[0] > 1.0);
                let range = preview.range_proof.as_ref().unwrap();
                assert_eq!(range.pixels, 20 * 16 - 1);
                assert_eq!(range.before.above_white, range.pixels);
                assert_eq!(range.before.blocks().flatten().count(), range.pixels);
            } else {
                assert!(preview.range_proof.is_none());
            }
            assert_eq!(pixels(&s), original);
            enabled.apply(&mut s).unwrap();
            let after = pixels(&s);
            assert_eq!(after, expected);
            let center = (10 * W as usize + 10) * 4;
            assert!(after[center] > original[center]);
            assert!(after[center..center + 3].iter().any(|v| (v * 255.0).fract() != 0.0));
            for (i, (a, b)) in original.chunks_exact(4).zip(after.chunks_exact(4)).enumerate() {
                assert_eq!(a[3], b[3]);
                if a[3] == 0.0 || i < W as usize * 3 {
                    assert_eq!(a, b);
                }
            }
            let d = s.active().unwrap();
            let saved = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
            let reopened = photocraft_format::load_from_bytes(&saved).unwrap();
            assert_eq!(reopened.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(bounds), after);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(pixels(&s), original);
        }
    }

    #[test]
    fn bundled_diffusion_requires_consent_and_undo_restores_the_reopened_source() {
        for (depth, format, profile) in [
            (8, PixelFormat::RGBA8, craft_cms::Builtin::Srgb),
            (16, PixelFormat::RGBA16, craft_cms::Builtin::DisplayP3),
            (32, PixelFormat::RGBA32F, craft_cms::Builtin::LinearSrgb),
        ] {
            let mut source = session(depth);
            let id = source
                .edit("Light", |doc, active| {
                    doc.icc_profile = Some(profile.profile().to_bytes());
                    let mut raster = Surface::new(format);
                    raster.fill_rect(doc.bounds(), &[0.65, 0.54, 0.46, 0.85]);
                    let id = doc.insert_above(*active, Layer::new("Light", LayerContent::Raster(raster)));
                    *active = Some(id);
                    Ok(id)
                })
                .unwrap();
            let saved = photocraft_format::save_to_bytes(&source.active().unwrap().doc, &Default::default()).unwrap();
            let mut s = crate::session();
            s.add_document(photocraft_format::load_from_bytes(&saved).unwrap(), None);
            s.execute("layer.select", json!({"layer":id.0})).unwrap();
            s.execute("select.rect", json!({"x":3,"y":3,"width":32,"height":22})).unwrap();
            let original = pixels(&s);
            let review = s.import_bundled_diffusion().unwrap();
            assert!(review.package().required.optics && !review.package().status.enabled);
            assert!(s.execute(ID, json!({})).is_err());
            let mut revoked = review.enable_for(&s, true).unwrap();
            revoked.preview(&s, &json!({})).unwrap();
            s.clear_plugin_review();
            assert!(revoked.apply(&mut s).is_err());
            assert_eq!(pixels(&s), original);
            let mut enabled = s.import_bundled_diffusion().unwrap().enable_for(&s, true).unwrap();
            let preview = enabled.preview(&s, &json!({"strength":0.6})).unwrap();
            assert!(preview.changed > 0);
            let Replacement::Pixels(staged) = &preview.replacement else { panic!() };
            let expected = staged.read_region(Rect::new(0, 0, W, H));
            enabled.apply(&mut s).unwrap();
            let d = s.active().unwrap();
            let copy = d.active_layer.unwrap();
            assert_ne!(copy, id);
            assert!(!d.doc.layer(id).unwrap().visible);
            assert_eq!(pixels(&s), expected);
            assert_ne!(expected, original);
            s.execute("edit.undo", json!({})).unwrap();
            let d = s.active().unwrap();
            assert!(d.doc.layer(copy).is_none());
            assert!(d.doc.layer(id).unwrap().visible);
            assert_eq!(pixels(&s), original);
        }
    }

    #[test]
    fn native_optics_rejects_stale_proof_and_hdr_views_without_baking_exposure() {
        let mut s = session(32);
        s.edit("Linear source", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
            let mut source = Surface::new(PixelFormat::RGBA32F);
            source.fill_rect(doc.bounds(), &[1.7, 0.4, 0.1, 1.0]);
            *active = Some(doc.insert_above(*active, Layer::new("Highlights", LayerContent::Raster(source))));
            Ok(())
        })
        .unwrap();
        s.execute("select.all", json!({})).unwrap();
        let id = s.active().unwrap().doc.id;
        let original = pixels(&s);
        s.import_plugin_for_review(&optical_package(1)).unwrap();
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        let params = json!({});
        let late = enabled.start(&s, &params).unwrap().render().unwrap();
        s.color_mut().proof_mut(id).enabled = true;
        assert!(enabled.accept(&s, late).is_err());
        s.color_mut().proof_mut(id).enabled = false;
        let normal = enabled.preview(&s, &params).unwrap();
        let range = normal.range_proof.clone().unwrap();
        let before = normal.before.clone();
        let Replacement::Pixels(staged) = &normal.replacement else { panic!() };
        let expected = staged.read_region(Rect::new(0, 0, W, H));
        s.color_mut().hdr.entry(id).or_default().exposure = -2.0;
        let dimmed = enabled.preview(&s, &params).unwrap();
        assert_eq!(dimmed.range_proof.as_ref(), Some(&range));
        assert!(dimmed.before[0] < before[0]);
        let Replacement::Pixels(staged) = &dimmed.replacement else { panic!() };
        assert_eq!(staged.read_region(Rect::new(0, 0, W, H)), expected);
        s.color_mut().hdr.remove(&id);
        assert!(enabled.apply(&mut s).is_err());
        assert_eq!(pixels(&s), original);
    }

    #[test]
    fn native_optics_reuses_only_matching_masked_input_and_recovers_after_stop() {
        let mut s = session(32);
        s.edit("Masked highlights", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.fill_rect(doc.bounds(), &[0.7]);
            selection.fill_rect(Rect::new(19, 0, 21, H), &[0.0]);
            doc.selection = Some(selection);
            let mut source = Surface::new(PixelFormat::RGBA32F);
            source.fill_rect(doc.bounds(), &[1.7, 0.2, 0.4, 0.6]);
            source.fill_rect(Rect::new(19, 0, 21, H), &[18.0, 0.0, 0.0, 1.0]);
            *active = Some(doc.insert_above(*active, Layer::new("Highlights", LayerContent::Raster(source))));
            Ok(())
        })
        .unwrap();
        let original = pixels(&s);
        s.import_plugin_for_review(&optical_package(1)).unwrap();
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        let line = |y, strength| json!({"brush":"hard-liner","strokes":[[[2,y,1.0],[37,y,1.0]]],"strength":strength});
        let upper = line(5, 1.0);
        let lower = line(23, 0.5);
        let alpha = |preview: &Preview, x: usize, y: usize| preview.before[(y * preview.size[0] + x) * 4 + 3];
        let full = enabled.preview(&s, &json!({})).unwrap();
        assert!(alpha(full, 8, 15) > 0);
        let painted = enabled.preview(&s, &upper).unwrap();
        assert_eq!(alpha(painted, 8, 15), 0);
        assert!(alpha(painted, 8, 5) > 0);
        let moved = enabled.preview(&s, &lower).unwrap();
        assert_eq!(moved.backend, PreviewBackend::Cpu);
        assert_eq!(alpha(moved, 8, 5), 0);
        assert_eq!(alpha(moved, 20, 23), 0);
        assert!(alpha(moved, 8, 23) > 0);
        let adjusted = line(23, 0.8);
        let job = enabled.start(&s, &adjusted).unwrap();
        assert!(matches!(&job.frozen, Some(Frozen { input: Input::Native(_), .. })));
        let warm = job.render().unwrap();
        assert_eq!(warm.backend, PreviewBackend::CpuRemix);
        let Replacement::Pixels(staged) = &warm.replacement else { panic!() };
        let expected = staged.read_region(Rect::new(0, 0, W, H));
        assert_ne!(expected, original);
        enabled.accept(&s, warm).unwrap();
        let stopped = enabled.start(&s, &adjusted).unwrap();
        assert!(stopped.render_interruptible(Arc::new(AtomicBool::new(true))).is_err());
        assert_eq!(pixels(&s), original);
        let fresh = enabled.preview(&s, &adjusted).unwrap();
        assert!(fresh.changed > 0);
        enabled.apply(&mut s).unwrap();
        assert_eq!(pixels(&s), expected);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pixels(&s), original);
    }

    #[test]
    fn native_optics_range_finds_unsampled_extremes_and_matches_masked_staging() {
        let mut s = crate::session();
        let bounds = Rect::new(0, 0, 515, 4);
        s.execute("file.new", json!({"width":515,"height":4,"depth":32,"mode":"rgb"})).unwrap();
        s.edit("Linear source", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
            let mut source = Surface::new(PixelFormat::RGBA32F);
            source.fill_rect(bounds, &[0.25, 0.5, 1.0, 1.0]);
            source.fill_rect(Rect::new(1, 1, 2, 2), &[-0.5, 4.0, 2.0, 0.125]);
            source.fill_rect(Rect::new(514, 3, 515, 4), &[0.0, 0.0, 3.0, 1.0]);
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.fill_rect(bounds, &[0.5]);
            doc.selection = Some(selection);
            *active = Some(doc.insert_above(*active, Layer::new("Source", LayerContent::Raster(source))));
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&optical_package(1)).unwrap();
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        let preview = enabled.preview(&s, &json!({})).unwrap();
        let proof = preview.range_proof.as_ref().unwrap();
        assert!(preview.size[0] < 515);
        let review = preview.highlights.as_ref().unwrap();
        assert_eq!(review.position, [1, 1]);
        assert_eq!(review.size, [184, 4]);
        let at = (review.size[0] + 1) * 4;
        let clipped = review.rgba(0.0, false, || false).unwrap();
        let dimmed = review.rgba(-2.0, false, || false).unwrap();
        let rolled = review.rgba(0.0, true, || false).unwrap();
        assert_eq!(&clipped[at..at + 4], &[0, 255, 255, 32]);
        assert_eq!(&dimmed[at..at + 4], &[0, 255, 188, 32]);
        assert!(rolled[at + 2] < rolled[at + 1] && rolled[at + 1] < 255);
        assert_eq!(rolled[at + 3], 32);
        assert!(review.rgba(f32::NAN, true, || false).is_err());
        assert!(review.rgba(17.0, true, || false).is_err());
        assert!(review.rgba(0.0, true, || true).is_err());
        assert_eq!(review.rgba(0.0, false, || false).unwrap(), clipped);
        assert_eq!(proof.before.below_black, 1);
        assert_eq!(proof.before.above_white, 2);
        assert_eq!(proof.before.blocks().next(), Some(Some([-0.5, 4.0])));
        assert_eq!(proof.before.blocks().last(), Some(Some([0.0, 3.0])));
        let Replacement::Pixels(staged) = &preview.replacement else { panic!() };
        let expected = staged.read_region(bounds);
        let after = at + 92 * 4;
        for c in 0..3 {
            let v = expected[(515 + 1) * 4 + c] * 0.25;
            let encoded = photocraft_color::convert::linear_to_srgb(v.clamp(0.0, 1.0));
            assert_eq!(dimmed[after + c], (255.0 * encoded).round() as u8);
        }
        let pixels = expected.chunks_exact(4);
        assert_eq!(proof.pixels, pixels.len());
        assert_eq!(proof.after.above_white, pixels.clone().filter(|p| p[..3].iter().any(|&v| v > 1.0)).count());
        assert_eq!(proof.after.below_black, pixels.clone().filter(|p| p[..3].iter().any(|&v| v < 0.0)).count());
        let rgb = pixels.flat_map(|p| p[..3].iter().copied());
        assert_eq!(proof.after.extrema, Some([rgb.clone().fold(f32::INFINITY, f32::min), rgb.fold(f32::NEG_INFINITY, f32::max)]));
    }

    #[test]
    fn native_optics_closeup_follows_the_strongest_change_across_tiles() {
        let mut s = crate::session();
        let bounds = Rect::new(0, 0, 1031, 67);
        s.execute("file.new", json!({"width":1031,"height":67,"depth":32,"mode":"rgb"})).unwrap();
        s.edit("Wide source", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
            let mut source = Surface::new(PixelFormat::RGBA32F);
            source.fill_rect(bounds, &[0.01, 0.01, 0.01, 1.0]);
            source.fill_rect(Rect::new(998, 35, 1010, 46), &[1.0, 0.0, 0.0, 1.0]);
            *active = Some(doc.insert_above(*active, Layer::new("Wide", LayerContent::Raster(source))));
            Ok(())
        })
        .unwrap();
        s.execute("select.all", json!({})).unwrap();
        s.import_plugin_for_review(&optical_package(1)).unwrap();
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        let preview = enabled.preview(&s, &json!({})).unwrap();
        assert!(preview.size[0] < bounds.width() as usize);
        let ([width, _], pair) = preview.closeup.as_ref().unwrap();
        assert!(pair.chunks_exact(*width * 4).any(|row| row[..*width * 2].chunks_exact(4).any(|p| p[0] > p[1])));
        let Replacement::Pixels(staged) = &preview.replacement else { panic!() };
        let expected = staged.read_region(bounds);
        enabled.apply(&mut s).unwrap();
        let d = s.active().unwrap();
        let output = d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(bounds);
        assert_eq!(output, expected);
    }

    #[test]
    fn masked_highlights_cannot_feed_float_bloom_or_appear_in_the_preview() {
        for version in [1, 3, 4, 5, 6, 7] {
            check_masked_highlights(version);
        }
    }

    fn check_masked_highlights(version: u8) {
        let mut s = session(32);
        let hole = Rect::new(8, 8, 9, 9);
        s.edit("masked source", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::LinearSrgb.profile().to_bytes());
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.fill_rect(Rect::new(4, 4, 16, 16), &[1.0]);
            selection.fill_rect(hole, &[0.0]);
            doc.selection = Some(selection);
            let mut source = Surface::new(PixelFormat::RGBA32F);
            source.fill_rect(Rect::new(4, 4, 16, 16), &[0.0, 0.0, 0.0, 1.0]);
            source.fill_rect(hole, &[20.0, 20.0, 20.0, 1.0]);
            *active = Some(doc.insert_above(*active, Layer::new("source", LayerContent::Raster(source))));
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&optical_package(version)).unwrap();
        let mut enabled = s.review_portrait().unwrap().enable(&s).unwrap();
        let preview = enabled.preview(&s, &json!({})).unwrap();
        assert_eq!(preview.changed, 0);
        let at = 4 * (4 * preview.size[0] + 4);
        let proof = preview.range_proof.as_ref().unwrap();
        assert_eq!(proof.before.above_white, 0);
        let review = preview.highlights.as_ref().unwrap();
        let pair = review.rgba(0.0, true, || false).unwrap();
        let masked = 4 * (4 * review.size[0] + 4);
        assert_eq!(&pair[masked..masked + 4], &[0; 4]);
        assert_eq!(proof.before.blocks().nth(at / 4), Some(None));
        assert_eq!(proof.after.blocks().nth(at / 4), Some(None));
        assert_eq!(&preview.before[at..at + 4], &[0; 4]);
        assert_eq!(&preview.rgba[at..at + 4], &[0; 4]);
        s.edit("change profile", |doc, _| {
            doc.icc_profile = Some(craft_cms::Builtin::Srgb.profile().to_bytes());
            Ok(())
        })
        .unwrap();
        assert!(enabled.controls(&s).is_err());
        assert!(s.review_portrait().is_err());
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

    #[test]
    fn plugin_review_reopens_the_photocraft_template_catalog() {
        use craft_plugin_review::{Template, reference::Reference};
        let mut count = 0;
        let bounds = Rect::new(0, 0, W, H);
        // Frozen API 1.36 author output exercises signed filters and multi-tab
        // controls independently of the catalog compiled into the current SDK.
        let authored = [
            ("CrossGrain", Reference::Grade, include_bytes!("fixtures/CrossGrain.craftplugin").to_vec()),
            ("TurningBlur", Reference::Grade, include_bytes!("fixtures/TurningBlur.craftplugin").to_vec()),
        ];
        let catalog = Template::search("", Some("PhotoCraft")).map(|item| {
            let recipe = item.template.create("org.example.fixture").unwrap().recipe().unwrap();
            (item.template.name, item.template.operation, recipe.pack().unwrap())
        });
        for (name, operation, bytes) in catalog.chain(authored) {
            eprintln!("PhotoCraft fixture {name}");
            let mut s = session(8);
            let target = s.active().unwrap().active_layer.unwrap();
            s.edit("Test colors", |doc, _| {
                let surf = doc.layer_mut(target).unwrap().surface_mut().unwrap();
                for (area, rgba) in [
                    (Rect::new(4, 4, 14, 11), [1., 1., 1., 1.]),
                    (Rect::new(19, 6, 31, 17), [0., 0.25, 0.6, 1.]),
                    (Rect::new(12, 18, 34, 23), [0.9, 0.2, 0.1, 1.]),
                ] {
                    surf.fill_rect(area, &photocraft_raster::from_rgba(&surf.format(), rgba));
                }
                Ok(())
            })
            .unwrap();
            let mut sources = Vec::new();
            let mend = operation == Reference::Mend;
            if !mend {
                for (label, color) in [("Red", [1., 0., 0., 1.]), ("Blue", [0., 0., 1., 1.])] {
                    s.execute("layer.new.layer", json!({"name":label})).unwrap();
                    s.edit("Donor", |doc, active| {
                        let surf = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
                        surf.fill_rect(bounds, &photocraft_raster::from_rgba(&surf.format(), color));
                        Ok(())
                    })
                    .unwrap();
                    sources.push((s.active().unwrap().active_layer.unwrap(), pixels(&s)));
                }
                s.execute("layer.select", json!({"layer":target.0})).unwrap();
            }
            s.execute("select.rect", json!({"x":2,"y":2,"width":36,"height":26})).unwrap();
            let original = pixels(&s);
            s.import_plugin_for_review(&bytes).unwrap();
            let mut review = s.review_portrait().unwrap();
            assert!(!review.package().status.enabled);
            if review.package().required.reference {
                review.choose_reference(0).unwrap();
            }
            if review.package().required.second_reference {
                review.choose_second_reference(1).unwrap();
            }
            let mut enabled = review.enable(&s).unwrap();
            let params = if mend { json!({"strokes":[[[18,14,0.9],[20,14,0.8]]]}) } else { json!({}) };
            let result = enabled.preview(&s, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(original, pixels(&s));
            if !mend && result.changed == 0 {
                assert!(enabled.apply(&mut s).is_err());
                assert_eq!(original, pixels(&s));
                eprintln!("{name} left the sample unchanged");
            } else {
                enabled.apply(&mut s).unwrap();
                let after = pixels(&s);
                assert!(original != after, "{name}");
                let d = s.active().unwrap();
                let saved = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
                let fresh = photocraft_format::load_from_bytes(&saved).unwrap();
                assert_eq!(fresh.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(bounds), after, "{name}");
                for (id, pixels) in sources {
                    assert_eq!(fresh.layer(id).unwrap().surface().unwrap().read_region(bounds), pixels);
                }
                s.execute("edit.undo", json!({})).unwrap();
                assert_eq!(pixels(&s), original, "{name}");
                s.execute("edit.redo", json!({})).unwrap();
                assert_eq!(pixels(&s), after, "{name}");
            }
            count += 1;
        }
        eprintln!("PhotoCraft completed {count} template fixtures");
        assert!(count >= 59);
    }
}
