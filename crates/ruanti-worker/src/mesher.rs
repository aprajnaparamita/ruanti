//! Meshing of map blocks, and what a Web Worker has to be told before it can do that.
//!
//! A worker shares no memory with the page. It gets the node types once, as the bytes of
//! [`Mesher::config_bytes`], and then one snapshot of the map per block. The node definitions
//! travel as the packet that the server sent: it is compressed, and there is a parser for it.
//!
//! Layout of the configuration, little endian. It is only for the two halves of one build, so
//! it has no version number:
//!
//! ```text
//! settings   u16 protocol version of the packet,
//!            u8 flags (1 smooth lighting, 2 water reflections, 4 waving water), 1 unused,
//!            f32 ambient occlusion gamma, u8 x 16 light table
//! packet     u32 length, then the node definition packet without its command number
//! visuals    the rest: `NodeVisuals::to_bytes`
//! ```
use crate::pack::pack;
use ruanti_mesh::{BytesError, LightTable, MeshInput, MeshSettings, NodeVisuals, generate};
use ruanti_proto::ToClient;
use ruanti_types::NodeDefs;
use std::sync::Arc;

/// Command number of the packet with the node definitions.
const NODE_DEFS: u16 = 0x3A;

/// Bytes in front of the packet, its length included.
const HEADER_SIZE: usize = 28;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MesherError {
    #[error("the mesher's configuration is cut short")]
    Truncated,
    #[error("bad node definitions: {0}")]
    NodeDefs(#[from] ruanti_proto::Error),
    #[error("bad node visuals: {0}")]
    Visuals(BytesError),
    #[error("bad snapshot of a block: {0}")]
    Input(BytesError),
}

/// Turns snapshots of the map into packed meshes.
#[derive(Clone, Debug)]
pub struct Mesher {
    defs: Arc<NodeDefs>,
    visuals: Arc<NodeVisuals>,
    settings: MeshSettings,
}

impl Mesher {
    /// Takes plain values, or an `Arc` where the caller goes on using them: the definitions of
    /// a big game take several megabytes.
    pub fn new(
        defs: impl Into<Arc<NodeDefs>>,
        visuals: impl Into<Arc<NodeVisuals>>,
        settings: MeshSettings,
    ) -> Self {
        Mesher {
            defs: defs.into(),
            visuals: visuals.into(),
            settings,
        }
    }

    /// The node types this was made with.
    pub fn defs(&self) -> &NodeDefs {
        &self.defs
    }

    /// Everything a worker needs. `node_def_packet` is the payload as it came from the server,
    /// and `protocol` the version agreed on with that server. The visuals must have been built
    /// from the same packet.
    pub fn config_bytes(
        node_def_packet: &[u8],
        protocol: u16,
        visuals: &NodeVisuals,
        settings: &MeshSettings,
    ) -> Vec<u8> {
        // All fields by name, so that a new one cannot be forgotten here.
        let MeshSettings {
            smooth_lighting,
            water_reflections,
            waving_water,
            light: LightTable(light),
            ambient_occlusion_gamma,
        } = *settings;
        let flags = [smooth_lighting, water_reflections, waving_water];
        let visuals = visuals.to_bytes();
        let mut out = Vec::with_capacity(HEADER_SIZE + node_def_packet.len() + visuals.len());
        out.extend(protocol.to_le_bytes());
        out.push(flags.iter().rev().fold(0, |bits, &f| bits << 1 | f as u8));
        out.push(0);
        out.extend(ambient_occlusion_gamma.to_le_bytes());
        out.extend(light);
        out.extend((node_def_packet.len() as u32).to_le_bytes());
        out.extend_from_slice(node_def_packet);
        out.extend_from_slice(&visuals);
        out
    }

    /// Reads what [`Mesher::config_bytes`] wrote.
    pub fn from_bytes(config: &[u8]) -> Result<Self, MesherError> {
        let (head, rest) = config
            .split_first_chunk::<HEADER_SIZE>()
            .ok_or(MesherError::Truncated)?;
        let [p0, p1, flags, _, g0, g1, g2, g3, light @ .., n0, n1, n2, n3] = *head;
        let packet_len = u32::from_le_bytes([n0, n1, n2, n3]) as usize;
        let (packet, visuals) = rest
            .split_at_checked(packet_len)
            .ok_or(MesherError::Truncated)?;
        let settings = MeshSettings {
            smooth_lighting: flags & 1 != 0,
            water_reflections: flags & 2 != 0,
            waving_water: flags & 4 != 0,
            light: LightTable(light),
            ambient_occlusion_gamma: f32::from_le_bytes([g0, g1, g2, g3]),
        };
        let protocol = u16::from_le_bytes([p0, p1]);
        let ToClient::NodeDefs(defs) = ToClient::parse(NODE_DEFS, packet, protocol)? else {
            return Err(ruanti_proto::Error::UnknownCommand(NODE_DEFS).into());
        };
        let visuals = NodeVisuals::from_bytes(visuals).map_err(MesherError::Visuals)?;
        Ok(Mesher::new(defs, visuals, settings))
    }

    /// Meshes a snapshot in the form of `MeshInput::to_bytes`. The result is what
    /// [`pack`] makes.
    pub fn mesh(&self, input: &[u8]) -> Result<Vec<u8>, MesherError> {
        let input = MeshInput::from_bytes(input).map_err(MesherError::Input)?;
        Ok(self.mesh_input(&input))
    }

    /// The same without a detour through bytes, for a block that is meshed on the spot.
    pub fn mesh_input(&self, input: &MeshInput) -> Vec<u8> {
        pack(&generate(input, &self.defs, &self.visuals, &self.settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::PackedView;
    use ruanti_mesh::{Image, MeshPart, MeshProvider, NodeMesh, TextureProvider, TextureSettings};
    use ruanti_proto::parse_block;
    use ruanti_types::*;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    /// Gives every list of images a place of its own and loads nothing.
    #[derive(Default)]
    struct Layers(HashMap<Vec<String>, u16>, u16);

    impl TextureProvider for Layers {
        fn size(&mut self, _: &str) -> Option<UVec2> {
            // A strip of four frames, for the tiles that are animated.
            Some(UVec2::new(16, 64))
        }
        fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
            let layer = *self.0.entry(frames.to_vec()).or_insert_with(|| {
                self.1 += frames.len() as u16;
                self.1 - frames.len() as u16
            });
            Some(TextureRef { array: 0, layer })
        }
        fn image(&mut self, _: &str) -> Option<Image> {
            None
        }
        fn average_color(&mut self, _: &str) -> Option<Color> {
            None
        }
    }

    /// The same small model under every name.
    struct Pyramid;

    impl MeshProvider for Pyramid {
        fn mesh(&self, _: &str) -> Option<NodeMesh> {
            let part = MeshPart {
                positions: vec![Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::Y * 0.5],
                indices: vec![0, 1, 2, 0, 3, 1, 1, 3, 2, 2, 3, 0],
                ..Default::default()
            };
            Some(NodeMesh {
                parts: vec![part],
                scale_by_bs: true,
            })
        }
    }

    fn visuals(defs: &NodeDefs) -> NodeVisuals {
        let textures = &mut Layers::default();
        NodeVisuals::build(defs, &TextureSettings::default(), textures, &Pyramid)
    }

    /// Node definitions of a game without nodes: version, count and length of the list.
    const NO_NODES: [u8; 7] = [1, 0, 0, 0, 0, 0, 0];

    fn packet(compressed: &[u8]) -> Vec<u8> {
        [&(compressed.len() as u32).to_be_bytes(), compressed].concat()
    }

    /// As servers before protocol 48 send it, in a zlib stream that only stores.
    fn zlib_packet() -> Vec<u8> {
        let (a, b) = NO_NODES
            .iter()
            .fold((1u32, 0u32), |(a, b), &v| (a + v as u32, b + a + v as u32));
        let stream = [
            &[0x78, 1, 1, 7, 0, !7, !0][..],
            &NO_NODES,
            &(b << 16 | a).to_be_bytes(),
        ];
        packet(&stream.concat())
    }

    /// As newer servers send it: a zstd frame with one raw block.
    fn zstd_packet() -> Vec<u8> {
        let head = [0x28, 0xB5, 0x2F, 0xFD, 0, 0x50, 7 << 3 | 1, 0, 0];
        packet(&[&head[..], &NO_NODES].concat())
    }

    /// Solid ground of the only drawable node every game has, and sunlit air above.
    fn floor(p: IVec3) -> MapNode {
        if p.y < 8 {
            MapNode::new(CONTENT_UNKNOWN)
        } else {
            MapNode {
                param1: 0x0F,
                ..MapNode::AIR
            }
        }
    }

    fn check(mesh: &[u8], block: I16Vec3) -> usize {
        let view = PackedView::new(mesh).unwrap();
        assert_eq!(view.block, block);
        view.parts.iter().map(|p| p.vertex_count as usize).sum()
    }

    #[test]
    fn configuration_survives() {
        let looks = visuals(&NodeDefs::default());
        for i in 0..8 {
            let settings = MeshSettings {
                smooth_lighting: i & 1 != 0,
                water_reflections: i & 2 != 0,
                waving_water: i & 4 != 0,
                light: LightTable(std::array::from_fn(|l| (l * i) as u8)),
                ambient_occlusion_gamma: 0.5 + i as f32,
            };
            for (protocol, packet) in [(47, zlib_packet()), (48, zstd_packet())] {
                let config = Mesher::config_bytes(&packet, protocol, &looks, &settings);
                let mesher = Mesher::from_bytes(&config).unwrap();
                assert_eq!(mesher.settings, settings);
                assert_eq!(*mesher.visuals, looks);
                assert_eq!(*mesher.defs, NodeDefs::default());
            }
        }
        // The version tells how the packet is compressed.
        let config = Mesher::config_bytes(&zlib_packet(), 48, &looks, &MeshSettings::default());
        let error = Mesher::from_bytes(&config).unwrap_err();
        assert!(matches!(error, MesherError::NodeDefs(_)), "{error}");
    }

    #[test]
    fn worker_and_page_make_the_same_mesh() {
        let settings = MeshSettings::default();
        let page = Mesher::new(NodeDefs::default(), visuals(&NodeDefs::default()), settings);
        let config = Mesher::config_bytes(&zstd_packet(), 50, &page.visuals, &settings);
        let worker = Mesher::from_bytes(&config).unwrap();
        let block = I16Vec3::new(-3, 2, 700);
        let input = MeshInput::from_fn(block, 16, floor);
        let mesh = worker.mesh(&input.to_bytes()).unwrap();
        assert_eq!(mesh, page.mesh_input(&input));
        // One face on top of each of the 16 x 16 columns.
        assert_eq!(check(&mesh, block), 16 * 16 * 4);
    }

    #[test]
    fn damage_is_an_error() {
        let looks = visuals(&NodeDefs::default());
        let config = Mesher::config_bytes(&zstd_packet(), 50, &looks, &MeshSettings::default());
        for n in 0..config.len() {
            assert!(Mesher::from_bytes(&config[..n]).is_err(), "{n} bytes");
        }
        // Any other change is an error or gives a mesher that works. A small world is enough.
        let input = MeshInput::from_fn(I16Vec3::ZERO, 4, |p| floor(p + IVec3::Y * 6)).to_bytes();
        for i in 0..config.len() {
            for bits in [0x01, 0x80, 0xFF] {
                let mut config = config.clone();
                config[i] ^= bits;
                if let Ok(mesher) = Mesher::from_bytes(&config) {
                    check(&mesher.mesh(&input).unwrap(), I16Vec3::ZERO);
                }
            }
        }

        let mesher = Mesher::from_bytes(&config).unwrap();
        for bad in [&[][..], &input[..11], &input[..input.len() - 1]] {
            let error = mesher.mesh(bad).unwrap_err();
            assert_eq!(error, MesherError::Input(BytesError::TooShort));
        }
    }

    /// What a real server sent.
    struct Real {
        packet: Vec<u8>,
        protocol: u16,
        blocks: HashMap<I16Vec3, MapBlock>,
    }

    /// Reads a recording of `ruanti-proto`'s `capture` example. They are too big to keep with the
    /// sources, so there may be none.
    fn real() -> Option<Real> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.run/rec-514/rec");
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = files.map(|f| f.path()).collect();
        files.sort();
        let Some(file) = files.first() else {
            println!("skipped: there is no recording");
            return None;
        };
        let data = std::fs::read(file).unwrap();
        let protocol = u16::from_be_bytes([data[0], data[1]]);
        let (mut packet, mut blocks) = (Vec::new(), HashMap::new());
        let mut rest = &data[3..];
        while let Some((&[c0, c1, n0, n1, n2, n3], tail)) = rest.split_first_chunk() {
            let (payload, tail) = tail.split_at(u32::from_be_bytes([n0, n1, n2, n3]) as usize);
            rest = tail;
            match u16::from_be_bytes([c0, c1]) {
                NODE_DEFS => packet = payload.to_vec(),
                command @ 0x20 => {
                    let parsed = ToClient::parse(command, payload, protocol).unwrap();
                    if let ToClient::BlockData { pos, data: block } = parsed {
                        blocks.insert(pos, parse_block(&block, data[2]).unwrap());
                    }
                }
                _ => {}
            }
        }
        Some(Real {
            packet,
            protocol,
            blocks,
        })
    }

    impl Real {
        fn defs(&self) -> Box<NodeDefs> {
            match ToClient::parse(NODE_DEFS, &self.packet, self.protocol) {
                Ok(ToClient::NodeDefs(defs)) => defs,
                other => panic!("{other:?}"),
            }
        }
        fn config(&self) -> Vec<u8> {
            let (looks, settings) = (visuals(&self.defs()), MeshSettings::default());
            Mesher::config_bytes(&self.packet, self.protocol, &looks, &settings)
        }
        fn inputs(&self) -> Vec<MeshInput> {
            let mut at: Vec<I16Vec3> = self.blocks.keys().copied().collect();
            at.sort_by_key(|p| p.to_array());
            let input = |p| MeshInput::from_blocks(p, 1, |p| self.blocks.get(&p));
            at.into_iter().map(input).collect()
        }
    }

    #[test]
    fn real_blocks() {
        let Some(real) = real() else { return };
        let defs = real.defs();
        let page = Mesher::new(defs.clone(), visuals(&defs), MeshSettings::default());
        let worker = Mesher::from_bytes(&real.config()).unwrap();
        assert_eq!(worker.defs, page.defs);
        assert_eq!(worker.visuals, page.visuals);

        let mut vertices = 0;
        for mut input in real.inputs() {
            input.crack = Some(I16Vec3::new(3, 4, 5));
            let mesh = worker.mesh(&input.to_bytes()).unwrap();
            assert_eq!(mesh, page.mesh_input(&input));
            vertices += check(&mesh, input.block);
        }
        println!("{} blocks, {vertices} vertices", real.blocks.len());
        assert!(real.blocks.len() > 100 && vertices > 100_000);
    }

    /// Makes the data for the browser test in `ruanti-client/src/web/selftest_mesh.rs`:
    /// `SELFTEST_DIR=... cargo test -p ruanti-worker --features mesher -- --ignored selftest`.
    #[test]
    #[ignore = "writes files"]
    fn selftest_data() {
        let folder = PathBuf::from(std::env::var_os("SELFTEST_DIR").unwrap());
        let real = real().unwrap();
        let inputs: Vec<u8> = real.inputs().iter().flat_map(MeshInput::to_bytes).collect();
        std::fs::write(folder.join("config.bin"), real.config()).unwrap();
        std::fs::write(folder.join("inputs.bin"), inputs).unwrap();
    }

    /// Servers can put any node anywhere, with any parameters.
    #[test]
    fn nonsense_worlds() {
        let Some(real) = real() else { return };
        let mesher = Mesher::from_bytes(&real.config()).unwrap();
        let ids = mesher.defs.len() as u32 + 10;
        let mut seed = 0x2545_F491u32;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for i in 0..12 {
            // Few kinds of nodes in one world give them neighbours they can connect to.
            let kinds: Vec<u16> = (0..2 << i).map(|_| (random() % ids) as u16).collect();
            let block = I16Vec3::from_array([i16::MIN, i16::MAX, i]);
            let input = MeshInput::from_fn(block, 16, |_| {
                let [param1, param2, ..] = random().to_le_bytes();
                MapNode {
                    content: kinds[random() as usize % kinds.len()],
                    param1,
                    param2,
                }
            });
            check(&mesher.mesh(&input.to_bytes()).unwrap(), block);
        }
    }
}
