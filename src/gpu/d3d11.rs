//! The Direct3D 11 backend. COM is called through hand-written vtable slots; only d3d11 and d3dcompiler (both in
//! every Windows 10 and 11) are linked. `D3d11::new(true)` uses WARP, the software device, for machines without a
//! GPU and for tests.

use super::{COVER_FLOATS, EDGE_FLOATS, Prepared, RAMP_WIDTH, Renderer, prepare};
use crate::canvas::{Fill, Scene};
use crate::pixmap::Pixmap;
use std::ffi::{CStr, c_char, c_void};

type Hr = i32;
type Ptr = *mut c_void;

#[link(name = "d3d11")]
unsafe extern "system" {
    fn D3D11CreateDevice(
        adapter: Ptr,
        driver: u32,
        software: Ptr,
        flags: u32,
        levels: *const u32,
        n: u32,
        sdk: u32,
        device: *mut Ptr,
        level: *mut u32,
        context: *mut Ptr,
    ) -> Hr;
}

#[link(name = "d3dcompiler")]
unsafe extern "system" {
    fn D3DCompile(
        src: *const c_void,
        len: usize,
        name: *const c_char,
        defines: Ptr,
        include: Ptr,
        entry: *const c_char,
        target: *const c_char,
        f1: u32,
        f2: u32,
        code: *mut Ptr,
        errors: *mut Ptr,
    ) -> Hr;
}

/// The function in vtable slot `slot` of a COM object.
unsafe fn slot<F: Copy>(obj: Ptr, slot: usize) -> F {
    unsafe {
        let vtable = *(obj as *const *const usize);
        std::mem::transmute_copy(&*vtable.add(slot))
    }
}

// `obj->method(args)` through vtable slot `n`.
macro_rules! com {
    ($obj:expr, $n:expr, ($($a:expr => $t:ty),*) $(-> $r:ty)?) => {{
        let o: Ptr = $obj;
        let f: unsafe extern "system" fn(Ptr $(, $t)*) $(-> $r)? = slot(o, $n);
        f(o $(, $a)*)
    }};
}

fn release(obj: Ptr) {
    if !obj.is_null() {
        unsafe { com!(obj, 2, () -> u32) };
    }
}

fn check(hr: Hr, what: &str) -> Result<(), String> {
    if hr < 0 { Err(format!("Direct3D 11: {what} failed (0x{:08x})", hr as u32)) } else { Ok(()) }
}

/// Device slots (ID3D11Device).
const CREATE_BUFFER: usize = 3;
const CREATE_TEXTURE2D: usize = 5;
const CREATE_SRV: usize = 7;
const CREATE_RTV: usize = 9;
const CREATE_INPUT_LAYOUT: usize = 11;
const CREATE_VS: usize = 12;
const CREATE_PS: usize = 15;
const CREATE_BLEND: usize = 20;
const CREATE_RASTERIZER: usize = 22;
const CREATE_SAMPLER: usize = 23;
/// Context slots (ID3D11DeviceContext).
const VS_SET_CB: usize = 7;
const PS_SET_SRV: usize = 8;
const PS_SET_SHADER: usize = 9;
const PS_SET_SAMPLERS: usize = 10;
const VS_SET_SHADER: usize = 11;
const DRAW: usize = 13;
const MAP: usize = 14;
const UNMAP: usize = 15;
const PS_SET_CB: usize = 16;
const IA_SET_LAYOUT: usize = 17;
const IA_SET_VB: usize = 18;
const IA_SET_TOPOLOGY: usize = 24;
const OM_SET_RT: usize = 33;
const OM_SET_BLEND: usize = 35;
const RS_SET_STATE: usize = 43;
const RS_SET_VIEWPORTS: usize = 44;
const COPY_RESOURCE: usize = 47;
const CLEAR_RTV: usize = 50;

const FORMAT_RGBA8: u32 = 28;
const FORMAT_R16F: u32 = 54;
const FORMAT_RG32F: u32 = 16;
const FORMAT_RGBA32F: u32 = 2;

#[repr(C)]
struct BufferDesc {
    width: u32,
    usage: u32,
    bind: u32,
    cpu: u32,
    misc: u32,
    stride: u32,
}

#[repr(C)]
struct Init {
    data: *const c_void,
    pitch: u32,
    slice: u32,
}

#[repr(C)]
struct TextureDesc {
    width: u32,
    height: u32,
    mips: u32,
    array: u32,
    format: u32,
    samples: u32,
    quality: u32,
    usage: u32,
    bind: u32,
    cpu: u32,
    misc: u32,
}

#[repr(C)]
struct InputElement {
    name: *const c_char,
    index: u32,
    format: u32,
    slot: u32,
    offset: u32,
    class: u32,
    step: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TargetBlend {
    enable: i32,
    src: u32,
    dst: u32,
    op: u32,
    src_a: u32,
    dst_a: u32,
    op_a: u32,
    mask: u8,
}

#[repr(C)]
struct BlendDesc {
    alpha_to_coverage: i32,
    independent: i32,
    targets: [TargetBlend; 8],
}

#[repr(C)]
struct RasterizerDesc {
    fill: u32,
    cull: u32,
    front_ccw: i32,
    bias: i32,
    bias_clamp: f32,
    slope_bias: f32,
    depth_clip: i32,
    scissor: i32,
    multisample: i32,
    aa_lines: i32,
}

#[repr(C)]
struct SamplerDesc {
    filter: u32,
    u: u32,
    v: u32,
    w: u32,
    lod_bias: f32,
    anisotropy: u32,
    compare: u32,
    border: [f32; 4],
    min_lod: f32,
    max_lod: f32,
}

#[repr(C)]
struct Viewport {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    min_z: f32,
    max_z: f32,
}

#[repr(C)]
struct Mapped {
    data: *mut c_void,
    row: u32,
    depth: u32,
}

const SHADERS: &str = r#"
cbuffer View : register(b0) { float4 view; };
Texture2D<float> accum : register(t0);
Texture2D ramp : register(t1);
Texture2D image : register(t2);
SamplerState lin : register(s0);

float4 ndc(float2 p) { return float4(p.x / view.x * 2 - 1, 1 - p.y / view.y * 2, 0, 1); }

struct EdgeV { float4 pos : SV_Position; nointerpolation float4 edge : EDGE; };
EdgeV vs_edge(float2 pos : POSITION, float4 edge : EDGE) { EdgeV o; o.pos = ndc(pos); o.edge = edge; return o; }

float ps_edge(EdgeV i) : SV_Target {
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
    return (e.w > e.y ? 1 : -1) * (yb - ya) * avg;
}

struct CoverV {
    float4 pos : SV_Position;
    nointerpolation float4 color : COLOR;
    nointerpolation float4 inva : INVA;
    nointerpolation float4 invb : INVB;
    nointerpolation float4 geo : GEO;
};
CoverV vs_cover(float2 pos : POSITION, float4 color : COLOR, float4 inva : INVA, float4 invb : INVB, float4 geo : GEO) {
    CoverV o; o.pos = ndc(pos); o.color = color; o.inva = inva; o.invb = invb; o.geo = geo; return o;
}

float4 ps_cover(CoverV i) : SV_Target {
    int2 px = int2(i.pos.xy);
    float cov = floor(min(abs(accum.Load(int3(px, 0))), 1) * 255 + 0.5) / 255;
    float2 d = float2(px) + 0.5;
    float2 p = float2(i.inva.x * d.x + i.inva.z * d.y + i.invb.x, i.inva.y * d.x + i.inva.w * d.y + i.invb.y);
    float kind = i.invb.z, row = (i.invb.w + 0.5) / view.z;
    float4 color = i.color;
    if (kind == 1) {
        float2 g = i.geo.zw - i.geo.xy;
        float t = dot(p - i.geo.xy, g) / max(dot(g, g), 1e-6);
        color = ramp.SampleLevel(lin, float2((saturate(t) * 255 + 0.5) / 256, row), 0);
    } else if (kind == 2) {
        float t = length(p - i.geo.xy) / max(i.geo.z, 1e-6);
        color = ramp.SampleLevel(lin, float2((saturate(t) * 255 + 0.5) / 256, row), 0);
    } else if (kind == 3) {
        color = image.SampleLevel(lin, p / i.geo.zw, 0);
    }
    return color * cov;
}

float4 ps_clear(CoverV i) : SV_Target { return 0; }
"#;

struct Shader {
    vs_edge: Ptr,
    ps_edge: Ptr,
    vs_cover: Ptr,
    ps_cover: Ptr,
    ps_clear: Ptr,
    edge_layout: Ptr,
    cover_layout: Ptr,
}

/// A frame-sized pair of targets: the color frame and the coverage accumulation.
struct Targets {
    width: u32,
    height: u32,
    color: Ptr,
    color_rtv: Ptr,
    staging: Ptr,
    accum: Ptr,
    accum_rtv: Ptr,
    accum_srv: Ptr,
}

pub struct D3d11 {
    device: Ptr,
    context: Ptr,
    warp: bool,
    shader: Shader,
    add: Ptr,
    over: Ptr,
    replace: Ptr,
    raster: Ptr,
    sampler: Ptr,
    targets: Option<Targets>,
}

fn compile(entry: &CStr, target: &CStr) -> Result<Ptr, String> {
    let (mut code, mut errors): (Ptr, Ptr) = (std::ptr::null_mut(), std::ptr::null_mut());
    let hr = unsafe {
        D3DCompile(
            SHADERS.as_ptr() as *const c_void,
            SHADERS.len(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            entry.as_ptr(),
            target.as_ptr(),
            1 << 15,
            0,
            &mut code,
            &mut errors,
        )
    };
    if hr < 0 {
        let message = if errors.is_null() {
            String::new()
        } else {
            unsafe {
                let p: *const u8 = com!(errors, 3, () -> *const u8);
                let n: usize = com!(errors, 4, () -> usize);
                String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
            }
        };
        release(errors);
        return Err(format!("Direct3D 11: shader {} did not compile: {message}", entry.to_string_lossy()));
    }
    release(errors);
    Ok(code)
}

/// Bytecode of a compiled blob.
unsafe fn bytes(blob: Ptr) -> (*const c_void, usize) {
    unsafe { (com!(blob, 3, () -> *const c_void), com!(blob, 4, () -> usize)) }
}

impl D3d11 {
    /// A hardware device, or WARP (software) when `warp` is set or no GPU device can be made.
    pub fn new(warp: bool) -> Result<D3d11, String> {
        let (mut device, mut context, mut level) = (std::ptr::null_mut(), std::ptr::null_mut(), 0u32);
        let mut used_warp = warp;
        let mut hr = -1;
        if !warp {
            hr = unsafe {
                D3D11CreateDevice(
                    std::ptr::null_mut(),
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                    0,
                    7,
                    &mut device,
                    &mut level,
                    &mut context,
                )
            };
        }
        if hr < 0 {
            used_warp = true;
            hr = unsafe {
                D3D11CreateDevice(
                    std::ptr::null_mut(),
                    5,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                    0,
                    7,
                    &mut device,
                    &mut level,
                    &mut context,
                )
            };
        }
        check(hr, "creating the device")?;
        let mut r = D3d11 {
            device,
            context,
            warp: used_warp,
            shader: Shader {
                vs_edge: std::ptr::null_mut(),
                ps_edge: std::ptr::null_mut(),
                vs_cover: std::ptr::null_mut(),
                ps_cover: std::ptr::null_mut(),
                ps_clear: std::ptr::null_mut(),
                edge_layout: std::ptr::null_mut(),
                cover_layout: std::ptr::null_mut(),
            },
            add: std::ptr::null_mut(),
            over: std::ptr::null_mut(),
            replace: std::ptr::null_mut(),
            raster: std::ptr::null_mut(),
            sampler: std::ptr::null_mut(),
            targets: None,
        };
        r.build()?;
        Ok(r)
    }

    fn build(&mut self) -> Result<(), String> {
        unsafe {
            let d = self.device;
            let vs_edge = compile(c"vs_edge", c"vs_4_0")?;
            let vs_cover = compile(c"vs_cover", c"vs_4_0")?;
            for (blob, out) in [(vs_edge, &mut self.shader.vs_edge), (vs_cover, &mut self.shader.vs_cover)] {
                let (p, n) = bytes(blob);
                check(
                    com!(d, CREATE_VS, (p => *const c_void, n => usize, std::ptr::null_mut() => Ptr, out as *mut Ptr => *mut Ptr) -> Hr),
                    "creating a vertex shader",
                )?;
            }
            for (entry, out) in [
                (c"ps_edge", &mut self.shader.ps_edge),
                (c"ps_cover", &mut self.shader.ps_cover),
                (c"ps_clear", &mut self.shader.ps_clear),
            ] {
                let blob = compile(entry, c"ps_4_0")?;
                let (p, n) = bytes(blob);
                let hr = com!(d, CREATE_PS, (p => *const c_void, n => usize, std::ptr::null_mut() => Ptr, out as *mut Ptr => *mut Ptr) -> Hr);
                release(blob);
                check(hr, "creating a pixel shader")?;
            }
            let el = |name: &'static CStr, format: u32, offset: u32| InputElement {
                name: name.as_ptr(),
                index: 0,
                format,
                slot: 0,
                offset,
                class: 0,
                step: 0,
            };
            let edge = [el(c"POSITION", FORMAT_RG32F, 0), el(c"EDGE", FORMAT_RGBA32F, 8)];
            let cover = [
                el(c"POSITION", FORMAT_RG32F, 0),
                el(c"COLOR", FORMAT_RGBA32F, 8),
                el(c"INVA", FORMAT_RGBA32F, 24),
                el(c"INVB", FORMAT_RGBA32F, 40),
                el(c"GEO", FORMAT_RGBA32F, 56),
            ];
            for (blob, layout, out) in [
                (vs_edge, &edge[..], &mut self.shader.edge_layout),
                (vs_cover, &cover[..], &mut self.shader.cover_layout),
            ] {
                let (p, n) = bytes(blob);
                let hr = com!(d, CREATE_INPUT_LAYOUT, (layout.as_ptr() => *const InputElement, layout.len() as u32 => u32, p => *const c_void, n => usize, out as *mut Ptr => *mut Ptr) -> Hr);
                release(blob);
                check(hr, "creating an input layout")?;
            }
            // Blend states: add (accumulation), premultiplied source-over (cover), replace (clear).
            let blend = |enable: i32, src: u32, dst: u32| {
                let t = TargetBlend { enable, src, dst, op: 1, src_a: src, dst_a: dst, op_a: 1, mask: 0xF };
                BlendDesc { alpha_to_coverage: 0, independent: 0, targets: [t; 8] }
            };
            for (desc, out) in
                [(blend(1, 2, 2), &mut self.add), (blend(1, 2, 6), &mut self.over), (blend(0, 2, 1), &mut self.replace)]
            {
                check(
                    com!(d, CREATE_BLEND, (&desc as *const BlendDesc => *const BlendDesc, out as *mut Ptr => *mut Ptr) -> Hr),
                    "creating a blend state",
                )?;
            }
            let rd = RasterizerDesc {
                fill: 3,
                cull: 1,
                front_ccw: 0,
                bias: 0,
                bias_clamp: 0.0,
                slope_bias: 0.0,
                depth_clip: 1,
                scissor: 0,
                multisample: 0,
                aa_lines: 0,
            };
            check(
                com!(d, CREATE_RASTERIZER, (&rd as *const RasterizerDesc => *const RasterizerDesc, &mut self.raster as *mut Ptr => *mut Ptr) -> Hr),
                "creating the rasterizer state",
            )?;
            let sd = SamplerDesc {
                filter: 0x15,
                u: 3,
                v: 3,
                w: 3,
                lod_bias: 0.0,
                anisotropy: 1,
                compare: 1,
                border: [0.0; 4],
                min_lod: 0.0,
                max_lod: f32::MAX,
            };
            check(
                com!(d, CREATE_SAMPLER, (&sd as *const SamplerDesc => *const SamplerDesc, &mut self.sampler as *mut Ptr => *mut Ptr) -> Hr),
                "creating the sampler",
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn texture(
        &self,
        width: u32,
        height: u32,
        format: u32,
        usage: u32,
        bind: u32,
        cpu: u32,
        init: Option<(&[u8], u32)>,
    ) -> Result<Ptr, String> {
        let desc =
            TextureDesc { width, height, mips: 1, array: 1, format, samples: 1, quality: 0, usage, bind, cpu, misc: 0 };
        let mut out = std::ptr::null_mut();
        let data = init.map(|(b, pitch)| Init { data: b.as_ptr() as *const c_void, pitch, slice: 0 });
        let ip = data.as_ref().map_or(std::ptr::null(), |d| d as *const Init);
        check(
            unsafe {
                com!(self.device, CREATE_TEXTURE2D, (&desc as *const TextureDesc => *const TextureDesc, ip => *const Init, &mut out as *mut Ptr => *mut Ptr) -> Hr)
            },
            "creating a texture",
        )?;
        Ok(out)
    }

    fn view(&self, resource: Ptr, slot_: usize) -> Result<Ptr, String> {
        let mut out = std::ptr::null_mut();
        check(
            unsafe {
                com!(self.device, slot_, (resource => Ptr, std::ptr::null() => *const c_void, &mut out as *mut Ptr => *mut Ptr) -> Hr)
            },
            "creating a view",
        )?;
        Ok(out)
    }

    fn buffer(&self, data: &[u8], bind: u32) -> Result<Ptr, String> {
        let desc = BufferDesc { width: data.len().max(16) as u32, usage: 1, bind, cpu: 0, misc: 0, stride: 0 };
        let mut padded;
        let bytes = if data.len() < 16 {
            padded = data.to_vec();
            padded.resize(16, 0);
            &padded[..]
        } else {
            data
        };
        let init = Init { data: bytes.as_ptr() as *const c_void, pitch: 0, slice: 0 };
        let mut out = std::ptr::null_mut();
        check(
            unsafe {
                com!(self.device, CREATE_BUFFER, (&desc as *const BufferDesc => *const BufferDesc, &init as *const Init => *const Init, &mut out as *mut Ptr => *mut Ptr) -> Hr)
            },
            "creating a buffer",
        )?;
        Ok(out)
    }

    fn targets(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.targets.as_ref().is_some_and(|t| (t.width, t.height) == (width, height)) {
            return Ok(());
        }
        self.drop_targets();
        let color = self.texture(width, height, FORMAT_RGBA8, 0, 0x20, 0, None)?;
        let color_rtv = self.view(color, CREATE_RTV)?;
        let staging = self.texture(width, height, FORMAT_RGBA8, 3, 0, 0x20000, None)?;
        let accum = self.texture(width, height, FORMAT_R16F, 0, 0x20 | 0x8, 0, None)?;
        let accum_rtv = self.view(accum, CREATE_RTV)?;
        let accum_srv = self.view(accum, CREATE_SRV)?;
        unsafe { com!(self.context, CLEAR_RTV, (accum_rtv => Ptr, &[0f32; 4] as *const [f32; 4] => *const [f32; 4])) };
        self.targets = Some(Targets { width, height, color, color_rtv, staging, accum, accum_rtv, accum_srv });
        Ok(())
    }

    fn drop_targets(&mut self) {
        if let Some(t) = self.targets.take() {
            for p in [t.color_rtv, t.color, t.staging, t.accum_srv, t.accum_rtv, t.accum] {
                release(p);
            }
        }
    }

    fn draw(&mut self, scene: &Scene, prep: &Prepared) -> Result<Pixmap, String> {
        let (w, h) = (scene.width.max(1), scene.height.max(1));
        self.targets(w, h)?;
        let t = self.targets.as_ref().expect("made above");
        let (ctx, null) = (self.context, std::ptr::null_mut::<c_void>());
        let as_bytes = |f: &[f32]| unsafe { std::slice::from_raw_parts(f.as_ptr() as *const u8, f.len() * 4) };
        let edges = self.buffer(as_bytes(&prep.edges), 1)?;
        let covers = self.buffer(as_bytes(&prep.covers), 1)?;
        let view = [w as f32, h as f32, prep.ramp_rows as f32, 0.0];
        let cb = self.buffer(as_bytes(&view), 4)?;
        let ramp = self.texture(
            RAMP_WIDTH as u32,
            prep.ramp_rows,
            FORMAT_RGBA8,
            1,
            0x8,
            0,
            Some((&prep.ramps, (RAMP_WIDTH * 4) as u32)),
        )?;
        let ramp_srv = self.view(ramp, CREATE_SRV)?;
        let mut images: Vec<Ptr> = Vec::new();
        unsafe {
            com!(ctx, CLEAR_RTV, (t.color_rtv => Ptr, &prep.clear as *const [f32; 4] => *const [f32; 4]));
            let vp = Viewport { x: 0.0, y: 0.0, w: w as f32, h: h as f32, min_z: 0.0, max_z: 1.0 };
            com!(ctx, RS_SET_VIEWPORTS, (1 => u32, &vp as *const Viewport => *const Viewport));
            com!(ctx, RS_SET_STATE, (self.raster => Ptr));
            com!(ctx, IA_SET_TOPOLOGY, (4 => u32));
            com!(ctx, VS_SET_CB, (0 => u32, 1 => u32, &cb as *const Ptr => *const Ptr));
            com!(ctx, PS_SET_CB, (0 => u32, 1 => u32, &cb as *const Ptr => *const Ptr));
            com!(ctx, PS_SET_SAMPLERS, (0 => u32, 1 => u32, &self.sampler as *const Ptr => *const Ptr));
            let factor = [0f32; 4];
            for b in &prep.batches {
                let image_srv = match b.image.and_then(|i| match &scene.items[i].fill {
                    Fill::Image(p, _) => Some(p),
                    _ => None,
                }) {
                    Some(p) => {
                        let tex =
                            self.texture(p.width, p.height, FORMAT_RGBA8, 1, 0x8, 0, Some((&p.data, p.width * 4)))?;
                        let srv = self.view(tex, CREATE_SRV)?;
                        images.extend([tex, srv]);
                        srv
                    }
                    None => null,
                };
                // 1. Accumulate the edges' coverage.
                let none = [null; 3];
                com!(ctx, PS_SET_SRV, (0 => u32, 3 => u32, none.as_ptr() => *const Ptr));
                com!(ctx, OM_SET_RT, (1 => u32, &t.accum_rtv as *const Ptr => *const Ptr, null => Ptr));
                com!(ctx, OM_SET_BLEND, (self.add => Ptr, factor.as_ptr() => *const f32, 0xffff_ffff => u32));
                com!(ctx, IA_SET_LAYOUT, (self.shader.edge_layout => Ptr));
                let (stride, offset) = ((EDGE_FLOATS * 4) as u32, 0u32);
                com!(ctx, IA_SET_VB, (0 => u32, 1 => u32, &edges as *const Ptr => *const Ptr, &stride as *const u32 => *const u32, &offset as *const u32 => *const u32));
                com!(ctx, VS_SET_SHADER, (self.shader.vs_edge => Ptr, null => Ptr, 0 => u32));
                com!(ctx, PS_SET_SHADER, (self.shader.ps_edge => Ptr, null => Ptr, 0 => u32));
                com!(ctx, DRAW, (b.edges.end - b.edges.start => u32, b.edges.start => u32));
                // 2. Cover: paint through the coverage onto the frame.
                com!(ctx, OM_SET_RT, (1 => u32, &t.color_rtv as *const Ptr => *const Ptr, null => Ptr));
                let srvs = [t.accum_srv, ramp_srv, image_srv];
                com!(ctx, PS_SET_SRV, (0 => u32, 3 => u32, srvs.as_ptr() => *const Ptr));
                com!(ctx, OM_SET_BLEND, (self.over => Ptr, factor.as_ptr() => *const f32, 0xffff_ffff => u32));
                com!(ctx, IA_SET_LAYOUT, (self.shader.cover_layout => Ptr));
                let stride = (COVER_FLOATS * 4) as u32;
                com!(ctx, IA_SET_VB, (0 => u32, 1 => u32, &covers as *const Ptr => *const Ptr, &stride as *const u32 => *const u32, &offset as *const u32 => *const u32));
                com!(ctx, VS_SET_SHADER, (self.shader.vs_cover => Ptr, null => Ptr, 0 => u32));
                com!(ctx, PS_SET_SHADER, (self.shader.ps_cover => Ptr, null => Ptr, 0 => u32));
                com!(ctx, DRAW, (b.covers.end - b.covers.start => u32, b.covers.start => u32));
                // 3. Zero the accumulation under the covered boxes for the next batch.
                com!(ctx, PS_SET_SRV, (0 => u32, 3 => u32, none.as_ptr() => *const Ptr));
                com!(ctx, OM_SET_RT, (1 => u32, &t.accum_rtv as *const Ptr => *const Ptr, null => Ptr));
                com!(ctx, OM_SET_BLEND, (self.replace => Ptr, factor.as_ptr() => *const f32, 0xffff_ffff => u32));
                com!(ctx, PS_SET_SHADER, (self.shader.ps_clear => Ptr, null => Ptr, 0 => u32));
                com!(ctx, DRAW, (b.covers.end - b.covers.start => u32, b.covers.start => u32));
            }
            com!(ctx, OM_SET_RT, (0 => u32, std::ptr::null::<Ptr>() => *const Ptr, null => Ptr));
            com!(ctx, COPY_RESOURCE, (t.staging => Ptr, t.color => Ptr));
        }
        for p in [edges, covers, cb, ramp_srv, ramp].into_iter().chain(images) {
            release(p);
        }
        // Read the frame back.
        let mut out = Pixmap::new(w, h);
        unsafe {
            let mut m = Mapped { data: std::ptr::null_mut(), row: 0, depth: 0 };
            check(
                com!(ctx, MAP, (t.staging => Ptr, 0 => u32, 1 => u32, 0 => u32, &mut m as *mut Mapped => *mut Mapped) -> Hr),
                "reading the frame back",
            )?;
            let row = w as usize * 4;
            for y in 0..h as usize {
                let src = std::slice::from_raw_parts((m.data as *const u8).add(y * m.row as usize), row);
                out.data[y * row..(y + 1) * row].copy_from_slice(src);
            }
            com!(ctx, UNMAP, (t.staging => Ptr, 0 => u32));
        }
        Ok(out)
    }
}

impl Renderer for D3d11 {
    fn render(&mut self, scene: &Scene) -> Result<Pixmap, String> {
        let prep = prepare(scene);
        self.draw(scene, &prep)
    }

    fn name(&self) -> String {
        if self.warp { "Direct3D 11 (WARP)".into() } else { "Direct3D 11".into() }
    }
}

impl Drop for D3d11 {
    fn drop(&mut self) {
        self.drop_targets();
        let s = &self.shader;
        for p in [
            s.vs_edge,
            s.ps_edge,
            s.vs_cover,
            s.ps_cover,
            s.ps_clear,
            s.edge_layout,
            s.cover_layout,
            self.add,
            self.over,
            self.replace,
            self.raster,
            self.sampler,
            self.context,
            self.device,
        ] {
            release(p);
        }
    }
}
