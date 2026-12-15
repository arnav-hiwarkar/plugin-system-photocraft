# Plugin packages

The former WebAssembly filter host and its install, list, remove, reload and run commands have been retired. PhotoCraft leaves existing files and saved folder preferences in place. It no longer scans the folder. Image Assets still uses Enable Generator.

Saved smart filters retain their recorded parameters. Trying to render or edit a legacy plug-in filter reports an error. Remove or disable the filter to continue without it.

The engine accepts package bytes through `Session::import_plugin_for_review`. Use `compare_plugin_receipt` to compare a test line, `plugin_review_status` to read the result and `clear_plugin_review` to discard it. Review belongs to one session. Even a match leaves the package off. No menu or automation command imports, enables or executes packages.
