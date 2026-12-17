use super::{NewChannel, PixelFormat, Rect, Surface};
use craft_plugin_review::develop::Develop;
use photocraft_doc::{AlphaChannel, ColorIndicates, Document};

#[derive(Clone, PartialEq)]
pub(super) struct Source {
    index: usize,
    name: String,
    indicates: ColorIndicates,
    generation: u64,
}

impl Source {
    fn label(&self) -> String {
        let polarity = match self.indicates {
            ColorIndicates::MaskedAreas => "white selects",
            ColorIndicates::SelectedAreas => "black selects",
        };
        format!("#{} “{}” · {polarity}", self.index + 1, self.name)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Plan {
    pub recipe: Develop,
    sources: Vec<Source>,
    chosen: [Option<usize>; 2],
    output: NewChannel,
}

fn sources(doc: &Document) -> Result<Vec<Source>, String> {
    if doc.channels.len() > 64 {
        return Err("Choose a document with at most 64 saved channels.".into());
    }
    let mut sources = Vec::new();
    for (index, channel) in doc.channels.iter().enumerate() {
        if channel.spot.is_some() || channel.surface.format() != PixelFormat::GRAY8 || !super::channel::valid_name(&channel.name) {
            continue;
        }
        sources.push(Source { index, name: channel.name.clone(), indicates: channel.indicates, generation: channel.surface.generation() });
    }
    if sources.len() < 2 {
        return Err("Save two named 8-bit alpha channels first.".into());
    }
    Ok(sources)
}

impl Plan {
    pub fn new(doc: &Document, recipe: &Develop) -> Result<Self, String> {
        Ok(Self { recipe: recipe.clone(), sources: sources(doc)?, chosen: [None; 2], output: NewChannel::suggest(doc) })
    }

    pub(super) fn pair(&self) -> Result<[&Source; 2], String> {
        let [Some(a), Some(b)] = self.chosen.map(|choice| self.sources.iter().find(|s| Some(s.index) == choice)) else {
            return Err("Choose both alpha channels.".into());
        };
        if a.index == b.index {
            return Err("Choose two different alpha channels.".into());
        }
        Ok([a, b])
    }

    pub fn check(&self, doc: &Document) -> Result<(), String> {
        if sources(doc)? != self.sources {
            return Err("Saved channels changed. Import again.".into());
        }
        self.output.check(doc)
    }

    pub fn destination(&self) -> String {
        let pair = match self.pair() {
            Ok([a, b]) => format!("{} then {}", a.label(), b.label()),
            Err(e) => e,
        };
        format!("{pair} · {} and insert masked Curves above this layer", self.output.destination())
    }

    pub fn saved(&self, surface: &Surface) -> AlphaChannel {
        AlphaChannel::new(self.output.name.clone(), surface.clone())
    }

    pub fn coverage(&self, doc: &Document, bounds: Rect, stop: &impl Fn() -> bool) -> Result<Surface, String> {
        self.check(doc)?;
        let [a, b] = self.pair()?;
        let first = doc.channels.get(a.index).ok_or("First alpha removed.")?;
        let second = doc.channels.get(b.index).ok_or("Second alpha removed.")?;
        let mut mask = Surface::new(PixelFormat::GRAY8);
        for y in bounds.y0..bounds.y1 {
            if stop() {
                return Err("Channel preview cancelled.".into());
            }
            let band = Rect::new(bounds.x0, y, bounds.x1, y + 1);
            let mut values = first.surface.try_read_region(band).map_err(|e| e.to_string())?;
            let other = second.surface.try_read_region(band).map_err(|e| e.to_string())?;
            let code = |channel: &AlphaChannel, v| (channel.selection_strength(v) * 255.).round() as u8;
            for (v, w) in values.iter_mut().zip(other) {
                *v = f32::from(self.recipe.coverage(code(first, *v), code(second, w))) / 255.;
            }
            mask.try_write_region(band, &values).map_err(|e| e.to_string())?;
        }
        Ok(mask)
    }
}

impl super::MatteReview {
    pub fn alpha_choices(&self) -> Option<Vec<(usize, String)>> {
        let super::Recipe::Curves(_, Some(plan)) = &self.scope.recipe else { return None };
        Some(plan.sources.iter().map(|s| (s.index, s.label())).collect())
    }

    pub fn alpha_inputs(&mut self) -> Option<(&mut [Option<usize>; 2], &mut String)> {
        let super::Recipe::Curves(_, Some(plan)) = &mut self.scope.recipe else { return None };
        Some((&mut plan.chosen, &mut plan.output.name))
    }
}
