# Plugin packages

The former WebAssembly filter host and its install, list, remove, reload and run commands have been retired. PhotoCraft leaves existing files and saved folder preferences in place. It no longer scans the folder. Image Assets still uses Enable Generator.

Saved smart filters retain their recorded parameters. Trying to render or edit a legacy plug-in filter reports an error. Remove or disable the filter to continue without it.

The engine accepts package bytes through `Session::import_plugin_for_review`. Use `compare_plugin_receipt` to compare a test line, `plugin_review_status` to read the result and `clear_plugin_review` to discard it. Review belongs to one session. Even a match leaves the package off.

Repeated crashes or timeouts in a private preview or layer inspection can block further attempts for the same reviewed package bytes. PhotoCraft uses the SHA-256 digest shown at review. A suite member and its identical standalone copy share that history. Other members with different digests are tracked separately. Stopping a preview discards its work without applying an edit.

## Check layers before handing off a document

Use **CleanSlate** to find problems without changing your document. You can start without a selection.

1. Open the document and choose **Filter → Plugins → Plugin Package…**.
2. Use **Choose .craftplugin…** for a single package. For a suite, choose its folder in the local library and review the inspection entry.
3. Check the active document and the rules listed under **Read once · This document only**. Select **Inspect** to allow one check of layer names, visibility, locks, layer count and canvas dimensions. **Stop inspection** cancels the check.
4. Use **Next** and **Previous** to read each finding. Layer 1 is the top layer. Count each group followed by its contents, even when collapsed. A layer’s own visibility switch and any lock on that layer count. A document finding covers the canvas or total layer count.
5. Choose **Back to packages** or **Close** to discard the results. Make any fixes yourself in the Layers panel, then review the package again.

The check includes up to 4,096 layers and groups with up to 4 MiB of names in total. Exceeding either limit stops the check without a partial report. Long names appear with an ellipsis in the dialog. The check uses the full names.

Inspection reads no image pixels, file paths or thumbnails. It writes no report and adds no undo step. Automated input hides the package review, including private names and findings. Changing the document, selection or package ends the review. PhotoCraft does not keep checking in the background.

## Remove one empty layer on desktop

Inspection stays read-only. For a separate removal example, make an empty raster layer called `Draft · rough` above the bottom layer. Select a different layer to keep active.

1. Choose **Filter → Plugins → Plugin Package…** and open a tool with the command `{"RemoveEmptyLayer":{"prefix":"Draft ·"}}`. The prefix is literal and case-sensitive, with 1–32 characters and at least one non-space character.
2. Check the document, package and prefix. Choose **Allow private layer review**. Pick one **Preview row** by name, row and layer ID. The first row is the top layer. The picker leaves the Layers panel selection alone.
3. Check the proposed layer count and target. Close to cancel or choose **Confirm removal of this empty layer**. One Undo restores the layer. Other layers and the pixel selection stay editable.

This example requires a writable document with 2–256 flat raster layers, names up to 256 UTF-8 bytes each, one selected layer and ordinary composite editing. It refuses groups, links, clipping, masks, effects, imported metadata, layer comps, variables, slices and timelines. It keeps the bottom layer and skips selected, hidden, locked or customized layers. Only a new, zero-default raster with no stored tiles qualifies. Even fully transparent paint or erased tiles can disqualify a layer.

The picker and preview are private to the dialog. Automated input hides them and cannot confirm. Changing the selection, document or package invalidates the review. Confirmation checks the original package source again.

## Browse a local folder on desktop

Open **Filter → Plugins → Plugin Package…** with a document open. Each package checks its own requirements. Choose a folder in the local library, or use **Choose .craftplugin…** to open one file directly. The library scans only the folder you choose. Canceling the folder picker keeps the previous list. Closing the dialog ends the scan.

Use Tab and Shift+Tab to move between search, favorites and the package controls. Press Space on a focused button to activate it. Search or mark favorites while packages are Off. Check any conflict or compatibility message. Refresh after changing files. Browsing grants no access to the document.

Review a placement, guide layout, pattern, path or mask tool, selection package or card. PhotoCraft reopens the file and checks its digest before showing the permissions and available targets. **Back to packages** leaves a selection review. For a mask tool, card or enabled selection, use **Disable and discard preview** to return to the list. A replacement attempt discards the old preview and consent even if the file is missing or has changed. Enable the new selection or mapped variables explicitly, preview privately and choose **Apply** for one undoable edit.

## Place a PNG as an editable layer on desktop

In a still 8-bit sRGB document, activate an unlocked pixel layer in composite view. Turn off HDR preview, proof colors and gamut warnings. Use a single canvas up to 8192 pixels per side and 16,777,216 pixels total.

1. Open **Filter → Plugins → Plugin Package…** and choose a placement package from a file or the local library. Check the package identity and destination. The package chooses **Fit inside canvas** or **Natural size**. It cannot supply an image path.
2. Use **Choose PNG…** to select one regular local file. PhotoCraft reads that file to show its thumbnail, filename, dimensions and BLAKE3 digest. No neighboring images are discovered. Choose a still PNG up to 16 MiB, 4096 pixels per side and 8,388,608 pixels total. The decoder must produce 8-bit samples without warnings. Untagged pixels are treated as sRGB. Convert other profiles to sRGB first. Non-sRGB ICC, gamma or chromaticity declarations, CICP tags and animations are refused.
3. Set **Left (px)** and **Top (px)** or center the image. Fit scales up or down proportionally to the nearest whole pixel using nearest-neighbor sampling. Natural size keeps one source pixel per canvas pixel and requires the entire image to fit. The current selection does not clip the new layer.
4. Approve the image and position, then choose **Preview placement**. The private preview shows the new layer alone across the canvas. **Stop preview**, changing position or choosing another file clears approval. **Disable and discard preview** returns to the package list.
5. Use **Check file again** to verify the source. Preview and Apply also recheck its digest. If it changed or went missing, use **Change or relink PNG…**, inspect the new thumbnail and approve again. A document, selection or package change requires a fresh review.
6. Choose **Apply** to add one editable top pixel layer. Undo removes it in one step. Save the native document and reopen it without the PNG or the package. The document contains the placed pixels and stores no source link.

## Add editable layout guides on desktop

In **Filter → Plugins → Plugin Package…**, open a layout tool. Check the digest, document number, grid, gutters, margins, baseline and safe zones. Choose **Entire canvas** or **Selection bounds inside canvas**, then **Enable for this target** and **Preview guides**. The selection option uses the bounding rectangle of nonzero coverage inside the canvas, including feathered pixels. It requires an 8-bit selection and a canvas of at most 16,777,216 pixels. Canvas mode skips the selection scan.

Check the shaded selection rectangle, line counts and sample positions in document pixels. Thin lines show existing guides and thick lines show additions. Coordinates less than 0.01 px apart on the same axis count as duplicates. The layout allows up to 16,000 candidate edges and up to 16,000 total guides after applying. A fully duplicated layout makes no edit.

**Stop preview** keeps the target enabled. **Disable and discard preview** returns to the package list so you can choose another target. Cancel closes the review. A document, selection or package change requires a fresh review.

**Apply** appends full-length native guides in one undo step. Existing guides and colors stay in place. Show guides and unlock them in View to move individual lines. Save as `.pcraft` to keep editable positions without the package.

## Exchange editable paths on desktop

Open a still RGB document with an unlocked raster layer active in composite view. In **Filter → Plugins → Plugin Package…**, choose an Art tool from a local library or a single `.craftplugin` file. Check the package digest and document. The tool starts Off.

**Export** — Choose **Work Path** or a numbered saved path. Check the outline, knots, canvas and geometry digest. Choose **Save these outlines to a new JSON file…** and give it a new name. Existing files cannot be replaced. Saving leaves the document untouched and gives the receiving editor no permission to apply anything.

**Import** — Choose **Choose and preview art JSON…** and pick one local `craft.art.1` file up to 512 KiB. The tool's `fit` setting either preserves source canvas pixels at the upper left or stretches each axis independently to the document size. PhotoCraft applies the source affine first. The preview frames all handles and the document rectangle, including off-canvas geometry. Check the claimed origin, transforms, digest and new path name. Tick the approval box and choose **Apply**. The Paths panel gains a new editable saved path in one undo step. The work path stays intact. Save as `.pcraft` to reopen without the package or JSON.

**Discard and choose another source** drops the preview and approval. Cancel, disable or reimport to end the review. Changes to the document or selection invalidate the preview. Applying uses the reviewed snapshot without reopening the file. Neither file paths nor access permissions travel in the package command.

Only static Combine outlines transfer. PhotoCraft keeps open and closed contours, absolute cubic controls and smooth hints. Other editors may lose the hints. Export rejects symmetry paths, inverted paths, other fill rules and compound operations. Paint, feather, mask properties, timing and live links are outside this format.

## Generate a seamless pattern

Open **Filter → Plugins → Plugin Package…** and choose a packed Pattern tool such as Mint Islands from the local library or file picker. Select an editable top-level RGB raster outside clipping stacks in a still document. The canvas limit is 8192 pixels per side and 16,777,216 pixels total. Use 8- or 16-bit sRGB or Display P3, or 32-bit RGB with an embedded linear sRGB profile. Untagged integer documents use the built-in RGB working space. Turn off proof colors and gamut warnings and reset any 32-bit preview adjustments.

Check both straight linear-sRGB colors and their alpha values, seed, cell counts, detail, threshold, feather and relief. The package supplies the defaults. Adjust **Seed** to change the layout and **Relief** to change normal slopes. **Tile width** and **Tile height** set the repeat period in pixels before approval. The upper left is the origin. Each axis defaults to one full canvas span. Choose divisors of the canvas dimensions for a whole number of repeats. Partial final tiles are cropped. Changing any setting clears the destination checkbox.

Approve the document, layer and dimensions and choose **Enable for this target**. For a new layer, **Preview pattern** generates across the full canvas without reading any source pixels, mask or selection. Existing selections do not limit coverage. The top row shows monitor-converted paint with transparency and a separate alpha view. The bottom row shows raw height and encoded XYZ normals. Each view averages blocks of the private full-resolution result at up to 256 pixels per side. Stop or discard to leave the document untouched. A changed target or replacement package requires fresh approval.

**Apply** adds a straight RGBA raster above the chosen layer and four saved grayscale channels in one undo step. RGB converts to the document profile. Alpha stays linear and comes from the palette blend. Height is the underlying scalar field from 0 to 1, including under transparent paint. Normals describe slopes in normalized tile coordinates, with +X right, +Y down and +Z out. Relief scales those slopes. Each component stores `(n + 1) / 2`. Decode with `2 × value − 1` and normalize after integer quantization. The four data channels bypass RGB color conversion and use document precision.

Save as `.pcraft` to reopen the raster and channels without the package. They stay editable. Opening the document never runs a package or grants access. The layer’s XMP holds a versioned recipe of at most 4 KiB, including the approved settings, package ID, version and digest, and a fingerprint of the five outputs. No package bytes or path are needed to display the result.

Select the original pattern layer and open **Filter → Plugins → Plugin Package…**. The saved pattern section shows its package ID, version, SHA-256, tile size, seed and relief. It reads only that layer’s recipe. You can keep painting or exporting without the package. A copied layer or unsupported recipe cannot replace the original outputs.

If the recipe needs a newer editor, PhotoCraft says so. Saving the layer again in `.pcraft` preserves unrecognized recipe data unchanged. Missing or incompatible settings leave the raster and channels editable without offering recovery. Painting on any of the five outputs still blocks replacement after saving and reopening.

To regenerate the unlocked original, choose **Locate original .craftplugin…** for a single file or use **Local library → Choose folder…**. PhotoCraft checks the full scan for the saved ID, version, digest and supported recipe format, including members of suites. Search and favorites do not narrow this check. Verify the displayed source and choose **Review original from library**. For a suite, only the matching member opens. Replacing even a different member invalidates the review. Refresh and review again if the file changes.

If the package is missing, choose a different folder or locate the original. If the version or contents differ, find the original or review a newer version separately. For duplicates or conflicts, keep a single exact source in the folder and choose **Refresh**. The layer and four channels stay editable in each case. Opening the document never scans a folder.

An exact match opens the saved settings with regeneration selected and access still off. Opening a package from an ordinary library row instead starts in new-layer mode. Choose **Regenerate this layer and its four saved channels** to load the saved values. Review the settings, adjust the seed, relief or tile size, check the replacement destination and enable it. **Preview pattern** checks the stored pixels locally, including transparent colors and pixels outside the canvas. The preview shows the generated planes before layer effects, opacity and masks. **Apply** replaces the five planes and settings together. The layer keeps its position in the stack, name, masks and appearance settings. Channel overlays stay in place. Undo restores all five planes and the prior recipe together.

Painted or moved pixels, missing, renamed, reordered or ambiguous channels, a changed canvas size, color space or depth, and a copied layer with a new ID prevent regeneration. Missing or unsupported settings leave ordinary editable pixels. Create a new pattern to keep those edits. Changes never propagate automatically.

### Update one saved Pattern to a newer version

1. Select the original unlocked layer and open **Filter → Plugins → Plugin Package…**. Choose **Choose newer Pattern version…** and pick one local `.craftplugin` file. **Locate original** still requires the exact original file. Opening a document or browsing a newer package never upgrades your work.
2. Compare **Saved Pattern** and **Proposed update**. Check both versions and SHA-256 digests against a source you trust. A matching ID alone cannot establish who made a package. PhotoCraft accepts only a newer Pattern with the same ID and supported schema. A repack at the same version, a downgrade or another kind of tool cannot update the layer.
3. Review **Changed settings**. Tile size, seed and relief start at your saved values. The new package supplies the colors, cells, detail, threshold and feather. Changing a control clears your confirmation.
4. Check the destination, select **Update this layer and its four channels to the version shown**, then choose **Enable this update** and **Preview update**. PhotoCraft checks the five saved outputs for edits and renders **Before** and **After** with the document’s masks, opacity and surrounding layers. The composite preview supports up to 512 layers and 268,435,456 canvas pixels multiplied by layer count.
5. Return to **After** and choose **Apply**, or **Disable and discard preview** to keep the original. Apply replaces the color layer’s pixels, height, three normal channels and saved recipe together. One **Undo** restores their previous contents, version and digest. If the file or target changes, choose the package again and review it from the beginning.

## Paint a tone and texture correction

Choose a still 8-bit RGB document in sRGB or Display P3. Untagged images use the built-in RGB working space. Turn off proof colors and gamut warnings. Select part of a visible, unlocked, unlinked top-level Normal raster at full opacity and fill, without masks, styles or clipping. The canvas limit is 8192 pixels per side and 16,777,216 pixels total.

Open a retouch package through **Filter → Plugins → Plugin Package…** from a file or the local library. Check the source, profile, selection rectangle and recipe. The smaller radius separates detail from tone. Smoothing evens out broad variations. Texture gain below 1 softens detail and above 1 emphasizes it. Tick the destination and choose **Enable for this target**.

For ToneSplit and other Retouch packages, adjust **Detail radius** and **Tone radius** after enabling. Detail must stay smaller than tone. To increase both, raise tone first. Set **Texture gain** to 1 and **Tone smoothing** to 0 for neutral color. The round brush starts at a 16 px radius.

Draw on the original selection. Each of up to 64 strokes can contain 256 samples. Selected neighbors contribute to smoothing even where you have yet to paint. Excluded pixels supply no color. Choose **Preview retouch** to see the corrected selection alone, reduced to at most 384 pixels per side for display. The calculation uses the document's RGB encoding. Only the preview and guide use the monitor transform.

Switch between **Before** and **After** to check the same crop at the same scale. **Coverage** shows the correction weight after selection and mask quantization. Black protects the source. Return to **After** to apply.

**Stop preview** discards work in progress. Editing strokes requires another preview. Changing the source, selection, profile, display or package invalidates the review. **Apply** inserts the full-resolution result in one undo step. The original stays in place. Save as `.pcraft` to reopen and paint on the new layer's mask without the package.

Keep the correction clipped to its source to preserve source transparency. Its pixel alpha holds the original selection ceiling, with transparent centers excluded. The editable gray mask stores coverage relative to that ceiling, so white reveals at most the selected amount. The product rounds to the reviewed 8-bit coverage even on soft edges.

## Make an editable mask or load a selection

On desktop, select the RGB pixel layer and return to the composite view. Open a mask tool from the package picker or local library. Check the digest, permission, operation, document, layer number and profile. Tick the displayed destination and choose **Enable for this target**. To target another layer, close the dialog, select it and import again. The package fixes the recipe and destination type. A Background becomes a regular layer when you write its mask.

Choose **Preview coverage**. The grayscale preview averages the staged raw values into blocks up to 384 pixels on the longest preview side. White means full coverage. It excludes mask density and feather. **Stop preview** cancels the worker. Replacing the package or changing the target invalidates the review. **Apply** commits the reviewed full-resolution plane in one undo step. Save as `.pcraft` to reopen the editable mask or selection without the package.

Luminance uses straight layer pixels, profile-specific linear RGB weights and alpha. Other sources are layer alpha, raw mask and selection. A recipe can set a range, soften the edge, invert coverage and limit the change by the current selection. Replace creates or updates a pixel mask. Add takes the greater coverage, subtract keeps the positive difference and intersect takes the lesser coverage. These combinations require a mask. Existing mask settings and off-canvas values survive. Load replaces only the document selection at 8-bit precision. Zero coverage clears it.

Use a still RGB canvas up to 8192 pixels per side and 16,777,216 pixels total. Integer layers use sRGB or Display P3, with the built-in working space for untagged documents. Float layers require embedded linear sRGB. New masks use document depth. Existing masks keep their depth. These operations leave saved channels alone.

## Save coverage as a new alpha channel

1. Open a channel package such as **ChannelProof.craftplugin** in **Filter → Plugins → Plugin Package…**. The same RGB layer, profile and canvas limits apply as for editable masks. Check the recipe and source. A raw mask source requires an existing mask. A selection source or a selection limit requires a selection.
2. Enter a **New channel name** of 1–64 characters without surrounding spaces or control characters. Choose a name distinct from existing alpha and spot channels, even when the case differs. Names such as RGB, Red and Quick Mask are reserved.
3. Choose **Masked Areas** for white where fully selected or **Selected Areas** for black where fully selected. Either way, loading the channel restores the same selection strength. The recipe’s inversion changes the strength itself. A selection limit multiplies that strength by the current selection, leaving unselected pixels empty.
4. Tick the destination and choose **Enable for this target**. Changing the name or polarity clears the tick. Choose **Preview coverage** to see the gray values that will be saved. The preview averages blocks of the full-resolution channel. Use **Disable and discard preview** to start over.
5. Choose **Apply** to add one channel at document depth, even for completely empty coverage. The active layer, Background status, mask, selection and existing channels stay unchanged. Undo removes the new channel in one step. Save as `.pcraft` to reopen it in the Channels panel without the package.

## Paint a selection with a pressure brush

Use the same desktop mask workflow and canvas limits above. Make a pixel selection first. Choose a Stroke package through **Filter → Plugins → Plugin Package…** or the local library. Check the settings, selection and target, then tick the destination and choose **Enable for this target**. A new mask starts black, so applying it hides everything outside the painted area. An existing mask keeps its settings and all unpainted coverage.

For SoftWeave and other Stroke packages, **Before** shows the original raw mask, black for a new mask. **After** shows the proposed raw mask at the same scale. Return to **After** to apply.

Draw on the local grayscale selection guide. White permits full paint. The guide samples at most 320 pixels per side and can miss thin features. Lines mark the captured paths. The editor takes one reading per drawing pass, drops identical consecutive samples and shows the latest pressure and tilt locally. Enable tablet pressure for pressure-sensitive presets. Touch force can provide pressure. A mouse works only with zero pressure size, flow response, curve and tilt controls. Freehand tilt requires tablet readings. Because the device feed has no tilt availability flag, tilt the pen away from upright at least once in each tilt-dependent stroke.

Use **Remove last stroke** or **Clear strokes** to revise. **Preview coverage** replays the ordered strokes with the package seed at full document resolution. The 8-bit brush coverage multiplied by the selection moves each raw mask value toward white by that fraction. An empty change cannot be applied. Drawing again, removing a stroke or stopping the preview discards the staged result. Changing the document, layer, selection, mask or package invalidates approval. **Apply** records one undo step. Save as `.pcraft` to retain the editable mask. The session discards the input samples when review closes.

- Each preview accepts 1–64 strokes of 1–256 samples each, up to 4,096 dabs per stroke and 33,554,432 total stamp area units. Each dab costs (2 × rounded-up radius + 1)², including clipped dabs. Exceeding a limit rejects the preview.
- Radius is 0.5–64 document pixels. Spacing is 0.05–2 current radii with a minimum step of 0.25 pixels. Pressure, hardness, flow, pressure size and flow response, tilt offset and flow response, and scatter use 0–1. The pressure curve and each normalized tilt axis use −1–1. The scatter seed is an unsigned 32-bit integer.

### Reuse Stroke paths in a new review

In the desktop Stroke panel, finish drawing or placing dabs before choosing **Save strokes…**. Choose a new local `.pcstrokes` filename and confirm **Write one new file without replacing**. The editor stages and verifies the bytes in the chosen directory. Existing files stay untouched. Choose a local filesystem that supports hard links. Saving leaves the preview and document unchanged. Nothing saves automatically.

In another review, enable the same package for the desired target. Choose **Load strokes…**, pick one local file and confirm **Read this file once**. The picker records file metadata only. If the file identity changes before or during the read, PhotoCraft keeps the current drawing and asks you to choose again. Both the package ID and SHA-256 must match. The canvas dimensions and the complete 8-bit selection coverage must also match, including feathering. The file contains a BLAKE3 fingerprint of that coverage. It contains no layer pixels, masks, brush controls, file paths or permissions. Treat it as private drawing data.

Compare the current and incoming stroke and sample counts. Cancel to keep the current paths or choose **Replace current strokes**. **Undo stroke load** restores the previous set until you edit the paths or replace them again. Replacing or restoring paths clears the staged preview. Check the current brush settings and preview coverage again before applying. Only Apply changes the mask and adds a document undo step. File access is separate from enabling the package and unavailable to automation and Retouch.

Version 1 uses little-endian binary data up to 352 KiB, with 1–64 ordered strokes of 1–256 samples each. Positions are document pixels from the top left, increasing right and down through the canvas edges. Each sample preserves 32-bit floating-point coordinates and optional pressure (0–1) and tilt (two axes, −1–1), including absent channels. Required channels must be present. The usual preview limits still apply.

### Controls shared by Stroke and Retouch

After enabling, adjust **Radius** (0.5–64 px), **Hardness** (edge firmness) and **Flow** (paint per dab). Click a value to type it. The guide ring shows the base radius before pressure, tilt or scatter. Changes replay every stroke. **Reset to package defaults** restores the initial controls and keeps the paths. **Remove last stroke** undoes one path locally. **Clear strokes** removes all paths. Neither edits document history.

For keyboard placement, turn on **Place a dab by number**. Enter zero-based document X and Y coordinates within the guide. Supply pressure and, when requested, a nonzero tilt vector. **Add dab** places one stroke at the pixel center. Editing the next dab’s fields leaves existing strokes alone.

Choose Preview manually or enable **Auto-preview after edits**. The editor waits for a quarter second without edits and for the stroke to end. A new edit cancels earlier work and clears Apply immediately. Switching comparison views reuses the accepted thumbnails. The controls and samples belong to this review only.

## Package controls

**Filter → Plugins → Plugin Package…** opens the host's review. Enable for the selected target to edit package controls. With **Chromapath**, try the Path curve, the Tint pad and the Finish dial. Search includes headings and hints across all tabs. **Reset visible** restores matching scalar defaults. An author can declare groups, numeric controls and canvases. Only PhotoCraft manages the dialog, target permissions and final edit. Color pickers and brush tools retain their native behavior.

### Save or load package settings

On desktop, enable the package and choose **Save preset…** beside the numeric controls. Select an unused local JSON filename and confirm **Save new preset**. The file includes the package ID, version, digest, numeric controls and colors, including hidden rows. It omits project content, brush strokes and permissions. Use a local folder that supports hard links.

For the exact same package build, choose **Load preset…**, select one JSON file up to 8 KiB and confirm **Read preset once**. Review each proposed value before choosing **Use reviewed settings**. Changing the draft or closing the review retires the pending choice. **Cancel preset** keeps the current draft. Preview changed controls before applying them to the document. File actions are unavailable to automation and the web editor.

## Fill two template variables

In an existing still RGB document, define a Text Replacement variable on editable type and a Visibility variable on a different layer. Open **Filter → Plugins → Plugin Package…** without a pixel selection. Choose a packed Guest Card or another compatible card. Check the package ID, version and digest. Map each slot by variable name and layer number, then choose **Enable for these variables**.

Start from the current values or choose **Use package defaults**. Enter single-line text within the displayed UTF-8 byte limit and set visibility. **Preview changes** renders a private copy in the background. PhotoCraft composites at native resolution in bands, averages the colors by opacity and area, then applies the display or proof transform before making an 8-bit thumbnail up to 720 pixels on its longest side. Linear RGB encoding and 32-bit exposure adjustments affect only the preview. Use normal display or a profile proof with gamut warnings off. The editable layers keep their original resolution.

**Stop preview** keeps your inputs. Editing either field, restoring defaults or starting another preview discards the previous result. A failed preview leaves Apply unavailable. Changes to the document, destination or display settings require a fresh review. Cancel discards the preview. **Apply** makes one undoable edit. Save as `.pcraft` to reopen the editable layers without the package. No data set is run or updated. A later import always needs fresh consent.

Use unlocked, unlinked layers and a single text style with available fonts. The local preview supports up to 8192 pixels per side and 16,777,216 pixels total. Timelines, video and smart objects are excluded. If the document or selection changes, import again.

## Keep the original and compare previews

For single-layer Portrait or Grade, turn on **Apply to a new raster copy** before Enable. This option requires a selection on a visible, unlinked top-level Normal raster at full opacity without clipping, masks, video or layer effects. Apply places a new corrected raster immediately above the source and hides the original. Its pixels stay intact. Undo removes the copy and restores visibility in one step. With the option off, Apply changes the selected layer. The destination cannot be changed by replaying command parameters.

Use **Show original pixels** after Preview to compare the same selection at the same scale. Switch back to the result to enable Apply. For a single layer, the input and its last separated low band can be reused for up to 4 × 1024² pixels, at most 32 MiB for these three planes. Changing the blur radius replaces the band. Larger areas use row scratch and release the full input after processing. Reuse ends with this grant.

Portrait and Grade move the last accepted input into the next preview after checking the grant, document, layer, selection and reference generations. A matching crop can reuse up to 16 MiB of approved reference pixels and a brush mask of up to 4 MiB in addition to the three planes. These limits exclude stroke lists, thumbnails, working buffers and the staged layer. A different preset, point, pressure or stroke list rebuilds the whole mask under the kit’s brush budget. A changed stroke-only crop also rebuilds the input. Mend can retain source pixels and selection coverage for up to 1,048,576 pixels.

Each preview computes the full crop so neighborhood reads, field coordinates and GPU comparisons use the same bounds. Only exact results stage changed tiles privately. Apply rechecks the grant and merges those tiles into the full-resolution layer or its copy in one edit.

## Arrange the preview

After **Enable for this selection**, use **Workspace width** and **Height** to resize the floating dialog. Dock the inspector on the left or right. Each side scrolls independently. At narrow widths the controls stack above the preview. **Reset layout** restores the default dimensions, inspector side, divider position and stroke path preference. PhotoCraft remembers these view preferences for the current UI session only. Reopening the dialog requires a fresh review and Enable.

For previews with an original image, turn on **Split comparison** in Paint mask or Pan. Drag the divider or adjust **Original on left**. Both halves share the same crop. Use **Show original pixels** for the entire original. Mend instead offers a close-up after a repair stroke. **Keep stroke paths visible** shows the stroke centerlines after rendering, not the exact coverage of the brush.

Select **Pan** and drag the magnified image to move it without painting. Double-click in Pan to fit. **Preview zoom** magnifies the sampled thumbnail up to 8×. Use the two pan sliders to reach the edges, **Center view** to recenter or **Fit** to see the whole selection. The original and result share the same view. Zooming and panning leave the render, mask and point values untouched. Use the close-up comparison to inspect full-resolution samples.

For native hosts, keep the interruptible preview task alive through `Enabled::accept`. Dropping the task signals cancellation, including after its worker returns. Once accepted, the preview belongs to the grant.

On desktop, **Stop preview** discards the pending result and keeps the controls and strokes. After stopping or a render error, adjust the settings and choose **Preview** again. A previous thumbnail can still guide edits. Apply stays disabled until a new preview succeeds. **Cancel** closes the dialog and ends consent.

## Portrait Retouch

1. Select an area on an unlocked 8-bit RGB pixel layer. For a pressure-painted selection, paint in Quick Mask and exit it first.
2. Open **Filter › Plugins › Plugin Package…**. On desktop, choose a Portrait `.craftplugin` file or select **Import bundled Portrait**. Both paths review the package and leave it Off.
3. Review the ID, version, SHA-256 digest, requested permission, document and layer. Choose **Enable for this selection** to allow a private preview and one application.
4. Adjust **Radius** (1–8 pixels), **Detail** and **Tone** (0–200%, with 100% neutral). The initial values come from the package. Choose **Preview** to see a scaled view of the layer within the selection bounds. Preview again after changing a control.
5. To limit the result further, paint on the preview with the mouse or stylus. The brush button cycles through the package presets. One preset applies to all strokes. Use **Undo stroke** or **Clear strokes**, then **Preview** again. With no strokes the whole selection is used.
6. **Apply** commits the full-resolution result as one undo step and preserves opacity. **Cancel** discards the preview. Reimporting or changing the target, including a selection edit followed by Undo, requires fresh consent.

Recipe API 1.25 supports up to 16 controls with section headings and hints. Scroll or use Tab and Shift+Tab to reach controls, adjust sliders with arrow keys, then choose **Preview**. **Reset controls** restores the author’s values. The mask and opacity still limit every resulting pixel.

Recipe API 1.1 can add a portable brush pack and a bounded vector field. The field changes color after the detail and tone controls, before coverage. On desktop, the worker reads immutable layer and selection snapshots in bands. It checks for cancellation between bands, dabs and output rows. The worker stages native tiles privately. Apply adopts that surface after rechecking the target. Actions recording excludes this single-use edit. The web build processes a preview synchronously. Direct calls to `filter.plugins.portraitRetouch` cannot grant consent or repeat an edit. A native host can use `Session::review_portrait` after importing bytes, present the offer, and call `Review::enable` on explicit consent. `Enabled::preview` also accepts `strokes` (lists of `[x, y, pressure]` points in document pixels) and a `brush` name from `Enabled::brushes`. Strokes are clipped to any selection. `Enabled::apply` consumes the preview and grant.


### Optical grades

To try an optical Grade without a file, select an area with bright details and choose **Filter → Plugins → Plugin Package… → Import bundled Diffusion**. On 16-bit and float RGB documents the picker hides the 8-bit-only examples. Diffusion spreads warm light around highlights. Import leaves it off.

1. Check the target, profile and permission. Choose a new raster copy if available, then **Enable for this selection**. The inspector keeps the target and destination visible.
2. Adjust **Grade strength**, choose **Preview** and compare the original. The report gives the full-resolution crop dimensions. Paint to narrow the effect and preview again.
3. Choose **Apply** to commit one edit or **Disable and discard preview** to return to the picker without changing the document. Stop a running preview first. Disabling clears the review, masks and staged result. Selecting the same package again requires fresh consent.

The v15 adapter accepts API 1.35 gradient contours. **TraceLight** follows luminance. **Cutline** follows alpha and adds a halo. **NeonWeave** combines smoothing, isolated edges and two diffusion passes. Set three colors and direction in Studio. After enabling in the editor, adjust gain, threshold and softness. Cutline follows alpha within the approved crop. The boundary of a mask can contribute a contour. Only the selected pixels receive color. The original alpha footprint stays fixed.

The v14 selection adapter accepts API 1.34 Lens and Grain. Try **Porthole** for distortion and colored fringes or **SilverDust** for repeatable grain. The lens center follows the selection crop. Holes in the selection contribute no source color. Alpha is unchanged. Check fine grain on the applied result at actual size, since the dialog magnifies a thumbnail.

An optical Grade receives and returns linear light. The v12 selection adapter supports API 1.32 diffusion. **Aureole** adds light on a perceptual curve, **Firelight** uses linear falloff passes. Both respect masked reads and selection coverage. The CPU supplies the final high-depth result.

The v10 selection adapter adds API 1.30 soft glow and line screens. **Radiance** gates and diffuses full highlight color. **Telecast** fits 360 lines to the selection’s bounding height. A short selection or small preview averages fine bands, so choose fewer lines in Studio to see distinct stripes on a small crop.

Review shows the layer depth and resolved color space. A change to the format, embedded profile or untagged working space requires fresh review.

- **8-bit and 16-bit RGB** support sRGB and Display P3. An embedded profile must parse and match one of those spaces under the editor’s color comparison. Untagged documents use the built-in sRGB or Display P3 working space. File-based working spaces are unavailable for untagged optics.
- **32-bit float RGB** requires an embedded linear sRGB profile. The editor preserves finite results outside the 0–1 display range. The stack accepts associated input RGB within ±65,504 and alpha from 0 to 1. Exposure and gamma affect the preview only.

Keep the selection bounds between 2 and 8,192 pixels on each side. The 8-bit limit is 9,437,184 pixels. Higher depths allow up to 2,097,152 pixels in the bounding rectangle across at most 128 tiles. Other packages still require 8-bit RGB.

For 16-bit and float optics, adjusting Strength or package controls reuses the last accepted crop after checking the grant, target, profile and selection. The worker caches up to 32 MiB of native input. A known solid selection without paint needs no coverage buffer. Other masks can add up to 8 MiB of combined coverage and 2 MiB of brush coverage. These limits exclude strokes, working memory and staged tiles. Float RGBA reads decode directly into the crop. An unchanged result skips the tile scan for staging. Moving a stroke, changing pressure or switching a painted brush rebuilds the input. Fully transparent samples carry no hidden color into the cache. Large 16-bit crops share a 256 KiB transfer table containing only the conversion of each possible channel code.

For crops up to 1,048,576 pixels, a CPU preview or CPU verification can keep the full-strength linear result alongside its input within the same 32 MiB total for both planes. Changing only Strength can then reuse those CPU passes, even with Live GPU preview on. The report says **Exact CPU preview · Reused optical passes**. Changing the optical stack or painted mask invalidates the result. Explicit GPU comparisons still run separately.

Each run still blends and reviews the complete selection at native resolution. The close-up follows the largest opacity-weighted channel change in native RGB. Stop discards pending work. Preview again before Apply. A new run after interruption can rebuild from the approved layer. For 16-bit and float optics, **Compare the strongest change up close** shows the document coordinates and the RGB samples before and after processing, before any display conversion. The 16-bit values are normalized to 0–1. Float readouts preserve negative and above-white values even when the thumbnail clips them.

No reference layers are read. Pixels with zero combined selection and paint coverage supply no color to the optical passes. Partial coverage blends in linear light. The dialog applies the monitor and proof transform to private preview images. Apply adopts the staged native RGB samples in one undo step and leaves alpha intact. Save as `.pcraft` to retain the layer depth and profile.

### Inspect float highlights and negative channels

After Preview on a 32-bit linear RGB optical Grade, open **Compare highlights in SDR**. The left and right crops show the same area before and after the effect. The coordinates locate the highest straight RGB channel in either image among selected pixels with positive alpha and coverage. Ties use the first pixel in row order. The crop shifts inward near an edge. A provisional comparison follows the GPU draft until verification replaces it.

Adjust **Highlight exposure (EV)** to recover bright detail. At −2 EV, linear 4 becomes 1. Toggle **Clip highlights instead of rolling off** to see what exceeds display white. With rolloff, exposed peaks up to 0.5 stay unchanged. For larger peaks p, the view maps p to 1 − 0.25/p and scales all three channels together. Negative channels display as zero. **Reset highlight view** restores 0 EV and rolloff. This separate SDR view bypasses canvas exposure and gamma, applies the preview’s proof and display transform after encoding, and rounds once to bytes. It leaves alpha, the range map, Apply and undo history unchanged. It does not drive a native HDR monitor.

The range scan also finds the peak. `Preview::highlights` retains up to two 92 × 92 linear RGBA crops (264.5 KiB total). `HighlightReview::rgba` accepts −16 through +16 EV, a rolloff flag and a cancellation callback. The dialog converts only these crops on demand and reuses the texture until the controls or preview change. No optical rerender or full-selection scan is needed to adjust the view.

After Preview on a 32-bit linear RGB optical Grade, open **Inspect linear RGB range**. Before and After show the lowest and highest channel values and full-resolution pixel counts. Each pixel with positive alpha and positive combined coverage counts once per threshold it crosses. A pixel with red below 0 and green above 1 counts in both totals. Values exactly at 0 and 1 stay inside the range. Measurements use straight RGB after mask blending and before exposure, proof or monitor conversion. A provisional result describes the GPU draft until CPU verification replaces it.

White marks blocks containing at least one channel above 1 at zero EV. Set **Map exposure (EV)** to −2 to isolate values above 4, or +1 to find values above 0.5. **Find negative channels** switches the test to values below zero. Use **Map original instead of result** to compare the same region. Gray blocks contain samples within the chosen limit. Black blocks contain no eligible samples. Edge blocks may be smaller. The marked block count follows the controls while the pixel totals always use 0 and 1.

The map uses every eligible pixel, including details skipped by the thumbnail. Native hosts can read `Preview::range_proof` and iterate `LinearRange::blocks()` in row order from the crop’s top left. Each entry holds the lowest and highest channel or is empty. The two grids together use at most 1 MiB (256 × 256 blocks each). The dialog builds one grayscale RGBA map of up to 256 KiB on demand. Map settings affect only this diagnostic. The image preview remains SDR and out-of-range values can survive Apply.

### Preview a Portrait field or Grade on the GPU

On desktop builds with `plugin-gpu`, **Live GPU preview** starts on for an 8-bit Grade, a 16-bit or float optical Grade, or an 8-bit Portrait package with a color field. After enabling the package, choose **Preview** or adjust a control. Edits cancel superseded work and refresh after a short pause. A **Provisional GPU preview** skips the second render and holds no writable tiles. **Apply** stays unavailable.

Choose **Verify on CPU** to render the same full-resolution crop with the approved references, package controls and mask. The dialog replaces the draft with the exact CPU result. For 8-bit input the comparison uses output RGB bytes. Higher depths compare full-resolution premultiplied linear samples after Strength and before the final mask blend or display conversion. If any sample differs, review the corrected image and choose **Accept corrected CPU preview**. The report gives the number of differing pixels and largest channel difference. Use **Actual size** in the close-up to see one display pixel per sample.

If the GPU cannot render the selection, the CPU result is exact and needs no verification. Above 2,097,152 pixels by bounding rectangle only the CPU runs. A fallback without comparison establishes no match. Turn off live preview for manual CPU previews, or select **Check GPU against CPU** to render and verify in one request. **Show detailed GPU differences** scans every pixel instead of stopping at the first mismatch.

High-depth drafts retain up to 32 MiB of private linear samples for verification. A busy device, unsupported stack or excessive GPU work falls back to CPU. The GPU only evaluates reviewed optical passes. CPU verification always supplies the native pixels for Apply. To require a hardware draft for both 16-bit Display P3 and 32-bit linear sRGB in the engine test, enable `plugin-gpu`, set `PHOTOCRAFT_REQUIRE_PLUGIN_GPU=1` and run `native_optics_gpu_draft_verifies_masked_p3_and_linear_before_undo`. A real draft can still differ from CPU.

Changing the monitor transform, proof or active HDR exposure or gamma invalidates the displayed result. Preview again. The display conversion operates on private thumbnails, including copies of the reference thumbnails. Cached source samples and staged native pixels retain their document values. For 16-bit and float optics the dialog keeps samples in floating point through exposure, proof and monitor conversion, then rounds once for the 8-bit thumbnail or close-up. This is an SDR comparison.

Native hosts can check `Enabled::offers_gpu_preview()` and request `Job::with_gpu_draft()`. After accepting a provisional preview, run and accept `Enabled::verify_draft()`. Show the CPU result before Apply and require explicit review via `Enabled::acknowledge_correction()` when `Preview::needs_review()` is true. Use `Enabled::cancel_pending()` to reject late delivery. The one-request methods `with_gpu_preview()` and `with_gpu_comparison()` still verify immediately. Package settings and command parameters cannot opt in.

### Use reference layers in a Portrait recipe

Select an area on the layer you want to change. Import a Portrait package that asks for a reference. Check the target name and layer number, then choose a different layer from the read-only list. Even a list with one entry requires a choice. For recipes requesting two references, choose a different layer in each list. Clear a choice to make that layer available in the other list. Check each name and number beside **Read only** before choosing **Enable for this selection**.

All layers must be visible top-level RGB8 pixel layers in the same document, in Normal mode at full opacity and fill, without masks, clipping, channel exclusions, advanced blending or styles. The target must allow pixel edits. The selection’s bounding rectangle can cover at most 4,194,304 pixels with one reference or 2,097,152 with two. Narrow a sparse selection if its edges are far apart.

Preview reads all layers at matching document coordinates. Unselected and fully transparent reference pixels supply no color. Painting a mask narrows the output. **Apply** changes only the target, preserves its opacity and takes one undo step. References stay unchanged. Copy output is unavailable for these recipes. Cancel discards the preview. After changing any layer or the selection, even if you undo the change, import and choose again.

Native hosts should present `Review::references()` in order and pass the chosen zero-based index to `Review::choose_reference`. When `required.second_reference` is set, also call `Review::choose_second_reference` with the other index before enabling. Each choice belongs to that review. Preview and Apply recheck all layers. The reference input cache belongs to the enabled selection and cannot be supplied through command parameters.

Check the named reference thumbnails after Preview. In Trio, choose **Left** for the first reference or **Right** for the second. The filled ring marks the active point. The smaller hollow ring shows the other point. Adjust each point independently with the movement buttons or its X and Y sliders.

### Position a point on the preview

After **Preview**, choose the point name under **Preview tool**. Click to place the point or drag the ring. Releasing it requests a fresh preview. Return to **Paint mask** to paint, compare the original or inspect a close-up. Existing strokes survive tool changes. For keyboard adjustments use the package sliders and choose **Preview**.

For fine positioning, use the **Move 1 px** buttons with a pointer or keyboard. Each step moves the ring by one full-resolution pixel, stopping at the selection bounds. The readout measures from the top-left of those bounds. Make several adjustments, then choose **Preview** once.

Authors can expose a point with two continuous sliders named `Center X` and `Center Y`, both ranging from 0 to 1. Use a shared name before the space and axis letter for each pair. X increases to the right and Y increases downward across the selection bounds. The upper-left corner is (0, 0) and the lower-right is (1, 1). The ring, sliders, variations and reset all use the same two values.

Conditional controls use the current scalar values, including changes from variations and reset. Hidden values keep their original slots in the package. A point appears only while both axes are visible. Hiding the active point returns the tool to **Paint mask**. Showing another point leaves its coordinates unchanged.

## Portable color grades

On a selected RGB8 layer, open **Filter › Plugins › Plugin Package…**. Choose **Import bundled Grade** or open a Grade file such as Harbor. After enabling it, adjust the grade strength and package controls, preview, optionally paint and preview again. The editor applies a 17³ color table in the document's RGB encoding, with selection and brush coverage and the original alpha. Apply keeps the pixels as a single Color Grade edit.

## Mend

Select the damage **plus clean surroundings** on an unlocked, visible top-level RGB8 layer at full opacity, in Normal mode. Use an unmasked layer without styles or clipping. Open **Filter › Plugins › Plugin Package…**, choose **Import bundled Mend** or the Dust package, read the permission and enable for this selection.

1. Choose **Preview** to see the source. Paint only the dust or scratch. The search stops at gaps in the selection or opacity.
2. Preview again. Inspect **Compare the last stroke up close** for the unedited and repaired samples. Turn it off to paint another stroke. The preview shows the selected layer in isolation.
3. Adjust **Donor reach**, **Texture**, **Repair strength** or the package sliders. Preview after each change. Lack of nearby clean donors stops the whole repair. Undo or narrow the stroke if necessary.
4. **Apply** inserts a sparse Mend layer above the source in one edit. Hide or remove it to reveal the original. **Cancel** discards staging. A source-only preview cannot create an empty layer.

## Author-defined surface and texture effects

Select part of an unlocked RGB8 layer and open **Filter → Plugins → Plugin Package…**.
Choose **Relief.craftplugin** for directional lighting based on surface brightness,
**Silk.craftplugin** for selective softening, or **Woodcut.craftplugin** for paper and ink.
Check the raster permission, work limit and destination before enabling. Use Preview after
each adjustment. Paint on the private image to narrow the result. Apply keeps the original
opacity. Cancel leaves the layer untouched.

Raster programs can use local averages and detail within the selection, a slope from
adjacent pixels, and brush, selection and opacity values. Radius affects the local
average. Detail and Tone appear only when the program uses the adjusted source.
A new stroke changes the final coverage without changing the local average.

### Named plugin variations

After Enable, select a variation under the package controls. Try Blueprint or Charcoal in Impression, or import Duet for a portable grade. Choices replace the package sliders and colors together and leave the current mask and native settings intact. Refine the controls and run Preview before Apply.

## Move color inside a selection

Open **Filter → Plugins → Plugin Package…** with a selection on an unlocked RGB8 layer. Import **Ripple**, **Fringe** or **Frost**, review the permission and enable the file for this selection. Ripple moves color in waves, Fringe separates red and blue and Frost uses a noise pattern to distort detail. Each has named variations. Use **Preview** before applying a change.

The package can sample original selected color up to 64 source pixels in each direction. Transparent and unselected neighbors contribute no color. The brush limits where the result lands. The source selection controls where the effect can read. The native layer keeps its original opacity.

Use **Compare the strongest change up close** for a magnified pair of crops around the largest opacity-weighted RGB channel difference. The left half is the original. The right half uses the same full-resolution pixels staged for Apply. The changed count excludes pixels that round back to their original color. A preview with no color changes cannot overwrite the source. An explicitly requested copy is still available. Undo restores the previous layer and visibility in one edit.

## Match color between layers

Place the reference below the active target so you can see the result. Use two distinct visible, unmasked, top-level Normal pixel layers at full opacity in an 8-bit sRGB document. Unlock and unlink the target. Make a selection covering useful color variation on both layers. Its bounding rectangle can contain up to 4,194,304 pixels. The canvas and composite limits for Curves also apply.

Open a Match package from the picker or library. Choose **Reference**, check both layer names and IDs, then approve and enable. Both samples use the same selection. Gaps and transparent pixels contribute nothing. Partial coverage and alpha reduce sample weight. Small or flat samples may be rejected.

Choose **Preview color and mask** to inspect the private composite, selection mask and proposed RGB channel points. Confidence measures sample support and tonal spread. Judge the visual result yourself. **Stop preview** discards the attempt. Changes to the document require fresh review.

**Apply** adds one editable Curves layer clipped to the target with a copy of the selection as its mask. The reference and target pixels stay intact. Undo once to remove the adjustment, or save as `.pcraft` to edit it later without the package.

## Finish a selection with a generated mask

Open a Finish package through **Filter → Plugins → Plugin Package…**. Use the same unlocked, unmasked 8-bit sRGB target and canvas and composite limits as Curves below. Turn off proof colors and gamut warnings. Select visible pixels. Check the mask settings and the list of layers in bottom-to-top order, tick the destination and choose **Enable for this target**.

A `craft.tool.1` Finish plan requires a `matte` with `ReplaceMask`, `limit_to_selection = true` and either `Alpha` or `Luminance` (linear luminance times alpha). Range, falloff and inversion operate on the original layer. Soft selection scales the result against black. The plan supplies an optional `retouch` and zero to four ordered Curves in `adjustments`. At least one result is required.

Only selected source pixels supply color. The optional tone and texture correction uses selected neighbors within the selection bounds and must fit the retouch processing budget. It runs first, without brush strokes. Its raster is opaque at visible selected centers and transparent elsewhere. Clipping preserves source transparency. Each generated layer gets its own editable copy of the mask, including soft edges. Editing a mask later can increase its strength.

Choose **Preview color and mask** to see the proposed full document above the mask. White reveals each result. A mask with no visible selected coverage is refused. **Stop preview** discards pending work. Changes to the document, selection, display or package require a fresh review. **Apply** adds the clipped layers together, leaving the source and selection intact. Undo once to remove them all. Save as `.pcraft` to edit them independently without the package.

The engine’s `finish_` cases in `crates/engine-core/src/cmd/portrait_cmds/matte/native/tests.rs` cover correction alone, Curves alone and both together. They compare preview and applied color, check alpha and luminance masks, reopen the native layers, exercise undo and redo, and reject cancelled, superseded and stale proposals after manual edits.

## Combine saved channels for Curves

Open a Develop package on the same layer and canvas described for Curves below. A selection is optional and stays unchanged. Use a document with at most 64 saved channels. Choose **First alpha** and **Second alpha** by number and name. Each must be a different named 8-bit grayscale alpha with a valid channel name. Spot channels are excluded.

PhotoCraft resolves each channel’s white or black selection polarity first. Add takes the larger coverage, Intersect the smaller, Subtract removes the second from the first down to zero, and Exclude takes the absolute difference. Inversion, if listed, happens last.

Enter an unused **New channel name** and review the source order, destination and one to four adjustments. Tick the target and choose **Enable for this target**. **Preview color and mask** shows the proposed composite above the combined coverage. White applies each adjustment fully. **Stop preview** cancels rendering. **Disable and discard preview** drops the proposal.

**Apply** saves that coverage as a white-selects alpha and inserts the listed Curves above the target with separate editable masks. One undo removes all additions. Save as `.pcraft` to reopen and edit them independently without the package. If the document or channels change, review again.

## Curves, chroma key and pixel sort

Choose a visible, unlocked, unlinked 8-bit sRGB pixel layer at the document root. Use Normal at full opacity without masks, clipping or effects. Make a selection in a still image up to 8192 pixels per side and 16,777,216 pixels total. Open a package from the picker or library, check its settings and destination, tick the target and choose **Enable for this target**.

- **Curves** accepts a single adjustment or an ordered stack of one to four. A selection-based graph requires a selection even with just one Curves step. The preview omits proof colors and gamut warnings. Check the layer names and RGB and per-channel points in application order, bottom to top. The package uses only selection coverage. PhotoCraft privately composites the proposed document, including layers above the adjustments. **Preview color and mask** shows that full-canvas result above the selection mask. White applies each adjustment fully. Gray blends each adjustment separately. The preview allows up to 512 layers including the additions and up to 268,435,456 canvas pixels multiplied by layer count.
  Apply inserts the listed native adjustments immediately above the target and selects the top one. Each starts with the same selection snapshot, including soft edges. Edit any curve or mask independently. One undo removes the entire stack.
- **Chroma Key** and **Pixel Sort** require proof colors and gamut warnings off. Only fully selected source pixels enter the linear sRGB filter. Their bounding rectangle can contain up to 8,847,360 pixels. Gaps and partially selected pixels stay transparent and break sorting runs. Chroma key adjusts transparency and spill. Pixel sort moves whole RGBA pixels within eligible runs. Output is clipped to the 8-bit sRGB range. A fully transparent result is refused.

The filter preview shows the isolated layer within those bounds above its alpha plane. Apply leaves the original visible underneath, so hide it to inspect transparency. Stop or discard a preview to leave the document alone. After changing the selection or source, review again. Each filter adds one layer in one undo step. Save in PhotoCraft’s native format to keep the layers without the package.

## Blend two layers on desktop

Activate the upper of two adjacent, visible top-level RGBA pixel layers. The lower layer is the backdrop. Unlock both, including any Background, and use Normal blending at full opacity and fill. Remove masks, clipping, links and active styles. Use composite view in a still RGB document, reset HDR preview adjustments and turn off proof colors and gamut warnings.

Open a layer blend package in **Filter → Plugins → Plugin Package…**. Check the digest, document, layer order, mode, strength and coverage. Approve both inputs and the destination, then choose **Enable for this target** and **Preview blend**. Both layers are read on the same document pixel grid across the canvas, up to 16,777,216 pixels and 8192 per side. Off-canvas pixels stay on the originals. An 8-bit selection multiplies the source strength once, including feathered edges. Outside the selection the output copies the backdrop. Deselect for full coverage.

Blending uses linear premultiplied RGB in the document primaries. Use 8- or 16-bit sRGB or Display P3, including the matching working space for untagged documents. For signed values or values above white use 32-bit RGB with an embedded linear sRGB profile. An integer destination refuses out-of-range blends. Hidden straight color at zero alpha contributes no light.

The private preview shows the new layer alone with transparency. It averages the staged pixels in linear light at up to 384 pixels per side and converts to 8-bit monitor color. The display clips values outside the ordinary display range. The float layer keeps the full result. **Stop preview** cancels rendering. **Disable and discard preview** or Cancel leaves the document untouched. Changes to the package, layers, document, selection or display require a new review.

**Apply** hides the two originals to avoid counting their transparency twice and inserts one editable raster above them. Undo restores both in one step. Save as `.pcraft` to reopen all three layers without the package.

## Merge three HDR exposures

Use a still 32-bit RGB document with an embedded linear sRGB profile. Deselect, reset the HDR display adjustments and switch off proof colors and gamut warnings. The full canvas can be up to 8192 pixels on either side and 8,388,608 pixels total.

Arrange three adjacent top-level RGBA rasters in the package’s EV order from bottom to top. The middle layer is the reference. Activate the top one. All three must be visible, unlocked and unlinked, with Normal blending, full opacity and fill, and no clipping, masks or styles.

Open **Filter → Plugins → Plugin Package…** and choose a packed HDR merge tool from the local library or file picker. Compare the document, layer names, IDs and EV values with your stack. Review the alignment search radius, offsets and deghost setting. Approve the order, alignment and output, then choose **Enable for this target**.

Choose **Preview HDR merge**. The private worker reads the full canvas. The display thumbnail averages in linear light and clips to the monitor preview range. The visible linear RGB range reports the minimum and maximum across full-resolution samples with positive alpha, before display clipping. The staged layer keeps straight float RGB and the middle exposure’s alpha, including its hidden color at zero alpha. **Stop preview** cancels the job. Discard leaves the document unchanged.

Check both measured offsets and confidence scores when using automatic alignment. To adjust them, choose **Correct offsets and review again**. Each pair gives the location to sample in that outer image relative to a middle pixel. For example, X +2 and Y −1 reads two pixels right and one up. Fixed offsets disable the search. Approve the corrections and preview again. A changed stack or package requires a fresh review.

**Apply** hides the three sources and inserts the reviewed 32-bit raster above them. One Undo restores the original stack. Save as `.pcraft` to keep the result and originals editable without the package.

## Switching documents and quitting

Package review belongs to the active document. Switching tabs, opening another document, closing the active document or successfully reverting it ends the review. Returning to the same tab or reopening the same file requires a fresh import and approval. A pending preview or file choice from the earlier review cannot apply or export anything.

This covers selection and Portrait effects, template cards, guides, paths, placement, blends, HDR merges and mask or layer tools including Match. The editor discards private overlays and proposals. Applied edits remain ordinary document content, with their existing history and save state.

Cancelling a close or quit prompt keeps the review usable if the active document stayed the same. If the prompt switched tabs or already closed a document, cancelling does not restore the earlier approval. Confirmed quit ends any remaining review.
