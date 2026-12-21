//! The OpenGL 3.3 backend. It draws into framebuffer objects of an off-screen context: EGL (`libEGL.so.1`, opened
//! at run time) on Linux and the BSDs, WGL with a never-shown window on Windows. Every GL function is looked up at
//! run time, so building needs no GL headers or libraries.

use super::{COVER_FLOATS, EDGE_FLOATS, Prepared, RAMP_WIDTH, Renderer, prepare};
use crate::canvas::{Fill, Scene};
use crate::pixmap::Pixmap;
use std::ffi::{CStr, c_char, c_void};

type Ptr = *mut c_void;

macro_rules! gl_api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Api { $($name: unsafe extern "system" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            fn load(context: &Context) -> Result<Api, String> {
                Ok(Api { $($name: unsafe {
                    let symbol = context.proc(concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                    if symbol.is_null() { return Err(format!("OpenGL: {} is missing", stringify!($name))); }
                    std::mem::transmute::<Ptr, unsafe extern "system" fn($($arg),*) $(-> $ret)?>(symbol)
                },)* })
            }
        }
    };
}

gl_api! {
    glGetString: fn(u32) -> *const c_char;
    glGetError: fn() -> u32;
    glViewport: fn(i32, i32, i32, i32);
    glClearColor: fn(f32, f32, f32, f32);
    glClear: fn(u32);
    glEnable: fn(u32);
    glDisable: fn(u32);
    glBlendFunc: fn(u32, u32);
    glDrawArrays: fn(u32, i32, i32);
    glReadPixels: fn(i32, i32, i32, i32, u32, u32, Ptr);
    glGenTextures: fn(i32, *mut u32);
    glDeleteTextures: fn(i32, *const u32);
    glBindTexture: fn(u32, u32);
    glActiveTexture: fn(u32);
    glTexImage2D: fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    glTexParameteri: fn(u32, u32, i32);
    glGenFramebuffers: fn(i32, *mut u32);
    glDeleteFramebuffers: fn(i32, *const u32);
    glBindFramebuffer: fn(u32, u32);
    glFramebufferTexture2D: fn(u32, u32, u32, u32, i32);
    glCheckFramebufferStatus: fn(u32) -> u32;
    glGenBuffers: fn(i32, *mut u32);
    glDeleteBuffers: fn(i32, *const u32);
    glBindBuffer: fn(u32, u32);
    glBufferData: fn(u32, isize, *const c_void, u32);
    glGenVertexArrays: fn(i32, *mut u32);
    glDeleteVertexArrays: fn(i32, *const u32);
    glBindVertexArray: fn(u32);
    glVertexAttribPointer: fn(u32, i32, u32, u8, i32, usize);
    glEnableVertexAttribArray: fn(u32);
    glDisableVertexAttribArray: fn(u32);
    glCreateShader: fn(u32) -> u32;
    glShaderSource: fn(u32, i32, *const *const c_char, *const i32);
    glCompileShader: fn(u32);
    glGetShaderiv: fn(u32, u32, *mut i32);
    glGetShaderInfoLog: fn(u32, i32, *mut i32, *mut c_char);
    glDeleteShader: fn(u32);
    glCreateProgram: fn() -> u32;
    glAttachShader: fn(u32, u32);
    glLinkProgram: fn(u32);
    glGetProgramiv: fn(u32, u32, *mut i32);
    glGetProgramInfoLog: fn(u32, i32, *mut i32, *mut c_char);
    glDeleteProgram: fn(u32);
    glUseProgram: fn(u32);
    glGetUniformLocation: fn(u32, *const c_char) -> i32;
    glUniform4f: fn(i32, f32, f32, f32, f32);
    glUniform1i: fn(i32, i32);
}

const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE0: u32 = 0x84C0;
const FRAMEBUFFER: u32 = 0x8D40;
const COLOR_ATTACHMENT0: u32 = 0x8CE0;
const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const ARRAY_BUFFER: u32 = 0x8892;
const STREAM_DRAW: u32 = 0x88E0;
const FLOAT: u32 = 0x1406;
const UNSIGNED_BYTE: u32 = 0x1401;
const RGBA: u32 = 0x1908;
const RED: u32 = 0x1903;
const RGBA8: i32 = 0x8058;
const R16F: i32 = 0x822D;
const HALF_FLOAT: u32 = 0x140B;
const LINEAR: i32 = 0x2601;
const NEAREST: i32 = 0x2600;
const CLAMP_TO_EDGE: i32 = 0x812F;
const MIN_FILTER: u32 = 0x2801;
const MAG_FILTER: u32 = 0x2800;
const WRAP_S: u32 = 0x2802;
const WRAP_T: u32 = 0x2803;
const BLEND: u32 = 0x0BE2;
const ONE: u32 = 1;
const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const COLOR_BUFFER_BIT: u32 = 0x4000;
const TRIANGLES: u32 = 4;
const VERTEX_SHADER: u32 = 0x8B31;
const FRAGMENT_SHADER: u32 = 0x8B30;
const COMPILE_STATUS: u32 = 0x8B81;
const LINK_STATUS: u32 = 0x8B82;
const VERSION: u32 = 0x1F02;
const RENDERER: u32 = 0x1F01;

/// The Direct3D shaders in GLSL. Frame rows are not flipped: scene row y is framebuffer row y, so `gl_FragCoord`
/// is the pixel center just as `SV_Position` is, and the read-back rows come out in scene order.
const COMMON: &str = "#version 330 core
uniform vec4 view;
vec4 ndc(vec2 p) { return vec4(p.x / view.x * 2.0 - 1.0, p.y / view.y * 2.0 - 1.0, 0.0, 1.0); }
";

const VS_EDGE: &str = "
layout(location = 0) in vec2 pos;
layout(location = 1) in vec4 edge_in;
flat out vec4 e;
void main() { gl_Position = ndc(pos); e = edge_in; }
";

const FS_EDGE: &str = "
flat in vec4 e;
layout(location = 0) out vec4 o;
void main() {
    vec2 p = floor(gl_FragCoord.xy);
    float ya = max(min(e.y, e.w), p.y), yb = min(max(e.y, e.w), p.y + 1.0);
    if (yb <= ya) { o = vec4(0.0); return; }
    float slope = (e.z - e.x) / (e.w - e.y);
    float xa = e.x + (ya - e.y) * slope, xb = e.x + (yb - e.y) * slope;
    float c = p.x + 1.0;
    float sa = clamp(xa - (c - 1.0), 0.0, 1.0), sb = clamp(xb - (c - 1.0), 0.0, 1.0);
    float ga = min(xa, c - 1.0) + sa - sa * sa * 0.5, gb = min(xb, c - 1.0) + sb - sb * sb * 0.5;
    float avg = abs(xb - xa) < 1e-4 ? clamp(c - (xa + xb) * 0.5, 0.0, 1.0) : (gb - ga) / (xb - xa);
    o = vec4((e.w > e.y ? 1.0 : -1.0) * (yb - ya) * avg, 0.0, 0.0, 0.0);
}
";

const VS_COVER: &str = "
layout(location = 0) in vec2 pos;
layout(location = 1) in vec4 color_in;
layout(location = 2) in vec4 inva_in;
layout(location = 3) in vec4 invb_in;
layout(location = 4) in vec4 geo_in;
flat out vec4 color; flat out vec4 inva; flat out vec4 invb; flat out vec4 geo;
void main() { gl_Position = ndc(pos); color = color_in; inva = inva_in; invb = invb_in; geo = geo_in; }
";

const FS_COVER: &str = "
uniform sampler2D accum;
uniform sampler2D ramp;
uniform sampler2D image;
flat in vec4 color; flat in vec4 inva; flat in vec4 invb; flat in vec4 geo;
layout(location = 0) out vec4 o;
void main() {
    ivec2 px = ivec2(gl_FragCoord.xy);
    float cov = floor(min(abs(texelFetch(accum, px, 0).r), 1.0) * 255.0 + 0.5) / 255.0;
    vec2 d = vec2(px) + 0.5;
    vec2 p = vec2(inva.x * d.x + inva.z * d.y + invb.x, inva.y * d.x + inva.w * d.y + invb.y);
    float kind = invb.z, row = (invb.w + 0.5) / view.z;
    vec4 c = color;
    if (kind == 1.0) {
        vec2 g = geo.zw - geo.xy;
        float t = dot(p - geo.xy, g) / max(dot(g, g), 1e-6);
        c = textureLod(ramp, vec2((clamp(t, 0.0, 1.0) * 255.0 + 0.5) / 256.0, row), 0.0);
    } else if (kind == 2.0) {
        float t = length(p - geo.xy) / max(geo.z, 1e-6);
        c = textureLod(ramp, vec2((clamp(t, 0.0, 1.0) * 255.0 + 0.5) / 256.0, row), 0.0);
    } else if (kind == 3.0) {
        c = textureLod(image, p / geo.zw, 0.0);
    }
    o = c * cov;
}
";

const FS_CLEAR: &str = "
layout(location = 0) out vec4 o;
void main() { o = vec4(0.0); }
";

/// A frame-sized pair of targets: the color frame and the coverage accumulation.
struct Targets {
    width: u32,
    height: u32,
    color: u32,
    color_fbo: u32,
    accum: u32,
    accum_fbo: u32,
}

pub struct Gl {
    api: Api,
    edge: u32,
    cover: u32,
    clear: u32,
    vao: u32,
    targets: Option<Targets>,
    renderer: String,
    /// Last: dropped after the GL objects above are deleted with it current.
    context: Context,
}

impl Gl {
    pub fn new() -> Result<Gl, String> {
        let context = Context::new()?;
        let api = Api::load(&context)?;
        let text = |name| unsafe {
            let p = (api.glGetString)(name);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        let (version, renderer) = (text(VERSION), text(RENDERER));
        let major_minor = version
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .take(2)
            .map(|s| s.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>();
        if major_minor.len() < 2 || (major_minor[0], major_minor[1]) < (3, 3) {
            return Err(format!("OpenGL 3.3 is needed; this context is {version:?}"));
        }
        let mut gl = Gl { api, edge: 0, cover: 0, clear: 0, vao: 0, targets: None, renderer, context };
        gl.edge = gl.program(VS_EDGE, FS_EDGE)?;
        gl.cover = gl.program(VS_COVER, FS_COVER)?;
        gl.clear = gl.program(VS_COVER, FS_CLEAR)?;
        unsafe {
            (gl.api.glGenVertexArrays)(1, &mut gl.vao);
            (gl.api.glUseProgram)(gl.cover);
            for (name, unit) in [(c"accum", 0), (c"ramp", 1), (c"image", 2)] {
                (gl.api.glUniform1i)((gl.api.glGetUniformLocation)(gl.cover, name.as_ptr()), unit);
            }
        }
        Ok(gl)
    }

    fn shader(&self, kind: u32, body: &str) -> Result<u32, String> {
        let a = &self.api;
        unsafe {
            let s = (a.glCreateShader)(kind);
            let parts = [COMMON.as_ptr() as *const c_char, body.as_ptr() as *const c_char];
            let lens = [COMMON.len() as i32, body.len() as i32];
            (a.glShaderSource)(s, 2, parts.as_ptr(), lens.as_ptr());
            (a.glCompileShader)(s);
            let mut ok = 0;
            (a.glGetShaderiv)(s, COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 4096];
                let mut n = 0;
                (a.glGetShaderInfoLog)(s, log.len() as i32, &mut n, log.as_mut_ptr() as *mut c_char);
                (a.glDeleteShader)(s);
                return Err(format!(
                    "OpenGL: shader did not compile: {}",
                    String::from_utf8_lossy(&log[..n.max(0) as usize])
                ));
            }
            Ok(s)
        }
    }

    fn program(&self, vs: &str, fs: &str) -> Result<u32, String> {
        let a = &self.api;
        let v = self.shader(VERTEX_SHADER, vs)?;
        let f = self.shader(FRAGMENT_SHADER, fs).inspect_err(|_| unsafe { (a.glDeleteShader)(v) })?;
        unsafe {
            let p = (a.glCreateProgram)();
            (a.glAttachShader)(p, v);
            (a.glAttachShader)(p, f);
            (a.glLinkProgram)(p);
            (a.glDeleteShader)(v);
            (a.glDeleteShader)(f);
            let mut ok = 0;
            (a.glGetProgramiv)(p, LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 4096];
                let mut n = 0;
                (a.glGetProgramInfoLog)(p, log.len() as i32, &mut n, log.as_mut_ptr() as *mut c_char);
                (a.glDeleteProgram)(p);
                return Err(format!(
                    "OpenGL: program did not link: {}",
                    String::from_utf8_lossy(&log[..n.max(0) as usize])
                ));
            }
            Ok(p)
        }
    }

    #[allow(clippy::too_many_arguments)]
    /// A 2D texture, with `data` rows of `width` texels uploaded when given.
    fn texture(
        &self,
        width: u32,
        height: u32,
        internal: i32,
        format: u32,
        kind: u32,
        filter: i32,
        data: Option<&[u8]>,
    ) -> u32 {
        let a = &self.api;
        let mut t = 0;
        unsafe {
            (a.glGenTextures)(1, &mut t);
            (a.glBindTexture)(TEXTURE_2D, t);
            (a.glTexImage2D)(
                TEXTURE_2D,
                0,
                internal,
                width as i32,
                height as i32,
                0,
                format,
                kind,
                data.map_or(std::ptr::null(), |d| d.as_ptr() as *const c_void),
            );
            for (p, v) in [(MIN_FILTER, filter), (MAG_FILTER, filter), (WRAP_S, CLAMP_TO_EDGE), (WRAP_T, CLAMP_TO_EDGE)]
            {
                (a.glTexParameteri)(TEXTURE_2D, p, v);
            }
        }
        t
    }

    fn framebuffer(&self, texture: u32) -> Result<u32, String> {
        let a = &self.api;
        let mut f = 0;
        unsafe {
            (a.glGenFramebuffers)(1, &mut f);
            (a.glBindFramebuffer)(FRAMEBUFFER, f);
            (a.glFramebufferTexture2D)(FRAMEBUFFER, COLOR_ATTACHMENT0, TEXTURE_2D, texture, 0);
            if (a.glCheckFramebufferStatus)(FRAMEBUFFER) != FRAMEBUFFER_COMPLETE {
                (a.glDeleteFramebuffers)(1, &f);
                return Err("OpenGL: a render target is not complete".into());
            }
        }
        Ok(f)
    }

    fn targets(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.targets.as_ref().is_some_and(|t| (t.width, t.height) == (width, height)) {
            return Ok(());
        }
        self.drop_targets();
        let color = self.texture(width, height, RGBA8, RGBA, UNSIGNED_BYTE, NEAREST, None);
        let accum = self.texture(width, height, R16F, RED, HALF_FLOAT, NEAREST, None);
        let color_fbo = self.framebuffer(color);
        let accum_fbo = self.framebuffer(accum);
        let (color_fbo, accum_fbo) = match (color_fbo, accum_fbo) {
            (Ok(c), Ok(a)) => (c, a),
            (c, a) => {
                unsafe {
                    for f in [c.as_ref().ok(), a.as_ref().ok()].into_iter().flatten() {
                        (self.api.glDeleteFramebuffers)(1, f);
                    }
                    (self.api.glDeleteTextures)(2, [color, accum].as_ptr());
                }
                return Err(c.and(a).err().unwrap_or_default());
            }
        };
        unsafe {
            (self.api.glBindFramebuffer)(FRAMEBUFFER, accum_fbo);
            (self.api.glClearColor)(0.0, 0.0, 0.0, 0.0);
            (self.api.glClear)(COLOR_BUFFER_BIT);
        }
        self.targets = Some(Targets { width, height, color, color_fbo, accum, accum_fbo });
        Ok(())
    }

    fn drop_targets(&mut self) {
        if let Some(t) = self.targets.take() {
            unsafe {
                (self.api.glDeleteFramebuffers)(2, [t.color_fbo, t.accum_fbo].as_ptr());
                (self.api.glDeleteTextures)(2, [t.color, t.accum].as_ptr());
            }
        }
    }

    /// Points attributes 0.. at consecutive vec2 then vec4 runs of a vertex of `floats` floats.
    unsafe fn attributes(&self, floats: usize) {
        let a = &self.api;
        let stride = (floats * 4) as i32;
        let count = 1 + (floats - 2) / 4;
        unsafe {
            for i in 0..5u32 {
                if (i as usize) < count {
                    let (size, offset) = if i == 0 { (2, 0) } else { (4, 8 + (i as usize - 1) * 16) };
                    (a.glVertexAttribPointer)(i, size, FLOAT, 0, stride, offset);
                    (a.glEnableVertexAttribArray)(i);
                } else {
                    (a.glDisableVertexAttribArray)(i);
                }
            }
        }
    }

    fn draw(&mut self, scene: &Scene, prep: &Prepared) -> Result<Pixmap, String> {
        let (w, h) = (scene.width.max(1), scene.height.max(1));
        self.context.current();
        self.targets(w, h)?;
        let t = self.targets.as_ref().expect("made above");
        let a = &self.api;
        let mut buffers = [0u32; 2];
        let mut images: Vec<u32> = Vec::new();
        let ramp =
            self.texture(RAMP_WIDTH as u32, prep.ramp_rows, RGBA8, RGBA, UNSIGNED_BYTE, LINEAR, Some(&prep.ramps));
        unsafe {
            (a.glGenBuffers)(2, buffers.as_mut_ptr());
            for (b, data) in buffers.iter().zip([&prep.edges, &prep.covers]) {
                (a.glBindBuffer)(ARRAY_BUFFER, *b);
                (a.glBufferData)(ARRAY_BUFFER, (data.len() * 4) as isize, data.as_ptr() as *const c_void, STREAM_DRAW);
            }
            (a.glBindVertexArray)(self.vao);
            (a.glViewport)(0, 0, w as i32, h as i32);
            (a.glBindFramebuffer)(FRAMEBUFFER, t.color_fbo);
            let c = prep.clear;
            (a.glClearColor)(c[0], c[1], c[2], c[3]);
            (a.glClear)(COLOR_BUFFER_BIT);
            for p in [self.edge, self.cover, self.clear] {
                (a.glUseProgram)(p);
                (a.glUniform4f)(
                    (a.glGetUniformLocation)(p, c"view".as_ptr()),
                    w as f32,
                    h as f32,
                    prep.ramp_rows as f32,
                    0.0,
                );
            }
            (a.glEnable)(BLEND);
            for b in &prep.batches {
                let image = match b.image.and_then(|i| match &scene.items[i].fill {
                    Fill::Image(p, _) => Some(p),
                    _ => None,
                }) {
                    Some(p) => {
                        let tex = self.texture(p.width, p.height, RGBA8, RGBA, UNSIGNED_BYTE, LINEAR, Some(&p.data));
                        images.push(tex);
                        tex
                    }
                    None => ramp,
                };
                // 1. Accumulate the edges' coverage.
                (a.glBindFramebuffer)(FRAMEBUFFER, t.accum_fbo);
                (a.glBlendFunc)(ONE, ONE);
                (a.glUseProgram)(self.edge);
                (a.glBindBuffer)(ARRAY_BUFFER, buffers[0]);
                self.attributes(EDGE_FLOATS);
                (a.glDrawArrays)(TRIANGLES, b.edges.start as i32, (b.edges.end - b.edges.start) as i32);
                // 2. Cover: paint through the coverage onto the frame.
                (a.glBindFramebuffer)(FRAMEBUFFER, t.color_fbo);
                for (unit, tex) in [t.accum, ramp, image].into_iter().enumerate() {
                    (a.glActiveTexture)(TEXTURE0 + unit as u32);
                    (a.glBindTexture)(TEXTURE_2D, tex);
                }
                (a.glBlendFunc)(ONE, ONE_MINUS_SRC_ALPHA);
                (a.glUseProgram)(self.cover);
                (a.glBindBuffer)(ARRAY_BUFFER, buffers[1]);
                self.attributes(COVER_FLOATS);
                (a.glDrawArrays)(TRIANGLES, b.covers.start as i32, (b.covers.end - b.covers.start) as i32);
                // 3. Zero the accumulation under the covered boxes for the next batch.
                (a.glActiveTexture)(TEXTURE0);
                (a.glBindTexture)(TEXTURE_2D, 0);
                (a.glBindFramebuffer)(FRAMEBUFFER, t.accum_fbo);
                (a.glDisable)(BLEND);
                (a.glUseProgram)(self.clear);
                (a.glDrawArrays)(TRIANGLES, b.covers.start as i32, (b.covers.end - b.covers.start) as i32);
                (a.glEnable)(BLEND);
            }
            (a.glDisable)(BLEND);
            // Read the frame back; rows come out in scene order (see the shaders).
            let mut out = Pixmap::new(w, h);
            (a.glBindFramebuffer)(FRAMEBUFFER, t.color_fbo);
            (a.glReadPixels)(0, 0, w as i32, h as i32, RGBA, UNSIGNED_BYTE, out.data.as_mut_ptr() as Ptr);
            (a.glBindFramebuffer)(FRAMEBUFFER, 0);
            (a.glDeleteBuffers)(2, buffers.as_ptr());
            images.push(ramp);
            (a.glDeleteTextures)(images.len() as i32, images.as_ptr());
            let error = (a.glGetError)();
            if error != 0 {
                return Err(format!("OpenGL: error 0x{error:04x} while drawing"));
            }
            Ok(out)
        }
    }
}

impl Renderer for Gl {
    fn render(&mut self, scene: &Scene) -> Result<Pixmap, String> {
        let prep = prepare(scene);
        self.draw(scene, &prep)
    }

    fn name(&self) -> String {
        format!("OpenGL ({})", self.renderer)
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        self.context.current();
        self.drop_targets();
        unsafe {
            for p in [self.edge, self.cover, self.clear] {
                (self.api.glDeleteProgram)(p);
            }
            (self.api.glDeleteVertexArrays)(1, &self.vao);
        }
    }
}

#[cfg(not(windows))]
use egl::Context;
#[cfg(windows)]
use wgl::Context;

/// A WGL context on a window that is never shown; its framebuffer objects are what gets drawn.
#[cfg(windows)]
mod wgl {
    use super::Ptr;
    use std::ffi::c_char;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Ptr;
        fn LoadLibraryW(name: *const u16) -> Ptr;
        fn GetProcAddress(module: Ptr, name: *const c_char) -> Ptr;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Ptr,
            menu: Ptr,
            instance: Ptr,
            param: Ptr,
        ) -> Ptr;
        fn DestroyWindow(window: Ptr) -> i32;
        fn GetDC(window: Ptr) -> Ptr;
        fn ReleaseDC(window: Ptr, dc: Ptr) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn ChoosePixelFormat(dc: Ptr, pfd: *const [u8; 40]) -> i32;
        fn SetPixelFormat(dc: Ptr, format: i32, pfd: *const [u8; 40]) -> i32;
    }

    #[link(name = "opengl32")]
    unsafe extern "system" {
        fn wglCreateContext(dc: Ptr) -> Ptr;
        fn wglDeleteContext(rc: Ptr) -> i32;
        fn wglMakeCurrent(dc: Ptr, rc: Ptr) -> i32;
        fn wglGetProcAddress(name: *const c_char) -> Ptr;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub struct Context {
        window: Ptr,
        dc: Ptr,
        rc: Ptr,
        opengl32: Ptr,
    }

    impl Context {
        pub fn new() -> Result<Context, String> {
            unsafe {
                // A plain popup of the system STATIC class: no class to register, and without WS_VISIBLE it never
                // appears on screen.
                let window = CreateWindowExW(
                    0,
                    wide("STATIC").as_ptr(),
                    wide("Nrl GL").as_ptr(),
                    0x8000_0000,
                    0,
                    0,
                    1,
                    1,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null_mut(),
                );
                if window.is_null() {
                    return Err("OpenGL: the hidden window could not be created".into());
                }
                let dc = GetDC(window);
                let mut c = Context {
                    window,
                    dc,
                    rc: std::ptr::null_mut(),
                    opengl32: LoadLibraryW(wide("opengl32.dll").as_ptr()),
                };
                // PIXELFORMATDESCRIPTOR: size, version 1, draw to window | support OpenGL | double buffer, RGBA, 32 bits.
                let mut pfd = [0u8; 40];
                pfd[0] = 40;
                pfd[2] = 1;
                pfd[4..8].copy_from_slice(&(0x4u32 | 0x20 | 0x1).to_le_bytes());
                pfd[9] = 32;
                let format = ChoosePixelFormat(dc, &pfd);
                if format == 0 || SetPixelFormat(dc, format, &pfd) == 0 {
                    return Err("OpenGL: no pixel format".into());
                }
                let legacy = wglCreateContext(dc);
                if legacy.is_null() || wglMakeCurrent(dc, legacy) == 0 {
                    if !legacy.is_null() {
                        wglDeleteContext(legacy);
                    }
                    return Err("OpenGL: no context".into());
                }
                c.rc = legacy;
                // Ask for a 3.3 core context; drivers without the extension keep the legacy one, checked by version.
                let create = c.proc(c"wglCreateContextAttribsARB".as_ptr());
                if !create.is_null() {
                    let create: unsafe extern "system" fn(Ptr, Ptr, *const i32) -> Ptr = std::mem::transmute(create);
                    let attribs = [0x2091, 3, 0x2092, 3, 0x9126, 1, 0];
                    let core = create(dc, std::ptr::null_mut(), attribs.as_ptr());
                    if !core.is_null() && wglMakeCurrent(dc, core) != 0 {
                        wglDeleteContext(legacy);
                        c.rc = core;
                    } else {
                        if !core.is_null() {
                            wglDeleteContext(core);
                        }
                        wglMakeCurrent(dc, legacy);
                    }
                }
                Ok(c)
            }
        }

        pub fn current(&self) {
            unsafe { wglMakeCurrent(self.dc, self.rc) };
        }

        /// Extension and 1.2+ functions come from the driver; 1.1 ones only from opengl32.dll.
        pub fn proc(&self, name: *const c_char) -> Ptr {
            unsafe {
                let p = wglGetProcAddress(name);
                if !matches!(p as isize, -1..=3) {
                    return p;
                }
                if self.opengl32.is_null() { std::ptr::null_mut() } else { GetProcAddress(self.opengl32, name) }
            }
        }
    }

    impl Drop for Context {
        fn drop(&mut self) {
            unsafe {
                wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
                if !self.rc.is_null() {
                    wglDeleteContext(self.rc);
                }
                ReleaseDC(self.window, self.dc);
                DestroyWindow(self.window);
            }
        }
    }
}

/// A surfaceless-in-practice EGL context: a 1x1 pbuffer keeps it current, the framebuffer objects get the drawing.
#[cfg(not(windows))]
mod egl {
    use super::Ptr;
    use std::ffi::{CString, c_char, c_int};

    unsafe extern "C" {
        fn dlopen(file: *const c_char, mode: c_int) -> Ptr;
        fn dlsym(handle: Ptr, name: *const c_char) -> Ptr;
    }

    macro_rules! egl_api {
        ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
            #[allow(non_snake_case)]
            struct Egl { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
            impl Egl {
                fn load() -> Result<Egl, String> {
                    let library = ["libEGL.so.1", "libEGL.so", "/usr/X11R7/lib/libEGL.so"].iter().map(|n| { let n = CString::new(*n).expect("no nul"); unsafe { dlopen(n.as_ptr(), 2) } }).find(|h| !h.is_null()).ok_or("OpenGL: libEGL is not installed")?;
                    Ok(Egl { $($name: unsafe {
                        let symbol = dlsym(library, concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                        if symbol.is_null() { return Err(format!("libEGL has no {}", stringify!($name))); }
                        std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol)
                    },)* })
                }
            }
        };
    }

    egl_api! {
        eglGetDisplay: fn(Ptr) -> Ptr;
        eglInitialize: fn(Ptr, *mut i32, *mut i32) -> u32;
        eglBindAPI: fn(u32) -> u32;
        eglChooseConfig: fn(Ptr, *const i32, *mut Ptr, i32, *mut i32) -> u32;
        eglCreatePbufferSurface: fn(Ptr, Ptr, *const i32) -> Ptr;
        eglCreateContext: fn(Ptr, Ptr, Ptr, *const i32) -> Ptr;
        eglMakeCurrent: fn(Ptr, Ptr, Ptr, Ptr) -> u32;
        eglGetProcAddress: fn(*const c_char) -> Ptr;
        eglDestroyContext: fn(Ptr, Ptr) -> u32;
        eglDestroySurface: fn(Ptr, Ptr) -> u32;
        eglTerminate: fn(Ptr) -> u32;
    }

    const NONE: i32 = 0x3038;

    pub struct Context {
        egl: Egl,
        display: Ptr,
        surface: Ptr,
        context: Ptr,
    }

    impl Context {
        pub fn new() -> Result<Context, String> {
            let egl = Egl::load()?;
            unsafe {
                let display = (egl.eglGetDisplay)(std::ptr::null_mut());
                if display.is_null() || (egl.eglInitialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                    return Err("OpenGL: no EGL display".into());
                }
                let fail = |what: &str| {
                    (egl.eglTerminate)(display);
                    Err(format!("OpenGL: {what}"))
                };
                if (egl.eglBindAPI)(0x30A2) == 0 {
                    return fail("EGL has no desktop OpenGL");
                }
                // Pbuffer surface, desktop OpenGL renderable.
                let attribs = [0x3033, 0x0001, 0x3040, 0x0008, NONE];
                let (mut config, mut n) = (std::ptr::null_mut(), 0);
                if (egl.eglChooseConfig)(display, attribs.as_ptr(), &mut config, 1, &mut n) == 0 || n < 1 {
                    return fail("no EGL configuration");
                }
                let surface = (egl.eglCreatePbufferSurface)(display, config, [0x3057, 1, 0x3056, 1, NONE].as_ptr());
                if surface.is_null() {
                    return fail("no EGL surface");
                }
                // OpenGL 3.3 core.
                let context = (egl.eglCreateContext)(
                    display,
                    config,
                    std::ptr::null_mut(),
                    [0x3098, 3, 0x30FB, 3, 0x30FD, 1, NONE].as_ptr(),
                );
                if context.is_null() || (egl.eglMakeCurrent)(display, surface, surface, context) == 0 {
                    if !context.is_null() {
                        (egl.eglDestroyContext)(display, context);
                    }
                    (egl.eglDestroySurface)(display, surface);
                    return fail("no OpenGL 3.3 context");
                }
                Ok(Context { egl, display, surface, context })
            }
        }

        pub fn current(&self) {
            unsafe { (self.egl.eglMakeCurrent)(self.display, self.surface, self.surface, self.context) };
        }

        pub fn proc(&self, name: *const c_char) -> Ptr {
            unsafe { (self.egl.eglGetProcAddress)(name) }
        }
    }

    impl Drop for Context {
        fn drop(&mut self) {
            unsafe {
                let none = std::ptr::null_mut();
                (self.egl.eglMakeCurrent)(self.display, none, none, none);
                (self.egl.eglDestroyContext)(self.display, self.context);
                (self.egl.eglDestroySurface)(self.display, self.surface);
                (self.egl.eglTerminate)(self.display);
            }
        }
    }
}
