//! The sky and the clouds: their settings from the game, and their draw calls.
use super::FrameInfo;
use super::assets::Assets;
use crate::gpu::{Blend, Depth, FxDraw, FxFog, FxFrame, MeshLayout, Stage};
use glam::{Mat4, Vec3};
use ruanti_fx::{
    Atmosphere, AtmosphereFrame, Clouds, Fog, Sky, SkyMaterial, SkyMedia, grow_quad_indices,
    quad_index_range,
};
use ruanti_game::Game;
use ruanti_tex::TextureSource;
use ruanti_types::Color;
use std::cell::RefCell;

/// Answers the sky's questions about image files.
struct Files<'a>(RefCell<&'a mut TextureSource>);

impl SkyMedia for Files<'_> {
    fn is_known(&self, file: &str) -> bool {
        self.0.borrow().is_known_source_image(file)
    }

    fn first_row(&self, file: &str) -> Option<Vec<Color>> {
        let image = self.0.borrow_mut().get(file)?;
        let row = image.rgba.get(..image.width as usize * 4)?;
        Some(row.as_chunks::<4>().0.iter().map(|p| Color::argb(p[3], p[0], p[1], p[2])).collect())
    }
}

/// Hands the server's wishes for sky, sun, moon, stars and clouds to the atmosphere. Call it
/// again when media have arrived: the sky looks for some images by name.
pub fn apply_settings(atmosphere: &mut Atmosphere, game: &Game, source: &mut TextureSource) {
    let files = Files(RefCell::new(source));
    atmosphere.sky.set_sky(&game.sky);
    atmosphere.sky.set_sun(&game.sun, &files);
    atmosphere.sky.set_moon(&game.moon, &files);
    atmosphere.sky.set_stars(&game.stars);
    atmosphere.clouds.set_params(&game.clouds);
}

/// A colour as the factors the renderer multiplies with.
pub(super) fn color_factors(color: Color) -> [f32; 4] {
    color.rgba().map(|c| f32::from(c) / 255.0)
}

/// Draws the sky and the clouds.
#[derive(Default)]
pub struct SkyView {
    /// The stars on the GPU: the mesh, and the revision it was made from.
    stars: Option<(u32, u32)>,
    /// The same for the clouds.
    clouds: Option<(u32, u32)>,
    /// Indices for quads, as many as were needed so far.
    quads: Vec<u32>,
}

impl SkyView {
    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        self.stars = None;
        self.clouds = None;
    }

    fn quad_indices(&mut self, quads: usize) -> Vec<u32> {
        grow_quad_indices(&mut self.quads, quads);
        self.quads[..quads * 6].to_vec()
    }

    /// Adds this frame's draw calls for the sky and the clouds.
    pub fn draw(
        &mut self,
        atmosphere: &Atmosphere,
        air: &AtmosphereFrame,
        info: &FrameInfo,
        assets: &mut Assets,
        out: &mut FxFrame,
    ) {
        let camera = &info.camera;
        // The sky has no place: it is a small cube around the eye, blown up to lie between
        // the near and the far plane. Nothing of it is tested against depth.
        let around_eye = info.clip
            * Mat4::from_translation(camera.relative_position)
            * Mat4::from_scale(Vec3::splat(camera.far * 0.5));
        let sky = &atmosphere.sky;

        let vertices = sky.vertices();
        let quads = self.quad_indices(vertices.len() / 4);
        let range = out.push(bytemuck::cast_slice(vertices), quads);
        for layer in sky.layers() {
            let mut draw = FxDraw::new(Stage::Sky, 0..0);
            draw.clip = around_eye;
            if layer.material == SkyMaterial::Stars {
                let Some(color) = sky.star_color() else { continue };
                let Some(mesh) = self.star_mesh(sky, assets) else { continue };
                draw.mesh = Some(mesh);
                draw.indices = quad_index_range(&layer.quads);
                draw.clip = around_eye * Mat4::from_mat3(sky.star_rotation());
                draw.color = color_factors(color);
            } else {
                let indices = quad_index_range(&layer.quads);
                draw.indices = range.start + indices.start..range.start + indices.end;
                if let Some(name) = sky.texture(layer.material) {
                    // Without its image a textured part of the sky is not drawn at all.
                    let Some(image) = assets.image(name) else { continue };
                    draw.image = image.id;
                }
                match layer.material {
                    SkyMaterial::Skybox(_) => {
                        draw.blend = Blend::Opaque;
                        draw.linear = true;
                    }
                    SkyMaterial::Sunrise => draw.linear = true,
                    _ => {}
                }
            }
            out.draws.push(draw);
        }

        if let Some(fog) = air.cloud_fog {
            self.draw_clouds(&atmosphere.clouds, fog, info, assets, out);
        }
    }

    fn star_mesh(&mut self, sky: &Sky, assets: &mut Assets) -> Option<u32> {
        let revision = sky.star_revision();
        if let Some((mesh, made_from)) = self.stars
            && made_from == revision
        {
            return Some(mesh);
        }
        let vertices = sky.star_vertices();
        if vertices.is_empty() {
            return None;
        }
        let bytes = bytemuck::cast_slice(vertices).to_vec();
        let indices = self.quad_indices(vertices.len() / 4);
        let mesh = match self.stars {
            Some((mesh, _)) => {
                assets.meshes.replace(mesh, MeshLayout::Fx, bytes, indices, assets.cmds);
                mesh
            }
            None => assets.meshes.add(MeshLayout::Fx, bytes, indices, assets.cmds),
        };
        self.stars = Some((mesh, revision));
        Some(mesh)
    }

    fn draw_clouds(
        &mut self,
        clouds: &Clouds,
        fog: Fog,
        info: &FrameInfo,
        assets: &mut Assets,
        out: &mut FxFrame,
    ) {
        let vertices = clouds.vertices();
        if vertices.is_empty() {
            return;
        }
        let revision = clouds.revision();
        let mesh = match self.clouds {
            Some((mesh, made_from)) if made_from == revision => mesh,
            known => {
                let bytes = bytemuck::cast_slice(vertices).to_vec();
                let indices = self.quad_indices(vertices.len() / 4);
                let mesh = match known {
                    Some((mesh, _)) => {
                        assets.meshes.replace(mesh, MeshLayout::Fx, bytes, indices, assets.cmds);
                        mesh
                    }
                    None => assets.meshes.add(MeshLayout::Fx, bytes, indices, assets.cmds),
                };
                self.clouds = Some((mesh, revision));
                mesh
            }
        };
        let place = Mat4::from_translation(clouds.translation(info.camera.offset));
        let mut draw = FxDraw::new(Stage::Clouds, 0..(vertices.len() / 4 * 6) as u32);
        draw.mesh = Some(mesh);
        draw.clip = info.clip * place;
        draw.world = place;
        draw.color = color_factors(clouds.color());
        // Clouds hide what is drawn behind them later, although they are blended: Luanti
        // lets see-through materials write depth. Without it the far side of a cloud would
        // also shine through its near side.
        draw.depth = Depth::TestAndWrite;
        // Flat clouds are seen from both sides, and so are the walls of a cloud that the
        // camera is inside of.
        draw.cull_back = clouds.is_3d() && !clouds.camera_inside();
        draw.fog = FxFog::Linear { start: fog.start, end: fog.end };
        out.draws.push(draw);
    }
}
