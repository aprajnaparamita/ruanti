// Effects: sky, clouds, particles, marks and colours over the picture. A texture times a
// vertex colour times one colour per draw call, with fog by distance if the draw asks for it.
// Colours are display values from start to end, as in the node shader.

struct Draw {
    // From the vertices' space to clip space.
    clip: mat4x4<f32>,
    // From the vertices' space to BS units relative to the camera offset.
    world: mat4x4<f32>,
    color: vec4<f32>,
    // x: 1 when fog applies. y: where it starts. z: where it is complete, both in BS units.
    fog: vec4<f32>,
    fog_color: vec4<f32>,
    // Camera position relative to the camera offset.
    eye: vec4<f32>,
}

@group(0) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) eye_vec: vec3<f32>,
}

@vertex
fn vertex(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let position = vec4<f32>(in.position, 1.0);
    out.clip = draw.clip * position;
    out.uv = in.uv;
    out.color = in.color * draw.color;
    out.eye_vec = (draw.world * position).xyz - draw.eye.xyz;
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    var col = textureSample(image, image_sampler, in.uv) * in.color;
    @if(CLIP) if (col.a < 0.5) { discard; }
    if (draw.fog.x > 0.5) {
        // Only the colour goes over to the fog; what was see-through stays so.
        let clear = clamp((draw.fog.z - length(in.eye_vec)) / (draw.fog.z - draw.fog.y), 0.0, 1.0);
        col = vec4<f32>(mix(draw.fog_color.rgb, col.rgb, clear), col.a);
    }
    return col;
}
