// Changes how strong the colours of the picture are: the server's `saturation`.

struct Grade {
    // x: 1 leaves colours as they are, 0 makes them grey.
    saturation: vec4<f32>,
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var picture_sampler: sampler;
@group(1) @binding(0) var<uniform> grade: Grade;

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

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(picture, picture_sampler, in.uv, 0.0);
    // How bright the eye takes the colour to be.
    let brightness = dot(color.rgb, vec3<f32>(0.2125, 0.7154, 0.0721));
    let graded = mix(vec3<f32>(brightness), color.rgb, grade.saturation.x);
    return vec4<f32>(clamp(graded, vec3<f32>(0.0), vec3<f32>(1.0)), color.a);
}
