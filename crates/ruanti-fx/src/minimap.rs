//! The minimap: what it knows of the world, its modes, its picture and markers.
//!
//! North (+Z) is up in all pictures. A round minimap turns with the player.

use glam::{I16Vec3, IVec2, Vec2, Vec3};
use ruanti_mesh::{Image, NodeVisuals};
use ruanti_sim::math::float_to_int;
use ruanti_types::{BS, CONTENT_AIR, Color, DrawType, MapBlock, MapNode, NodeDefs, block_index};
use std::collections::HashMap;

/// Width and height of [`Minimap::image`].
pub const MINIMAP_SIZE: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MinimapKind {
    #[default]
    Off,
    /// The world from above.
    Surface,
    /// Hollow places around the player.
    Radar,
    /// A picture given by the server that moves with the player.
    Texture,
}

impl MinimapKind {
    /// From the number in the protocol. Unknown kinds show an empty map.
    pub fn from_wire(kind: u16) -> Option<Self> {
        [Self::Off, Self::Surface, Self::Radar, Self::Texture].get(kind as usize).copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MinimapMode {
    pub kind: MinimapKind,
    /// Empty for the usual text, which [`Minimap::label`] then makes up.
    pub label: String,
    /// Nodes across; pixels across for textures.
    pub size: u16,
    pub texture: String,
    /// Nodes per pixel of the texture.
    pub scale: u16,
}

/// Topmost node of a column that can be seen.
#[derive(Clone, Copy)]
struct Pixel {
    content: u16,
    param2: u8,
    height: u8,
    air_count: u8,
}

/// What the minimap keeps of a map block.
enum Column {
    /// Only air: common, and not worth 1.5 KiB.
    Air,
    Pixels(Box<[Pixel; 256]>),
}

#[derive(Clone, Copy)]
struct Scan {
    content: u16,
    param2: u8,
    height: u16,
    air_count: u16,
}

const EMPTY: Scan = Scan { content: CONTENT_AIR, param2: 0, height: 0, air_count: 0 };

/// Where the map may be seen, one entry per pixel of the image.
struct Masks {
    round: Vec<bool>,
    square: Vec<bool>,
}

/// Side of the grid on which the surface is shaded: the reference's shader takes its samples
/// of the heights this far apart.
const RELIEF_SIZE: usize = 256;

/// What the light on the surface is made of, per cell of the shading grid, without the
/// direction the light comes from: that changes whenever a round map turns.
#[derive(Default)]
struct Relief {
    /// The [`Minimap::revision`] these belong to.
    revision: Option<u32>,
    /// Heights at the middle of each cell, 0 to 1.
    heights: Vec<f32>,
    /// 1.1 times the normal of the surface, then 0.05 times the height from -1 to 1.
    lit: Vec<[f32; 4]>,
    /// The fixed light, mirrored at the surface.
    mirrored: Vec<[f32; 3]>,
    /// Brightness per cell for the light of the last picture.
    brightness: Vec<f32>,
}

pub struct Minimap {
    blocks: HashMap<I16Vec3, Column>,
    modes: Vec<MinimapMode>,
    mode: usize,
    round: bool,
    position: I16Vec3,
    /// Degrees.
    yaw: f32,
    surface_height: u16,
    masks: Masks,

    dirty: bool,
    scan: Vec<Scan>,
    image: Vec<[u8; 4]>,
    heights: Vec<u8>,
    height_size: usize,
    revision: u32,
    relief: Relief,
}

impl Minimap {
    /// The player's settings `minimap_shape_round` and `minimap_double_scan_height`, both on
    /// by default.
    pub fn new(round: bool, double_scan_height: bool) -> Self {
        let mode = |kind, size| MinimapMode { kind, size, scale: 1, ..Default::default() };
        use MinimapKind::*;
        Minimap {
            blocks: HashMap::new(),
            modes: vec![
                mode(Off, 0),
                mode(Surface, 256),
                mode(Surface, 128),
                mode(Surface, 64),
                mode(Radar, 512),
                mode(Radar, 256),
                mode(Radar, 128),
            ],
            mode: 0,
            round,
            position: I16Vec3::ZERO,
            yaw: 0.0,
            surface_height: if double_scan_height { 256 } else { 128 },
            masks: Masks { round: round_mask(), square: square_mask() },
            dirty: true,
            scan: Vec::new(),
            image: Vec::new(),
            heights: Vec::new(),
            height_size: 0,
            revision: 0,
            relief: Relief::default(),
        }
    }

    /// Takes over a new or changed block.
    pub fn update_block(&mut self, bp: I16Vec3, block: &MapBlock, defs: &NodeDefs) {
        self.blocks.insert(bp, scan_block(block, defs));
        self.dirty = true;
    }

    /// The reference keeps showing blocks that were unloaded; call this to save memory.
    pub fn remove_block(&mut self, bp: I16Vec3) {
        self.dirty |= self.blocks.remove(&bp).is_some();
    }

    /// Forgets the world, but not the modes.
    pub fn clear_blocks(&mut self) {
        self.blocks.clear();
        self.dirty = true;
    }

    /// Replaces the shapes `minimap_mask_round.png` and `minimap_mask_square.png`, of which
    /// only the transparent pixels matter. Built-in copies are used until then.
    pub fn set_masks(&mut self, round: Option<&Image>, square: Option<&Image>) {
        let mask = |image: &Image| {
            let size = image.size;
            (0..MINIMAP_SIZE * MINIMAP_SIZE)
                .map(|i| {
                    let (x, y) = ((i % MINIMAP_SIZE) as u32, (i / MINIMAP_SIZE) as u32);
                    x < size.x && y < size.y && pixel(image, x, y)[3] != 0
                })
                .collect()
        };
        if let Some(image) = round {
            self.masks.round = mask(image);
        }
        if let Some(image) = square {
            self.masks.square = mask(image);
        }
        self.dirty = true;
    }

    /// Replaces all modes, as a server may.
    pub fn set_modes(&mut self, modes: impl IntoIterator<Item = MinimapMode>, selected: usize) {
        self.modes.clear();
        self.modes.extend(
            modes.into_iter().filter(|m| m.kind != MinimapKind::Texture || !m.texture.is_empty()),
        );
        self.set_mode(selected);
    }

    /// An index out of range hides the minimap.
    pub fn set_mode(&mut self, index: usize) {
        if index >= self.modes.len() && self.modes.first().is_none_or(|m| m.kind != MinimapKind::Off)
        {
            self.modes.insert(0, MinimapMode::default());
        }
        self.mode = if index < self.modes.len() { index } else { 0 };
        self.dirty = true;
    }

    /// The next mode, past radar if the player may not use it. Returns its label.
    pub fn next_mode(&mut self, radar_allowed: bool) -> String {
        loop {
            self.set_mode(if self.mode + 1 < self.modes.len() { self.mode + 1 } else { 0 });
            if radar_allowed || self.mode == 0 || self.mode().kind != MinimapKind::Radar {
                return self.label();
            }
        }
    }

    /// Leaves radar mode after the server has forbidden it.
    pub fn leave_radar(&mut self) {
        while self.mode != 0 && self.mode().kind == MinimapKind::Radar {
            self.next_mode(false);
        }
    }

    pub fn mode(&self) -> &MinimapMode {
        &self.modes[self.mode]
    }

    pub fn is_visible(&self) -> bool {
        self.mode().kind != MinimapKind::Off
    }

    /// The text shown when a mode is selected, in English unless the server gave one.
    pub fn label(&self) -> String {
        let m = self.mode();
        let zoom = |full: u16| full.checked_div(m.size).unwrap_or(0);
        match m.kind {
            _ if !m.label.is_empty() => m.label.clone(),
            MinimapKind::Off => "Minimap hidden".into(),
            MinimapKind::Surface => format!("Minimap in surface mode, Zoom x{}", zoom(256)),
            MinimapKind::Radar => format!("Minimap in radar mode, Zoom x{}", zoom(512)),
            MinimapKind::Texture => "Minimap in texture mode".into(),
        }
    }

    pub fn is_round(&self) -> bool {
        self.round
    }
    pub fn set_round(&mut self, round: bool) {
        self.dirty |= self.round != round;
        self.round = round;
    }

    /// `position` in BS units and `yaw` in degrees, of the player.
    pub fn set_player(&mut self, position: Vec3, yaw: f32) {
        let p = float_to_int(position, BS);
        self.dirty |= p != self.position;
        self.position = p;
        self.yaw = yaw;
    }

    fn scan_height(&self) -> u16 {
        match self.mode().kind {
            MinimapKind::Surface => self.surface_height,
            MinimapKind::Radar => 32,
            _ => 0,
        }
    }

    /// Redraws [`Minimap::image`] and [`Minimap::heights`] if anything changed that they
    /// show, and returns whether it did. `texture` is asked for the picture of a texture mode.
    ///
    /// Takes a few milliseconds for the largest maps, so while walking it may be worth
    /// calling it only a few times per second.
    pub fn update(
        &mut self,
        defs: &NodeDefs,
        visuals: &NodeVisuals,
        texture: &mut dyn FnMut(&str) -> Option<Image>,
    ) -> bool {
        if !self.is_visible() || !std::mem::take(&mut self.dirty) {
            return false;
        }
        self.revision += 1;
        self.height_size = 0;
        self.heights.clear();
        self.image.clear();
        self.image.resize(MINIMAP_SIZE * MINIMAP_SIZE, [0; 4]);
        if self.mode().size == 0 {
            return true;
        }
        match self.mode().kind {
            MinimapKind::Off => {}
            MinimapKind::Texture => {
                if let Some(image) = texture(&self.mode().texture) {
                    self.draw_texture(&image);
                }
            }
            kind => {
                // The reference has no room for more either.
                let size = (self.mode().size as usize).min(MINIMAP_SIZE);
                self.scan_world(size as i32, self.scan_height() as i32);
                if kind == MinimapKind::Radar {
                    self.draw_radar(size);
                } else {
                    self.draw_surface(size, defs, visuals);
                }
            }
        }
        true
    }

    fn scan_world(&mut self, size: i32, height: i32) {
        self.scan.clear();
        self.scan.resize((size * size) as usize, EMPTY);
        let p = self.position.as_ivec3();
        let min = p - glam::IVec3::new(size / 2, height / 2, size / 2);
        let max = glam::IVec3::new(min.x + size - 1, p.y + height / 2, min.z + size - 1);
        let (block_min, block_max) = (min >> 4i32, max >> 4i32);
        // Upwards, so that higher blocks cover lower ones.
        for bz in block_min.z..=block_max.z {
            for by in block_min.y..=block_max.y {
                for bx in block_min.x..=block_max.x {
                    let Ok(bp) = I16Vec3::try_from(glam::IVec3::new(bx, by, bz)) else { continue };
                    let Some(column) = self.blocks.get(&bp) else { continue };
                    let base_y = ((by * 16).max(min.y) - min.y) as u16;
                    let (x0, x1) = ((bx * 16).max(min.x), (bx * 16 + 15).min(max.x));
                    let (z0, z1) = ((bz * 16).max(min.z), (bz * 16 + 15).min(max.z));
                    for z in z0..=z1 {
                        let row = ((z - min.z) * size - min.x) as isize;
                        let row = (row + x0 as isize) as usize;
                        let out = &mut self.scan[row..row + (x1 - x0 + 1) as usize];
                        let pixels = match column {
                            Column::Air => {
                                out.iter_mut().for_each(|o| o.air_count += 16);
                                continue;
                            }
                            Column::Pixels(p) => p,
                        };
                        let from = ((z & 15) * 16 + (x0 & 15)) as usize;
                        for (o, p) in out.iter_mut().zip(&pixels[from..]) {
                            o.air_count += p.air_count as u16;
                            if p.content != CONTENT_AIR {
                                o.content = p.content;
                                o.param2 = p.param2;
                                o.height = base_y + p.height as u16;
                            }
                        }
                    }
                }
            }
        }
    }

    fn draw_radar(&mut self, size: usize) {
        let scan = std::mem::take(&mut self.scan);
        self.draw(size, size, |x, y| {
            let air = scan[(size - 1 - y) * size + x].air_count as u32;
            [0, if air > 0 { (32 + air * 8).min(255) as u8 } else { 0 }, 0, 240]
        });
        self.scan = scan;
    }

    fn draw_surface(&mut self, size: usize, defs: &NodeDefs, visuals: &NodeVisuals) {
        let mut last = (MapNode::IGNORE, [0; 4]);
        let mut colors = HashMap::new();
        let mut color_of = |content: u16, param2: u8| {
            let node = MapNode { content, param1: 0, param2 };
            if last.0 != node {
                let color = *colors
                    .entry((content, param2))
                    .or_insert_with(|| surface_color(node, defs, visuals));
                last = (node, color);
            }
            last.1
        };
        // Rows from north to south.
        let mut pixels = Vec::with_capacity(size * size);
        self.heights.reserve(size * size);
        for row in self.scan.chunks_exact(size).rev() {
            pixels.extend(row.iter().map(|s| color_of(s.content, s.param2)));
            self.heights.extend(row.iter().map(|s| s.height as u8));
        }
        self.height_size = size;
        self.draw(size, size, |x, y| pixels[y * size + x]);
    }

    fn draw_texture(&mut self, image: &Image) {
        let mode = self.mode();
        let (size, scale) = (mode.size as i32, mode.scale.max(1) as i32);
        let dim = image.size.as_ivec2();
        let corner = IVec2::new(
            ((size - dim.x) >> 1) - self.position.x as i32 / scale,
            ((size - dim.y) >> 1) + self.position.z as i32 / scale,
        );
        self.draw(size as usize, size as usize, |x, y| {
            let p = IVec2::new(x as i32, y as i32) - corner;
            if p.cmpge(IVec2::ZERO).all() && p.cmplt(dim).all() {
                pixel(image, p.x as u32, p.y as u32)
            } else {
                [0, 0, 0, 255]
            }
        });
    }

    /// Scales a picture to the full size and cuts out the shape.
    fn draw(&mut self, width: usize, height: usize, at: impl Fn(usize, usize) -> [u8; 4]) {
        let columns = scaled_steps(width);
        let rows = scaled_steps(height);
        let mask = if self.round { &self.masks.round } else { &self.masks.square };
        let lines = self.image.as_chunks_mut::<MINIMAP_SIZE>().0.iter_mut();
        let lines = lines.zip(mask.as_chunks::<MINIMAP_SIZE>().0);
        for ((line, mask), &y) in lines.zip(&rows) {
            for ((out, &visible), &x) in line.iter_mut().zip(mask).zip(&columns) {
                if visible {
                    *out = at(x, y);
                }
            }
        }
    }

    /// RGBA, [`MINIMAP_SIZE`] squared, not turned. Empty before the first update.
    pub fn image(&self) -> &[u8] {
        bytemuck::cast_slice(&self.image)
    }

    /// Heights of the surface with their width, one byte per pixel, for the shader that
    /// shades them. Empty in other modes. Not cut to the shape.
    pub fn heights(&self) -> (&[u8], usize) {
        (&self.heights, self.height_size)
    }

    /// Increases whenever the image changes.
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// Degrees to turn the map and its frame `minimap_overlay_round.png` (or `_square`),
    /// counterclockwise.
    pub fn map_rotation(&self) -> f32 {
        if self.round { 360.0 - self.yaw } else { 0.0 }
    }

    /// Degrees to turn `player_marker.png`, which covers the whole map, counterclockwise.
    pub fn player_rotation(&self) -> f32 {
        if self.round { 0.0 } else { self.yaw }
    }

    /// `yawVec` of the shader that shades the surface.
    pub fn yaw_vector(&self) -> Vec3 {
        if self.round {
            let (s, c) = self.yaw.to_radians().sin_cos();
            Vec3::new(c, s, 1.0)
        } else {
            Vec3::new(1.0, 0.0, 1.0)
        }
    }

    /// Centres of the markers of objects at these world positions (BS units), for objects
    /// with the property `show_on_minimap`. Results are fractions of the map's rectangle,
    /// (0, 0) being its top left corner. Draw `object_marker_red.png` there, not turned, 0.05
    /// of the width in size.
    pub fn markers(&self, objects: impl IntoIterator<Item = Vec3>, out: &mut Vec<Vec2>) {
        out.clear();
        let size = self.mode().size as i32;
        if !self.is_visible() || size == 0 {
            return;
        }
        let height = self.scan_height() as i32;
        let corner = self.position.as_ivec3() - glam::IVec3::new(size / 2, height / 2, size / 2);
        let mask = if self.round { &self.masks.round } else { &self.masks.square };
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        for object in objects {
            let p = float_to_int(object, BS).as_ivec3() - corner;
            let inside = |v: i32, max: i32| (0..=max).contains(&v);
            if !(inside(p.x, size) && inside(p.y, height) && inside(p.z, size)) {
                continue;
            }
            let full = MINIMAP_SIZE as f32;
            let x = (p.x as f32 / size as f32 * full) as usize;
            let z = (p.z as f32 / size as f32 * full) as usize;
            if x >= MINIMAP_SIZE || z >= MINIMAP_SIZE || !mask[z * MINIMAP_SIZE + x] {
                continue;
            }
            let mut at = Vec2::new(x as f32 / full - 0.5, 1.0 - z as f32 / full - 0.5);
            if self.round {
                at = Vec2::new(at.x * cos - at.y * sin, at.x * sin + at.y * cos);
            }
            out.push(at + 0.5);
        }
    }

    /// The map with north up, shaded like the reference's shader does for the way the player
    /// faces now, without frame and markers: turn it by [`Minimap::map_rotation`] when
    /// drawing. RGBA, `side` squared.
    ///
    /// A round map is lit from another side whenever the player turns. What does not depend
    /// on that is kept from call to call, so making the picture again for a new yaw takes a
    /// fraction of a millisecond per 256 pixels of `side`.
    pub fn picture(&mut self, side: usize, out: &mut Vec<u8>) {
        out.clear();
        out.resize(side * side * 4, 0);
        if self.image.is_empty() || side == 0 {
            return;
        }
        let shaded = self.height_size > 0;
        if shaded {
            if self.relief.revision != Some(self.revision) {
                self.update_relief();
            }
            let light = self.yaw_vector();
            let relief = &mut self.relief;
            relief.brightness.clear();
            relief.brightness.extend(relief.lit.iter().zip(&relief.mirrored).map(|(l, m)| {
                let diffuse = light.x * l[0] + light.y * l[1] + light.z * l[2];
                let specular = light.x * m[0] + light.y * m[1] + light.z * m[2];
                diffuse + l[3] + 0.5 * specular.clamp(0.0, 1.0)
            }));
        }
        // Which pixel of the image and which cell of the grid lie under the middle of each
        // pixel of the picture.
        let under = |full: usize| -> Vec<usize> {
            (0..side).map(|v| ((v as f32 + 0.5) / side as f32 * full as f32) as usize).collect()
        };
        let (texels, cells) = (under(MINIMAP_SIZE), under(RELIEF_SIZE));
        let rows = out.chunks_exact_mut(side * 4).zip(texels.iter().zip(&cells));
        for (row, (&texel_y, &cell_y)) in rows {
            let line = &self.image[texel_y * MINIMAP_SIZE..][..MINIMAP_SIZE];
            let brightness: &[f32] = if shaded {
                &self.relief.brightness[cell_y * RELIEF_SIZE..][..RELIEF_SIZE]
            } else {
                &[]
            };
            let pixels = row.as_chunks_mut::<4>().0.iter_mut();
            for (out, (&texel_x, &cell_x)) in pixels.zip(texels.iter().zip(&cells)) {
                let base = line[texel_x];
                if base[3] == 0 {
                    continue;
                }
                *out = base;
                if let Some(&brightness) = brightness.get(cell_x) {
                    for (o, b) in out.iter_mut().zip(base).take(3) {
                        *o = (b as f32 * brightness + 0.5) as u8;
                    }
                }
            }
        }
    }

    /// Works out the parts of [`Minimap::shade`] that stay the same while the light turns,
    /// for the middle of every cell of the grid.
    fn update_relief(&mut self) {
        const N: usize = RELIEF_SIZE;
        let mut relief = std::mem::take(&mut self.relief);
        relief.revision = Some(self.revision);
        relief.heights.clear();
        relief.heights.extend((0..N * N).map(|i| {
            let middle = Vec2::new((i % N) as f32 + 0.5, (i / N) as f32 + 0.5);
            self.height_at(middle / N as f32)
        }));
        // The neighbours of a cell are one step of the shader away; past the edge the
        // heights begin again, as in `height_at`.
        let heights = &relief.heights;
        let h = |x: usize, y: usize| heights[(y % N) * N + x % N];
        let from = Vec3::new(0.0, 0.75, 1.0).normalize();
        relief.lit.clear();
        relief.mirrored.clear();
        for y in 0..N {
            for x in 0..N {
                let (left, right, below, above) = (x + N - 1, x + 1, y + N - 1, y + 1);
                let (tl, t, tr) = (h(left, above), h(x, above), h(right, above));
                let (bl, b, br) = (h(left, below), h(x, below), h(right, below));
                let (l, r) = (h(left, y), h(right, y));
                let dx = (tr + 2.0 * r + br) - (tl + 2.0 * l + bl);
                let dy = (bl + 2.0 * b + br) - (tl + 2.0 * t + tr);
                let bump = Vec3::new(dx, dy, 0.1).normalize();
                let height = 2.0 * h(x, y) - 1.0;
                relief.lit.push([1.1 * bump.x, 1.1 * bump.y, 1.1 * bump.z, 0.05 * height]);
                relief.mirrored.push((from - 2.0 * bump.dot(from) * bump).to_array());
            }
        }
        self.relief = relief;
    }

    /// The finished map without frame and markers: turned, and shaded like the reference's
    /// shader does. For clients without a shader of their own; costs far more than drawing
    /// [`Minimap::image`] on the graphics card. RGBA, `size` squared.
    pub fn render(&self, size: usize, out: &mut Vec<u8>) {
        out.clear();
        out.resize(size * size * 4, 0);
        if self.image.is_empty() || size == 0 {
            return;
        }
        let light = self.yaw_vector();
        let (sin, cos) = if self.round { self.yaw.to_radians().sin_cos() } else { (0.0, 1.0) };
        let shaded = self.height_size > 0;
        for (i, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = |v: usize| (v as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let (x, y) = (at(i % size), -at(i / size));
            let (x, y) = (x * cos - y * sin, x * sin + y * cos);
            if x.abs() >= 1.0 || y.abs() >= 1.0 {
                continue;
            }
            let uv = Vec2::new((x + 1.0) * 0.5, (1.0 - y) * 0.5);
            let texel = uv * MINIMAP_SIZE as f32;
            let base = self.image[texel.y as usize * MINIMAP_SIZE + texel.x as usize];
            if base[3] == 0 {
                continue;
            }
            let brightness = if shaded { self.shade(uv, light) } else { 1.0 };
            for (o, b) in out.iter_mut().zip(base) {
                *o = (b as f32 * brightness + 0.5) as u8;
            }
            out[3] = base[3];
        }
    }

    fn height_at(&self, uv: Vec2) -> f32 {
        let size = self.height_size;
        let p = uv * size as f32 - 0.5;
        let (corner, f) = (p.floor(), p - p.floor());
        let wrap = |v: f32| (v as i32).rem_euclid(size as i32) as usize;
        let at = |x: f32, y: f32| self.heights[wrap(y) * size + wrap(x)] as f32 / 255.0;
        let row = |y: f32| at(corner.x, y) * (1.0 - f.x) + at(corner.x + 1.0, y) * f.x;
        row(corner.y) * (1.0 - f.y) + row(corner.y + 1.0) * f.y
    }

    fn shade(&self, uv: Vec2, light: Vec3) -> f32 {
        const STEP: f32 = 1.0 / 256.0;
        let h = |x: f32, y: f32| self.height_at(uv + Vec2::new(x, y) * STEP);
        let (tl, t, tr) = (h(-1.0, 1.0), h(0.0, 1.0), h(1.0, 1.0));
        let (bl, b, br) = (h(-1.0, -1.0), h(0.0, -1.0), h(1.0, -1.0));
        let (l, r) = (h(-1.0, 0.0), h(1.0, 0.0));
        let dx = (tr + 2.0 * r + br) - (tl + 2.0 * l + bl);
        let dy = (bl + 2.0 * b + br) - (tl + 2.0 * t + tr);
        let bump = Vec3::new(dx, dy, 0.1).normalize();
        let height = 2.0 * h(0.0, 0.0) - 1.0;
        let from = Vec3::new(0.0, 0.75, 1.0).normalize();
        let reflected = from - 2.0 * bump.dot(from) * bump;
        let specular = reflected.dot(light).clamp(0.0, 1.0);
        1.1 * light.dot(bump) + 0.05 * height + 0.5 * specular
    }
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
    let i = y as usize * image.size.x as usize + x as usize;
    image.pixels.get(i).map_or([0; 4], |c| c.rgba())
}

fn scan_block(block: &MapBlock, defs: &NodeDefs) -> Column {
    if block.nodes.iter().all(|n| n.content == CONTENT_AIR) {
        return Column::Air;
    }
    let mut pixels =
        Box::new([Pixel { content: CONTENT_AIR, param2: 0, height: 0, air_count: 0 }; 256]);
    let mut last = (CONTENT_AIR, true);
    for z in 0..16 {
        for x in 0..16 {
            let pixel = &mut pixels[z * 16 + x];
            let mut found = false;
            for y in (0..16).rev() {
                let n = block.nodes[block_index(x, y, z)];
                if n.content != last.0 {
                    last = (n.content, defs.get(n.content).drawtype == DrawType::Airlike);
                }
                if last.1 {
                    pixel.air_count += 1;
                } else if !found {
                    found = true;
                    pixel.content = n.content;
                    pixel.param2 = n.param2;
                    pixel.height = y as u8;
                }
            }
        }
    }
    Column::Pixels(pixels)
}

fn surface_color(n: MapNode, defs: &NodeDefs, visuals: &NodeVisuals) -> [u8; 4] {
    let def = defs.get(n.content);
    let visual = visuals.get(n.content);
    let (tile, overlay) = (&def.tiles[0], &def.overlay_tiles[0]);
    let own = if overlay.name.is_empty() { tile.color } else { overlay.color };
    let color = own.unwrap_or_else(|| visual.node_color(n.param2));
    let texture = visual.minimap_color;
    let f = |a: u8, b: u8| (a as u32 * b as u32 / 255) as u8;
    Color::argb(240, f(color.r(), texture.r()), f(color.g(), texture.g()), f(color.b(), texture.b()))
        .rgba()
}

/// Which source pixel each of the 512 pixels shows.
fn scaled_steps(size: usize) -> Vec<usize> {
    let (step, mut at) = if MINIMAP_SIZE.is_multiple_of(size) {
        (size as f32 / MINIMAP_SIZE as f32, 0.0f32)
    } else {
        ((size - 1) as f32 / (MINIMAP_SIZE - 1) as f32, 0.5)
    };
    (0..MINIMAP_SIZE)
        .map(|_| {
            let i = (at as usize).min(size - 1);
            at += step;
            i
        })
        .collect()
}

/// Same shape as `minimap_mask_round.png` of the reference, up to a few pixels at the rim.
fn round_mask() -> Vec<bool> {
    let square = |v: usize| (v as i32 - 256) * (v as i32 - 256);
    (0..MINIMAP_SIZE * MINIMAP_SIZE)
        .map(|i| square(i % MINIMAP_SIZE) + square(i / MINIMAP_SIZE) <= 61_740)
        .collect()
}

/// Same shape as `minimap_mask_square.png`.
fn square_mask() -> Vec<bool> {
    let inside = |v: usize| (10..=501).contains(&v);
    (0..MINIMAP_SIZE * MINIMAP_SIZE)
        .map(|i| inside(i % MINIMAP_SIZE) && inside(i / MINIMAP_SIZE))
        .collect()
}
