//! mpv's picture as a texture of Lag's own scene (Linux): drawn into a framebuffer of the window's GL context right
//! before the window itself is drawn.
use crate::{
    render::{Display, GlTarget, Loader, MpvGlRenderer},
    Error, MpvPlayer, Result,
};
use glow::HasContext;
use std::num::NonZeroU32;

pub struct SceneVideo {
    gl: glow::Context,
    renderer: MpvGlRenderer,
    target: Option<GlTarget>,
}
impl SceneVideo {
    /// # Safety
    /// The window's GL context is current here, in `draw` and in `destroy`; `loader` finds its functions.
    /// `redraw` may be called on any thread and must only ask for a new frame of the window.
    pub unsafe fn new(
        player: &MpvPlayer,
        loader: Loader<'_>,
        display: Display,
        redraw: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        unsafe {
            let gl = glow::Context::from_loader_function_cstr(|name| loader(name));
            let state = State::of(&gl);
            // Drawn by the processor (a virtual machine): there is no card to decode on, and libva 2.20 (Ubuntu 24.04)
            // falls over when it asks such a Wayland desktop for one.
            let card = gl.get_parameter_string(glow::RENDERER);
            let software = ["llvmpipe", "softpipe", "swrast"].iter().any(|name| card.contains(name));
            let display = if software { Display::Unknown } else { display };
            let renderer = MpvGlRenderer::new(player, loader, display, redraw);
            state.restore(&gl);
            Ok(Self { gl, renderer: renderer?, target: None })
        }
    }
    /// Draws the current picture when mpv has a new one or the size changed. `Some`: the texture changed.
    ///
    /// # Safety
    /// See `new`. A texture given out before must not be drawn any more once the size changes.
    pub unsafe fn draw(&mut self, size: (u32, u32)) -> Result<Option<(NonZeroU32, (u32, u32))>> {
        // asked every time: with advanced control mpv waits for its render work to be done
        let fresh = self.renderer.needs_render();
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        let resized = self.target.as_ref().is_none_or(|t| t.size != size);
        if !fresh && !resized {
            return Ok(None);
        }
        unsafe {
            let state = State::of(&self.gl);
            let drawn = self.draw_into(size, resized);
            state.restore(&self.gl);
            drawn.map(Some)
        }
    }
    unsafe fn draw_into(&mut self, size: (u32, u32), resized: bool) -> Result<(NonZeroU32, (u32, u32))> {
        unsafe {
            if resized {
                if let Some(old) = self.target.take() {
                    old.destroy(&self.gl);
                }
                self.target = Some(GlTarget::new(&self.gl, size)?);
            }
            let target = self.target.as_ref().ok_or_else(|| Error("no player framebuffer".into()))?;
            // mpv expects GL's own defaults
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::STENCIL_TEST);
            self.gl.disable(glow::BLEND);
            self.gl.disable(glow::CULL_FACE);
            self.gl.color_mask(true, true, true, true);
            self.gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            self.renderer.render(target.fbo.0.get(), size)?;
            Ok((target.texture.0, size))
        }
    }
    pub fn report_swap(&self) {
        self.renderer.report_swap();
    }
    /// # Safety
    /// See `new`; nothing draws the texture any more.
    pub unsafe fn destroy(mut self) {
        unsafe {
            if let Some(target) = self.target.take() {
                target.destroy(&self.gl);
            }
        }
    }
}

/// What mpv changes and the window's own renderer relies on.
struct State {
    framebuffer: i32,
    viewport: [i32; 4],
    program: i32,
    active_texture: i32,
    array_buffer: i32,
    vertex_array: i32,
    unpack_alignment: i32,
    enabled: [(u32, bool); 4],
}
impl State {
    unsafe fn of(gl: &glow::Context) -> Self {
        unsafe {
            let mut viewport = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            Self {
                framebuffer: gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING),
                viewport,
                program: gl.get_parameter_i32(glow::CURRENT_PROGRAM),
                active_texture: gl.get_parameter_i32(glow::ACTIVE_TEXTURE),
                array_buffer: gl.get_parameter_i32(glow::ARRAY_BUFFER_BINDING),
                vertex_array: gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING),
                unpack_alignment: gl.get_parameter_i32(glow::UNPACK_ALIGNMENT),
                enabled: [glow::SCISSOR_TEST, glow::STENCIL_TEST, glow::BLEND, glow::CULL_FACE]
                    .map(|what| (what, gl.is_enabled(what))),
            }
        }
    }
    unsafe fn restore(self, gl: &glow::Context) {
        let id = |n: i32| NonZeroU32::new(n as u32);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, id(self.framebuffer).map(glow::NativeFramebuffer));
            let [x, y, w, h] = self.viewport;
            gl.viewport(x, y, w, h);
            gl.use_program(id(self.program).map(glow::NativeProgram));
            gl.active_texture(self.active_texture as u32);
            gl.bind_vertex_array(id(self.vertex_array).map(glow::NativeVertexArray));
            gl.bind_buffer(glow::ARRAY_BUFFER, id(self.array_buffer).map(glow::NativeBuffer));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, self.unpack_alignment);
            for (what, on) in self.enabled {
                if on {
                    gl.enable(what);
                } else {
                    gl.disable(what);
                }
            }
        }
    }
}
