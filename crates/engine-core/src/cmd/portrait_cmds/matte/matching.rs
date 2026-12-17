use super::{EnabledMatte, LayerId, MatteReview, Output, Recipe, Rect, Surface};
use craft_plugin_review::field::matching::{Estimate, Shot, Transfer};
use photocraft_doc::Document;

impl MatteReview {
    pub fn match_references(&self) -> impl Iterator<Item = &str> {
        self.references.iter().map(|(_, _, label)| label.as_str())
    }

    pub fn choose_match_reference(&mut self, index: usize) -> Result<(), String> {
        let Recipe::Match(_, reference) = &mut self.scope.recipe else { return Err("Choose a Match package.".into()) };
        *reference = None;
        self.scope.target.chosen[0] = None;
        let &(id, generation, _) = self.references.get(index).ok_or("Choose a listed reference layer.")?;
        *reference = Some(id);
        self.scope.target.chosen[0] = Some((id, generation));
        Ok(())
    }
}

impl EnabledMatte {
    pub fn match_proposal(&self) -> Option<&str> {
        let Output::Layers(_, text) = &self.proposal.as_ref()?.output else { return None };
        text.as_deref()
    }
}

pub(super) fn estimate(
    doc: &Document,
    ids: [LayerId; 2],
    area: Rect,
    mask: &Surface,
    transfer: &Transfer,
    stop: &impl Fn() -> bool,
) -> Result<Estimate, String> {
    let width = area.width();
    let height = area.height();
    let count = width as usize * height as usize;
    if count > 4_194_304 {
        return Err("Reduce the selection bounds to at most 4,194,304 pixels for Match.".into());
    }
    let memory = "Cannot allocate Match samples.";
    let mut coverage = Vec::new();
    coverage.try_reserve_exact(count).map_err(|_| memory)?;
    for y in area.y0..area.y1 {
        if stop() {
            return Err("Match cancelled.".into());
        }
        mask.try_append_interleaved(Rect::new(area.x0, y, area.x1, y + 1), &mut coverage).map_err(|e| e.to_string())?;
    }
    mask.region_health(area)?;
    let read = |id| -> Result<Vec<[u8; 4]>, String> {
        let surface = super::super::plain_rgb(doc.layer(id).ok_or("Match layer removed.")?).map_err(|e| e.to_string())?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(|_| memory)?;
        for (row, y) in (area.y0..area.y1).enumerate() {
            if stop() {
                return Err("Match cancelled.".into());
            }
            let start = row * width as usize;
            pixels.resize(start + width as usize, [0; 4]);
            let line = &mut pixels[start..];
            surface.read_rgba8_into(Rect::new(area.x0, y, area.x1, y + 1), line);
            for (pixel, &weight) in line.iter_mut().zip(&coverage[start..]) {
                if weight == 0 || pixel[3] == 0 {
                    *pixel = [0; 4];
                }
            }
        }
        surface.region_health(area)?;
        Ok(pixels)
    };
    let samples = [read(ids[0])?, read(ids[1])?];
    let [reference, target] = samples.each_ref().map(|pixels| Shot { width, height, rgba: pixels.as_flattened(), mask: Some(&coverage) });
    transfer.estimate(reference, target, stop).map_err(str::to_owned)
}
