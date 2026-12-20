//! Minimal EGL + OpenGL ES 3 renderer: one shader, one dynamic VBO, and a
//! CPU-side vertex batch. Every primitive (rects, rounded rects, circles,
//! thick line segments for the stroke font) becomes triangles in a single
//! draw call per frame. The batch buffer is allocated once and reused, so
//! the frame loop performs no heap allocation after warmup.
//!
//! Coordinates are the fixed 420 × 933.33 (9:20) design stage,
//! letterboxed into the surface, origin top-left, y down — the same space the layout
//! and the fx state machines work in.

use std::ffi::c_void;
use std::os::raw::c_int;

// ---------------------------------------------------------------- EGL FFI

type EGLDisplay = *mut c_void;
type EGLSurface = *mut c_void;
type EGLContext = *mut c_void;
type EGLConfig = *mut c_void;

const EGL_NONE: c_int = 0x3038;
const EGL_RED_SIZE: c_int = 0x3024;
const EGL_GREEN_SIZE: c_int = 0x3023;
const EGL_BLUE_SIZE: c_int = 0x3022;
const EGL_ALPHA_SIZE: c_int = 0x3021;
const EGL_SURFACE_TYPE: c_int = 0x3033;
const EGL_WINDOW_BIT: c_int = 0x0004;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;

#[cfg_attr(target_os = "android", link(name = "EGL"))]
extern "C" {
    fn eglGetDisplay(display_id: *mut c_void) -> EGLDisplay;
    fn eglInitialize(dpy: EGLDisplay, major: *mut c_int, minor: *mut c_int) -> u32;
    fn eglChooseConfig(
        dpy: EGLDisplay,
        attribs: *const c_int,
        configs: *mut EGLConfig,
        config_size: c_int,
        num_config: *mut c_int,
    ) -> u32;
    fn eglCreateContext(
        dpy: EGLDisplay,
        config: EGLConfig,
        share_ctx: EGLContext,
        attribs: *const c_int,
    ) -> EGLContext;
    fn eglCreateWindowSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        win: *mut c_void,
        attribs: *const c_int,
    ) -> EGLSurface;
    fn eglMakeCurrent(dpy: EGLDisplay, draw: EGLSurface, read: EGLSurface, ctx: EGLContext) -> u32;
    fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> u32;
    fn eglQuerySurface(dpy: EGLDisplay, surface: EGLSurface, attribute: c_int, value: *mut c_int) -> u32;
    fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> u32;
    fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> u32;
    fn eglTerminate(dpy: EGLDisplay) -> u32;
}

// ----------------------------------------------------------------- GL FFI

const GL_COLOR_BUFFER_BIT: u32 = 0x0000_4000;
const GL_BLEND: u32 = 0x0BE2;
const GL_SRC_ALPHA: u32 = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_TRIANGLES: u32 = 0x0004;
const GL_FLOAT: u32 = 0x1406;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_DYNAMIC_DRAW: u32 = 0x88E8;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_FALSE: c_int = 0;

#[cfg_attr(target_os = "android", link(name = "GLESv3"))]
extern "C" {
    fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(mask: u32);
    fn glEnable(cap: u32);
    fn glBlendFunc(sfactor: u32, dfactor: u32);
    fn glCreateShader(ty: u32) -> u32;
    fn glShaderSource(shader: u32, count: c_int, string: *const *const u8, length: *const c_int);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, pname: u32, params: *mut c_int);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, pname: u32, params: *mut c_int);
    fn glUseProgram(program: u32);
    fn glDeleteShader(shader: u32);
    fn glGetAttribLocation(program: u32, name: *const u8) -> c_int;
    fn glGetUniformLocation(program: u32, name: *const u8) -> c_int;
    fn glUniform2f(location: c_int, x: f32, y: f32);
    fn glGenBuffers(n: c_int, buffers: *mut u32);
    fn glBindBuffer(target: u32, buffer: u32);
    fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
    fn glVertexAttribPointer(
        index: u32,
        size: c_int,
        ty: u32,
        normalized: u8,
        stride: c_int,
        pointer: *const c_void,
    );
    fn glEnableVertexAttribArray(index: u32);
    fn glDrawArrays(mode: u32, first: c_int, count: c_int);
}

const VERT_SRC: &[u8] = b"#version 300 es
layout(location = 0) in vec2 aPos;
layout(location = 1) in vec4 aColor;
layout(location = 2) in vec3 aMisc;
uniform vec2 uSize;
out vec4 vColor;
out vec2 vUv;
out float vShape;
void main() {
    vec2 clip = vec2(aPos.x / uSize.x * 2.0 - 1.0, 1.0 - aPos.y / uSize.y * 2.0);
    gl_Position = vec4(clip, 0.0, 1.0);
    vColor = aColor;
    vUv = aMisc.xy;
    vShape = aMisc.z;
}
\0";

const FRAG_SRC: &[u8] = b"#version 300 es
precision mediump float;
in vec4 vColor;
in vec2 vUv;
in float vShape;
out vec4 fragColor;
void main() {
    float a = vColor.a;
    if (vShape > 0.5) {
        float d = length(vUv - 0.5) * 2.0;
        a *= smoothstep(1.0, 0.82, d);
        if (a < 0.004) discard;
    }
    fragColor = vec4(vColor.rgb, a);
}
\0";

// ------------------------------------------------------------------ Batch

#[derive(Clone, Copy, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb(r: f32, g: f32, b: f32) -> Color {
        Color { r, g, b, a: 1.0 }
    }
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }
    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
}

/// Floats per vertex: pos(2) + color(4) + misc(uv 2 + shape 1).
const STRIDE: usize = 9;

/// A reusable triangle batch in design-unit coordinates.
pub const DESIGN_W: f32 = 420.0;
pub const DESIGN_H: f32 = 933.3333;

pub struct Batch {
    verts: Vec<f32>,
    shake_x: f32,
    shake_y: f32,
    shake_rot: f32,
}

impl Batch {
    pub fn new() -> Batch {
        Batch { verts: Vec::with_capacity(STRIDE * 3 * 4096), shake_x: 0.0, shake_y: 0.0, shake_rot: 0.0 }
    }

    pub fn clear(&mut self) {
        self.verts.clear();
        self.shake_x = 0.0;
        self.shake_y = 0.0;
        self.shake_rot = 0.0;
    }

    /// Whole-screen shake transform (trauma² in the app layer). Rotation is
    /// around the design centre; hit areas never see this transform.
    pub fn set_shake(&mut self, x: f32, y: f32, rot_rad: f32) {
        self.shake_x = x;
        self.shake_y = y;
        self.shake_rot = rot_rad;
    }

    pub fn reset_shake(&mut self) {
        self.set_shake(0.0, 0.0, 0.0);
    }

    fn push(&mut self, x: f32, y: f32, c: Color, u: f32, v: f32, shape: f32) {
        let (x, y) = if self.shake_rot != 0.0 {
            let cx = DESIGN_W / 2.0;
            let cy = DESIGN_H / 2.0;
            let dx = x - cx;
            let dy = y - cy;
            let (sin, cos) = self.shake_rot.sin_cos();
            (
                cx + dx * cos - dy * sin + self.shake_x,
                cy + dx * sin + dy * cos + self.shake_y,
            )
        } else {
            (x + self.shake_x, y + self.shake_y)
        };
        self.verts.extend_from_slice(&[x, y, c.r, c.g, c.b, c.a, u, v, shape]);
    }

    /// Filled polygon as a triangle fan around `centre` (impact burst).
    pub fn polygon(&mut self, centre: (f32, f32), pts: &[(f32, f32)], c: Color) {
        if pts.len() < 3 {
            return;
        }
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            self.push(centre.0, centre.1, c, 0.5, 0.5, 0.0);
            self.push(a.0, a.1, c, 0.0, 0.0, 0.0);
            self.push(b.0, b.1, c, 1.0, 0.0, 0.0);
        }
    }

    /// Filled convex quad (scatter-cube face).
    pub fn quad_pts(&mut self, pts: [(f32, f32); 4], c: Color) {
        self.push(pts[0].0, pts[0].1, c, 0.0, 0.0, 0.0);
        self.push(pts[1].0, pts[1].1, c, 1.0, 0.0, 0.0);
        self.push(pts[2].0, pts[2].1, c, 1.0, 1.0, 0.0);
        self.push(pts[0].0, pts[0].1, c, 0.0, 0.0, 0.0);
        self.push(pts[2].0, pts[2].1, c, 1.0, 1.0, 0.0);
        self.push(pts[3].0, pts[3].1, c, 0.0, 1.0, 0.0);
    }

    fn quad(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color, shape: f32) {
        // Two triangles; uv spans the quad so the circle shader can mask.
        self.push(x, y, c, 0.0, 0.0, shape);
        self.push(x + w, y, c, 1.0, 0.0, shape);
        self.push(x, y + h, c, 0.0, 1.0, shape);
        self.push(x + w, y, c, 1.0, 0.0, shape);
        self.push(x + w, y + h, c, 1.0, 1.0, shape);
        self.push(x, y + h, c, 0.0, 1.0, shape);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        if w > 0.0 && h > 0.0 {
            self.quad(x, y, w, h, c, 0.0);
        }
    }

    /// Rounded rect composed from rects + corner circles (no extra shader
    /// state needed).
    pub fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        if r <= 0.0 {
            self.rect(x, y, w, h, c);
            return;
        }
        self.rect(x + r, y, w - 2.0 * r, h, c);
        self.rect(x, y + r, r, h - 2.0 * r, c);
        self.rect(x + w - r, y + r, r, h - 2.0 * r, c);
        self.circle(x + r, y + r, r, c);
        self.circle(x + w - r, y + r, r, c);
        self.circle(x + r, y + h - r, r, c);
        self.circle(x + w - r, y + h - r, r, c);
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        if r > 0.0 {
            self.quad(cx - r, cy - r, 2.0 * r, 2.0 * r, c, 1.0);
        }
    }

    /// A thick line segment (quad oriented along the segment).
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            self.circle(x0, y0, width / 2.0, c);
            return;
        }
        let nx = -dy / len * (width / 2.0);
        let ny = dx / len * (width / 2.0);
        self.push(x0 - nx, y0 - ny, c, 0.0, 0.0, 0.0);
        self.push(x1 - nx, y1 - ny, c, 1.0, 0.0, 0.0);
        self.push(x0 + nx, y0 + ny, c, 0.0, 1.0, 0.0);
        self.push(x1 - nx, y1 - ny, c, 1.0, 0.0, 0.0);
        self.push(x1 + nx, y1 + ny, c, 1.0, 1.0, 0.0);
        self.push(x0 + nx, y0 + ny, c, 0.0, 1.0, 0.0);
    }

    fn vertex_count(&self) -> usize {
        self.verts.len() / STRIDE
    }

    fn as_ptr(&self) -> *const c_void {
        self.verts.as_ptr() as *const c_void
    }

    fn byte_len(&self) -> isize {
        (self.verts.len() * std::mem::size_of::<f32>()) as isize
    }
}

// --------------------------------------------------------------- Renderer

pub struct Renderer {
    display: EGLDisplay,
    context: EGLContext,
    surface: EGLSurface,
    program: u32,
    vbo: u32,
    u_size_loc: c_int,
    pub width_px: i32,
    pub height_px: i32,
    /// Design units are the mockup's fixed 420 × 933.33 (9:20) stage.
    pub units_w: f32,
    pub units_h: f32,
    /// Pixels per design unit inside the letterboxed stage.
    pub scale: f32,
    offset_x: f32,
    offset_y: f32,
}

impl Renderer {
    /// Create an EGL context and window surface on `window`
    /// (an `ANativeWindow*`). Returns None if any step fails.
    pub fn new(window: *mut c_void) -> Option<Renderer> {
        unsafe {
            let display = eglGetDisplay(std::ptr::null_mut());
            if display.is_null() || eglInitialize(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return None;
            }
            // No depth/stencil: the whole UI is flat 2D.
            let config_attribs: [c_int; 13] = [
                EGL_RED_SIZE, 8,
                EGL_GREEN_SIZE, 8,
                EGL_BLUE_SIZE, 8,
                EGL_ALPHA_SIZE, 8,
                EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
                EGL_NONE,
            ];
            let mut config: EGLConfig = std::ptr::null_mut();
            let mut num_config: c_int = 0;
            if eglChooseConfig(
                display,
                config_attribs.as_ptr(),
                &mut config,
                1,
                &mut num_config,
            ) == 0
                || num_config == 0
            {
                eglTerminate(display);
                return None;
            }
            let ctx_attribs: [c_int; 3] = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let context = eglCreateContext(display, config, std::ptr::null_mut(), ctx_attribs.as_ptr());
            if context.is_null() {
                eglTerminate(display);
                return None;
            }
            let surface = eglCreateWindowSurface(display, config, window, std::ptr::null());
            if surface.is_null() {
                eglDestroyContext(display, context);
                eglTerminate(display);
                return None;
            }
            if eglMakeCurrent(display, surface, surface, context) == 0 {
                eglDestroySurface(display, surface);
                eglDestroyContext(display, context);
                eglTerminate(display);
                return None;
            }
            let program = match build_program() {
                Some(p) => p,
                None => {
                    eglDestroySurface(display, surface);
                    eglDestroyContext(display, context);
                    eglTerminate(display);
                    return None;
                }
            };
            let mut vbo: u32 = 0;
            glGenBuffers(1, &mut vbo);
            glUseProgram(program);
            glEnable(GL_BLEND);
            glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            let u_size_loc = glGetUniformLocation(program, b"uSize\0".as_ptr());
            let mut r = Renderer {
                display,
                context,
                surface,
                program,
                vbo,
                u_size_loc,
                width_px: 0,
                height_px: 0,
                units_w: DESIGN_W,
                units_h: DESIGN_H,
                scale: 1.0,
                offset_x: 0.0,
                offset_y: 0.0,
            };
            r.sync_size();
            Some(r)
        }
    }

    /// Pick up a changed surface size. Returns true when the size changed
    /// (the caller then recomputes its cached layout).
    pub fn sync_size(&mut self) -> bool {
        unsafe {
            let mut w: c_int = 0;
            let mut h: c_int = 0;
            eglQuerySurface(self.display, self.surface, EGL_WIDTH, &mut w);
            eglQuerySurface(self.display, self.surface, EGL_HEIGHT, &mut h);
            if w > 0 && h > 0 && (w != self.width_px || h != self.height_px) {
                self.width_px = w;
                self.height_px = h;
                self.scale = (w as f32 / DESIGN_W).min(h as f32 / DESIGN_H);
                self.units_w = DESIGN_W;
                self.units_h = DESIGN_H;
                self.offset_x = (w as f32 - DESIGN_W * self.scale) / 2.0;
                self.offset_y = (h as f32 - DESIGN_H * self.scale) / 2.0;
                return true;
            }
            false
        }
    }

    /// Convert a surface pixel position to design units.
    pub fn to_units(&self, px: f32, py: f32) -> (f32, f32) {
        (
            (px - self.offset_x) / self.scale,
            (py - self.offset_y) / self.scale,
        )
    }

    /// Draw one frame: clear, upload the batch, draw, present.
    /// Returns false when the surface is gone and the renderer should be
    /// dropped.
    pub fn frame(&mut self, batch: &Batch, clear: Color) -> bool {
        unsafe {
            // Clear the full surface first so letterbox bars are black, then
            // draw the 9:20 stage centred inside it.
            glViewport(0, 0, self.width_px.max(1), self.height_px.max(1));
            glClearColor(0.0, 0.0, 0.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glViewport(
                self.offset_x.round() as c_int,
                // GL viewport origin is bottom-left; offset_y is top-based.
                (self.height_px as f32 - self.offset_y - DESIGN_H * self.scale).round() as c_int,
                (DESIGN_W * self.scale).round().max(1.0) as c_int,
                (DESIGN_H * self.scale).round().max(1.0) as c_int,
            );
            glClearColor(clear.r, clear.g, clear.b, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            let count = batch.vertex_count();
            if count > 0 {
                glUseProgram(self.program);
                glUniform2f(self.u_size_loc, self.units_w, self.units_h);
                glBindBuffer(GL_ARRAY_BUFFER, self.vbo);
                glBufferData(GL_ARRAY_BUFFER, batch.byte_len(), batch.as_ptr(), GL_DYNAMIC_DRAW);
                let stride = (STRIDE * std::mem::size_of::<f32>()) as c_int;
                glVertexAttribPointer(0, 2, GL_FLOAT, 0, stride, std::ptr::null());
                glEnableVertexAttribArray(0);
                glVertexAttribPointer(
                    1,
                    4,
                    GL_FLOAT,
                    0,
                    stride,
                    (2 * std::mem::size_of::<f32>()) as *const c_void,
                );
                glEnableVertexAttribArray(1);
                glVertexAttribPointer(
                    2,
                    3,
                    GL_FLOAT,
                    0,
                    stride,
                    (6 * std::mem::size_of::<f32>()) as *const c_void,
                );
                glEnableVertexAttribArray(2);
                glDrawArrays(GL_TRIANGLES, 0, count as c_int);
            }
            eglSwapBuffers(self.display, self.surface) != 0
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            eglMakeCurrent(
                self.display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            eglDestroySurface(self.display, self.surface);
            eglDestroyContext(self.display, self.context);
            eglTerminate(self.display);
        }
    }
}

fn compile_shader(ty: u32, src: &[u8]) -> Option<u32> {
    unsafe {
        let sh = glCreateShader(ty);
        if sh == 0 {
            return None;
        }
        let len = (src.len() - 1) as c_int; // sources are NUL-terminated
        glShaderSource(sh, 1, &src.as_ptr(), &len);
        glCompileShader(sh);
        let mut ok: c_int = GL_FALSE;
        glGetShaderiv(sh, GL_COMPILE_STATUS, &mut ok);
        if ok == GL_FALSE {
            glDeleteShader(sh);
            return None;
        }
        Some(sh)
    }
}

fn build_program() -> Option<u32> {
    unsafe {
        let vs = compile_shader(GL_VERTEX_SHADER, VERT_SRC)?;
        let fs = compile_shader(GL_FRAGMENT_SHADER, FRAG_SRC)?;
        let prog = glCreateProgram();
        if prog == 0 {
            return None;
        }
        glAttachShader(prog, vs);
        glAttachShader(prog, fs);
        glLinkProgram(prog);
        let mut ok: c_int = GL_FALSE;
        glGetProgramiv(prog, GL_LINK_STATUS, &mut ok);
        glDeleteShader(vs);
        glDeleteShader(fs);
        if ok == GL_FALSE {
            return None;
        }
        // Attribute locations are fixed by the shader's layout qualifiers.
        let _ = glGetAttribLocation(prog, b"aPos\0".as_ptr());
        Some(prog)
    }
}
