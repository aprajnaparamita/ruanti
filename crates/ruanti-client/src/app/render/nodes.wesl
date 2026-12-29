// Map blocks, drawn the way Luanti's nodes shader draws them: texture times vertex light, fog,
// no lighting model. Colours are display values from start to end; nothing here is linear.

struct Frame {
    // From BS units relative to the camera offset to clip space.
    view_proj: mat4x4<f32>,
    // xyz: camera position relative to the camera offset. w: Luanti's animation timer, 0..10.
    eye: vec4<f32>,
    // xyz: the camera offset in BS units. w: seconds, for animated tiles.
    camera_offset: vec4<f32>,
    // rgb: colour of daylight. w: where fog is complete, in BS units.
    day_light: vec4<f32>,
    fog_color: vec4<f32>,
    // x: fog shading parameter. y: crack level, negative for none. z: frames in the crack
    // texture. w: unused.
    fog: vec4<f32>,
    // 1 or 0: waving water, leaves, plants.
    waving: vec4<f32>,
    // Water wave height, length, speed.
    wave: vec4<f32>,
}

struct Region {
    // xyz: first node of the region, relative to the camera offset, in BS units.
    // w: scale of the crack texture on the node being dug.
    origin: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> region: Region;
@group(1) @binding(0) var tiles: texture_2d_array<f32>;
@group(1) @binding(1) var tiles_sampler: sampler;
@if(CRACK) @group(2) @binding(0) var crack_texture: texture_2d<f32>;
@if(CRACK) @group(2) @binding(1) var crack_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    // rgb: light times node colour. a: share of daylight.
    @location(2) color: vec4<f32>,
    // Low 16 bits: first array layer. Then 8 bits frame count, 8 bits frame length in 1/32 s.
    @location(3) layer: u32,
    // xyz: normal times 127. w: Luanti's material type.
    @location(4) normal_kind: vec4<i32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) eye_vec: vec3<f32>,
    @location(3) @interpolate(flat) layer: u32,
}

const KIND_WAVING_LEAVES: i32 = 4;
const KIND_WAVING_PLANTS: i32 = 5;
const KIND_WAVING_LIQUID_FIRST: i32 = 7;
const KIND_WAVING_LIQUID_LAST: i32 = 9;
// Light from lamps is a little brighter than white, as in Luanti.
const ARTIFICIAL_LIGHT: f32 = 1.04;

fn smooth_curve(x: f32) -> f32 {
    return x * x * (3.0 - 2.0 * x);
}

fn triangle_wave(x: f32) -> f32 {
    return abs(fract(x + 0.5) * 2.0 - 1.0);
}

fn smooth_triangle_wave(x: f32) -> f32 {
    return smooth_curve(triangle_wave(x)) * 2.0 - 1.0;
}

// GLSL's mod, which rounds down; `%` rounds towards zero.
fn mod289(x: vec4<f32>) -> vec4<f32> {
    return x - 289.0 * floor(x / 289.0);
}

fn perm(x: vec4<f32>) -> vec4<f32> {
    return mod289(((x * 34.0) + 1.0) * x);
}

fn snoise(p: vec3<f32>) -> f32 {
    let a = floor(p);
    var d = p - a;
    d = d * d * (3.0 - 2.0 * d);
    let b = a.xxyy + vec4<f32>(0.0, 1.0, 0.0, 1.0);
    let k1 = perm(b.xyxy);
    let k2 = perm(k1.xyxy + b.zzww);
    let c = k2 + a.zzzz;
    let k3 = perm(c);
    let k4 = perm(c + 1.0);
    let o1 = fract(k3 * (1.0 / 41.0));
    let o2 = fract(k4 * (1.0 / 41.0));
    let o3 = o2 * d.z + o1 * (1.0 - d.z);
    let o4 = o3.yw * d.x + o3.xz * (1.0 - d.x);
    return o4.y * d.y + o4.x * (1.0 - d.y);
}

@vertex
fn vertex(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let kind = in.normal_kind.w;
    let wpos = region.origin.xyz + in.position;
    var pos = wpos;
    let timer = frame.eye.w;

    if (kind == KIND_WAVING_LEAVES || kind == KIND_WAVING_PLANTS) {
        let enabled = (kind == KIND_WAVING_LEAVES && frame.waving.y > 0.5)
            || (kind == KIND_WAVING_PLANTS && frame.waving.z > 0.5);
        if (enabled) {
            let t_offset = (wpos.x + wpos.y) * 0.001 + wpos.z * 0.002;
            let disp_x = (smooth_triangle_wave(timer * 23.0 + t_offset)
                + smooth_triangle_wave(timer * 11.0 + t_offset)) * 0.4;
            let disp_z = (smooth_triangle_wave(timer * 31.0 + t_offset)
                + smooth_triangle_wave(timer * 29.0 + t_offset)
                + smooth_triangle_wave(timer * 13.0 + t_offset)) * 0.5;
            if (kind == KIND_WAVING_LEAVES) {
                pos.x += disp_x;
                pos.y += disp_z * 0.1;
                pos.z += disp_z;
            } else if (in.uv.y < 0.05) {
                pos.x += disp_x;
                pos.z += disp_z;
            }
        }
        // Keeps oversized plants from fighting over depth with their neighbours.
        pos.z += fract(wpos.y * 0.1) * 0.1;
    } else if (kind >= KIND_WAVING_LIQUID_FIRST && kind <= KIND_WAVING_LIQUID_LAST
        && frame.waving.x > 0.5) {
        var wave_pos = wpos + frame.camera_offset.xyz;
        wave_pos.x /= frame.wave.y * 3.0;
        wave_pos.z /= frame.wave.y * 2.0;
        wave_pos.z += timer * frame.wave.z * 10.0;
        pos.y += (snoise(wave_pos) - 1.0) * frame.wave.x * 5.0;
    }

    out.clip = frame.view_proj * vec4<f32>(pos, 1.0);
    out.eye_vec = frame.eye.xyz - pos;
    out.uv = in.uv;

    // Animated tiles lie on consecutive layers; the time picks one.
    let frames = (in.layer >> 16u) & 0xffu;
    var layer = in.layer & 0xffffu;
    if (frames > 1u) {
        let length = f32(max(in.layer >> 24u, 1u));
        layer += u32(frame.camera_offset.w * 32.0 / length) % frames;
    }
    out.layer = layer;

    // The vertex colour holds light for day and night at once: alpha says how much of it is
    // daylight, which takes the colour of the sky's light.
    let night = 1.0 - in.color.a;
    var rgb = in.color.rgb * (in.color.a * frame.day_light.rgb + night * ARTIFICIAL_LIGHT) * 2.0;
    // Dark places get a little blue.
    let brightness = (rgb.r + rgb.g + rgb.b) / 3.0;
    rgb.b += max(0.0, 0.021 - abs(0.2 * brightness - 0.021) + 0.07 * brightness);
    out.color = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    var base = textureSample(tiles, tiles_sampler, in.uv, in.layer);

    @if(CRACK) let crack_frames = frame.fog.z;
    @if(CRACK) let crack_progress = min(frame.fog.y, crack_frames - 1.0);
    // Undo the scaling of world-aligned tiles, so that the crack covers one node.
    @if(CRACK) let scaled_uv = in.uv * region.origin.w;
    @if(CRACK) let node_uv = select(scaled_uv, fract(scaled_uv), scaled_uv > vec2<f32>(1.0));
    @if(CRACK) let crack_uv = vec2<f32>(0.0, crack_progress / crack_frames)
        + node_uv * vec2<f32>(1.0, 1.0 / crack_frames);
    @if(CRACK) let crack = textureSampleLevel(crack_texture, crack_sampler, crack_uv, 0.0);

    @if(DISCARD_ZERO) if (base.a == 0.0) { discard; }
    @if(DISCARD_HALF) if (base.a < 0.5) { discard; }

    @if(CRACK) if (crack_progress >= 0.0) { base = mix(base, crack, crack.a); }

    var col = vec4<f32>(base.rgb * in.color, 1.0);

    // Fog: far things take the colour of the sky, and on the way there the colour of a
    // brighter haze.
    let shading = frame.fog.x;
    let clarity = clamp(shading - shading * length(in.eye_vec) / frame.day_light.w, 0.0, 1.0);
    let fog_color = frame.fog_color;
    var fog_max = max(max(fog_color.r, fog_color.g), fog_color.b);
    if (fog_max < 0.0000001) { fog_max = 1.0; }
    col = mix(fog_color * pow(fog_color / fog_max, vec4<f32>(2.0 * clarity)), col, clarity);
    return vec4<f32>(col.rgb, base.a);
}
