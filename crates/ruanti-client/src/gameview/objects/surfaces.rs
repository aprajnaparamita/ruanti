//! Which texture an object shows on which triangles.
use super::models::Part;
use crate::gameview::assets::Assets;
use ruanti_sim::objects::Object;
use ruanti_types::ObjectVisual;

/// Stands in for a texture that the object does not name.
const NO_TEXTURE: &str = "no_texture.png";
/// Shown for a visual that this client does not know.
const UNKNOWN_OBJECT: &str = "unknown_object.png";
/// Shown where an object says that a part has no texture: Luanti draws it black.
pub const NOTHING: &str = "[fill:1x1:#000000";

/// Triangles that show one texture.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub part: Part,
    /// Texture string.
    pub image: String,
    /// One can see through some of it, and it must be blended with what is behind.
    pub is_blended: bool,
}

/// Works out the texture string of every material. `slots` says which of the object's textures
/// belongs to each material of its model. `is_new` tells a visual that was just made from one
/// whose textures changed.
pub fn set_materials(materials: &mut Vec<String>, object: &Object, slots: &[u32], is_new: bool) {
    let textures = &object.properties.textures;
    let modifier = object.texture_modifier();
    let named = |texture: Option<&String>| {
        format!("{}{modifier}", texture.map_or(NO_TEXTURE, String::as_str))
    };
    let fixed = match object.properties.visual {
        ObjectVisual::Cube => (0..6).map(|face| named(textures.get(face))).collect(),
        ObjectVisual::UprightSprite => {
            vec![named(textures.first()), named(textures.get(1).or(textures.first()))]
        }
        ObjectVisual::Sprite => vec![named(textures.first())],
        ObjectVisual::Unknown => vec![UNKNOWN_OBJECT.to_owned()],
        ObjectVisual::Item | ObjectVisual::WieldItem | ObjectVisual::Node => Vec::new(),
        ObjectVisual::Mesh => {
            if is_new {
                materials.clear();
            }
            materials.resize(slots.len(), String::new());
            for (material, slot) in materials.iter_mut().zip(slots) {
                // An empty string leaves the material as it was.
                let texture = textures.get(*slot as usize).filter(|t| !t.is_empty());
                if let Some(texture) = texture {
                    *material = format!("{texture}{modifier}");
                }
            }
            // Models of old mods have more materials than their objects have textures: the last
            // texture covers the rest. Luanti does this only when it makes the visual.
            let is_short = slots.iter().any(|slot| *slot as usize >= textures.len());
            if is_new && is_short && !textures.is_empty() {
                for i in 1..materials.len() {
                    if materials[i].is_empty() {
                        materials[i] = materials[i - 1].clone();
                    }
                }
            }
            return;
        }
    };
    *materials = fixed;
}

/// Puts the materials on the parts of a mesh. Neighbours with the same texture become one.
pub fn cover(
    parts: &[Part],
    materials: &[String],
    use_texture_alpha: bool,
    assets: &mut Assets,
) -> Vec<Surface> {
    let mut out: Vec<Surface> = Vec::new();
    for part in parts {
        let material = materials.get(part.material).map_or("", String::as_str);
        let image = assets.source.mesh_texture_name(material);
        if let Some(last) = out.last_mut()
            && last.image == image
            && last.part.goes_on_with(part)
        {
            last.part.indices.end = part.indices.end;
            continue;
        }
        let is_blended = use_texture_alpha && is_translucent(&image, assets);
        out.push(Surface { part: part.clone(), image, is_blended });
    }
    out
}

/// Whether a texture has texels between clear and solid. One without them looks the same when
/// it is drawn solid, and then the parts of a model hide each other as they should: what is
/// blended does not cover what is drawn after it.
fn is_translucent(image: &str, assets: &mut Assets) -> bool {
    let Some(pixels) = assets.source.get(image) else { return false };
    pixels.rgba.as_chunks::<4>().0.iter().any(|texel| !matches!(texel[3], 0 | 255))
}
