// The 2D layer: images, fills and text are all a texture times a vertex colour.

struct Target {
    // 2 / width, 2 / height of the picture in pixels.
    scale: vec4<f32>,
}

@group(0) @binding(0) var<uniform> surface: Target;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct VertexIn {
    // Pixels from the top left corner.
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vertex(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = vec4<f32>(
        in.position.x * surface.scale.x - 1.0,
        1.0 - in.position.y * surface.scale.y,
        0.0,
        1.0,
    );
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(image, image_sampler, in.uv) * in.color;
}
