use super::{Primaries, ReferencePreview, Target, refuse};
use crate::{Session, color_cmds::ColorExt};
use craft_plugin_review::{
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_codecs as codecs;
use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_doc::{Layer, LayerContent, LayerId, PixelFormat};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_BYTES: u64 = 16 << 20;

#[derive(Clone, PartialEq)]
struct Scope {
    target: Target,
    name: String,
    selected: Vec<LayerId>,
    active: u64,
    generation: u64,
    display: u64,
}

impl Scope {
    fn read(s: &Session) -> Result<Self, String> {
        let target = super::target(s, [None, None], true).map_err(|e| e.to_string())?;
        let state = s.active().ok_or("Document closed.")?;
        let doc = &state.doc;
        if s.authorize.is_some()
            || s.color_restrict.is_some()
            || s.filter_mask_layer.is_some()
            || doc.timeline.is_some()
            || doc.depth != photocraft_color::SampleType::U8
            || !matches!(target.profile.as_ref().and_then(|p| p.primaries(doc.depth).ok()), Some(Primaries::Rec709))
            || crate::proof_sim::hdr_active(s.color(), doc)
            || s.color().proof_ref(doc.id).is_some_and(|p| p.enabled || p.gamut_warning)
        {
            return Err("Use the editor directly on a still 8-bit sRGB document without proof or HDR preview.".into());
        }
        let [w, h] = [doc.size.width, doc.size.height];
        if doc.has_artboards() || !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || w * h > 16_777_216 {
            return Err("Choose a single canvas without artboards up to 8192 per side and 16,777,216 pixels.".into());
        }
        Ok(Self {
            target,
            name: doc.name.clone(),
            selected: state.selected_layers().to_vec(),
            active: s.active_generation(),
            generation: s.place_generation,
            display: s.color().display_signature(doc),
        })
    }
    fn canvas(&self) -> [u32; 2] {
        [self.target.bounds.width(), self.target.bounds.height()]
    }
}

// The decoder exposes ICC and CICP, but discards these older colour declarations.
fn check_png_color(bytes: &[u8]) -> Result<(), &'static str> {
    const INVALID: &str = "Choose a complete, still sRGB PNG.";
    const COLOR: &str = "Convert this PNG to sRGB before placing it.";
    const SRGB: [u32; 8] = [31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000];
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n").ok_or(INVALID)?;
    while let Some(header) = rest.get(..8) {
        let n = u32::from_be_bytes(header[..4].try_into().map_err(|_| INVALID)?) as usize;
        let (chunk, tail) = rest.split_at_checked(n.checked_add(12).ok_or(INVALID)?).ok_or(INVALID)?;
        let data = &chunk[8..8 + n];
        match &header[4..] {
            b"gAMA" if data != 45455_u32.to_be_bytes() => return Err(COLOR),
            b"cHRM" if n != 32 || !data.chunks_exact(4).zip(SRGB).all(|(v, expected)| v == expected.to_be_bytes()) => return Err(COLOR),
            b"acTL" => return Err(INVALID),
            b"IEND" if n == 0 && tail.is_empty() => return Ok(()),
            b"IEND" => return Err(INVALID),
            _ => {}
        }
        rest = tail;
    }
    Err(INVALID)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) || !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES) {
        return Err("Missing or invalid image. Relink a regular PNG up to 16 MiB.".into());
    }
    File::open(path).and_then(|f| codecs::read_bounded(f, MAX_BYTES)).map_err(|_| "Cannot read this PNG. Relink it.".into())
}

#[derive(Clone)]
struct Source {
    path: PathBuf,
    digest: blake3::Hash,
}
impl Source {
    fn verify(&self) -> Result<(), String> {
        if blake3::hash(&read(&self.path)?) != self.digest {
            return Err("PNG changed. Relink and approve the new thumbnail.".into());
        }
        Ok(())
    }
}

struct Asset {
    source: Source,
    image: Arc<codecs::Image>,
    size: [u32; 2],
}

pub struct Review {
    offer: ToolOffer,
    scope: Scope,
    fit: bool,
    asset: Option<Asset>,
}

impl Session {
    pub fn review_place(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|s| s.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Place { fit } = &offer.tool.command else { return Ok(None) };
        Ok(Some(Review { fit: *fit, offer, scope: Scope::read(self)?, asset: None }))
    }
}

fn display(s: &Session) -> Result<Option<Arc<craft_cms::Transform>>, String> {
    let doc = &s.active().ok_or("Document closed.")?.doc;
    Ok(s.color().canvas_display(doc).map_err(|e| e.to_string())?.transform.clone())
}

impl Review {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn destination(&self) -> String {
        let [w, h] = self.scope.canvas();
        let mode = if self.fit { "Fit inside canvas" } else { "Natural size" };
        format!("{} #{} · revision {} · {w} × {h} · {mode}", self.scope.name, self.scope.target.doc.0, self.scope.target.revision)
    }
    pub fn check(&self, s: &Session) -> Result<(), String> {
        if !self.offer.is_current(&s.plugin_review) || self.scope != Scope::read(s)? {
            return Err("Package, document or selection changed. Review again.".into());
        }
        Ok(())
    }
    fn retire(&mut self, s: &mut Session) {
        s.place_generation = s.place_generation.wrapping_add(1);
        self.scope.generation = s.place_generation;
    }
    pub fn choose(&mut self, s: &mut Session, path: &Path) -> Result<ReferencePreview, String> {
        self.check(s)?;
        self.retire(s);
        self.asset = None;
        let bytes = read(path)?;
        check_png_color(&bytes)?;
        let options = codecs::DecodeOptions { limits: codecs::Limits::new(4096, 4096, 8_388_608, 32 << 20), ..Default::default() };
        let image = codecs::decode_as_with(codecs::Format::Png, &bytes, &options).map_err(|_| "Choose a valid PNG within the image limits.")?;
        if image.sample_type() != codecs::SampleType::U8
            || !image.warnings.is_empty()
            || image.cicp.is_some()
            || image.icc.as_ref().is_some_and(|bytes| !craft_cms::Profile::parse(bytes).is_ok_and(|p| p.same_colors(craft_cms::Builtin::Srgb.profile())))
        {
            return Err("Use a single 8-bit sRGB or untagged PNG without decode warnings.".into());
        }
        let image = image.convert(codecs::ChannelLayout::Rgba, codecs::SampleType::U8);
        let [w, h] = [image.width(), image.height()];
        let [cw, ch] = self.scope.canvas();
        let size = if self.fit {
            if cw * h <= ch * w { [cw, ((h * cw + w / 2) / w).max(1)] } else { [((w * ch + h / 2) / h).max(1), ch] }
        } else if w <= cw && h <= ch {
            [w, h]
        } else {
            return Err("Natural size exceeds the canvas. Choose a smaller PNG or a fit package.".into());
        };
        let mut thumbnail = super::reference_preview(image.data().as_chunks::<4>().0, w as usize, h as usize);
        thumbnail.rgba = super::native_optics::display_bytes(thumbnail.rgba.iter().map(|&v| f32::from(v) / 255.).collect(), display(s)?.as_deref(), &|| false)?;
        self.asset = Some(Asset { source: Source { path: path.to_owned(), digest: blake3::hash(&bytes) }, image: Arc::new(image), size });
        Ok(thumbnail)
    }
    pub fn details(&self) -> Option<(String, [u32; 2])> {
        let a = self.asset.as_ref()?;
        let name = a.source.path.file_name()?.to_string_lossy();
        let [w, h] = a.size;
        let [cw, ch] = self.scope.canvas();
        Some((format!("{name:?} · {} × {} → {w} × {h}\nBLAKE3 {}", a.image.width(), a.image.height(), a.source.digest), [cw - w, ch - h]))
    }
    pub fn verify(&self) -> Result<(), String> {
        self.asset.as_ref().ok_or("Choose a PNG.")?.source.verify()
    }
    pub fn start(&mut self, s: &mut Session, position: [u32; 2]) -> Result<Job, String> {
        self.check(s)?;
        self.retire(s);
        let asset = self.asset.as_ref().ok_or("Choose a PNG.")?;
        let canvas = self.scope.canvas();
        if (0..2).any(|i| position[i] > canvas[i] - asset.size[i]) {
            return Err("Keep the image inside the canvas.".into());
        }
        let grant = s.plugin_review.enable_tool(&self.offer, self.scope.clone())?;
        let ticket = grant.begin(&s.plugin_review, &self.scope)?;
        Ok(Job { grant, ticket, display: display(s)?, source: asset.source.clone(), image: asset.image.clone(), position, size: asset.size, canvas })
    }
}

pub struct Job {
    display: Option<Arc<craft_cms::Transform>>,
    grant: ToolGrant<Scope>,
    ticket: Ticket,
    source: Source,
    image: Arc<codecs::Image>,
    position: [u32; 2],
    size: [u32; 2],
    canvas: [u32; 2],
}

pub struct Preview {
    grant: ToolGrant<Scope>,
    ticket: Ticket,
    source: Source,
    output: Surface,
}

impl Job {
    pub fn render(self, stop: &AtomicBool) -> Result<(Preview, ReferencePreview), String> {
        let check = || if stop.load(Ordering::Acquire) || self.ticket.is_cancelled() { Err("Placement cancelled.") } else { Ok(()) };
        check()?;
        self.source.verify()?;
        let [cw, ch] = self.canvas;
        let [x, y] = self.position;
        let [w, h] = self.size;
        let mut output = Surface::new(PixelFormat::RGBA8);
        let mut row = Vec::with_capacity(w as usize * 4);
        let sw = self.image.width();
        let sh = self.image.height();
        let step = cw.max(ch).div_ceil(384);
        let size = [cw.div_ceil(step) as usize, ch.div_ceil(step) as usize];
        let mut blocks = vec![[0.0f64; 4]; size[0] * size[1]];
        for j in 0..h {
            check()?;
            row.clear();
            let sy = (2 * j + 1) * sh / (2 * h);
            for i in 0..w {
                let sx = (2 * i + 1) * sw / (2 * w);
                let offset = ((sy * sw + sx) * 4) as usize;
                let pixel = &self.image.data()[offset..offset + 4];
                row.extend_from_slice(pixel);
                let block = &mut blocks[((y + j) / step) as usize * size[0] + ((x + i) / step) as usize];
                let alpha = f64::from(pixel[3]) / 255.;
                for c in 0..3 {
                    block[c] += alpha * f64::from(srgb_to_linear(f32::from(pixel[c]) / 255.));
                }
                block[3] += alpha;
            }
            let area = Rect::new(x as i32, (y + j) as i32, (x + w) as i32, (y + j + 1) as i32);
            output.try_write_interleaved(area, &row).map_err(|_| "Cannot allocate placement pixels.")?;
        }
        let mut samples = Vec::with_capacity(blocks.len() * 4);
        for (index, block) in blocks.into_iter().enumerate() {
            let left = (index % size[0]) as u32 * step;
            let top = (index / size[0]) as u32 * step;
            let count = (cw - left).min(step) * (ch - top).min(step);
            for &v in &block[..3] {
                samples.push(if block[3] > 0. { linear_to_srgb((v / block[3]) as f32) } else { 0. });
            }
            samples.push((block[3] / f64::from(count)) as f32);
        }
        let rgba = super::native_optics::display_bytes(samples, self.display.as_deref(), &|| check().is_err())?;
        output.region_health(Rect::new(0, 0, cw as i32, ch as i32))?;
        check()?;
        Ok((Preview { grant: self.grant, ticket: self.ticket, source: self.source, output }, ReferencePreview { size, rgba }))
    }
}

impl Preview {
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &Scope::read(s)?)
    }
    pub fn apply(self, s: &mut Session) -> crate::Result<Value> {
        s.place_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.place_apply = None;
        result
    }
    pub(super) fn commit(self, s: &mut Session) -> crate::Result<Value> {
        let scope = Scope::read(s).map_err(refuse)?;
        self.grant.finish(&s.plugin_review, &scope, &self.ticket).map_err(refuse)?;
        self.source.verify().map_err(refuse)?;
        self.output.region_health(scope.target.bounds).map_err(refuse)?;
        s.edit("Place image", move |doc, active| {
            let id = doc.insert_above(None, Layer::new("Placed image", LayerContent::Raster(self.output)));
            *active = Some(id);
            Ok(json!({"layer":id.0}))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;
    use std::fs;

    fn package(fit: bool) -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.placement".into(),
            version: [1, 0, 0],
            title: "Place image".into(),
            command: Command::Place { fit },
        }
        .pack()
        .unwrap()
    }

    fn session() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":6,"height":5,"mode":"rgb","depth":8})).unwrap();
        s.edit("Prepare canvas", |doc, active| {
            doc.icc_profile = Some(craft_cms::Builtin::Srgb.profile().to_bytes());
            *active = Some(doc.insert_above(None, Layer::new("Base", LayerContent::Raster(Surface::new(PixelFormat::RGBA8)))));
            Ok(())
        })
        .unwrap();
        s
    }

    fn png(path: &Path, red: u8) {
        let image = codecs::Image::from_u8(2, 1, codecs::ChannelLayout::Rgba, vec![red, 0, 0, 255, 0, 0, 255, 128]).unwrap();
        fs::write(path, codecs::encode(&image, codecs::Format::Png, &Default::default()).unwrap()).unwrap();
    }

    #[test]
    fn reject_linear_gamma_and_foreign_primaries_before_decoding() {
        fn tagged(tag: &[u8; 4], data: &[u32]) -> Vec<u8> {
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.extend((data.len() as u32 * 4).to_be_bytes());
            bytes.extend_from_slice(tag);
            for value in data {
                bytes.extend(value.to_be_bytes());
            }
            bytes.extend([0; 8]);
            bytes.extend(b"IEND");
            bytes.extend([0; 4]);
            bytes
        }
        assert!(check_png_color(&tagged(b"gAMA", &[45455])).is_ok());
        assert!(check_png_color(&tagged(b"gAMA", &[100000])).is_err());
        assert!(check_png_color(&tagged(b"cHRM", &[31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000])).is_ok());
        assert!(check_png_color(&tagged(b"cHRM", &[31270, 32900, 68000, 32000, 26500, 69000, 15000, 6000])).is_err());
        assert!(check_png_color(&tagged(b"gAMA", &[45455])[..18]).is_err());
    }

    fn preview(review: &mut Review, s: &mut Session, position: [u32; 2]) -> Preview {
        review.start(s, position).unwrap().render(&AtomicBool::new(false)).unwrap().0
    }

    #[test]
    fn file_and_library_only_place_the_chosen_pixels_and_reopen_without_sources() {
        for fit in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("placement.craftplugin");
            let image = dir.path().join("pick.png");
            fs::write(&file, package(fit)).unwrap();
            png(&image, 255);
            let mut s = session();
            if fit {
                let library = super::super::library::Catalog::scan(dir.path(), || false).unwrap();
                let target = library.entries[0].target(Host::PhotoCraft).unwrap();
                assert_eq!(target.route, super::super::library::Route::Tool);
                assert!(target.refusal.is_none());
                assert!(s.import_package_entry(&library.entries[0]).unwrap().is_none());
            } else {
                assert!(s.import_package_file(&file).unwrap().is_none());
            }
            let history = s.active().unwrap().history.past_len();
            let original = s.active().unwrap().doc.layers.clone();
            let mut review = s.review_place().unwrap().unwrap();
            assert!(review.details().is_none());
            assert!(review.start(&mut s, [0, 0]).is_err());
            assert!(s.execute(super::super::ID, json!({"path":image})).is_err());
            let thumbnail = review.choose(&mut s, &image).unwrap();
            assert_eq!(thumbnail.size, [2, 1]);
            assert_eq!(thumbnail.rgba[7], 128);
            let [x, y] = review.details().unwrap().1;
            assert_eq!([x, y], if fit { [0, 2] } else { [4, 4] });
            assert!(review.start(&mut s, [x + 1, y]).is_err());
            let result = preview(&mut review, &mut s, [x, y]);
            assert_eq!(s.active().unwrap().doc.layers, original);
            assert_eq!(s.active().unwrap().history.past_len(), history);
            let staged = result.output.clone();
            assert_eq!(staged.rgba(x as i32, y as i32), [1., 0., 0., 1.]);
            assert_eq!(staged.rgba(x as i32, y as i32 - 1), [0.; 4]);
            assert!((staged.rgba(5, 4)[3] - 128. / 255.).abs() < 1e-5);
            result.apply(&mut s).unwrap();
            s.clear_plugin_review();
            fs::remove_file(&image).unwrap();
            fs::remove_file(&file).unwrap();
            let d = s.active().unwrap();
            assert_eq!(d.history.past_len(), history + 1);
            let id = d.active_layer.unwrap();
            assert_eq!(d.doc.layers.last().unwrap().id, id);
            assert_eq!(d.doc.effective_locks(id), Default::default());
            let bytes = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
            let reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
            assert_eq!(reopened.layer(id).unwrap().surface(), Some(&staged));
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.active().unwrap().doc.layers, original);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(crate::active_layer_of(&s).unwrap().surface(), Some(&staged));
        }
    }

    #[test]
    fn changed_missing_and_relinked_sources_retire_previous_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.png");
        let mut s = session();
        s.import_plugin_for_review(&package(false)).unwrap();
        let mut review = s.review_place().unwrap().unwrap();
        let history = s.active().unwrap().history.past_len();
        png(&path, 255);
        review.choose(&mut s, &path).unwrap();
        let old = preview(&mut review, &mut s, [0, 0]);
        png(&path, 0);
        assert!(review.verify().is_err());
        assert!(old.apply(&mut s).is_err());
        assert!(review.start(&mut s, [0, 0]).unwrap().render(&AtomicBool::new(false)).is_err());
        review.choose(&mut s, &path).unwrap();
        let old = preview(&mut review, &mut s, [0, 0]);
        fs::remove_file(&path).unwrap();
        assert!(old.apply(&mut s).is_err());
        let alternate = dir.path().join("other.png");
        png(&alternate, 64);
        review.choose(&mut s, &alternate).unwrap();
        let stale = preview(&mut review, &mut s, [0, 0]);
        review.choose(&mut s, &alternate).unwrap();
        assert!(stale.apply(&mut s).is_err());
        let current = preview(&mut review, &mut s, [1, 1]);
        assert_eq!(s.active().unwrap().history.past_len(), history);
        current.apply(&mut s).unwrap();
        assert!((crate::active_layer_of(&s).unwrap().surface().unwrap().rgba(1, 1)[0] - 64. / 255.).abs() < 1e-5);
    }

    #[test]
    fn cancellation_replacement_and_document_changes_never_commit_a_stale_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        png(&path, 123);
        let mut s = session();
        s.import_plugin_for_review(&package(false)).unwrap();
        let mut review = s.review_place().unwrap().unwrap();
        review.choose(&mut s, &path).unwrap();
        let original = s.active().unwrap().doc.layers.clone();
        let old = preview(&mut review, &mut s, [1, 0]);
        assert!(review.start(&mut s, [0, 0]).unwrap().render(&AtomicBool::new(true)).is_err());
        assert!(old.apply(&mut s).is_err());
        let old = preview(&mut review, &mut s, [1, 0]);
        s.import_plugin_for_review(&package(false)).unwrap();
        assert!(old.apply(&mut s).is_err());
        let mut review = s.review_place().unwrap().unwrap();
        review.choose(&mut s, &path).unwrap();
        let old = preview(&mut review, &mut s, [1, 0]);
        s.execute("select.all", json!({})).unwrap();
        assert!(old.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().doc.layers, original);
    }

    #[test]
    fn invalid_or_oversized_png_drops_the_old_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        png(&path, 123);
        let mut s = session();
        s.import_plugin_for_review(&package(true)).unwrap();
        let mut review = s.review_place().unwrap().unwrap();
        review.choose(&mut s, &path).unwrap();
        let old = preview(&mut review, &mut s, [0, 0]);
        fs::write(&path, b"not an image").unwrap();
        assert!(review.choose(&mut s, &path).is_err());
        assert!(review.details().is_none());
        png(&path, 123);
        assert!(old.apply(&mut s).is_err());
        File::options().write(true).open(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert!(review.choose(&mut s, &path).is_err());
        let wide = codecs::Image::from_u8(4097, 1, codecs::ChannelLayout::Rgb, vec![0; 4097 * 3]).unwrap();
        fs::write(&path, codecs::encode(&wide, codecs::Format::Png, &Default::default()).unwrap()).unwrap();
        assert!(review.choose(&mut s, &path).is_err());
        assert!(review.start(&mut s, [0, 0]).is_err());
    }
}
