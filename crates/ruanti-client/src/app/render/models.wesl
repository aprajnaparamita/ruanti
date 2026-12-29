// Objects, items and the hand, drawn the way Luanti's object shader draws them: texture times
// light, darker on faces that look away from above, fog like the map. Colours are display
// values from start to end.
//
// Two kinds of mesh come here. Meshes of objects are textured with one image and may follow
// bones. Meshes of items and of nodes shown as objects are made like the map (TILES): their
// vertices name a layer of a texture array.

struct Frame {
    view_proj: mat4x4<f32>,
    // xyz: camera position relative to the camera offset.
    eye: vec4<f32>,
    // w: seconds, for animated tiles.
    camera_offset: vec4<f32>,
    // rgb: colour of daylight. w: where fog is complete, in BS units.
    day_light: vec4<f32>,
    fog_color: vec4<f32>,
    // x: fog shading parameter.
    fog: vec4<f32>,
    waving: vec4<f32>,
    wave: vec4<f32>,
}

struct Draw {
    // From the mesh's space to clip space.
    clip: mat4x4<f32>,
    // From the mesh's space to BS units relative to the camera offset.
    world: mat4x4<f32>,
    // rgb: light. a: share of daylight in it.
    color: vec4<f32>,
    // xy: scale, zw: offset of the texture coordinates.
    uv: vec4<f32>,
    // x: 1 when faces are shaded by direction. y: 1 when fog applies.
    flags: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> draw: Draw;

@if(TILES) @group(1) @binding(0) var tiles: texture_2d_array<f32>;
@if(TILES) @group(1) @binding(1) var tiles_sampler: sampler;
@if(!TILES) @group(1) @binding(0) var image: texture_2d<f32>;
@if(!TILES) @group(1) @binding(1) var image_sampler: sampler;

// Where each bone is now, as a change from the mesh at rest.
@if(!TILES) struct Bones {
    joints: array<mat4x4<f32>, 128>,
}
@if(!TILES) @group(2) @binding(0) var<uniform> bones: Bones;

@if(TILES) struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    // Low 16 bits: first array layer. Then 8 bits frame count, 8 bits frame length in 1/32 s.
    @location(3) layer: u32,
    // xyz: normal times 127.
    @location(4) normal_kind: vec4<i32>,
}
@if(!TILES) struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) joints: vec4<u32>,
    @location(5) weights: vec4<f32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) eye_vec: vec3<f32>,
    @location(3) @interpolate(flat) layer: u32,
}

// Light from lamps is a little brighter than white, as in Luanti.
const ARTIFICIAL_LIGHT: f32 = 1.04;

// How bright a face is by where it looks: the top brightest, the bottom darkest.
fn directional_ambient(normal: vec3<f32>) -> f32 {
    let v = normal * normal;
    if (normal.y < 0.0) {
        return dot(v, vec3<f32>(0.670820, 0.447213, 0.836660));
    }
    return dot(v, vec3<f32>(0.670820, 1.0, 0.836660));
}

@vertex
fn vertex(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    var position = vec4<f32>(in.position, 1.0);

    @if(TILES) var normal = vec3<f32>(in.normal_kind.xyz);
    @if(!TILES) var normal = in.normal;
    // A vertex without weights does not follow any bone.
    @if(!TILES) if (in.weights.x + in.weights.y + in.weights.z + in.weights.w > 0.0) {
        let skin = in.weights.x * bones.joints[in.joints.x]
            + in.weights.y * bones.joints[in.joints.y]
            + in.weights.z * bones.joints[in.joints.z]
            + in.weights.w * bones.joints[in.joints.w];
        position = vec4<f32>((skin * position).xyz, 1.0);
        normal = (skin * vec4<f32>(normal, 0.0)).xyz;
    }

    out.clip = draw.clip * position;
    out.uv = in.uv * draw.uv.xy + draw.uv.zw;
    out.eye_vec = frame.eye.xyz - (draw.world * position).xyz;

    // Animated tiles lie on consecutive layers; the time picks one.
    @if(TILES) let frames = (in.layer >> 16u) & 0xffu;
    @if(TILES) var layer = in.layer & 0xffffu;
    @if(TILES) if (frames > 1u) {
        let length = f32(max(in.layer >> 24u, 1u));
        layer += u32(frame.camera_offset.w * 32.0 / length) % frames;
    }
    @if(TILES) out.layer = layer;
    @if(!TILES) out.layer = 0u;

    // A normal of exactly zero means the face is not shaded; any other length counts.
    var shade = 1.0;
    let world_normal = (draw.world * vec4<f32>(normal, 0.0)).xyz;
    if (draw.flags.x > 0.5 && dot(world_normal, world_normal) > 0.0) {
        shade = directional_ambient(normalize(world_normal));
    }

    // The light holds day and night at once: alpha says how much of it is daylight, which
    // takes the colour of the sky's light.
    let light = in.color * draw.color;
    let night = 1.0 - light.a;
    var rgb = light.rgb * (light.a * frame.day_light.rgb + night * ARTIFICIAL_LIGHT) * 2.0;
    // Dark places get a little blue.
    let brightness = (rgb.r + rgb.g + rgb.b) / 3.0;
    rgb.b += max(0.0, 0.021 - abs(0.2 * brightness - 0.021) + 0.07 * brightness);
    out.color = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * shade;
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    @if(TILES) let base = textureSample(tiles, tiles_sampler, in.uv, in.layer);
    @if(!TILES) let base = textureSample(image, image_sampler, in.uv);

    @if(DISCARD_ZERO) if (base.a == 0.0) { discard; }
    @if(DISCARD_HALF) if (base.a < 0.5) { discard; }

    var col = vec4<f32>(base.rgb * in.color, 1.0);
    if (draw.flags.y > 0.5) {
        let shading = frame.fog.x;
        let clarity = clamp(shading - shading * length(in.eye_vec) / frame.day_light.w, 0.0, 1.0);
        let fog_color = frame.fog_color;
        var fog_max = max(max(fog_color.r, fog_color.g), fog_color.b);
        if (fog_max < 0.0000001) { fog_max = 1.0; }
        col = mix(fog_color * pow(fog_color / fog_max, vec4<f32>(2.0 * clarity)), col, clarity);
    }
    return vec4<f32>(col.rgb, base.a);
}
