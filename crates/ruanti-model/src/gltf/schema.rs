//! The parts of a glTF document that Luanti uses, checked as strictly as Luanti checks the whole
//! document: a file it refuses because of, say, a broken camera is refused here too.
use super::json::Value;
use std::collections::{BTreeMap, HashSet};

type Res<T> = Result<T, String>;

fn check(ok: bool, what: &str) -> Res<()> {
    if ok {
        Ok(())
    } else {
        Err(format!("invalid {what}"))
    }
}

fn index(v: &Value) -> Option<usize> {
    match *v {
        Value::Index(n) => usize::try_from(n).ok(),
        // 3.0 counts as a whole number.
        Value::Number(n) if n >= 0.0 && n.fract() == 0.0 && n < u64::MAX as f64 => {
            usize::try_from(n as u64).ok()
        }
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match *v {
        Value::Index(n) => Some(n as f64),
        Value::Number(n) => Some(n),
        _ => None,
    }
}

fn string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// An object whose members are read by name. An absent member is `None`, one of the wrong type
/// is an error.
#[derive(Clone, Copy)]
struct Object<'a>(&'a BTreeMap<String, Value>);

impl<'a> Object<'a> {
    fn new(v: &'a Value) -> Res<Self> {
        match v {
            Value::Object(o) => Ok(Object(o)),
            _ => Err("expected an object".into()),
        }
    }

    fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    fn read<T>(&self, key: &str, f: impl FnOnce(&'a Value) -> Option<T>) -> Res<Option<T>> {
        self.0
            .get(key)
            .map(|v| f(v).ok_or_else(|| format!("invalid {key}")))
            .transpose()
    }

    fn parse<T>(&self, key: &str, f: impl FnOnce(Object<'a>) -> Res<T>) -> Res<Option<T>> {
        self.0.get(key).map(|v| f(Object::new(v)?)).transpose()
    }

    fn need<T>(&self, key: &str, f: impl FnOnce(&'a Value) -> Option<T>) -> Res<T> {
        self.read(key, f)?.ok_or_else(|| format!("missing {key}"))
    }

    fn index(&self, key: &str) -> Res<Option<usize>> {
        self.read(key, index)
    }

    fn need_index(&self, key: &str) -> Res<usize> {
        self.need(key, index)
    }

    fn string(&self, key: &str) -> Res<Option<String>> {
        self.read(key, string)
    }

    /// A number in a range, `NaN` cannot occur.
    fn number(&self, key: &str, ok: impl Fn(f64) -> bool) -> Res<Option<f64>> {
        self.read(key, |v| number(v).filter(|&n| ok(n)))
    }

    fn numbers<const N: usize>(&self, key: &str) -> Res<Option<[f64; N]>> {
        self.read(key, |v| match v {
            Value::Array(a) if a.len() == N => {
                let mut out = [0.0; N];
                for (o, v) in out.iter_mut().zip(a) {
                    *o = number(v)?;
                }
                Some(out)
            }
            _ => None,
        })
    }

    /// One of a fixed set of names or codes.
    fn choice<T: Copy>(&self, key: &str, choices: &[(&str, T)]) -> Res<Option<T>> {
        self.read(key, |v| match v {
            Value::String(s) => choices.iter().find(|c| c.0 == s).map(|c| c.1),
            _ => None,
        })
    }

    fn code<T: Copy>(&self, key: &str, choices: &[(usize, T)]) -> Res<Option<T>> {
        self.read(key, |v| {
            let n = index(v)?;
            choices.iter().find(|c| c.0 == n).map(|c| c.1)
        })
    }

    /// A list, empty if absent. If present it must have entries.
    fn list<T>(&self, key: &str, mut f: impl FnMut(&'a Value) -> Res<T>) -> Res<Vec<T>> {
        match self.0.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(a)) if !a.is_empty() => a
                .iter()
                .enumerate()
                .map(|(i, v)| f(v).map_err(|e| format!("{key} {i}: {e}")))
                .collect(),
            Some(_) => Err(format!("invalid {key}")),
        }
    }

    fn objects<T>(&self, key: &str, mut f: impl FnMut(Object<'a>) -> Res<T>) -> Res<Vec<T>> {
        self.list(key, |v| f(Object::new(v)?))
    }

    fn indices(&self, key: &str) -> Res<Vec<usize>> {
        self.list(key, |v| index(v).ok_or_else(|| "not an index".into()))
    }

    fn distinct_indices(&self, key: &str) -> Res<Vec<usize>> {
        let list = self.indices(key)?;
        check(list.iter().collect::<HashSet<_>>().len() == list.len(), key)?;
        Ok(list)
    }

    /// `NAME_0`, `NAME_1` and so on.
    fn numbered(&self, name: &str) -> Res<Vec<usize>> {
        (0..)
            .map_while(|i| self.index(&format!("{name}_{i}")).transpose())
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    I8,
    U8,
    I16,
    U16,
    U32,
    F32,
}

impl Component {
    pub fn size(self) -> usize {
        match self {
            Component::I8 | Component::U8 => 1,
            Component::I16 | Component::U16 => 2,
            Component::U32 | Component::F32 => 4,
        }
    }
}

/// Where data starts: a buffer view and an offset into it.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub view: usize,
    pub offset: usize,
}

impl Place {
    fn new(o: Object) -> Res<Place> {
        Ok(Place {
            view: o.need_index("bufferView")?,
            offset: o.index("byteOffset")?.unwrap_or(0),
        })
    }
}

#[derive(Debug)]
pub struct Sparse {
    pub count: usize,
    pub indices: Place,
    pub index_type: Component,
    pub values: Place,
}

#[derive(Debug)]
pub struct Accessor {
    /// Without one all elements have their default value.
    pub place: Option<Place>,
    pub component: Component,
    /// Numbers per element. 4 also stands for 2x2 matrices, see `is_mat2`.
    pub width: usize,
    pub is_mat2: bool,
    pub count: usize,
    pub sparse: Option<Sparse>,
}

impl Accessor {
    fn new(o: Object) -> Res<Accessor> {
        use Component::*;
        let view = o.index("bufferView")?;
        let offset = o.index("byteOffset")?.unwrap_or(0);
        let component = o
            .code(
                "componentType",
                &[
                    (5120, I8),
                    (5121, U8),
                    (5122, I16),
                    (5123, U16),
                    (5125, U32),
                    (5126, F32),
                ],
            )?
            .ok_or("missing componentType")?;
        check(offset % component.size() == 0, "byteOffset")?;
        let (width, is_mat2) = o
            .choice(
                "type",
                &[
                    ("SCALAR", (1, false)),
                    ("VEC2", (2, false)),
                    ("VEC3", (3, false)),
                    ("VEC4", (4, false)),
                    ("MAT2", (4, true)),
                    ("MAT3", (9, false)),
                    ("MAT4", (16, false)),
                ],
            )?
            .ok_or("missing type")?;
        let count = o.need_index("count")?;
        check(count >= 1, "count")?;
        o.string("name")?;
        o.read("normalized", |v| matches!(v, Value::Bool(_)).then_some(()))?;
        for key in ["min", "max"] {
            o.read(key, |v| match v {
                Value::Array(a) => {
                    (a.len() == width && a.iter().all(|v| number(v).is_some())).then_some(())
                }
                _ => None,
            })?;
        }
        let sparse = o.parse("sparse", |o| {
            let count = o.need_index("count")?;
            check(count >= 1, "count")?;
            let (indices, index_type) = o
                .parse("indices", |o| {
                    let index_type =
                        o.code("componentType", &[(5121, U8), (5123, U16), (5125, U32)])?;
                    Ok((Place::new(o)?, index_type.ok_or("missing componentType")?))
                })?
                .ok_or("missing indices")?;
            let values = o.parse("values", Place::new)?.ok_or("missing values")?;
            Ok(Sparse {
                count,
                indices,
                index_type,
                values,
            })
        })?;
        let place = view.map(|view| Place { view, offset });
        Ok(Accessor {
            place,
            component,
            width,
            is_mat2,
            count,
            sparse,
        })
    }

    pub fn element_size(&self) -> usize {
        self.component.size() * self.width
    }
}

#[derive(Debug)]
pub struct View {
    pub buffer: usize,
    pub offset: usize,
    pub length: usize,
    pub stride: Option<usize>,
}

impl View {
    fn new(o: Object) -> Res<View> {
        o.string("name")?;
        o.code("target", &[(34962, ()), (34963, ())])?;
        let view = View {
            buffer: o.need_index("buffer")?,
            offset: o.index("byteOffset")?.unwrap_or(0),
            length: o.need_index("byteLength")?,
            stride: o.index("byteStride")?,
        };
        check(view.length >= 1, "byteLength")?;
        check(
            view.stride
                .is_none_or(|s| (4..=252).contains(&s) && s % 4 == 0),
            "byteStride",
        )?;
        Ok(view)
    }

    /// Whether `count` elements fit.
    fn holds(&self, offset: usize, count: usize, component: usize, element: usize) -> bool {
        let stride = self.stride.unwrap_or(element);
        let end = (count - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(element))
            .and_then(|n| n.checked_add(offset));
        self.stride.is_none_or(|s| s % component == 0) && end.is_some_and(|e| e <= self.length)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Rotation,
    Scale,
    Translation,
    Weights,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    Cubic,
    Linear,
    Step,
}

#[derive(Debug)]
pub struct Channel {
    pub sampler: usize,
    pub node: Option<usize>,
    pub path: Path,
}

#[derive(Debug)]
pub struct AnimationSampler {
    pub input: usize,
    pub output: usize,
    pub interpolation: Interpolation,
}

#[derive(Debug)]
pub struct Animation {
    pub name: String,
    pub channels: Vec<Channel>,
    pub samplers: Vec<AnimationSampler>,
}

impl Animation {
    fn new(o: Object) -> Res<Animation> {
        let channels = o.objects("channels", |o| {
            let (node, path) = o
                .parse("target", |o| {
                    let path = o.choice(
                        "path",
                        &[
                            ("rotation", Path::Rotation),
                            ("scale", Path::Scale),
                            ("translation", Path::Translation),
                            ("weights", Path::Weights),
                        ],
                    )?;
                    Ok((o.index("node")?, path.ok_or("missing path")?))
                })?
                .ok_or("missing target")?;
            Ok(Channel {
                sampler: o.need_index("sampler")?,
                node,
                path,
            })
        })?;
        let samplers = o.objects("samplers", |o| {
            let interpolation = o.choice(
                "interpolation",
                &[
                    ("CUBICSPLINE", Interpolation::Cubic),
                    ("LINEAR", Interpolation::Linear),
                    ("STEP", Interpolation::Step),
                ],
            )?;
            Ok(AnimationSampler {
                input: o.need_index("input")?,
                output: o.need_index("output")?,
                interpolation: interpolation.unwrap_or(Interpolation::Linear),
            })
        })?;
        check(!channels.is_empty() && !samplers.is_empty(), "animation")?;
        Ok(Animation {
            name: o.string("name")?.unwrap_or_default(),
            channels,
            samplers,
        })
    }
}

#[derive(Debug)]
pub struct Material {
    /// Texture index of the base colour.
    pub texture: Option<usize>,
    /// Sets of texture coordinates that other textures of the material need.
    needed_uv_sets: Vec<usize>,
}

/// Texture index and set of texture coordinates.
fn texture_info(o: Object) -> Res<(usize, usize)> {
    Ok((o.need_index("index")?, o.index("texCoord")?.unwrap_or(0)))
}

fn unit(n: f64) -> bool {
    (0.0..=1.0).contains(&n)
}

impl Material {
    fn new(o: Object) -> Res<Material> {
        o.string("name")?;
        o.number("alphaCutoff", |n| n >= 0.0)?;
        o.choice("alphaMode", &[("BLEND", ()), ("MASK", ()), ("OPAQUE", ())])?;
        o.read("doubleSided", |v| matches!(v, Value::Bool(_)).then_some(()))?;
        let emissive = o.numbers::<3>("emissiveFactor")?;
        check(
            emissive.is_none_or(|v| v.into_iter().all(unit)),
            "emissiveFactor",
        )?;
        let others = [
            o.parse("emissiveTexture", texture_info)?,
            o.parse("normalTexture", |o| {
                o.number("scale", |_| true)?;
                texture_info(o)
            })?,
            o.parse("occlusionTexture", |o| {
                o.number("strength", unit)?;
                texture_info(o)
            })?,
        ];
        let texture = o.parse("pbrMetallicRoughness", |o| {
            let color = o.numbers::<4>("baseColorFactor")?;
            check(
                color.is_none_or(|v| v.into_iter().all(unit)),
                "baseColorFactor",
            )?;
            o.number("metallicFactor", unit)?;
            o.number("roughnessFactor", unit)?;
            o.parse("metallicRoughnessTexture", texture_info)?;
            o.parse("baseColorTexture", texture_info)
        })?;
        Ok(Material {
            texture: texture.flatten().map(|t| t.0),
            needed_uv_sets: others.into_iter().flatten().map(|t| t.1).collect(),
        })
    }
}

#[derive(Debug)]
pub struct Primitive {
    pub position: Option<usize>,
    pub normal: Option<usize>,
    pub uvs: Vec<usize>,
    /// Same length as `weights`.
    pub joints: Vec<usize>,
    pub weights: Vec<usize>,
    pub indices: Option<usize>,
    pub material: Option<usize>,
    pub is_triangles: bool,
    /// Accessors that must exist and have one element per vertex, but are not used.
    others: Vec<usize>,
}

impl Primitive {
    fn new(o: Object) -> Res<Primitive> {
        let attributes = |o: Object| -> Res<_> {
            let mut others = o.numbered("COLOR")?;
            others.extend(o.index("TANGENT")?);
            Ok((
                o.index("POSITION")?,
                o.index("NORMAL")?,
                o.numbered("TEXCOORD")?,
                others,
            ))
        };
        let ((position, normal, uvs, mut others), joints, weights) = o
            .parse("attributes", |o| {
                Ok((
                    attributes(o)?,
                    o.numbered("JOINTS")?,
                    o.numbered("WEIGHTS")?,
                ))
            })?
            .ok_or("missing attributes")?;
        check(
            joints.len() == weights.len(),
            "attributes: JOINTS and WEIGHTS differ",
        )?;
        let is_empty = |p: Option<usize>, n: Option<usize>, uvs: &[usize], others: &[usize]| {
            p.is_none() && n.is_none() && uvs.is_empty() && others.is_empty()
        };
        check(
            !is_empty(position, normal, &uvs, &others) || !joints.is_empty(),
            "attributes",
        )?;
        for target in o.objects("targets", attributes)? {
            let (p, n, uvs, rest) = target;
            check(!is_empty(p, n, &uvs, &rest), "targets")?;
            others.extend(p.into_iter().chain(n).chain(uvs).chain(rest));
        }
        const TRIANGLES: usize = 4;
        let mode = o.index("mode")?.unwrap_or(TRIANGLES);
        check(mode <= 6, "mode")?;
        Ok(Primitive {
            position,
            normal,
            uvs,
            joints,
            weights,
            indices: o.index("indices")?,
            material: o.index("material")?,
            is_triangles: mode == TRIANGLES,
            others,
        })
    }
}

#[derive(Debug)]
pub enum NodePose {
    Matrix([f64; 16]),
    Trs {
        translation: [f64; 3],
        rotation: [f64; 4],
        scale: [f64; 3],
    },
}

#[derive(Debug)]
pub struct Node {
    pub name: Option<String>,
    pub children: Vec<usize>,
    pub pose: NodePose,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    camera: Option<usize>,
}

impl Node {
    fn new(o: Object) -> Res<Node> {
        let translation = o.numbers("translation")?;
        let rotation = o.numbers::<4>("rotation")?;
        let scale = o.numbers("scale")?;
        check(
            rotation.is_none_or(|r| r.into_iter().all(|v| (-1.0..=1.0).contains(&v))),
            "rotation",
        )?;
        let pose = match o.numbers("matrix")? {
            Some(matrix) => {
                let alone = translation.is_none() && rotation.is_none() && scale.is_none();
                check(alone, "matrix: there is another transform")?;
                NodePose::Matrix(matrix)
            }
            None => NodePose::Trs {
                translation: translation.unwrap_or([0.0; 3]),
                rotation: rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
                scale: scale.unwrap_or([1.0; 3]),
            },
        };
        o.list("weights", |v| {
            number(v).ok_or_else(|| "not a number".into())
        })?;
        let mesh = o.index("mesh")?;
        let skin = o.index("skin")?;
        check(skin.is_none() || mesh.is_some(), "skin: there is no mesh")?;
        Ok(Node {
            name: o.string("name")?,
            children: o.distinct_indices("children")?,
            pose,
            mesh,
            skin,
            camera: o.index("camera")?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sampler {
    pub wrap: [crate::Wrap; 2],
}

impl Sampler {
    fn new(o: Object) -> Res<Sampler> {
        use crate::Wrap;
        const WRAPS: [(usize, Wrap); 3] = [
            (10497, Wrap::Repeat),
            (33071, Wrap::ClampToEdge),
            (33648, Wrap::Mirror),
        ];
        const FILTERS: [(usize, ()); 6] = [
            (9728, ()),
            (9729, ()),
            (9984, ()),
            (9985, ()),
            (9986, ()),
            (9987, ()),
        ];
        o.string("name")?;
        o.code("magFilter", &FILTERS[..2])?;
        o.code("minFilter", &FILTERS)?;
        let wrap = |key| o.code(key, &WRAPS).map(Option::unwrap_or_default);
        Ok(Sampler {
            wrap: [wrap("wrapS")?, wrap("wrapT")?],
        })
    }
}

#[derive(Debug)]
pub struct Skin {
    pub inverse_binds: Option<usize>,
    pub joints: Vec<usize>,
    skeleton: Option<usize>,
}

/// Lists are empty when the document has none.
#[derive(Debug)]
pub struct Document {
    pub accessors: Vec<Accessor>,
    pub views: Vec<View>,
    pub buffers: Vec<Vec<u8>>,
    pub animations: Vec<Animation>,
    pub materials: Vec<Material>,
    pub meshes: Vec<Vec<Primitive>>,
    pub nodes: Vec<Node>,
    pub samplers: Vec<Sampler>,
    pub skins: Vec<Skin>,
    /// Sampler of each texture.
    pub textures: Vec<Option<usize>>,
    pub needs_extensions: bool,
    pub has_images: bool,
}

fn buffer(o: Object, glb: Option<&[u8]>) -> Res<Vec<u8>> {
    let length = o.need_index("byteLength")?;
    check(length >= 1, "byteLength")?;
    o.string("name")?;
    let mut data = match glb {
        Some(data) => {
            check(!o.has("uri"), "uri: the data is in the file")?;
            // Up to three bytes of padding.
            check(data.len() <= length.saturating_add(3), "byteLength")?;
            data.to_vec()
        }
        None => {
            let uri = o.need("uri", |v| match v {
                Value::String(s) => Some(s.as_str()),
                _ => None,
            })?;
            let base64 = [
                "data:application/octet-stream;base64,",
                "data:application/gltf-buffer;base64,",
            ]
            .iter()
            .find_map(|prefix| uri.strip_prefix(prefix))
            .ok_or("only base64 data URIs are supported")?;
            decode_base64(base64.as_bytes()).ok_or("invalid base64")?
        }
    };
    check(data.len() >= length, "byteLength")?;
    data.truncate(length);
    Ok(data)
}

/// Padding may be left out, but not be wrong, and no bits may be lost.
fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
    let padding = text.iter().rev().take_while(|&&c| c == b'=').count();
    let text = &text[..text.len() - padding];
    if padding != 0 && padding != (4 - text.len() % 4) % 4 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for group in text.chunks(4) {
        let mut bits = 0u32;
        for &c in group {
            let digit = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(digit);
        }
        match group.len() {
            4 => out.extend_from_slice(&bits.to_be_bytes()[1..]),
            3 if bits & 0b11 == 0 => out.extend_from_slice(&((bits >> 2) as u16).to_be_bytes()),
            2 if bits & 0b1111 == 0 => out.push((bits >> 4) as u8),
            _ => return None,
        }
    }
    Some(out)
}

fn camera(o: Object) -> Res<()> {
    o.string("name")?;
    let needed = |o: Object, key: &str, ok: fn(f64) -> bool| -> Res<()> {
        o.number(key, ok)?
            .map(drop)
            .ok_or_else(|| format!("missing {key}"))
    };
    let positive = |n| n > 0.0;
    o.parse("orthographic", |o| {
        needed(o, "xmag", |_| true)?;
        needed(o, "ymag", |_| true)?;
        needed(o, "zfar", positive)?;
        needed(o, "znear", |n| n >= 0.0)
    })?;
    o.parse("perspective", |o| {
        o.number("aspectRatio", positive)?;
        o.number("zfar", positive)?;
        needed(o, "yfov", positive)?;
        needed(o, "znear", positive)
    })?;
    o.choice("type", &[("orthographic", ()), ("perspective", ())])?
        .ok_or_else(|| "missing type".into())
}

fn names(o: Object, key: &str) -> Res<Vec<String>> {
    let list = o.list(key, |v| string(v).ok_or_else(|| "not a string".into()))?;
    check(list.iter().collect::<HashSet<_>>().len() == list.len(), key)?;
    Ok(list)
}

impl Document {
    /// `glb` is the data of the first buffer if it came with a binary file.
    pub fn new(json: &Value, glb: Option<&[u8]>) -> Res<Document> {
        let o = Object::new(json)?;
        o.parse("asset", |o| {
            for key in ["copyright", "generator", "minVersion"] {
                o.string(key)?;
            }
            o.need("version", string)
        })?
        .ok_or("missing asset")?;

        let mut glb = glb;
        let buffers = o.objects("buffers", |o| buffer(o, glb.take()))?;
        let cameras = o.objects("cameras", camera)?.len();
        let images = o.objects("images", |o| {
            o.choice("mimeType", &[("image/jpeg", ()), ("image/png", ())])?;
            o.string("name")?;
            o.string("uri")?;
            o.index("bufferView")
        })?;
        let textures = o.objects("textures", |o| {
            o.string("name")?;
            Ok((o.index("sampler")?, o.index("source")?))
        })?;
        let scenes = o.objects("scenes", |o| {
            o.string("name")?;
            o.distinct_indices("nodes")
        })?;
        names(o, "extensionsUsed")?;
        let doc = Document {
            accessors: o.objects("accessors", Accessor::new)?,
            views: o.objects("bufferViews", View::new)?,
            buffers,
            animations: o.objects("animations", Animation::new)?,
            materials: o.objects("materials", Material::new)?,
            meshes: o.objects("meshes", |o| {
                o.string("name")?;
                o.list("weights", |v| {
                    number(v).ok_or_else(|| "not a number".into())
                })?;
                let primitives = o.objects("primitives", Primitive::new)?;
                check(!primitives.is_empty(), "primitives")?;
                Ok(primitives)
            })?,
            nodes: o.objects("nodes", Node::new)?,
            samplers: o.objects("samplers", Sampler::new)?,
            skins: o.objects("skins", |o| {
                o.string("name")?;
                let joints = o.distinct_indices("joints")?;
                check(!joints.is_empty(), "joints")?;
                Ok(Skin {
                    inverse_binds: o.index("inverseBindMatrices")?,
                    joints,
                    skeleton: o.index("skeleton")?,
                })
            })?,
            textures: textures.iter().map(|t| t.0).collect(),
            needs_extensions: !names(o, "extensionsRequired")?.is_empty(),
            has_images: !images.is_empty(),
        };

        let exists = |i: Option<usize>, len: usize, what: &str| {
            check(i.is_none_or(|i| i < len), &format!("reference to {what}"))
        };
        for view in images {
            exists(view, doc.views.len(), "bufferView")?;
        }
        for (_, source) in &textures {
            exists(
                *source,
                if doc.has_images { usize::MAX } else { 0 },
                "image",
            )?;
        }
        for &node in scenes.iter().flatten() {
            exists(Some(node), doc.nodes.len(), "node")?;
        }
        exists(o.index("scene")?, scenes.len(), "scene")?;
        for node in &doc.nodes {
            exists(node.camera, cameras, "camera")?;
        }
        doc.check_references()?;
        Ok(doc)
    }

    fn check_references(&self) -> Res<()> {
        let accessor = |i: usize| {
            self.accessors
                .get(i)
                .ok_or_else(|| format!("accessor {i} does not exist"))
        };
        for view in &self.views {
            let buffer = self
                .buffers
                .get(view.buffer)
                .ok_or("buffer does not exist")?;
            let end = view.offset.checked_add(view.length);
            check(
                end.is_some_and(|e| e <= buffer.len()),
                "bufferView: out of bounds",
            )?;
        }
        for a in &self.accessors {
            let fits = |place: Place, count, component: Component, width, may_stride| {
                self.views.get(place.view).is_some_and(|v| {
                    (may_stride || v.stride.is_none())
                        && v.holds(
                            place.offset,
                            count,
                            component.size(),
                            component.size() * width,
                        )
                })
            };
            let mut ok = a
                .place
                .is_none_or(|p| fits(p, a.count, a.component, a.width, true));
            if let Some(s) = &a.sparse {
                ok = ok
                    && fits(s.indices, s.count, s.index_type, 1, false)
                    && fits(s.values, s.count, a.component, a.width, false);
            }
            check(ok, "accessor: out of bounds")?;
        }
        for primitive in self.meshes.iter().flatten() {
            let used = [
                &primitive.uvs,
                &primitive.joints,
                &primitive.weights,
                &primitive.others,
            ];
            let mut attributes = [primitive.position, primitive.normal]
                .into_iter()
                .flatten()
                .chain(used.into_iter().flatten().copied());
            let first = attributes.next().ok_or("primitive without attributes")?;
            let count = accessor(first)?.count;
            for i in attributes {
                check(accessor(i)?.count == count, "attributes: counts differ")?;
            }
            if let Some(i) = primitive.indices {
                accessor(i)?;
            }
            if let Some(i) = primitive.material {
                let material = self.materials.get(i).ok_or("material does not exist")?;
                let ok = material
                    .needed_uv_sets
                    .iter()
                    .all(|&set| set < primitive.uvs.len());
                check(ok, "texCoord")?;
            }
        }
        for node in &self.nodes {
            check(
                node.mesh.is_none_or(|i| i < self.meshes.len()),
                "reference to mesh",
            )?;
            check(
                node.skin.is_none_or(|i| i < self.skins.len()),
                "reference to skin",
            )?;
        }
        for skin in &self.skins {
            skin.inverse_binds.map(accessor).transpose()?;
            let mut nodes = skin.joints.iter().chain(&skin.skeleton);
            check(nodes.all(|&i| i < self.nodes.len()), "reference to joint")?;
        }
        for &sampler in self.textures.iter().flatten() {
            check(sampler < self.samplers.len(), "reference to sampler")?;
        }
        for animation in &self.animations {
            for sampler in &animation.samplers {
                let (input, output) = (accessor(sampler.input)?, accessor(sampler.output)?);
                check(
                    input.width == 1 && input.component == Component::F32,
                    "sampler input",
                )?;
                let ok = match sampler.interpolation {
                    Interpolation::Cubic => {
                        input.count >= 2 && input.count.checked_mul(3) == Some(output.count)
                    }
                    _ => input.count == output.count,
                };
                check(ok, "sampler: counts differ")?;
            }
            for channel in &animation.channels {
                check(
                    channel.node.is_none_or(|i| i < self.nodes.len()),
                    "reference to node",
                )?;
                check(
                    channel.sampler < animation.samplers.len(),
                    "reference to sampler",
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(decode_base64(b"").unwrap(), b"");
        assert_eq!(decode_base64(b"TWFu").unwrap(), b"Man");
        assert_eq!(decode_base64(b"TWE=").unwrap(), b"Ma");
        assert_eq!(decode_base64(b"TWE").unwrap(), b"Ma");
        assert_eq!(decode_base64(b"TQ==").unwrap(), b"M");
        for bad in ["T", "TQ=", "TWF=", "TR==", "TWFu=", "TW=u", "TWF u"] {
            assert!(decode_base64(bad.as_bytes()).is_none(), "{bad}");
        }
    }
}
