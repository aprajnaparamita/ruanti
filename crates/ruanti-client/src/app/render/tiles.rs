//! The array textures of node tiles on the GPU.
use crate::gpu::{RenderStats, TileLayer};
use crate::texarray::{TextureFilter, mip_levels};
use bevy::platform::collections::HashMap;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use glam::UVec2;

struct Array {
    texture: Texture,
    view: TextureView,
    size: UVec2,
    /// Layers of the texture.
    capacity: u32,
    mips: u32,
    /// Layers below this have been written.
    filled: u32,
}

/// The largest number of layers we make an array texture with, given the GPU's limit. WebGL
/// takes a texture with one layer for a plain 2D texture, and a square one with six layers
/// for a cube; powers of two from 2 up are neither, so only those are used.
fn usable_layers(limit: u32) -> u32 {
    let limit = limit.max(2);
    if limit.is_power_of_two() { limit } else { limit.next_power_of_two() / 2 }
}

/// Array, clamp u, clamp v.
pub type TileKey = (u16, bool, bool);

pub struct Tiles {
    pub layout: BindGroupLayoutDescriptor,
    arrays: Vec<Option<Array>>,
    samplers: HashMap<(bool, bool), Sampler>,
    groups: HashMap<TileKey, BindGroup>,
    filter: TextureFilter,
    max_layers: u32,
}

impl Tiles {
    pub fn new(device: &RenderDevice) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "node tiles",
            &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        );
        Tiles {
            layout,
            arrays: Vec::new(),
            samplers: HashMap::default(),
            groups: HashMap::default(),
            filter: TextureFilter::default(),
            max_layers: usable_layers(device.limits().max_texture_array_layers),
        }
    }

    /// Layers one array can have.
    pub fn max_layers(&self) -> u32 {
        self.max_layers
    }

    /// A change of filter needs new samplers. Mipmaps of textures that exist do not change:
    /// the game sends the tiles again after `ResetTiles` for that.
    pub fn set_filter(&mut self, filter: TextureFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.samplers.clear();
            self.groups.clear();
        }
    }

    pub fn reset(&mut self) {
        self.arrays.clear();
        self.groups.clear();
    }

    fn capacity_for(&self, layers: u32) -> u32 {
        layers.max(2).next_power_of_two().min(self.max_layers)
    }

    fn make(&self, device: &RenderDevice, size: UVec2, capacity: u32) -> Array {
        let mips = if self.filter.mip_map { mip_levels(size) } else { 1 };
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("node tiles"),
            size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: capacity },
            mip_level_count: mips,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        });
        Array { texture, view, size, capacity, mips, filled: 0 }
    }

    pub fn apply(
        &mut self,
        layers: Vec<TileLayer>,
        totals: &[(u16, u32)],
        device: &RenderDevice,
        queue: &RenderQueue,
        encoder: &mut CommandEncoder,
        stats: &mut RenderStats,
    ) {
        // Make or enlarge the textures first, so that every layer has a place.
        for &(id, total) in totals {
            let Some(size) = layers.iter().find(|l| l.at.array == id).map(|l| l.size) else {
                continue;
            };
            let at = id as usize;
            if self.arrays.len() <= at {
                self.arrays.resize_with(at + 1, || None);
            }
            let wanted = self.capacity_for(total);
            match &self.arrays[at] {
                Some(old) if old.capacity >= total.min(wanted) && old.size == size => {}
                Some(old) if old.size == size => {
                    let mut new = self.make(device, size, wanted.max(old.capacity));
                    // Only what was written before: the layers of this batch are written to
                    // the new texture before this copy runs, and must not be covered by it.
                    for mip in 0..old.mips.min(new.mips) {
                        let source = |texture| TexelCopyTextureInfo {
                            texture,
                            mip_level: mip,
                            origin: Origin3d::ZERO,
                            aspect: TextureAspect::All,
                        };
                        if old.filled > 0 {
                            encoder.copy_texture_to_texture(
                                source(&old.texture),
                                source(&new.texture),
                                Extent3d {
                                    width: (size.x >> mip).max(1),
                                    height: (size.y >> mip).max(1),
                                    depth_or_array_layers: old.filled,
                                },
                            );
                        }
                    }
                    new.filled = old.filled;
                    self.arrays[at] = Some(new);
                    self.groups.retain(|key, _| key.0 != id);
                }
                _ => {
                    self.arrays[at] = Some(self.make(device, size, wanted));
                    self.groups.retain(|key, _| key.0 != id);
                }
            }
        }

        for layer in layers {
            let Some(Some(array)) = self.arrays.get_mut(layer.at.array as usize) else {
                continue;
            };
            let index = layer.at.layer as u32;
            if index >= array.capacity || layer.size != array.size {
                continue;
            }
            for (mip, data) in layer.mips.iter().enumerate().take(array.mips as usize) {
                let (w, h) = ((array.size.x >> mip).max(1), (array.size.y >> mip).max(1));
                if data.len() != (w * h * 4) as usize {
                    break;
                }
                queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &array.texture,
                        mip_level: mip as u32,
                        origin: Origin3d { x: 0, y: 0, z: index },
                        aspect: TextureAspect::All,
                    },
                    data,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                    },
                    Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
                stats.uploaded_bytes += data.len() as u64;
            }
            array.filled = array.filled.max(index + 1);
        }
    }

    /// Makes the bind groups that the frame's draw calls will ask for.
    pub fn prepare(
        &mut self,
        wanted: impl Iterator<Item = TileKey>,
        device: &RenderDevice,
        cache: &PipelineCache,
    ) {
        let layout = cache.get_bind_group_layout(&self.layout);
        for key in wanted {
            if self.groups.contains_key(&key) {
                continue;
            }
            let Some(Some(array)) = self.arrays.get(key.0 as usize) else {
                continue;
            };
            let filter = self.filter;
            let sampler = self.samplers.entry((key.1, key.2)).or_insert_with(|| {
                let wrap = |clamp| if clamp { AddressMode::ClampToEdge } else { AddressMode::Repeat };
                let smooth = filter.bilinear || filter.trilinear;
                device.create_sampler(&SamplerDescriptor {
                    label: Some("node tiles"),
                    address_mode_u: wrap(key.1),
                    address_mode_v: wrap(key.2),
                    // Magnified textures stay sharp whatever the filter: it is pixel art.
                    mag_filter: FilterMode::Nearest,
                    min_filter: if smooth { FilterMode::Linear } else { FilterMode::Nearest },
                    mipmap_filter: if filter.trilinear {
                        MipmapFilterMode::Linear
                    } else {
                        MipmapFilterMode::Nearest
                    },
                    ..Default::default()
                })
            });
            let group = device.create_bind_group(
                "node tiles",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&array.view) },
                    BindGroupEntry { binding: 1, resource: BindingResource::Sampler(sampler) },
                ],
            );
            self.groups.insert(key, group);
        }
    }

    pub fn group(&self, key: TileKey) -> Option<&BindGroup> {
        self.groups.get(&key)
    }
}
