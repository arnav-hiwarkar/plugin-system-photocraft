use craft_plugin_review::SDK_PIN;
use craft_plugin_review::glow::{Package, ReceiptComparison, SCHEMA_ID};
use photocraft_engine_core::{Session, commands, filters, session};
use photocraft_geom::Rect;
use serde_json::json;

#[test]
fn review_stays_off_and_belongs_to_one_session() -> Result<(), String> {
    let package = Package::encode("org.example.glow", [0, 1, 0], SDK_PIN, &["exact", "EC255", "PC255"]).map_err(|e| e.to_string())?;
    let mut first = Session::new();
    let second = Session::new();
    let status = first.import_plugin_for_review(package.bytes())?;
    assert_eq!(status.id, "org.example.glow");
    assert!(!status.enabled);
    let compared = first.compare_plugin_receipt(&format!("{} {SCHEMA_ID}", package.digest()))?;
    assert_eq!(compared.comparison, Some(ReceiptComparison::Match));
    assert!(!compared.enabled);
    assert_eq!(first.plugin_review_status(), Some(compared));
    assert!(second.plugin_review_status().is_none());
    first.clear_plugin_review();
    assert!(first.plugin_review_status().is_none());
    assert!(first.compare_plugin_receipt("").is_err());
    assert!(first.import_plugin_for_review(b"invalid").is_err());
    Ok(())
}

#[test]
fn retired_commands_and_saved_filters_cannot_run() {
    let mut editor = session();
    assert!(commands::find("file.new").is_some());
    for id in ["plugin.install", "plugin.list", "plugin.reload", "plugin.remove", "plugin.run"] {
        assert!(commands::find(id).is_none());
        assert!(editor.execute(id, json!({})).is_err());
    }
    let surface = photocraft_raster::Surface::new(photocraft_color::PixelFormat::GRAY8);
    let bounds = Rect::new(0, 0, 1, 1);
    let saved = json!({"id": "org.example.filter", "params": {"amount": 1}});
    let result = filters::apply_filter_to_surface("plugin.run", &saved, &surface, bounds, None, bounds);
    assert!(matches!(result, Err(e) if e.to_string().contains("can no longer run")));
}
