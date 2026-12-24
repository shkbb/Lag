//! Lag's own shaders on Direct3D 11: a captured picture onto the planes an encoder reads (NV12, or P010 for HDR), and
//! one picture into a part of another (several screens in one video). The counterpart of `linux/convert.rs`.
//!
//! What a picture looks like depends on where it comes from (`Light`): an ordinary screen gives 8 bits with the sRGB
//! curve; a screen in HDR mode gives scRGB: linear light, 1.0 = 80 nits, colours outside of BT.709 below zero.

use crate::d3d::D3D11Context;
use std::sync::OnceLock;
use windows::core::{s, Result, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The light in a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Light {
    /// 8 bits, sRGB.
    Sdr,
    /// scRGB of a screen whose white (of ordinary windows) is this bright, in nits.
    Hdr { white: f32 },
}
impl Light {
    /// Screens in HDR mode, and only they, are captured as numbers with a point.
    pub fn of(picture: &ID3D11Texture2D, white: f32) -> Self {
        if format_of(picture) == HDR_FORMAT {
            Self::Hdr { white }
        } else {
            Self::Sdr
        }
    }
    /// What a picture with this light is kept in.
    pub fn format(self) -> DXGI_FORMAT {
        match self {
            Self::Sdr => DXGI_FORMAT_B8G8R8A8_UNORM,
            Self::Hdr { .. } => HDR_FORMAT,
        }
    }
}
pub const HDR_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
pub fn format_of(t: &ID3D11Texture2D) -> DXGI_FORMAT {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: writes the description.
    unsafe { t.GetDesc(&mut d) };
    d.Format
}

const SOURCE: &str = r"
Texture2D<float4> source : register(t0);
SamplerState smooth : register(s0);
cbuffer Numbers : register(b0) {
    float4 part;  // of the source: left, top, width, height, all 0..1
    float2 tap;   // where the four samples of a much smaller picture lie, in the source; 0 = one sample
    float scale;  // what the light is multiplied by
    float knee;   // where bright light begins to be bent into SDR
};
void whole(uint id : SV_VertexID, out float4 at : SV_Position, out float2 uv : TEXCOORD0) {
    uv = float2((id << 1) & 2, id & 2);
    at = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    uv = part.xy + uv * part.zw;
}
float3 read(float2 uv) {
    if (tap.x == 0) return source.SampleLevel(smooth, uv, 0).rgb;
    float2 other = float2(tap.x, -tap.y);
    return (source.SampleLevel(smooth, uv + tap, 0).rgb + source.SampleLevel(smooth, uv - tap, 0).rgb
          + source.SampleLevel(smooth, uv + other, 0).rgb + source.SampleLevel(smooth, uv - other, 0).rgb) * 0.25;
}
float3 srgb(float3 c) { return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(abs(c), 1 / 2.4) - 0.055; }
// light brighter than white is bent so that it fits, its hue stays
float3 to_sdr(float2 uv) {
    float3 c = max(read(uv) * scale, 0);
    float most = max(c.r, max(c.g, c.b));
    if (most > knee) c *= (knee + (1 - knee) * (1 - exp((knee - most) / (1 - knee)))) / most;
    return srgb(c);
}
float3 linear_light(float3 c) { return c <= 0.04045 ? c / 12.92 : pow((abs(c) + 0.055) / 1.055, 2.4); }
// BT.2100 PQ of BT.2020 colours; `scale` makes 1.0 = 10000 nits
float3 pq(float3 lit) {
    static const float3x3 bt2020 = { 0.627403896, 0.329283039, 0.043313065,
                                     0.069097289, 0.919540395, 0.011362316,
                                     0.016391439, 0.088013308, 0.895595253 };
    float3 light = pow(saturate(mul(bt2020, lit * scale)), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * light) / (1 + 18.6875 * light), 78.84375);
}
float3 to_pq(float2 uv) { return pq(read(uv)); }
float3 sdr_to_pq(float2 uv) { return pq(linear_light(read(uv))); }
static const float3 k709 = { 0.2126, 0.7152, 0.0722 };
static const float3 k2020 = { 0.2627, 0.6780, 0.0593 };
float luma8(float3 c) { return (16 + 219 * dot(c, k709)) / 255; }
float2 chroma8(float3 c) {
    float y = dot(c, k709);
    return (128 + 224 * float2((c.b - y) / 1.8556, (c.r - y) / 1.5748)) / 255;
}
// ten bits, in the upper part of sixteen
float luma10(float3 c) { return (64 + 876 * dot(c, k2020)) * 64 / 65535; }
float2 chroma10(float3 c) {
    float y = dot(c, k2020);
    return (512 + 896 * float2((c.b - y) / 1.8814, (c.r - y) / 1.4746)) * 64 / 65535;
}
float  y_sdr(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return luma8(read(uv)); }
float2 c_sdr(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return chroma8(read(uv)); }
float  y_bent(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return luma8(to_sdr(uv)); }
float2 c_bent(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return chroma8(to_sdr(uv)); }
float  y_hdr(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return luma10(to_pq(uv)); }
float2 c_hdr(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return chroma10(to_pq(uv)); }
float  y_lit(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return luma10(sdr_to_pq(uv)); }
float2 c_lit(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return chroma10(sdr_to_pq(uv)); }
float4 copy(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return float4(read(uv) * scale, 1); }
float4 copy_lit(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return float4(linear_light(read(uv)) * scale, 1); }
float4 copy_bent(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return float4(to_sdr(uv), 1); }
// a layer (sRGB, premultiplied) to lie over linear light
float4 layer(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float4 c = source.SampleLevel(smooth, uv, 0);
    return float4(linear_light(c.a > 0 ? saturate(c.rgb / c.a) : 0) * c.a * scale, c.a);
}
";

/// Names of the pixel shaders in `SOURCE`.
const PIXEL: [PCSTR; 12] = [
    s!("y_sdr"),
    s!("c_sdr"),
    s!("y_bent"),
    s!("c_bent"),
    s!("y_hdr"),
    s!("c_hdr"),
    s!("y_lit"),
    s!("c_lit"),
    s!("copy"),
    s!("copy_lit"),
    s!("copy_bent"),
    s!("layer"),
];
#[derive(Clone, Copy)]
enum Draw {
    /// Luma; the chroma of the same follows it.
    Sdr = 0,
    Bent = 2,
    Hdr = 4,
    Lit = 6,
    Copy = 8,
    CopyLit = 9,
    CopyBent = 10,
    Layer = 11,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    // SAFETY: the blobs own their memory and are read within their stated size.
    unsafe {
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
        let compiled = D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            None,
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        );
        if let (Err(_), Some(text)) = (&compiled, &errors) {
            log::warn!("[shade] {}", String::from_utf8_lossy(bytes(text)).trim());
        }
        compiled?;
        Ok(bytes(&code.expect("compiled")).to_vec())
    }
}
/// The vertex shader, then `PIXEL`; the same for every card, so compiled once.
fn programs() -> Result<&'static [Vec<u8>]> {
    static PROGRAMS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    if let Some(ready) = PROGRAMS.get() {
        return Ok(ready);
    }
    let mut all = vec![compile(s!("whole"), s!("vs_4_0"))?];
    for name in PIXEL {
        all.push(compile(name, s!("ps_4_0"))?);
    }
    Ok(PROGRAMS.get_or_init(|| all))
}

/// Where something is drawn, in pixels: left, top, width, height.
pub type Area = [f32; 4];
#[repr(C)]
struct Numbers {
    part: [f32; 4],
    tap: [f32; 2],
    scale: f32,
    knee: f32,
}

pub fn texture(d: &D3D11Context, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut made = None;
    unsafe { d.device.CreateTexture2D(desc, None, Some(&mut made))? };
    Ok(made.expect("CreateTexture2D returned no texture"))
}
pub fn description(w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}
pub fn size_of_texture(t: &ID3D11Texture2D) -> (u32, u32) {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe { t.GetDesc(&mut d) };
    (d.Width, d.Height)
}

/// A picture that can be drawn into (`format`: None = the texture's own).
pub fn view(d: &D3D11Context, t: &ID3D11Texture2D, format: Option<DXGI_FORMAT>) -> Result<ID3D11RenderTargetView> {
    let desc = format.map(|format| D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
    });
    let mut made = None;
    unsafe {
        let desc = desc.as_ref().map(|d| d as *const _);
        d.device.CreateRenderTargetView(t, desc, Some(&mut made))?;
    }
    Ok(made.expect("CreateRenderTargetView returned no view"))
}

/// The two planes of an NV12 or P010 texture.
pub struct Planes {
    pub texture: ID3D11Texture2D,
    luma: ID3D11RenderTargetView,
    chroma: ID3D11RenderTargetView,
    /// Where the picture was drawn last: everything outside of it is black already.
    filled: std::cell::Cell<Option<Area>>,
}
impl Planes {
    pub fn new(d: &D3D11Context, w: u32, h: u32, ten_bits: bool) -> Result<Self> {
        let (whole, luma, chroma) = if ten_bits {
            (DXGI_FORMAT_P010, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM)
        } else {
            (DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM)
        };
        let texture = texture(d, &description(w, h, whole, D3D11_BIND_RENDER_TARGET))?;
        let (luma, chroma) = (view(d, &texture, Some(luma))?, view(d, &texture, Some(chroma))?);
        Ok(Self { texture, luma, chroma, filled: Default::default() })
    }
}

pub struct Shader {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: Vec<ID3D11PixelShader>,
    numbers: ID3D11Buffer,
    smooth: ID3D11SamplerState,
    over: ID3D11BlendState,
    blended: std::cell::Cell<bool>,
}
impl Shader {
    pub fn new(d: &D3D11Context) -> Result<Self> {
        let programs = programs()?;
        // SAFETY: plain object creation; every result is checked.
        unsafe {
            let mut vertex = None;
            d.device.CreateVertexShader(&programs[0], None, Some(&mut vertex))?;
            let mut pixel = Vec::new();
            for code in &programs[1..] {
                let mut one = None;
                d.device.CreatePixelShader(code, None, Some(&mut one))?;
                pixel.push(one.expect("pixel shader"));
            }
            let mut numbers = None;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<Numbers>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            d.device.CreateBuffer(&desc, None, Some(&mut numbers))?;
            let mut smooth = None;
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                ..Default::default()
            };
            d.device.CreateSamplerState(&desc, Some(&mut smooth))?;
            let mut over = None;
            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            d.device.CreateBlendState(&desc, Some(&mut over))?;
            Ok(Self {
                over: over.expect("blend state"),
                blended: Default::default(),
                device: d.device.clone(),
                context: d.context.clone(),
                vertex: vertex.expect("vertex shader"),
                pixel,
                numbers: numbers.expect("buffer"),
                smooth: smooth.expect("sampler"),
            })
        }
    }

    /// The whole of `from` onto an encoder's picture, at `area` of it with black around. `white`: how bright ordinary
    /// white is in HDR. `hdr`: the planes are P010.
    pub fn onto_planes(&self, from: &ID3D11Texture2D, white: f32, to: &Planes, area: Area, hdr: bool) -> Result<()> {
        let light = Light::of(from, white);
        if to.filled.replace(Some(area)) != Some(area) {
            let (black, grey) = if hdr { (64. * 64. / 65535., 512. * 64. / 65535.) } else { (16. / 255., 128. / 255.) };
            unsafe {
                self.context.ClearRenderTargetView(&to.luma, &[black, 0., 0., 0.]);
                self.context.ClearRenderTargetView(&to.chroma, &[grey, grey, 0., 0.]);
            }
        }
        let (draw, scale) = match (light, hdr) {
            (Light::Sdr, false) => (Draw::Sdr, 1.),
            (Light::Sdr, true) => (Draw::Lit, white / 10_000.),
            (Light::Hdr { white }, false) => (Draw::Bent, 80. / white),
            (Light::Hdr { .. }, true) => (Draw::Hdr, 80. / 10_000.),
        };
        let source = self.source(from)?;
        let half = area.map(|v| v / 2.);
        self.draw(&source, size_of_texture(from), draw as usize, scale, &to.luma, area);
        self.draw(&source, size_of_texture(from), draw as usize + 1, scale, &to.chroma, half);
        self.done();
        Ok(())
    }
    /// The whole of `from` into a part of another picture. `into`: the light that picture has; ordinary white becomes
    /// its white, so an SDR screen beside an HDR one looks as it does on the desk.
    pub fn into_part(
        &self,
        from: &ID3D11Texture2D,
        light: Light,
        to: &ID3D11RenderTargetView,
        into: Light,
        area: Area,
    ) -> Result<()> {
        let (draw, scale) = match (light, into) {
            (Light::Sdr, Light::Sdr) => (Draw::Copy, 1.),
            (Light::Sdr, Light::Hdr { white }) => (Draw::CopyLit, white / 80.),
            (Light::Hdr { white }, Light::Sdr) => (Draw::CopyBent, 80. / white),
            (Light::Hdr { white: own }, Light::Hdr { white }) => (Draw::Copy, white / own),
        };
        let source = self.source(from)?;
        self.draw(&source, size_of_texture(from), draw as usize, scale, to, area);
        self.done();
        Ok(())
    }
    /// A layer (8 bits, sRGB, premultiplied) of the same size over a picture of an HDR screen.
    pub fn lay_over(&self, layer: &ID3D11Texture2D, white: f32, to: &ID3D11RenderTargetView) -> Result<()> {
        let (w, h) = size_of_texture(layer);
        let source = self.source(layer)?;
        self.blended.set(true);
        self.draw(&source, (w, h), Draw::Layer as usize, white / 80., to, [0., 0., w as f32, h as f32]);
        self.blended.set(false);
        self.done();
        Ok(())
    }
    pub fn fill(&self, to: &ID3D11RenderTargetView, colour: [f32; 4]) {
        unsafe { self.context.ClearRenderTargetView(to, &colour) };
    }

    fn source(&self, from: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
        let mut made = None;
        unsafe { self.device.CreateShaderResourceView(from, None, Some(&mut made))? };
        Ok(made.expect("CreateShaderResourceView returned no view"))
    }
    fn draw(
        &self,
        source: &ID3D11ShaderResourceView,
        (w, h): (u32, u32),
        pixel: usize,
        scale: f32,
        to: &ID3D11RenderTargetView,
        area: Area,
    ) {
        let [x, y, aw, ah] = area;
        // more than one and a half pixels into one: a single smooth sample would leave some of them out
        let tap = |from: u32, to: f32| if from as f32 / to > 1.5 { 0.25 / to } else { 0. };
        let (tx, ty) = (tap(w, aw), tap(h, ah));
        // halving is exactly what one smooth sample does
        let halved = |from: u32, to: f32| (from as f32 / to - 2.).abs() < 0.01;
        let tap = if halved(w, aw) && halved(h, ah) { [0., 0.] } else { [tx, ty] };
        // `read` asks for the first one only
        let tap = if tap[0] == 0. && tap[1] != 0. { [1e-9, tap[1]] } else { tap };
        let numbers = Numbers { part: [0., 0., 1., 1.], tap, scale, knee: 0.8 };
        let c = &self.context;
        // SAFETY: everything set here lives until `done`; the state a drawing needs is set whole, others (Direct2D)
        // leave theirs behind.
        unsafe {
            c.UpdateSubresource(&self.numbers, 0, None, (&numbers as *const Numbers).cast(), 0, 0);
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.VSSetConstantBuffers(0, Some(&[Some(self.numbers.clone())]));
            c.HSSetShader(None, None);
            c.DSSetShader(None, None);
            c.GSSetShader(None, None);
            c.PSSetShader(&self.pixel[pixel], None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.numbers.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: x,
                TopLeftY: y,
                Width: aw,
                Height: ah,
                MinDepth: 0.,
                MaxDepth: 1.,
            }]));
            c.OMSetBlendState(self.blended.get().then_some(&self.over), None, u32::MAX);
            c.OMSetDepthStencilState(None, 0);
            c.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            c.PSSetShaderResources(0, Some(&[Some(source.clone())]));
            c.Draw(3, 0);
        }
    }
    fn done(&self) {
        unsafe {
            self.context.OMSetRenderTargets(None, None);
            self.context.OMSetBlendState(None, None, u32::MAX);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: u32 = 64;
    const WHITE: f32 = 203.;

    /// A 16-bit float; enough for the numbers here (none too small for its exponent).
    fn half(v: f32) -> u16 {
        if v == 0. {
            return 0;
        }
        let bits = v.to_bits();
        ((bits >> 16 & 0x8000) as i32 + (((bits >> 23 & 0xff) as i32 - 112) << 10) + (bits >> 13 & 0x3ff) as i32) as u16
    }
    /// One colour, as a screen in HDR mode (`light`: 1.0 = 80 nits) or an ordinary one gives it.
    fn lit(d: &D3D11Context, light: [f32; 3]) -> ID3D11Texture2D {
        let t = texture(d, &description(W, W, HDR_FORMAT, D3D11_BIND_SHADER_RESOURCE)).unwrap();
        let [r, g, b] = light.map(half);
        let px = vec![[r, g, b, half(1.)]; (W * W) as usize];
        unsafe { d.context.UpdateSubresource(&t, 0, None, px.as_ptr().cast(), W * 8, 0) };
        t
    }
    fn plain(d: &D3D11Context, bgra: u32) -> ID3D11Texture2D {
        let desc = description(W, W, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE);
        let t = texture(d, &desc).unwrap();
        let px = vec![bgra; (W * W) as usize];
        unsafe { d.context.UpdateSubresource(&t, 0, None, px.as_ptr().cast(), W * 4, 0) };
        t
    }
    /// The bytes of the middle row, then those of the chroma's.
    fn rows(d: &D3D11Context, t: &ID3D11Texture2D) -> (Vec<u8>, Vec<u8>) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { t.GetDesc(&mut desc) };
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let staging = texture(d, &desc).unwrap();
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            d.context.CopyResource(&staging, t);
            d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let row = |y: u32| {
                let at = (m.pData as *const u8).add((y * m.RowPitch) as usize);
                std::slice::from_raw_parts(at, m.RowPitch as usize).to_vec()
            };
            let planes = matches!(desc.Format, DXGI_FORMAT_NV12 | DXGI_FORMAT_P010);
            let found = (row(W / 2), if planes { row(W + W / 4) } else { Vec::new() });
            d.context.Unmap(&staging, 0);
            found
        }
    }
    /// Luma, blue and red difference, in the clip's own numbers.
    fn yuv(d: &D3D11Context, from: &ID3D11Texture2D, hdr: bool) -> [i32; 3] {
        let planes = Planes::new(d, W, W, hdr).unwrap();
        Shader::new(d).unwrap().onto_planes(from, WHITE, &planes, [0., 0., W as f32, W as f32], hdr).unwrap();
        let (y, c) = rows(d, &planes.texture);
        let ten = |b: &[u8], i: usize| (u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) >> 6) as i32;
        if hdr {
            [ten(&y, 20), ten(&c, 20), ten(&c, 21)]
        } else {
            [y[20] as i32, c[20] as i32, c[21] as i32]
        }
    }
    fn near(found: [i32; 3], wanted: [i32; 3], by: i32) {
        assert!(found.iter().zip(wanted).all(|(f, w)| (f - w).abs() <= by), "{found:?} instead of {wanted:?}");
    }

    /// The numbers of BT.2100: 203 nits are 58.1 % of the PQ signal, 1000 nits 75.2 %, 10000 all of it.
    #[test]
    fn hdr_light_becomes_pq() {
        let d = D3D11Context::new(-1).unwrap();
        let nits = |n: f32| lit(&d, [n / 80.; 3]);
        near(yuv(&d, &nits(203.), true), [573, 512, 512], 2);
        near(yuv(&d, &nits(1000.), true), [723, 512, 512], 2);
        near(yuv(&d, &nits(10_000.), true), [940, 512, 512], 2);
        near(yuv(&d, &nits(0.), true), [64, 512, 512], 1);
        // an ordinary window between them is as bright as its white
        near(yuv(&d, &plain(&d, 0xffff_ffff), true), [573, 512, 512], 2);
        // pure red of 100 nits (BT.709): 62.7, 6.9 and 1.6 nits of the primaries of BT.2020
        near(yuv(&d, &lit(&d, [100. / 80., 0., 0.]), true), [341, 446, 601], 2);
    }
    #[test]
    fn hdr_light_is_bent_into_an_ordinary_clip() {
        let d = D3D11Context::new(-1).unwrap();
        let level = |part: f32| yuv(&d, &lit(&d, [part * WHITE / 80.; 3]), false);
        near(level(0.), [16, 128, 128], 1);
        // below the knee the same as an ordinary screen's
        near(level(0.2159), yuv(&d, &plain(&d, 0xff80_8080), false), 1);
        let (white, bright, sun) = (level(1.)[0], level(4.)[0], level(40.)[0]);
        assert!((225..=235).contains(&white), "white is {white}");
        assert!(white < bright && bright <= sun && sun <= 235, "{white} {bright} {sun}");
        // the hue of a very bright red stays
        let [y, u, v] = yuv(&d, &lit(&d, [20., 0., 0.]), false);
        near([y, u, v], yuv(&d, &plain(&d, 0xffff_0000), false), 3);
    }
    #[test]
    fn screens_of_both_kinds_meet_at_white() {
        let d = D3D11Context::new(-1).unwrap();
        let shader = Shader::new(&d).unwrap();
        let area = [0., 0., W as f32, W as f32];
        let part = |from: &ID3D11Texture2D, own: f32, into: Light| {
            let bind = D3D11_BIND_FLAG(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0);
            let whole = texture(&d, &description(W, W, into.format(), bind)).unwrap();
            shader.into_part(from, Light::of(from, own), &view(&d, &whole, None).unwrap(), into, area).unwrap();
            let row = rows(&d, &whole).0;
            match into {
                Light::Sdr => row[40] as f32,
                Light::Hdr { .. } => {
                    let h = u16::from_le_bytes([row[80], row[81]]) as u32;
                    f32::from_bits((((h >> 10) + 112) << 23) | ((h & 0x3ff) << 13))
                }
            }
        };
        let hdr = Light::Hdr { white: WHITE };
        let white = plain(&d, 0xffff_ffff);
        assert!((part(&white, 0., hdr) - WHITE / 80.).abs() < 0.01);
        assert!((part(&lit(&d, [5.; 3]), 400., hdr) - WHITE / 80.).abs() < 0.01, "another screen's own white");
        assert_eq!(part(&white, 0., Light::Sdr), 255.);
        assert!((245. ..=255.).contains(&part(&lit(&d, [WHITE / 80.; 3]), WHITE, Light::Sdr)));

        // half of a white layer over darkness, in light
        let below = texture(&d, &description(W, W, HDR_FORMAT, D3D11_BIND_RENDER_TARGET)).unwrap();
        let target = view(&d, &below, None).unwrap();
        shader.fill(&target, [0., 0., 0., 1.]);
        shader.lay_over(&plain(&d, 0x8080_8080), WHITE, &target).unwrap();
        let row = rows(&d, &below).0;
        let h = u16::from_le_bytes([row[80], row[81]]) as u32;
        let light = f32::from_bits((((h >> 10) + 112) << 23) | ((h & 0x3ff) << 13));
        assert!((light - WHITE / 80. * 128. / 255.).abs() < 0.02, "{light}");
    }
}
