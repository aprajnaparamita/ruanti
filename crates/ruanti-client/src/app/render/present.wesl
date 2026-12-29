// Copies the finished picture to the window.
//
// The picture holds display values, as Luanti's does. The window's texture is an sRGB one,
// which encodes what is written to it, so the values are decoded here first: the two cancel
// out and the screen shows exactly the bytes of the picture.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var picture_sampler: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> VertexOut {
    // One triangle that covers the screen.
    var out: VertexOut;
    let uv = vec2<f32>(f32(index >> 1u), f32(index & 1u)) * 2.0;
    out.clip = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(picture, picture_sampler, in.uv, 0.0).rgb;
    @if(DECODE_SRGB) return vec4<f32>(decode(color), 1.0);
    @if(!DECODE_SRGB) return vec4<f32>(color, 1.0);
}
