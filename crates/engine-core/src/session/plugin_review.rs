use super::Session;
use craft_plugin_review::Status;

impl Session {
    pub fn import_plugin_for_review(&mut self, bytes: &[u8]) -> Result<Status, String> {
        self.plugin_review.import(bytes)
    }

    pub fn compare_plugin_receipt(&mut self, line: &str) -> Result<Status, String> {
        self.plugin_review.compare(line)
    }

    pub fn plugin_review_status(&self) -> Option<Status> {
        self.plugin_review.status()
    }

    pub fn clear_plugin_review(&mut self) {
        // Dropping the import revokes every grant and signals its registered workers.
        self.plugin_review.clear();
        self.portrait_apply = None;
        self.card_apply = None;
        self.guide_apply = None;
        self.fusion_apply = None;
        self.mix_apply = None;
        self.matte_apply = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.art_apply = None;
            self.place_apply = None;
            self.art_generation = self.art_generation.wrapping_add(1);
            self.place_generation = self.place_generation.wrapping_add(1);
        }
    }

    /// Identity for the package dialog and outstanding picker callbacks, even before import.
    /// Compare by pointer. Reopening the same file or replacing the session never reuses it
    /// while a caller still holds the old identity.
    pub fn plugin_document(&self) -> &std::sync::Arc<()> {
        &self.plugin_document
    }

    /// Retire private work only. Native edits, history and saved state belong to the document.
    pub fn retire_plugin_document(&mut self) {
        self.clear_plugin_review();
        self.plugin_document = std::sync::Arc::new(());
    }
}

#[cfg(test)]
mod tests;
