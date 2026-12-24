# Vendored crates

## slint-interpreter 1.18.1

An unmodified copy of `slint-interpreter` 1.18.1 from crates.io (licence: GPL-3.0-only OR
LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0, see `LICENSES/`), with two additions marked
`LAG PATCH`:

- `highlight::sources_at` + `ComponentInstance::element_sources_at(x, y)`: every element under a point, with the
  source location of each, in one pass over the item tree.
- `eval.rs`, `RegisterCustomFontByPath`: a window given to `create_with_existing_window` is introduced to its
  renderer before a font is registered. Upstream does it only for windows it makes itself, so Lag's overlay
  windows (`shell/surface.rs`) logged an error for every font.

Why the first: the theme editor (`crates/lag-app/src/theme_editor.rs`) picks the element under the mouse. The public
`component_positions(path, offset)` walks the whole item tree for ONE element (~64 ms on Lag's UI with a full
library), so testing every element of Lag's interface took over a minute per click. The addition reuses the
crate's own private helpers (`all_instances`, `item_flat_index_to_rect`, the LLR debug info).

When upgrading Slint: copy the new version here and re-apply the `LAG PATCH` blocks (highlight.rs, api.rs, eval.rs),
or drop the patch if upstream exposes an equivalent.

## i-slint-renderer-femtovg 1.18.1

An unmodified copy of `i-slint-renderer-femtovg` 1.18.1 from crates.io (same licence as above, see `LICENSES/`),
with additions marked `LAG PATCH` (images.rs, itemrenderer.rs, lib.rs). All three stop the renderer from creating
OpenGL objects in the middle of a frame, where the NVIDIA driver waits for the GPU each time:

- `TextureCache` keeps colorized copies by (source texture, colour, image flags): a tinted image (every tinted
  `MaterialIcon`) is colorized once per window and shared, not once per element.
- `TextureCache` keeps pixel-buffer images (clip thumbnails: no cache key of their own) by buffer address, size
  and how they are drawn, together with the image (so the address stays theirs); up to 256 unused stay uploaded.
- empty GPU textures (layers: a clip with rounded corners, an opacity layer, a shadow) go to a pool when dropped,
  per canvas and size, and are handed out again after the frame that returned them was flushed; femtovg keeps the
  framebuffer of a live image, so no framebuffer / renderbuffer is created again.

Why (owner, 2026-11-27 / 12-04: "листається наче слайдшоу", "плавність рівня ютубу"): the `--gpu-check` profile
(`tools/profile.py`) put ~50% of the UI thread while scrolling the library in the driver, creating framebuffers,
renderbuffers and textures for every new card. After the patches: 124-129 fps (was 37-45), drawing 2-3 ms a frame
(was 13-20), the UI thread idle half the time.

When upgrading Slint: copy the new version here and re-apply the `LAG PATCH` blocks, or drop a patch if upstream
does the same itself.
