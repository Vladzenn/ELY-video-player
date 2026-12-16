//! OpenGL rendering of libmpv frames and presentation through an egui paint callback.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui;
use eframe::glow::{self, HasContext as _};

use super::ffi::{
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_FLIP_Y, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_OPENGL_FBO, MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, MpvApi, MpvHandle,
    MpvOpenGlFbo, MpvOpenGlInitParams, MpvRenderContext, MpvRenderParam, RenderUpdateFn,
};

type ProcResolver = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

static GL_PROC_RESOLVER: OnceLock<ProcResolver> = OnceLock::new();

/// Installs the loader used by libmpv to resolve OpenGL entry points. Must be called
/// before creating the mpv render context.
pub fn install_proc_resolver(resolver: ProcResolver) {
    let _ = GL_PROC_RESOLVER.set(resolver);
}

unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return null_mut();
    }
    let Some(resolver) = GL_PROC_RESOLVER.get() else {
        return null_mut();
    };
    // SAFETY: mpv passes a NUL-terminated function name.
    let name = unsafe { CStr::from_ptr(name) };
    resolver(name) as *mut c_void
}

struct RenderWake {
    egui_ctx: egui::Context,
    dirty: AtomicBool,
}

unsafe extern "C" fn render_update_callback(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    // SAFETY: cb_ctx is a pointer to the RenderWake Arc kept alive by RenderContext.
    // The callback never calls mpv and only uses thread-safe primitives.
    let wake = unsafe { &*(cb_ctx as *const RenderWake) };
    wake.dirty.store(true, Ordering::Release);
    wake.egui_ctx.request_repaint();
}

/// Owns libmpv's OpenGL render context. All rendering must happen on the UI thread
/// while eframe's OpenGL context is current.
pub struct RenderContext {
    api: Arc<MpvApi>,
    ctx: MpvRenderContext,
    wake: Arc<RenderWake>,
}

// SAFETY: RenderContext is only ever accessed on the UI thread (from `App::ui`,
// paint callbacks, and `App::on_exit`). The Send bound is required to keep it inside
// the Arc<Mutex<RenderState>> captured by egui's paint callback closure; no other
// thread ever touches the mpv render context.
unsafe impl Send for RenderContext {}

impl RenderContext {
    /// Creates libmpv's OpenGL render context for `mpv`.
    ///
    /// # Safety
    /// Must be called on the UI thread with eframe's OpenGL context current. `mpv`
    /// must be a valid initialized mpv handle that outlives this render context.
    pub unsafe fn create(
        api: Arc<MpvApi>,
        mpv: MpvHandle,
        egui_ctx: egui::Context,
    ) -> Result<Self, String> {
        if GL_PROC_RESOLVER.get().is_none() {
            return Err("OpenGL proc resolver was not installed before mpv render init".to_owned());
        }

        let mut ctx: MpvRenderContext = null_mut();
        let mut init = MpvOpenGlInitParams {
            get_proc_address: Some(get_proc_address),
            get_proc_address_ctx: null_mut(),
        };
        let mut params = [
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_API_TYPE,
                data: c"opengl".as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut init as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_INVALID,
                data: null_mut(),
            },
        ];

        // SAFETY: mpv is an initialized handle, params follows the render API contract.
        let rc = unsafe { (api.render_context_create)(&mut ctx, mpv, params.as_mut_ptr()) };
        if rc < 0 || ctx.is_null() {
            return Err(format!(
                "Could not create the mpv OpenGL render context: {}",
                api.error_string(rc)
            ));
        }

        let wake = Arc::new(RenderWake {
            egui_ctx,
            dirty: AtomicBool::new(true),
        });

        // SAFETY: wake stays alive until RenderContext::free, which unregisters and frees
        // the native render context before dropping wake.
        unsafe {
            (api.render_context_set_update_callback)(
                ctx,
                Some(render_update_callback as RenderUpdateFn),
                Arc::as_ptr(&wake) as *mut c_void,
            );
        }

        Ok(Self { api, ctx, wake })
    }

    pub fn take_dirty(&self) -> bool {
        self.wake.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn mark_dirty(&self) {
        self.wake.dirty.store(true, Ordering::Release);
    }

    /// Renders the current mpv frame into `surface`'s framebuffer.
    pub fn render(&self, surface: &VideoSurface) -> Result<(), String> {
        let (fbo, width, height) = surface
            .target()
            .ok_or_else(|| "Video surface has not been sized yet".to_owned())?;

        let mut fbo_desc = MpvOpenGlFbo {
            fbo: fbo.0.get() as c_int,
            w: width as c_int,
            h: height as c_int,
            internal_format: glow::RGBA8 as c_int,
        };
        let mut flip_y: c_int = 0;
        let mut params = [
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo_desc as *mut MpvOpenGlFbo).cast(),
            },
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int).cast(),
            },
            MpvRenderParam {
                rtype: MPV_RENDER_PARAM_INVALID,
                data: null_mut(),
            },
        ];

        // SAFETY: ctx is valid, the UI thread has the GL context current, and the
        // descriptors outlive the call.
        let rc = unsafe { (self.api.render_context_render)(self.ctx, params.as_mut_ptr()) };
        if rc < 0 {
            return Err(format!(
                "mpv failed to render a video frame: {}",
                self.api.error_string(rc)
            ));
        }
        Ok(())
    }

    /// Frees the native render context. Must be called with the GL context current.
    pub fn free(mut self) {
        // SAFETY: Unregister the callback first so no callback can race with teardown.
        unsafe {
            (self.api.render_context_set_update_callback)(self.ctx, None, null_mut());
            (self.api.render_context_free)(self.ctx);
        }
        self.ctx = null_mut();
    }
}

const VERTEX_SHADER: &str = r#"
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
out vec2 v_uv;
void main() {
    v_uv = a_uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
in vec2 v_uv;
out vec4 out_color;
uniform sampler2D u_tex;
void main() {
    out_color = texture(u_tex, v_uv);
}
"#;

// Fullscreen quad: two triangles, position + uv. The mpv frame is rendered upright
// into our FBO, so bottom-left texture coordinates line up with NDC (-1, -1).
#[rustfmt::skip]
const QUAD_VERTICES: [f32; 24] = [
    -1.0, -1.0, 0.0, 0.0,
     1.0, -1.0, 1.0, 0.0,
     1.0,  1.0, 1.0, 1.0,
    -1.0, -1.0, 0.0, 0.0,
     1.0,  1.0, 1.0, 1.0,
    -1.0,  1.0, 0.0, 1.0,
];

/// Persistent GL objects for composing mpv's output texture into egui.
pub struct VideoSurface {
    program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    texture: Option<glow::Texture>,
    framebuffer: Option<glow::Framebuffer>,
    width: u32,
    height: u32,
}

impl VideoSurface {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: All GL calls happen on the UI thread with eframe's GL context current.
        unsafe {
            let program = create_program(gl)?;
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("Could not create GL vertex array: {e}"))?;
            let vbo = gl
                .create_buffer()
                .map_err(|e| format!("Could not create GL buffer: {e}"))?;

            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let bytes = std::slice::from_raw_parts(
                QUAD_VERTICES.as_ptr().cast::<u8>(),
                std::mem::size_of_val(&QUAD_VERTICES),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);

            let stride = 4 * std::mem::size_of::<f32>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 8);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            Ok(Self {
                program,
                vao,
                vbo,
                texture: None,
                framebuffer: None,
                width: 0,
                height: 0,
            })
        }
    }

    /// Ensures the render target matches `width` x `height` (in physical pixels).
    /// Returns true if the target was recreated.
    pub fn ensure_size(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
    ) -> Result<bool, String> {
        let width = width.clamp(1, 4096);
        let height = height.clamp(1, 4096);
        if self.width == width && self.height == height && self.framebuffer.is_some() {
            return Ok(false);
        }

        // SAFETY: GL context is current on this thread.
        unsafe {
            if let Some(fbo) = self.framebuffer.take() {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    None,
                    0,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.delete_framebuffer(fbo);
            }
            if let Some(texture) = self.texture.take() {
                gl.delete_texture(texture);
            }

            let texture = gl
                .create_texture()
                .map_err(|e| format!("Could not create video texture: {e}"))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);

            let fbo = gl
                .create_framebuffer()
                .map_err(|e| format!("Could not create video framebuffer: {e}"))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
                return Err(format!(
                    "Video framebuffer is incomplete (status {status:#x})"
                ));
            }

            self.texture = Some(texture);
            self.framebuffer = Some(fbo);
            self.width = width;
            self.height = height;
        }
        Ok(true)
    }

    fn target(&self) -> Option<(glow::Framebuffer, u32, u32)> {
        self.framebuffer.map(|fbo| (fbo, self.width, self.height))
    }

    /// Clears the offscreen target to black before mpv composites a new frame.
    pub fn clear(&self, gl: &glow::Context) {
        let Some(fbo) = self.framebuffer else {
            return;
        };
        // SAFETY: GL context is current on this thread.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, self.width as i32, self.height as i32);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    /// Draws the last mpv frame inside the current egui callback viewport.
    pub fn paint(&self, gl: &glow::Context, viewport: (i32, i32, i32, i32)) {
        let Some(texture) = self.texture else {
            return;
        };
        // SAFETY: Called from an egui_glow paint callback on the UI thread with GL current.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(viewport.0, viewport.1, viewport.2, viewport.3);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.color_mask(true, true, true, true);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let location = gl.get_uniform_location(self.program, "u_tex");
            gl.uniform_1_i32(location.as_ref(), 0);
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
        }
    }

    /// Releases all GL objects. Must be called with the GL context current.
    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: GL context is current on this thread.
        unsafe {
            if let Some(fbo) = self.framebuffer.take() {
                gl.delete_framebuffer(fbo);
            }
            if let Some(texture) = self.texture.take() {
                gl.delete_texture(texture);
            }
            gl.delete_buffer(self.vbo);
            gl.delete_vertex_array(self.vao);
            gl.delete_program(self.program);
        }
    }
}

unsafe fn create_program(gl: &glow::Context) -> Result<glow::Program, String> {
    // SAFETY: Caller guarantees a current GL context on this thread.
    unsafe {
        let program = gl
            .create_program()
            .map_err(|e| format!("Could not create video shader program: {e}"))?;

        let mut compiled = Vec::new();
        for (shader_type, source) in [
            (glow::VERTEX_SHADER, VERTEX_SHADER),
            (glow::FRAGMENT_SHADER, FRAGMENT_SHADER),
        ] {
            let shader = gl
                .create_shader(shader_type)
                .map_err(|e| format!("Could not create video shader: {e}"))?;
            gl.shader_source(shader, &format!("#version 330 core\n{source}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                for shader in compiled {
                    gl.delete_shader(shader);
                }
                gl.delete_program(program);
                return Err(format!("Video shader compilation failed: {log}"));
            }
            gl.attach_shader(program, shader);
            compiled.push(shader);
        }

        gl.link_program(program);
        let linked = gl.get_program_link_status(program);
        let log = if linked {
            String::new()
        } else {
            gl.get_program_info_log(program)
        };
        for shader in compiled {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        if !linked {
            gl.delete_program(program);
            return Err(format!("Video shader link failed: {log}"));
        }
        Ok(program)
    }
}

/// GL objects and mpv render context shared between the app and its paint callback.
pub struct RenderState {
    pub context: Option<RenderContext>,
    pub surface: Option<VideoSurface>,
    pub last_error: Option<String>,
}

impl RenderState {
    pub fn new() -> Self {
        Self {
            context: None,
            surface: None,
            last_error: None,
        }
    }

    /// Frees the mpv render context and surface GL objects. Must be called on the
    /// UI thread with the GL context current, before the Player is dropped.
    pub fn free_gl(&mut self, gl: &glow::Context) {
        if let Some(context) = self.context.take() {
            context.free();
        }
        if let Some(mut surface) = self.surface.take() {
            surface.destroy(gl);
        }
    }
}

impl Default for RenderState {
    fn default() -> Self {
        Self::new()
    }
}

/// Adds the libmpv video output to an egui painter for `rect`. The callback resizes
/// the offscreen target to `rect`, renders a new mpv frame when one is available,
/// and composites the result into the viewport.
pub fn add_video_callback(ui: &egui::Ui, rect: egui::Rect, state: Arc<Mutex<RenderState>>) {
    if !rect.is_positive() {
        return;
    }
    let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let viewport = info.viewport_in_pixels();
        if viewport.width_px <= 0 || viewport.height_px <= 0 {
            return;
        }
        let Ok(mut guard) = state.lock() else {
            return;
        };
        let RenderState {
            context,
            surface,
            last_error,
        } = &mut *guard;
        let Some(context) = context.as_ref() else {
            return;
        };
        if surface.is_none() {
            match VideoSurface::new(gl) {
                Ok(created) => *surface = Some(created),
                Err(error) => {
                    *last_error = Some(error);
                    return;
                }
            }
        }
        let Some(surface) = surface.as_mut() else {
            return;
        };
        let recreated =
            match surface.ensure_size(gl, viewport.width_px as u32, viewport.height_px as u32) {
                Ok(recreated) => recreated,
                Err(error) => {
                    *last_error = Some(error);
                    return;
                }
            };

        let needs_frame = context.take_dirty() || recreated;
        if needs_frame {
            surface.clear(gl);
            match context.render(surface) {
                Ok(()) => *last_error = None,
                Err(error) => *last_error = Some(error),
            }
        }
        surface.paint(
            gl,
            (
                viewport.left_px,
                viewport.from_bottom_px,
                viewport.width_px,
                viewport.height_px,
            ),
        );
    });
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(callback),
    });
}
