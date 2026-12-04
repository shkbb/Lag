// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

use std::collections::HashMap;
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use i_slint_core::graphics::BorrowedOpenGLTexture;
use i_slint_core::graphics::euclid;
use i_slint_core::graphics::{ImageCacheKey, IntSize, SharedImageBuffer, SharedPixelBuffer};
use i_slint_core::items::ImageTiling;
use i_slint_core::lengths::PhysicalPx;
use i_slint_core::{ImageInner, items::ImageRendering};

use super::itemrenderer::CanvasRc;

pub trait TextureImporter
where
    Self: femtovg::Renderer + Sized,
{
    #[cfg(not(target_family = "wasm"))]
    fn convert_opengl_texture(opengl_texture: std::num::NonZero<u32>) -> Self::NativeTexture;

    #[cfg(feature = "unstable-wgpu-30")]
    fn convert_wgpu_30_texture(wgpu_texture: wgpu_30::Texture) -> Self::NativeTexture;
}

impl TextureImporter for femtovg::renderer::OpenGl {
    #[cfg(not(target_family = "wasm"))]
    fn convert_opengl_texture(opengl_texture: std::num::NonZero<u32>) -> Self::NativeTexture {
        glow::NativeTexture(opengl_texture)
    }

    #[cfg(feature = "unstable-wgpu-30")]
    fn convert_wgpu_30_texture(_wgpu_texture: wgpu_30::Texture) -> Self::NativeTexture {
        unimplemented!()
    }
}

#[cfg(feature = "wgpu-30")]
impl TextureImporter for femtovg::renderer::WGPURenderer {
    #[cfg(not(target_family = "wasm"))]
    fn convert_opengl_texture(_opengl_texture: std::num::NonZero<u32>) -> Self::NativeTexture {
        todo!()
    }

    #[cfg(feature = "unstable-wgpu-30")]
    fn convert_wgpu_30_texture(wgpu_texture: wgpu_30::Texture) -> Self::NativeTexture {
        wgpu_texture
    }
}
pub struct Texture<R: femtovg::Renderer + TextureImporter> {
    pub id: femtovg::ImageId,
    canvas: CanvasRc<R>,
    /// LAG PATCH: an empty GPU texture (a layer, a shadow): back to the pool when dropped, not deleted
    pooled: Option<(u32, u32)>,
}

// LAG PATCH (lag-rs/vendor/README.md): layer textures are reused instead of created and deleted again and again.
// A clip with rounded corners (every clip card's thumbnail), an opacity between 0 and 1 or a shadow is drawn
// through an offscreen texture, and the first draw into one creates a framebuffer + stencil renderbuffer. Creating
// them mid-frame made the NVIDIA OpenGL driver wait: ~30% of the UI thread while scrolling the library went to
// create_renderbuffer / create_framebuffer (profile 2026-12-04). A dropped empty texture goes to a pool (per
// canvas, by size; femtovg keeps its framebuffer while the image lives); a new one of that size comes from there.
// A texture returned during a frame is handed out only after that frame was flushed.
struct Pooled {
    /// a `Weak` of the canvas, type-erased (`alive` / `free` know its type)
    canvas: *const (),
    alive: unsafe fn(*const ()) -> bool,
    free: unsafe fn(*const ()),
    key: usize,
    size: (u32, u32),
    id: femtovg::ImageId,
    frame: u64,
}

impl Drop for Pooled {
    fn drop(&mut self) {
        unsafe { (self.free)(self.canvas) }
    }
}

unsafe fn canvas_alive<R: femtovg::Renderer>(p: *const ()) -> bool {
    let w = unsafe { std::rc::Weak::from_raw(p as *const std::cell::RefCell<femtovg::Canvas<R>>) };
    let alive = w.strong_count() > 0;
    std::mem::forget(w);
    alive
}

unsafe fn canvas_free<R: femtovg::Renderer>(p: *const ()) {
    drop(unsafe { std::rc::Weak::from_raw(p as *const std::cell::RefCell<femtovg::Canvas<R>>) });
}

thread_local! {
    static POOL: std::cell::RefCell<Vec<Pooled>> = const { std::cell::RefCell::new(Vec::new()) };
    static FRAME: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// At most this many pooled textures per canvas, and this many pixels in all of them.
const POOL_MAX: usize = 128;
const POOL_MAX_PIXELS: u64 = 48 * 1024 * 1024;

/// LAG PATCH: a frame was flushed (textures returned before now can be handed out again).
pub fn pool_frame_done() {
    FRAME.with(|f| f.set(f.get() + 1));
}

fn pool_take<R: femtovg::Renderer + TextureImporter>(canvas: &CanvasRc<R>, size: (u32, u32)) -> Option<femtovg::ImageId> {
    let key = Rc::as_ptr(canvas) as *const () as usize;
    let now = FRAME.with(|f| f.get());
    POOL.with(|p| {
        let mut p = p.borrow_mut();
        // entries of a canvas that is gone (and its ids with it)
        p.retain(|e| unsafe { (e.alive)(e.canvas) });
        let i = p.iter().position(|e| e.key == key && e.size == size && e.frame < now)?;
        Some(p.swap_remove(i).id)
    })
}

fn pool_put<R: femtovg::Renderer + TextureImporter>(canvas: &CanvasRc<R>, size: (u32, u32), id: femtovg::ImageId) -> bool {
    let key = Rc::as_ptr(canvas) as *const () as usize;
    let frame = FRAME.with(|f| f.get());
    POOL.with(|p| {
        let mut p = p.borrow_mut();
        let (count, pixels) = p
            .iter()
            .filter(|e| e.key == key)
            .fold((0usize, 0u64), |(c, px), e| (c + 1, px + e.size.0 as u64 * e.size.1 as u64));
        if count >= POOL_MAX || pixels + size.0 as u64 * size.1 as u64 > POOL_MAX_PIXELS {
            return false;
        }
        let weak = Rc::downgrade(canvas).into_raw() as *const ();
        p.push(Pooled { canvas: weak, alive: canvas_alive::<R>, free: canvas_free::<R>, key, size, id, frame });
        true
    })
}

/// LAG PATCH: the key of a pixel-buffer image (no cache key of its own: every clip thumbnail): the buffer's
/// address and size plus how it is drawn. The cache entry keeps the image, so the address stays its own.
pub type BufferKey = (usize, u32, u32, ImageRendering, (ImageTiling, ImageTiling));

pub fn buffer_key(image: &ImageInner, rendering: ImageRendering, tiling: (ImageTiling, ImageTiling)) -> Option<BufferKey> {
    let ImageInner::EmbeddedImage { buffer, cache_key } = image else { return None };
    if !matches!(cache_key, ImageCacheKey::Invalid) {
        return None;
    }
    let (ptr, w, h) = match buffer {
        SharedImageBuffer::RGB8(b) => (b.as_bytes().as_ptr() as usize, b.width(), b.height()),
        SharedImageBuffer::RGBA8(b) => (b.as_bytes().as_ptr() as usize, b.width(), b.height()),
        SharedImageBuffer::RGBA8Premultiplied(b) => (b.as_bytes().as_ptr() as usize, b.width(), b.height()),
    };
    Some((ptr, w, h, rendering, tiling))
}

impl<R: femtovg::Renderer + TextureImporter> Texture<R> {
    pub fn size(&self) -> Option<IntSize> {
        self.canvas
            .borrow()
            .image_info(self.id)
            .map(|info| [info.width() as u32, info.height() as u32].into())
            .ok()
    }

    pub fn as_render_target(&self) -> femtovg::RenderTarget {
        femtovg::RenderTarget::Image(self.id)
    }

    pub fn adopt(canvas: &CanvasRc<R>, image_id: femtovg::ImageId) -> Rc<Texture<R>> {
        Texture { id: image_id, canvas: canvas.clone(), pooled: None }.into()
    }

    pub fn new_empty_on_gpu(
        canvas: &CanvasRc<R>,
        width: u32,
        height: u32,
    ) -> Option<Rc<Texture<R>>> {
        if width == 0 || height == 0 {
            return None;
        }
        // LAG PATCH: one of the same size from the pool (every user clears or overwrites it before drawing)
        let image_id = match pool_take(canvas, (width, height)) {
            Some(id) => id,
            None => canvas
                .borrow_mut()
                .create_image_empty(
                    width as usize,
                    height as usize,
                    femtovg::PixelFormat::Rgba8,
                    femtovg::ImageFlags::PREMULTIPLIED | femtovg::ImageFlags::FLIP_Y,
                )
                .unwrap(),
        };
        Some(Self { canvas: canvas.clone(), id: image_id, pooled: Some((width, height)) }.into())
    }

    pub(crate) fn filter(&self, filter: femtovg::ImageFilter) -> Rc<Self> {
        let size = self.size().unwrap();
        let filtered_image = Self::new_empty_on_gpu(&self.canvas, size.width, size.height).expect(
            "internal error: this can only fail if the filtered image was zero width or height",
        );

        self.canvas.borrow_mut().filter_image(filtered_image.id, filter, self.id);

        filtered_image
    }

    pub fn as_paint(&self) -> femtovg::Paint {
        self.as_paint_with_alpha(1.0)
    }

    pub fn as_paint_with_alpha(&self, alpha_tint: f32) -> femtovg::Paint {
        let size = self
            .size()
            .expect("internal error: CachedImage::as_paint() called on zero-sized texture");
        femtovg::Paint::image(
            self.id,
            0.,
            0.,
            size.width as f32,
            size.height as f32,
            0.,
            alpha_tint,
        )
    }

    pub fn id(&self) -> femtovg::ImageId {
        self.id
    }

    // Upload the image to the GPU. This function could take just a canvas as parameter,
    // but since an upload requires a current context, this is "enforced" by taking
    // a renderer instead (which implies a current context).
    pub fn new_from_image(
        image: &ImageInner,
        canvas: &CanvasRc<R>,
        target_size_for_scalable_source: Option<euclid::Size2D<u32, PhysicalPx>>,
        scaling: ImageRendering,
        tiling: (ImageTiling, ImageTiling),
    ) -> Option<Rc<Self>> {
        let image_flags = base_image_flags(scaling, tiling);

        let image_id = match image {
            #[cfg(target_arch = "wasm32")]
            ImageInner::HTMLImage(html_image) => {
                if html_image.is_loaded() {
                    // Anecdotal evidence suggests that HTMLImageElement converts to a texture with
                    // pre-multiplied alpha. It's possible that this is not generally applicable, but it
                    // is the case for SVGs.
                    let image_flags = if html_image.is_svg() {
                        if let Some(target_size) = target_size_for_scalable_source {
                            let dom_element = &html_image.dom_element;
                            dom_element.set_width(target_size.width);
                            dom_element.set_height(target_size.height);
                        }
                        image_flags | femtovg::ImageFlags::PREMULTIPLIED
                    } else {
                        image_flags
                    };
                    canvas.borrow_mut().create_image(&html_image.dom_element, image_flags).unwrap()
                } else {
                    return None;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            ImageInner::BorrowedOpenGLTexture(BorrowedOpenGLTexture {
                texture_id,
                size,
                origin,
                ..
            }) => {
                let image_flags = match origin {
                    i_slint_core::graphics::BorrowedOpenGLTextureOrigin::TopLeft => image_flags,
                    i_slint_core::graphics::BorrowedOpenGLTextureOrigin::BottomLeft => {
                        image_flags | femtovg::ImageFlags::FLIP_Y
                    }
                    _ => unimplemented!(
                        "internal error: missing implementation for BorrowedOpenGLTextureOrigin"
                    ),
                };
                canvas
                    .borrow_mut()
                    .create_image_from_native_texture(
                        <R as TextureImporter>::convert_opengl_texture(*texture_id),
                        femtovg::ImageInfo::new(
                            image_flags,
                            size.width as _,
                            size.height as _,
                            femtovg::PixelFormat::Rgba8,
                        ),
                    )
                    .unwrap()
            }
            #[cfg(feature = "unstable-wgpu-30")]
            ImageInner::WGPUTexture(i_slint_core::graphics::WGPUTexture::WGPU30Texture(
                texture,
            )) => {
                let texture = texture.clone();
                let size = texture.size();

                canvas
                    .borrow_mut()
                    .create_image_from_native_texture(
                        <R as TextureImporter>::convert_wgpu_30_texture(texture),
                        femtovg::ImageInfo::new(
                            image_flags,
                            size.width as _,
                            size.height as _,
                            femtovg::PixelFormat::Rgba8,
                        ),
                    )
                    .unwrap()
            }
            _ => {
                let buffer = image.render_to_buffer(target_size_for_scalable_source)?;
                let (image_source, flags) = image_buffer_to_image_source(&buffer);
                canvas.borrow_mut().create_image(image_source, image_flags | flags).unwrap()
            }
        };

        Some(Self::adopt(canvas, image_id))
    }
}

impl<R: femtovg::Renderer + TextureImporter> Drop for Texture<R> {
    fn drop(&mut self) {
        // LAG PATCH: an empty texture goes back to the pool while it has room
        if let Some(size) = self.pooled {
            if pool_put(&self.canvas, size, self.id) {
                return;
            }
        }
        self.canvas.borrow_mut().delete_image(self.id);
    }
}

#[derive(PartialEq, Eq, Hash, Debug)]
pub struct TextureCacheKey {
    source_key: ImageCacheKey,
    target_size_for_scalable_source: Option<euclid::Size2D<u32, PhysicalPx>>,
    gpu_image_flags: ImageRendering,
    gpu_image_tiling: (ImageTiling, ImageTiling),
}

impl TextureCacheKey {
    pub fn new(
        resource: &ImageInner,
        target_size_for_scalable_source: Option<euclid::Size2D<u32, PhysicalPx>>,
        gpu_image_flags: ImageRendering,
        gpu_image_tiling: (ImageTiling, ImageTiling),
    ) -> Option<Self> {
        ImageCacheKey::new(resource).map(|source_key| Self {
            source_key,
            target_size_for_scalable_source,
            gpu_image_flags,
            gpu_image_tiling,
        })
    }
}

// Cache used to avoid repeatedly decoding images from disk. Entries with a count
// of 1 are drained after flushing the renderer commands to the screen.
pub struct TextureCache<R: femtovg::Renderer + TextureImporter>(
    HashMap<TextureCacheKey, Rc<Texture<R>>>,
    /// LAG PATCH: colorized copies, shared by every element that draws the same image in the same colour
    HashMap<ColorizedKey, Rc<Texture<R>>>,
    /// LAG PATCH: pixel-buffer images (clip thumbnails) uploaded once, with the image they came from, its size in
    /// bytes and when it was last asked for
    HashMap<BufferKey, (Rc<Texture<R>>, ImageInner, usize, u64)>,
    /// LAG PATCH: a counter for the "last asked for" above
    std::cell::Cell<u64>,
);

/// LAG PATCH: bytes of buffer textures kept although no element draws them (scrolling back finds them uploaded)
const BUFFERS_KEPT_BYTES: usize = 96 << 20;
/// LAG PATCH: a buffer image larger than this is not kept (a theme's video frame: a new one every frame)
const BUFFER_MAX_BYTES: usize = 4 << 20;

/// LAG PATCH (lag-rs/vendor/README.md): (source texture, colour as ARGB, image flags). An image with `colorize`
/// (every tinted icon) got a colorized texture of its own per element, made through an offscreen framebuffer;
/// scrolling a list made new elements all the time: ~640 tiny framebuffers in a few seconds of scrolling the
/// library, and the NVIDIA OpenGL driver waited for the GPU at each (owner, 2026-11-27: "листається наче
/// слайдшоу"). The same icon in the same colour is made once now.
pub type ColorizedKey = (femtovg::ImageId, u32, u32);

/// LAG PATCH: kept colorized copies at most (past that, the ones no element uses go)
const COLORIZED_MAX: usize = 512;

impl<R: femtovg::Renderer + TextureImporter> Default for TextureCache<R> {
    fn default() -> Self {
        Self(Default::default(), Default::default(), Default::default(), Default::default())
    }
}

impl<R: femtovg::Renderer + TextureImporter> TextureCache<R> {
    // Look up the given image cache key in the image cache and upgrade the weak reference to a strong one if found,
    // otherwise a new image is created/loaded from the given callback.
    pub(crate) fn lookup_image_in_cache_or_create(
        &mut self,
        cache_key: TextureCacheKey,
        image_create_fn: impl Fn() -> Option<Rc<Texture<R>>>,
    ) -> Option<Rc<Texture<R>>> {
        Some(match self.0.entry(cache_key) {
            std::collections::hash_map::Entry::Occupied(existing_entry) => {
                existing_entry.get().clone()
            }
            std::collections::hash_map::Entry::Vacant(vacant_entry) => {
                let new_image = image_create_fn()?;
                vacant_entry.insert(new_image.clone());
                new_image
            }
        })
    }

    /// LAG PATCH: the shared colorized copy for `key`, if there is one.
    pub(crate) fn colorized(&self, key: &ColorizedKey) -> Option<Rc<Texture<R>>> {
        self.1.get(key).cloned()
    }

    /// LAG PATCH: shares a colorized copy.
    pub(crate) fn add_colorized(&mut self, key: ColorizedKey, texture: Rc<Texture<R>>) {
        if self.1.len() >= COLORIZED_MAX {
            self.1.retain(|_, t| Rc::strong_count(t) > 1);
        }
        if self.1.len() < COLORIZED_MAX {
            self.1.insert(key, texture);
        }
    }

    /// LAG PATCH: the texture of a pixel-buffer image, if it was uploaded.
    pub(crate) fn buffer_texture(&mut self, key: &BufferKey) -> Option<Rc<Texture<R>>> {
        let stamp = self.3.get() + 1;
        self.3.set(stamp);
        self.2.get_mut(key).map(|e| {
            e.3 = stamp;
            e.0.clone()
        })
    }

    /// LAG PATCH: remembers an uploaded pixel-buffer image (keeping the image, so its buffer address stays its own).
    /// Unused ones past `BUFFERS_KEPT_BYTES` go, the least recently asked for first.
    pub(crate) fn add_buffer_texture(&mut self, key: BufferKey, texture: Rc<Texture<R>>, image: ImageInner) {
        let bytes = key.1 as usize * key.2 as usize * 4;
        if bytes > BUFFER_MAX_BYTES {
            return;
        }
        let stamp = self.3.get() + 1;
        self.3.set(stamp);
        self.2.insert(key, (texture, image, bytes, stamp));
        let unused: usize = self.2.values().filter(|e| Rc::strong_count(&e.0) == 1).map(|e| e.2).sum();
        if unused > BUFFERS_KEPT_BYTES {
            let mut old: Vec<(u64, BufferKey, usize)> =
                self.2.iter().filter(|(_, e)| Rc::strong_count(&e.0) == 1).map(|(k, e)| (e.3, *k, e.2)).collect();
            old.sort_by_key(|o| o.0);
            let mut over = unused - BUFFERS_KEPT_BYTES;
            for (_, k, b) in old {
                if over == 0 {
                    break;
                }
                self.2.remove(&k);
                over = over.saturating_sub(b);
            }
        }
    }

    pub(crate) fn drain(&mut self) {
        self.0.retain(|_, cached_image| {
            // * Retain images that are used by elements, so that they can be effectively
            // shared (one image element refers to foo.png, another element is created
            // and refers to the same -> share).
            // * Also retain images that are still loading (async HTML), where the size
            // is not known yet. Otherwise we end up in a loop where an image is not loaded
            // yet, we report (0, 0) to the layout, the image gets removed here, the closure
            // still triggers a load and marks the layout as dirt, which loads the
            // image again, etc.
            Rc::strong_count(cached_image) > 1 || cached_image.size().is_none()
        });
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
        self.1.clear();
        self.2.clear();
    }
}

fn image_buffer_to_image_source(
    buffer: &SharedImageBuffer,
) -> (femtovg::ImageSource<'_>, femtovg::ImageFlags) {
    fn image_source<Pixel: Clone>(buffer: &SharedPixelBuffer<Pixel>) -> imgref::ImgRef<'_, Pixel> {
        let pixels = buffer.as_slice();
        let read = buffer.width() as u64 * buffer.height() as u64;
        // `femtovg::Canvas::create_image` is unsound: it is safe to call, yet it hands the driver
        // the buffer's pointer along with the pixel count from `ImageSource::dimensions()`, so an
        // `ImgRef` that overstates its buffer reads out of bounds.
        assert!(pixels.len() as u64 >= read);
        imgref::ImgRef::new(&pixels[..read as usize], buffer.width() as _, buffer.height() as _)
    }

    match buffer {
        SharedImageBuffer::RGB8(buffer) => {
            (image_source(buffer).into(), femtovg::ImageFlags::empty())
        }
        SharedImageBuffer::RGBA8(buffer) => {
            (image_source(buffer).into(), femtovg::ImageFlags::empty())
        }
        SharedImageBuffer::RGBA8Premultiplied(buffer) => {
            (image_source(buffer).into(), femtovg::ImageFlags::PREMULTIPLIED)
        }
    }
}

pub fn base_image_flags(
    scaling: ImageRendering,
    tiling: (ImageTiling, ImageTiling),
) -> femtovg::ImageFlags {
    (match scaling {
        ImageRendering::Pixelated => femtovg::ImageFlags::NEAREST,
        ImageRendering::Smooth | _ => femtovg::ImageFlags::empty(),
    } | match tiling.0 {
        ImageTiling::Repeat | ImageTiling::Round => femtovg::ImageFlags::REPEAT_X,
        ImageTiling::None | _ => femtovg::ImageFlags::empty(),
    } | match tiling.1 {
        ImageTiling::Repeat | ImageTiling::Round => femtovg::ImageFlags::REPEAT_Y,
        ImageTiling::None | _ => femtovg::ImageFlags::empty(),
    })
}
