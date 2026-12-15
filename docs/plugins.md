# Plugin packages

The former WebAssembly filter host and its install, list, remove, reload and run commands have been retired. PhotoCraft leaves existing files and saved folder preferences in place. It no longer scans the folder. Image Assets still uses Enable Generator.

Saved smart filters retain their recorded parameters. Trying to render or edit a legacy plug-in filter reports an error. Remove or disable the filter to continue without it.

The engine accepts package bytes through `Session::import_plugin_for_review`. Use `compare_plugin_receipt` to compare a test line, `plugin_review_status` to read the result and `clear_plugin_review` to discard it. Review belongs to one session. Even a match leaves the package off.

## Portrait Retouch

1. Select an area on an unlocked 8-bit RGB pixel layer. For a pressure-painted selection, paint in Quick Mask and exit it first.
2. Open **Filter › Plugins › Portrait Retouch or Color Grade…**. On desktop, choose a Portrait `.craftplugin` file or select **Import bundled Portrait**. Both paths review the package and leave it Off.
3. Review the ID, version, SHA-256 digest, requested permission, document and layer. Choose **Enable for this selection** to allow a private preview and one application.
4. Adjust **Radius** (1–8 pixels), **Detail** and **Tone** (0–200%, with 100% neutral). The initial values come from the package. Choose **Preview** to see a scaled view of the layer within the selection bounds. Preview again after changing a control.
5. To limit the result further, paint on the preview with the mouse or stylus. The brush button cycles through the package presets. One preset applies to all strokes. Use **Undo stroke** or **Clear strokes**, then **Preview** again. With no strokes the whole selection is used.
6. **Apply** commits the full-resolution result as one undo step and preserves opacity. **Cancel** discards the preview. Reimporting or changing the target, including a selection edit followed by Undo, requires fresh consent.

Recipe API 1.3 can add up to eight package sliders. For example, Prism maps shadows to ink and highlights to paper. Change Shadow lift and Split tone, then choose Preview. Reset controls restores the author’s values. The mask and opacity still limit every resulting pixel.

Recipe API 1.1 can add a portable brush pack and a bounded vector field. The field changes color after the detail and tone controls, before coverage. On desktop, the worker reads immutable layer and selection snapshots in bands. It checks for cancellation between bands, dabs and output rows. Apply writes the result directly into native tiles. Actions recording excludes this single-use edit. The web build processes a preview synchronously. Direct calls to `filter.plugins.portraitRetouch` cannot grant consent or repeat an edit. A native host can use `Session::review_portrait` after importing bytes, present the offer, and call `Review::enable` on explicit consent. `Enabled::preview` also accepts `strokes` (lists of `[x, y, pressure]` points in document pixels) and a `brush` name from `Enabled::brushes`. Strokes are clipped to any selection. `Enabled::apply` consumes the preview and grant.


## Portable color grades

On a selected RGB8 layer, open **Filter › Plugins › Portrait Retouch or Color Grade…**. Choose **Import bundled Grade** or open a Grade file such as Harbor. After enabling it, adjust the grade strength and package controls, preview, optionally paint and preview again. The editor applies a 17³ color table in the document's RGB encoding, with selection and brush coverage and the original alpha. Apply keeps the pixels as a single Color Grade edit.
