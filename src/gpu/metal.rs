//! The Metal backend for macOS, driven through the Objective-C runtime like the Cocoa window. Shaders read their
//! vertices straight from buffers by vertex index, so no vertex descriptors are needed. Each batch clears the
//! accumulation with its load action instead of a clear pass.

use super::{COVER_FLOATS, EDGE_FLOATS, Prepared, RAMP_WIDTH, Renderer, prepare};
use crate::canvas::{Fill, Scene};
use crate::pixmap::Pixmap;
use crate::platform::cocoa::{Id, Sel, class, msg, objc_msgSend, sel};
use std::ffi::{CStr, CString, c_char, c_void};

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> Id;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Region {
    origin: [usize; 3],
    size: [usize; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ClearColor([f64; 4]);

const RGBA8: usize = 70;
const R16F: usize = 25;
const USAGE_READ_TARGET: usize = 1 | 4;
const STORAGE_MANAGED: usize = 1;
const STORAGE_PRIVATE: usize = 2;
const LOAD: usize = 1;
const CLEAR: usize = 2;
const STORE: usize = 1;
const TRIANGLE: usize = 3;
const ONE: usize = 1;
const ONE_MINUS_SRC_ALPHA: usize = 5;

const SHADERS: &str = r#"
#include <metal_stdlib>
using namespace metal;

float4 ndc(float2 p, float4 view) { return float4(p.x / view.x * 2 - 1, 1 - p.y / view.y * 2, 0, 1); }

struct EdgeV { float4 pos [[position]]; float4 edge [[flat]]; };
vertex EdgeV vs_edge(uint vid [[vertex_id]], const device float* v [[buffer(0)]], constant float4& view [[buffer(1)]]) {
    const device float* q = v + vid * 6;
    EdgeV o; o.pos = ndc(float2(q[0], q[1]), view); o.edge = float4(q[2], q[3], q[4], q[5]); return o;
}

fragment float4 ps_edge(EdgeV i [[stage_in]]) {
    float2 p = floor(i.pos.xy);
    float4 e = i.edge;
    float ya = max(min(e.y, e.w), p.y), yb = min(max(e.y, e.w), p.y + 1);
    if (yb <= ya) return 0;
    float slope = (e.z - e.x) / (e.w - e.y);
    float xa = e.x + (ya - e.y) * slope, xb = e.x + (yb - e.y) * slope;
    float c = p.x + 1;
    float sa = saturate(xa - (c - 1)), sb = saturate(xb - (c - 1));
    float ga = min(xa, c - 1) + sa - sa * sa * 0.5, gb = min(xb, c - 1) + sb - sb * sb * 0.5;
    float avg = abs(xb - xa) < 1e-4 ? saturate(c - (xa + xb) * 0.5) : (gb - ga) / (xb - xa);
    return float4((e.w > e.y ? 1 : -1) * (yb - ya) * avg, 0, 0, 0);
}

struct CoverV { float4 pos [[position]]; float4 color [[flat]]; float4 inva [[flat]]; float4 invb [[flat]]; float4 geo [[flat]]; };
vertex CoverV vs_cover(uint vid [[vertex_id]], const device float* v [[buffer(0)]], constant float4& view [[buffer(1)]]) {
    const device float* q = v + vid * 18;
    CoverV o;
    o.pos = ndc(float2(q[0], q[1]), view);
    o.color = float4(q[2], q[3], q[4], q[5]);
    o.inva = float4(q[6], q[7], q[8], q[9]);
    o.invb = float4(q[10], q[11], q[12], q[13]);
    o.geo = float4(q[14], q[15], q[16], q[17]);
    return o;
}

fragment float4 ps_cover(CoverV i [[stage_in]], constant float4& view [[buffer(0)]], texture2d<float> accum [[texture(0)]],
                         texture2d<float> ramp [[texture(1)]], texture2d<float> image [[texture(2)]]) {
    constexpr sampler lin(filter::linear, address::clamp_to_edge);
    uint2 px = uint2(i.pos.xy);
    float cov = floor(min(abs(accum.read(px).r), 1.0) * 255 + 0.5) / 255;
    float2 d = float2(px) + 0.5;
    float2 p = float2(i.inva.x * d.x + i.inva.z * d.y + i.invb.x, i.inva.y * d.x + i.inva.w * d.y + i.invb.y);
    float kind = i.invb.z, row = (i.invb.w + 0.5) / view.z;
    float4 color = i.color;
    if (kind == 1) {
        float2 g = i.geo.zw - i.geo.xy;
        float t = dot(p - i.geo.xy, g) / max(dot(g, g), 1e-6);
        color = ramp.sample(lin, float2((saturate(t) * 255 + 0.5) / 256, row), level(0));
    } else if (kind == 2) {
        float t = length(p - i.geo.xy) / max(i.geo.z, 1e-6);
        color = ramp.sample(lin, float2((saturate(t) * 255 + 0.5) / 256, row), level(0));
    } else if (kind == 3) {
        color = image.sample(lin, p / i.geo.zw, level(0));
    }
    return color * cov;
}
"#;

fn release(o: Id) {
    if !o.is_null() {
        unsafe { msg![o, c"release"; ()] };
    }
}

/// An autorelease pool for the scope of a call.
struct Pool(Id);

impl Pool {
    fn new() -> Pool {
        Pool(unsafe { msg![class(c"NSAutoreleasePool"), c"new"; Id] })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        unsafe { msg![self.0, c"drain"; ()] };
    }
}

fn describe(error: Id) -> String {
    if error.is_null() {
        return "unknown error".into();
    }
    unsafe {
        let text: Id = msg![error, c"localizedDescription"; Id];
        let utf8: *const c_char =
            if text.is_null() { std::ptr::null() } else { msg![text, c"UTF8String"; *const c_char] };
        if utf8.is_null() { "unknown error".into() } else { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
    }
}

/// A frame-sized pair of targets: the color frame and the coverage accumulation.
struct Targets {
    width: u32,
    height: u32,
    color: Id,
    accum: Id,
}

pub struct Metal {
    device: Id,
    queue: Id,
    edge: Id,
    cover: Id,
    targets: Option<Targets>,
    name: String,
}

impl Metal {
    pub fn new() -> Result<Metal, String> {
        let _pool = Pool::new();
        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            if device.is_null() {
                return Err("Metal: no device".into());
            }
            let mut m = Metal {
                device,
                queue: msg![device, c"newCommandQueue"; Id],
                edge: std::ptr::null_mut(),
                cover: std::ptr::null_mut(),
                targets: None,
                name: String::new(),
            };
            let name: Id = msg![device, c"name"; Id];
            if !name.is_null() {
                let utf8: *const c_char = msg![name, c"UTF8String"; *const c_char];
                if !utf8.is_null() {
                    m.name = CStr::from_ptr(utf8).to_string_lossy().into_owned();
                }
            }
            let source = CString::new(SHADERS).expect("no nul");
            let source: Id = msg![class(c"NSString"), c"stringWithUTF8String:", source.as_ptr() => *const c_char; Id];
            let mut error: Id = std::ptr::null_mut();
            let library: Id = msg![device, c"newLibraryWithSource:options:error:", source => Id, std::ptr::null_mut() => Id, &mut error => *mut Id; Id];
            if library.is_null() {
                return Err(format!("Metal: shaders did not compile: {}", describe(error)));
            }
            let built = m.pipeline(library, c"vs_edge", c"ps_edge", R16F, (ONE, ONE)).and_then(|edge| {
                m.edge = edge;
                m.pipeline(library, c"vs_cover", c"ps_cover", RGBA8, (ONE, ONE_MINUS_SRC_ALPHA))
            });
            release(library);
            m.cover = built?;
            Ok(m)
        }
    }

    unsafe fn pipeline(
        &self,
        library: Id,
        vs: &CStr,
        fs: &CStr,
        format: usize,
        (src, dst): (usize, usize),
    ) -> Result<Id, String> {
        unsafe {
            let function = |name: &CStr| -> Id {
                let name = msg![class(c"NSString"), c"stringWithUTF8String:", name.as_ptr() => *const c_char; Id];
                msg![library, c"newFunctionWithName:", name => Id; Id]
            };
            let (v, f) = (function(vs), function(fs));
            let desc: Id = msg![msg![class(c"MTLRenderPipelineDescriptor"), c"alloc"; Id], c"init"; Id];
            msg![desc, c"setVertexFunction:", v => Id; ()];
            msg![desc, c"setFragmentFunction:", f => Id; ()];
            let attachment: Id =
                msg![msg![desc, c"colorAttachments"; Id], c"objectAtIndexedSubscript:", 0usize => usize; Id];
            msg![attachment, c"setPixelFormat:", format => usize; ()];
            msg![attachment, c"setBlendingEnabled:", 1i8 => i8; ()];
            msg![attachment, c"setSourceRGBBlendFactor:", src => usize; ()];
            msg![attachment, c"setSourceAlphaBlendFactor:", src => usize; ()];
            msg![attachment, c"setDestinationRGBBlendFactor:", dst => usize; ()];
            msg![attachment, c"setDestinationAlphaBlendFactor:", dst => usize; ()];
            let mut error: Id = std::ptr::null_mut();
            let state: Id = msg![self.device, c"newRenderPipelineStateWithDescriptor:error:", desc => Id, &mut error => *mut Id; Id];
            for o in [desc, v, f] {
                release(o);
            }
            if state.is_null() { Err(format!("Metal: pipeline failed: {}", describe(error))) } else { Ok(state) }
        }
    }

    unsafe fn texture(&self, width: u32, height: u32, format: usize, usage: usize, storage: usize) -> Id {
        unsafe {
            let desc: Id = msg![class(c"MTLTextureDescriptor"), c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:", format => usize, width as usize => usize, height as usize => usize, 0i8 => i8; Id];
            msg![desc, c"setUsage:", usage => usize; ()];
            msg![desc, c"setStorageMode:", storage => usize; ()];
            msg![self.device, c"newTextureWithDescriptor:", desc => Id; Id]
        }
    }

    /// A shader-read RGBA texture holding `data`.
    unsafe fn upload(&self, width: u32, height: u32, data: &[u8]) -> Id {
        unsafe {
            let t = self.texture(width, height, RGBA8, 1, STORAGE_MANAGED);
            let region = Region { origin: [0; 3], size: [width as usize, height as usize, 1] };
            msg![t, c"replaceRegion:mipmapLevel:withBytes:bytesPerRow:", region => Region, 0usize => usize, data.as_ptr() as *const c_void => *const c_void, width as usize * 4 => usize; ()];
            t
        }
    }

    fn targets(&mut self, width: u32, height: u32) {
        if self.targets.as_ref().is_some_and(|t| (t.width, t.height) == (width, height)) {
            return;
        }
        self.drop_targets();
        unsafe {
            let color = self.texture(width, height, RGBA8, USAGE_READ_TARGET, STORAGE_MANAGED);
            let accum = self.texture(width, height, R16F, USAGE_READ_TARGET, STORAGE_PRIVATE);
            self.targets = Some(Targets { width, height, color, accum });
        }
    }

    fn drop_targets(&mut self) {
        if let Some(t) = self.targets.take() {
            release(t.color);
            release(t.accum);
        }
    }

    unsafe fn pass(command: Id, target: Id, load: usize, clear: [f32; 4]) -> Id {
        unsafe {
            let rpd: Id = msg![class(c"MTLRenderPassDescriptor"), c"renderPassDescriptor"; Id];
            let attachment: Id =
                msg![msg![rpd, c"colorAttachments"; Id], c"objectAtIndexedSubscript:", 0usize => usize; Id];
            msg![attachment, c"setTexture:", target => Id; ()];
            msg![attachment, c"setLoadAction:", load => usize; ()];
            msg![attachment, c"setStoreAction:", STORE => usize; ()];
            msg![attachment, c"setClearColor:", ClearColor(clear.map(|v| v as f64)) => ClearColor; ()];
            msg![command, c"renderCommandEncoderWithDescriptor:", rpd => Id; Id]
        }
    }

    fn draw(&mut self, scene: &Scene, prep: &Prepared) -> Result<Pixmap, String> {
        let (w, h) = (scene.width.max(1), scene.height.max(1));
        let _pool = Pool::new();
        self.targets(w, h);
        let t = self.targets.as_ref().expect("made above");
        let view = [w as f32, h as f32, prep.ramp_rows as f32, 0.0];
        let mut owned: Vec<Id> = Vec::new();
        unsafe {
            let buffer = |data: &[f32]| -> Id {
                let bytes = (data.len() * 4).max(16);
                let padded;
                let ptr = if data.len() * 4 < 16 {
                    padded = [0f32; 4];
                    padded.as_ptr()
                } else {
                    data.as_ptr()
                };
                msg![self.device, c"newBufferWithBytes:length:options:", ptr as *const c_void => *const c_void, bytes => usize, 0usize => usize; Id]
            };
            let (edges, covers) = (buffer(&prep.edges), buffer(&prep.covers));
            let ramp = self.upload(RAMP_WIDTH as u32, prep.ramp_rows, &prep.ramps);
            owned.extend([edges, covers, ramp]);
            let command: Id = msg![self.queue, c"commandBuffer"; Id];
            let vp = view.as_ptr() as *const c_void;
            // The frame starts as the clear color; with no batches this pass alone does it.
            let e = Self::pass(command, t.color, CLEAR, prep.clear);
            msg![e, c"endEncoding"; ()];
            for b in &prep.batches {
                let image = match b.image.and_then(|i| match &scene.items[i].fill {
                    Fill::Image(p, _) => Some(p),
                    _ => None,
                }) {
                    Some(p) => {
                        let tex = self.upload(p.width, p.height, &p.data);
                        owned.push(tex);
                        tex
                    }
                    None => ramp,
                };
                // 1. Accumulate the edges' coverage into a cleared accumulation.
                let e = Self::pass(command, t.accum, CLEAR, [0.0; 4]);
                msg![e, c"setRenderPipelineState:", self.edge => Id; ()];
                msg![e, c"setVertexBuffer:offset:atIndex:", edges => Id, 0usize => usize, 0usize => usize; ()];
                msg![e, c"setVertexBytes:length:atIndex:", vp => *const c_void, 16usize => usize, 1usize => usize; ()];
                msg![e, c"drawPrimitives:vertexStart:vertexCount:", TRIANGLE => usize, b.edges.start as usize => usize, (b.edges.end - b.edges.start) as usize => usize; ()];
                msg![e, c"endEncoding"; ()];
                // 2. Cover: paint through the coverage onto the frame.
                let e = Self::pass(command, t.color, LOAD, [0.0; 4]);
                msg![e, c"setRenderPipelineState:", self.cover => Id; ()];
                msg![e, c"setVertexBuffer:offset:atIndex:", covers => Id, 0usize => usize, 0usize => usize; ()];
                msg![e, c"setVertexBytes:length:atIndex:", vp => *const c_void, 16usize => usize, 1usize => usize; ()];
                msg![e, c"setFragmentBytes:length:atIndex:", vp => *const c_void, 16usize => usize, 0usize => usize; ()];
                for (i, tex) in [t.accum, ramp, image].into_iter().enumerate() {
                    msg![e, c"setFragmentTexture:atIndex:", tex => Id, i => usize; ()];
                }
                msg![e, c"drawPrimitives:vertexStart:vertexCount:", TRIANGLE => usize, b.covers.start as usize => usize, (b.covers.end - b.covers.start) as usize => usize; ()];
                msg![e, c"endEncoding"; ()];
            }
            // Bring the managed frame back to the CPU side.
            let blit: Id = msg![command, c"blitCommandEncoder"; Id];
            msg![blit, c"synchronizeResource:", t.color => Id; ()];
            msg![blit, c"endEncoding"; ()];
            msg![command, c"commit"; ()];
            msg![command, c"waitUntilCompleted"; ()];
            let error: Id = msg![command, c"error"; Id];
            for o in owned {
                release(o);
            }
            if !error.is_null() {
                return Err(format!("Metal: drawing failed: {}", describe(error)));
            }
            let mut out = Pixmap::new(w, h);
            let region = Region { origin: [0; 3], size: [w as usize, h as usize, 1] };
            msg![t.color, c"getBytes:bytesPerRow:fromRegion:mipmapLevel:", out.data.as_mut_ptr() as *mut c_void => *mut c_void, w as usize * 4 => usize, region => Region, 0usize => usize; ()];
            Ok(out)
        }
    }
}

impl Renderer for Metal {
    fn render(&mut self, scene: &Scene) -> Result<Pixmap, String> {
        let prep = prepare(scene);
        self.draw(scene, &prep)
    }

    fn name(&self) -> String {
        format!("Metal ({})", self.name)
    }
}

impl Drop for Metal {
    fn drop(&mut self) {
        self.drop_targets();
        for o in [self.edge, self.cover, self.queue, self.device] {
            release(o);
        }
    }
}

/// The vertex layouts the shaders index by hand.
const _: () = assert!(EDGE_FLOATS == 6 && COVER_FLOATS == 18);
