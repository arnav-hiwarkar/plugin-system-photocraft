use super::{PixelFormat, SampleType, Surface};
use photocraft_doc::{AlphaChannel, ColorIndicates, Document};
use serde_json::json;
use std::collections::HashSet;

#[derive(Clone, PartialEq)]
pub struct NewChannel {
    pub name: String,
    pub indicates: ColorIndicates,
}

impl NewChannel {
    pub(super) fn suggest(doc: &Document) -> Self {
        let taken: HashSet<_> = doc.channels.iter().map(|c| c.name.trim().to_lowercase()).collect();
        let name = (1..=taken.len() + 1).map(|n| format!("Matte {n}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap_or_else(|| "Matte".into());
        Self { name, indicates: ColorIndicates::MaskedAreas }
    }

    pub(super) fn check(&self, doc: &Document) -> Result<(), String> {
        let name = &self.name;
        if !valid_name(name) {
            return Err("Use 1–64 characters without surrounding spaces, line breaks or control characters.".into());
        }
        let key = name.to_lowercase();
        if crate::channel_cmds::parse_ref(&json!(name), doc).is_some()
            || matches!(key.as_str(), "new" | "targeted" | "layer mask")
            || doc.channels.iter().any(|c| c.name.trim().to_lowercase() == key)
        {
            return Err("That name is reserved or already in use. Choose a new channel name.".into());
        }
        Ok(())
    }

    pub(super) fn destination(&self) -> String {
        let polarity = match self.indicates {
            ColorIndicates::MaskedAreas => "Masked Areas · white selects",
            ColorIndicates::SelectedAreas => "Selected Areas · black selects",
        };
        format!("Create alpha channel “{}” · {polarity}", self.name)
    }

    pub(super) fn blank(&self, depth: SampleType) -> AlphaChannel {
        let mut channel = AlphaChannel::new(self.name.clone(), Surface::new(PixelFormat::GRAY8.with_sample(depth)));
        channel.indicates = self.indicates;
        channel
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !(name.is_empty()
        || name.trim() != name
        || name.chars().count() > 64
        || name.chars().any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
}
