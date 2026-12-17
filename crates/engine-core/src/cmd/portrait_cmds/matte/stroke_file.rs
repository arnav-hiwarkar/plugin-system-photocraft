//! Desktop Stroke review only. A file carries samples, never a preview or approval.
use super::{EnabledMatte, PenSample, Recipe, Rect, Session, spill};
use craft_plugin_review::{input::SelectedFile, output::Destination};
use std::path::Path;

const LIMIT: u64 = 352 * 1024;
const INVALID: &str = "Invalid or incomplete stroke samples.";
const MAGIC: &[u8] = b"PCSTROKE\x01document-px-top-left-xy-right-down\0";

/// One metadata-only picker decision, with the stroke format's fixed byte limit.
pub struct StrokeSource(SelectedFile);

impl StrokeSource {
    pub fn capture(path: &Path) -> Result<Self, String> {
        SelectedFile::capture(path, LIMIT).map(Self)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

struct Format {
    header: Vec<u8>,
    width: f32,
    height: f32,
    pressure: bool,
    tilt: bool,
}

impl EnabledMatte {
    fn check_stroke_source(&self, s: &Session) -> Result<(), String> {
        self.grant.revalidate(&s.plugin_review, &super::Scope::read(s, &self.recipe)?)
    }

    fn stroke_format(&self, s: &Session) -> Result<Format, String> {
        let Recipe::Stroke(brush, style) = &self.recipe else { return Err("Enable Stroke first.".into()) };
        self.check_stroke_source(s)?;
        let status = s.plugin_review_status().ok_or("Review closed.")?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let selection = doc.selection.as_ref().ok_or("Missing selection.")?;
        let (w, h) = (doc.size.width, doc.size.height);
        // Hash the actual GRAY8 coverage, not the downsampled guide or a session generation.
        let mut hash = blake3::Hasher::new();
        let mut samples = Vec::new();
        let mut bytes = Vec::new();
        let scratch = spill::read_error_generation();
        for y in (0..h).step_by(64) {
            selection.read_region_into(Rect::new(0, y as i32, w as i32, (y + 64).min(h) as i32), &mut samples);
            bytes.clear();
            bytes.extend(samples.iter().map(|v| (v * 255.).round() as u8));
            hash.update(&bytes);
        }
        spill::check_since(scratch)?;
        let mut header = MAGIC.to_vec();
        for field in [status.id, status.digest] {
            header.extend(u16::try_from(field.len()).map_err(|_| INVALID)?.to_le_bytes());
            header.extend(field.as_bytes());
        }
        header.extend(w.to_le_bytes());
        header.extend(h.to_le_bytes());
        header.extend(hash.finalize().as_bytes());
        Ok(Format {
            header,
            width: w as f32,
            height: h as f32,
            pressure: brush.pressure_size > 0. || brush.pressure_flow > 0. || style.pressure_curve != 0.,
            tilt: style.tilt_offset > 0. || style.tilt_flow > 0.,
        })
    }

    /// Host only, following a separate one-file write confirmation in the desktop panel.
    pub fn save_strokes(&self, s: &Session, path: &Path, strokes: &[Vec<PenSample>]) -> Result<(), String> {
        self.save_strokes_to(s, &Destination::capture(path)?, strokes)
    }

    /// The desktop picker retains the original folder identity across the confirmation prompt.
    pub fn save_strokes_to(&self, s: &Session, destination: &Destination, strokes: &[Vec<PenSample>]) -> Result<(), String> {
        let bytes = self.stroke_format(s)?.encode(strokes)?;
        let stage = destination.stage(&bytes, || self.check(s))?;
        self.check_stroke_source(s)?;
        stage.publish()
    }

    /// Host only, following a separate one-file read confirmation. Caller confirms replacement.
    pub fn load_strokes(&self, s: &Session, path: &Path) -> Result<Vec<Vec<PenSample>>, String> {
        let format = self.stroke_format(s)?;
        self.read_strokes(s, format, StrokeSource::capture(path)?)
    }

    /// Consume the desktop picker's original identity only after explicit read consent.
    pub fn load_strokes_from(&self, s: &Session, source: StrokeSource) -> Result<Vec<Vec<PenSample>>, String> {
        self.read_strokes(s, self.stroke_format(s)?, source)
    }

    fn read_strokes(&self, s: &Session, format: Format, source: StrokeSource) -> Result<Vec<Vec<PenSample>>, String> {
        let bytes = source.0.read()?;
        self.check_stroke_source(s)?;
        format.decode(&bytes)
    }
}

impl Format {
    fn validate(&self, p: PenSample) -> Result<(), String> {
        if !(0.0..=self.width).contains(&p.x)
            || !(0.0..=self.height).contains(&p.y)
            || p.pressure.map_or(self.pressure, |v| !(0.0..=1.).contains(&v))
            || p.tilt.map_or(self.tilt, |axes| axes.into_iter().any(|v| !(-1.0..=1.).contains(&v)))
        {
            return Err("Invalid document position, pressure or tilt for this brush.".into());
        }
        Ok(())
    }

    fn encode(&self, strokes: &[Vec<PenSample>]) -> Result<Vec<u8>, String> {
        if !(1..=64).contains(&strokes.len()) {
            return Err(INVALID.into());
        }
        let mut bytes = self.header.clone();
        bytes.push(strokes.len() as u8);
        for stroke in strokes {
            if !(1..=256).contains(&stroke.len()) {
                return Err(INVALID.into());
            }
            bytes.extend((stroke.len() as u16).to_le_bytes());
            for &p in stroke {
                self.validate(p)?;
                bytes.push(u8::from(p.pressure.is_some()) | (u8::from(p.tilt.is_some()) << 1));
                for v in [p.x, p.y].into_iter().chain(p.pressure).chain(p.tilt.into_iter().flatten()) {
                    bytes.extend(v.to_le_bytes());
                }
            }
        }
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        Ok(bytes)
    }

    fn decode(&self, bytes: &[u8]) -> Result<Vec<Vec<PenSample>>, String> {
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        // Match the entire expected header without allocating from untrusted field lengths.
        let mut input = bytes.strip_prefix(self.header.as_slice()).ok_or("Use a v1 stroke file for this exact package, canvas and selection.")?;
        let count = u8::from_le_bytes(take(&mut input)?);
        if !(1..=64).contains(&count) {
            return Err(INVALID.into());
        }
        let mut strokes = Vec::new();
        for _ in 0..count {
            let len = u16::from_le_bytes(take(&mut input)?);
            if !(1..=256).contains(&len) {
                return Err(INVALID.into());
            }
            let mut stroke = Vec::with_capacity(len.into());
            for _ in 0..len {
                let [flags] = take(&mut input)?;
                if flags > 3 {
                    return Err(INVALID.into());
                }
                let mut number = || take(&mut input).map(f32::from_le_bytes);
                let p = PenSample {
                    x: number()?,
                    y: number()?,
                    pressure: if flags & 1 != 0 { Some(number()?) } else { None },
                    tilt: if flags & 2 != 0 { Some([number()?, number()?]) } else { None },
                };
                self.validate(p)?;
                stroke.push(p);
            }
            strokes.push(stroke);
        }
        if !input.is_empty() {
            return Err(INVALID.into());
        }
        Ok(strokes)
    }
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], String> {
    let (value, rest) = input.split_first_chunk::<N>().ok_or(INVALID)?;
    *input = rest;
    Ok(*value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_round_trip_preserves_absent_channels_and_rejects_corruption() {
        let mut format = Format { header: MAGIC.to_vec(), width: 2., height: 1., pressure: false, tilt: false };
        let mouse = PenSample { x: 0.5, y: 1., pressure: None, tilt: None };
        let pen = PenSample { x: 2., y: 0., pressure: Some(0.), tilt: Some([-1., 1.]) };
        let paths = vec![vec![mouse, pen], vec![pen]];
        let bytes = format.encode(&paths).unwrap();
        assert_eq!(format.decode(&bytes).unwrap(), paths);
        for len in 0..bytes.len() {
            assert!(format.decode(&bytes[..len]).is_err());
        }
        let mut bad = bytes.clone();
        bad.push(0);
        assert!(format.decode(&bad).is_err());
        let mut corrupt = |offset: usize, data: &[u8]| {
            bad.clone_from(&bytes);
            bad[offset..offset + data.len()].copy_from_slice(data);
            assert!(format.decode(&bad).is_err());
        };
        corrupt(8, &[2]);
        corrupt(MAGIC.len(), &[65]);
        corrupt(MAGIC.len() + 1, &257u16.to_le_bytes());
        corrupt(MAGIC.len() + 3, &[4]);
        corrupt(MAGIC.len() + 4, &f32::NAN.to_le_bytes());
        corrupt(MAGIC.len() + 4, &3f32.to_le_bytes());
        corrupt(bytes.len() - 12, &1.1f32.to_le_bytes());
        corrupt(bytes.len() - 4, &(-1.1f32).to_le_bytes());
        format.pressure = true;
        assert!(format.decode(&bytes).is_err());
        format.pressure = false;
        format.tilt = true;
        assert!(format.decode(&bytes).is_err());
        let max = vec![vec![pen; 256]; 64];
        assert_eq!(format.decode(&format.encode(&max).unwrap()).unwrap(), max);
    }
}
