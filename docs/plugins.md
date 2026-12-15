# Plugin packages

The former WebAssembly filter host and its install, list, remove, reload and run commands have been retired. PhotoCraft leaves existing files and saved folder preferences in place. It no longer scans the folder. Image Assets still uses Enable Generator.

Saved smart filters retain their recorded parameters. Trying to render or edit a legacy plug-in filter reports an error. Remove or disable the filter to continue without it.

The engine accepts package bytes through `Session::import_plugin_for_review`. Use `compare_plugin_receipt` to compare a test line, `plugin_review_status` to read the result and `clear_plugin_review` to discard it. Review belongs to one session. Even a match leaves the package off. No menu or automation command imports, enables or executes packages.

## Portrait Retouch (bundled reference plugin)

Filter › Plugins › Portrait Retouch… (`filter.plugins.portraitRetouch`) is compiled in and uses the Craft extension kit's retouch algorithm (`craft_plugin_lab::portrait::Retouch`) and brush presets (`craft_brush_pack`). It is not a package and nothing is loaded at run time. Detail and Tone (0–200 %, 100 leaves the image as it is) and Radius (1–8 px) act inside the selection; paint the selection in Quick Mask to use the pressure brush. Automation can also pass `strokes` (lists of `[x, y, pressure]` in document pixels) painted with the `soft-airbrush` or `hard-liner` preset, clipped to any selection. The dialog's Preview runs on a private copy of the document and OK is one history step. It refuses, with the reason, images that are not 8-bit RGB, layers that are not pixel layers, a mask or channel target, Quick Mask, and areas outside the kit's size limits. Alpha is never written.
