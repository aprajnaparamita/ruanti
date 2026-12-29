//! A piece of a real server's world without the server: the packets it once sent and the game's
//! media in one file, turned into what the renderer needs.
//!
//! `examples/demo_bundle.rs` makes the file. Reading it:
//!
//! ```no_run
//! use ruanti_client::recording::{Bundle, LayerCounter, MediaMeshes, Recording};
//! use ruanti_mesh::{NodeVisuals, TextureSettings};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let bytes = Vec::new();
//! let bundle = Bundle::parse(&bytes)?;
//! let recording = Recording::parse(bundle.recording)?;
//! let mut textures = ruanti_tex::TextureSource::default();
//! bundle.fill_textures(&mut textures);
//! // A renderer passes a provider of its own here, one that uploads the images.
//! let mut layers = LayerCounter::new(&mut textures);
//! let meshes = MediaMeshes::new(&bundle.media);
//! let settings = TextureSettings::default();
//! let visuals = NodeVisuals::build(&recording.node_defs, &settings, &mut layers, &meshes);
//! # Ok(()) }
//! ```
//!
//! Neither file is trusted: what is damaged gives an error, or is left out and counted.

mod bundle;
mod layers;
mod meshes;

pub use bundle::{Bundle, BundleError, Files, MediaKind};
pub use layers::{LayerArray, LayerCounter};
pub use meshes::{MediaMeshes, read_node_mesh};

use glam::{I16Vec3, Vec3};
use ruanti_proto::{Error, MediaAnnounce, Reader, ToClient, parse_block};
use ruanti_types::{
    CloudParams, LIGHT_SUN, Lighting, MapBlock, MapNode, MoonParams, NodeDef, NodeDefs, ParamType,
    SkyParams, StarParams, SunParams, block_index,
};
use std::collections::{BTreeMap, HashMap};

/// Command of the packet in [`Recording::node_defs_packet`], as `ToClient::parse` wants it.
pub const NODE_DEFS_COMMAND: u16 = 0x3A;
/// Command of the packet in [`Recording::item_defs_packet`].
pub const ITEM_DEFS_COMMAND: u16 = 0x3D;

/// More than a client ever holds. Every block takes 16 KiB of memory, however few bytes it was
/// packed into, so without a limit a small file could use up all there is.
const MAX_BLOCKS: usize = 1 << 15;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecordingError {
    #[error("the recording is cut off in its header")]
    NoHeader,
    #[error("the recording has no node definitions")]
    NoNodeDefs,
    #[error("the recorded node definitions cannot be read: {0}")]
    BadNodeDefs(Error),
}

/// Where the server put the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerPlace {
    /// Of the feet, BS space.
    pub position: Vec3,
    /// Degrees. 0 looks north (+Z), 90 west (-X).
    pub yaw: f32,
    /// Degrees. Positive looks down.
    pub pitch: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeOfDay {
    /// 0 to 23999. 6000 is 6 o'clock.
    pub time: u16,
    /// Seconds in the game per real second.
    pub speed: f32,
}

/// What the server set for the looks of sky and light. Where it set nothing (`None`), the
/// client's defaults apply.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Environment {
    /// Includes the fog.
    pub sky: Option<SkyParams>,
    /// Only from servers before protocol 39, which cannot describe sun, moon and stars: whether
    /// to show them, with their default looks.
    pub legacy_show_bodies: Option<bool>,
    pub sun: Option<SunParams>,
    pub moon: Option<MoonParams>,
    pub stars: Option<StarParams>,
    pub clouds: Option<CloudParams>,
    pub lighting: Option<Lighting>,
    /// Share of daylight, 0 to 1, in place of the one that follows from the time.
    pub day_night_ratio: Option<f32>,
}

/// Packets of one kind that could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damaged {
    pub count: usize,
    /// What was wrong with the first one.
    pub first: Error,
}

/// What a client knows after the packets of a recording. `ruanti-proto`'s example `capture`
/// makes recordings and describes the format.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    pub protocol: u16,
    /// Serialization version of the map blocks.
    pub ser_version: u8,
    pub node_defs: NodeDefs,
    /// The payload that `node_defs` came from, for workers, which take it as bytes.
    pub node_defs_packet: Vec<u8>,
    /// The payload with the item definitions. Nobody has looked into it yet.
    pub item_defs_packet: Option<Vec<u8>>,
    /// By position in blocks, with all recorded changes made.
    pub blocks: HashMap<I16Vec3, MapBlock>,
    /// The files the server offered; their contents are in the [`Bundle`].
    pub media: Vec<MediaAnnounce>,
    pub player: Option<PlayerPlace>,
    pub time: Option<TimeOfDay>,
    pub environment: Environment,
    /// How many packets were of no use here, by command number.
    pub ignored: BTreeMap<u16, usize>,
    /// Packets that could not be read and were skipped, by command number.
    pub damaged: BTreeMap<u16, Damaged>,
    /// The recording ends in the middle of a packet.
    pub cut_off: bool,
}

impl Recording {
    pub fn parse(data: &[u8]) -> Result<Recording, RecordingError> {
        let r = &mut Reader::new(data);
        let (Ok(protocol), Ok(ser_version)) = (r.get(), r.get()) else {
            return Err(RecordingError::NoHeader);
        };
        let mut out = Recording { protocol, ser_version, ..Default::default() };
        while r.has_more() {
            let Ok((command, payload)) = next_packet(r) else {
                out.cut_off = true;
                break;
            };
            match out.apply(command, payload) {
                Ok(()) => {}
                Err(Error::UnknownCommand(_)) => out.ignore(command),
                Err(e) => {
                    log::warn!("recorded packet {command:#04x} skipped: {e}");
                    let entry = out.damaged.entry(command);
                    entry.or_insert(Damaged { count: 0, first: e }).count += 1;
                }
            }
        }
        // Without them every node would look like the unknown node.
        if out.node_defs_packet.is_empty() {
            return Err(match out.damaged.remove(&NODE_DEFS_COMMAND) {
                Some(d) => RecordingError::BadNodeDefs(d.first),
                None => RecordingError::NoNodeDefs,
            });
        }
        Ok(out)
    }

    fn ignore(&mut self, command: u16) {
        *self.ignored.entry(command).or_default() += 1;
    }

    fn apply(&mut self, command: u16, payload: &[u8]) -> ruanti_proto::Result<()> {
        if command == ITEM_DEFS_COMMAND {
            self.item_defs_packet = Some(payload.to_vec());
            return Ok(());
        }
        let env = &mut self.environment;
        match ToClient::parse(command, payload, self.protocol)? {
            ToClient::NodeDefs(defs) => {
                self.node_defs = *defs;
                self.node_defs_packet = payload.to_vec();
            }
            ToClient::BlockData { pos, data } => {
                let block = parse_block(&data, self.ser_version)?;
                if self.blocks.len() >= MAX_BLOCKS && !self.blocks.contains_key(&pos) {
                    return Err(Error::TooLarge("the recorded map"));
                }
                self.blocks.insert(pos, block);
            }
            ToClient::AddNode { pos, node, keep_metadata } => {
                self.set_node(pos, node, keep_metadata);
            }
            ToClient::RemoveNode { pos } => self.set_node(pos, MapNode::AIR, false),
            ToClient::AnnounceMedia { files, .. } => self.media = files,
            ToClient::MovePlayer { position, pitch, yaw } => {
                self.player = Some(PlayerPlace { position, yaw, pitch });
            }
            ToClient::TimeOfDay { time, speed } => self.time = Some(TimeOfDay { time, speed }),
            ToClient::SetSky { sky, legacy_show_bodies } => {
                env.sky = Some(*sky);
                env.legacy_show_bodies = legacy_show_bodies;
            }
            ToClient::SetSun(sun) => env.sun = Some(sun),
            ToClient::SetMoon(moon) => env.moon = Some(moon),
            ToClient::SetStars(stars) => env.stars = Some(stars),
            ToClient::CloudParams(clouds) => env.clouds = Some(clouds),
            ToClient::SetLighting(lighting) => env.lighting = Some(lighting),
            ToClient::OverrideDayNightRatio(ratio) => env.day_night_ratio = ratio,
            _ => self.ignore(command),
        }
        Ok(())
    }

    /// The node at a position in nodes, if its block was recorded.
    pub fn node(&self, pos: I16Vec3) -> Option<MapNode> {
        Some(self.blocks.get(&(pos >> 4))?.nodes[index_in_block(pos)])
    }

    /// Changes one node, unless its block was not recorded.
    fn set_node(&mut self, pos: I16Vec3, node: MapNode, keep_metadata: bool) {
        let Some(old) = self.node(pos) else { return };
        let param1 = self.light_in_place_of(old, pos, node);
        let Some(block) = self.blocks.get_mut(&(pos >> 4)) else { return };
        block.nodes[index_in_block(pos)] = MapNode { param1, ..node };
        if !keep_metadata {
            block.meta.remove(&(pos & 15));
        }
    }

    /// The `param1` for `node` when it takes the place of `old`: servers send single nodes
    /// without their light. Luanti works out how the change spreads through the map. Here only
    /// the node itself is lit, from its neighbours, so that a dug hole is not pitch black.
    fn light_in_place_of(&self, old: MapNode, pos: I16Vec3, node: MapNode) -> u8 {
        let def = self.node_defs.get(node.content);
        if def.param_type != ParamType::Light {
            return node.param1;
        }
        let traits =
            |d: &NodeDef| (d.param_type, d.light_propagates, d.sunlight_propagates, d.light_source);
        if traits(def) == traits(self.node_defs.get(old.content)) {
            return old.param1;
        }
        // The day bank is the low half, the night bank the high one.
        let bank = |shift: u8| {
            let from = |dir: I16Vec3| {
                let n = self.node(pos.checked_add(dir)?)?;
                let d = self.node_defs.get(n.content);
                let light =
                    if d.param_type == ParamType::Light { n.param1 >> shift & 15 } else { 0 };
                let sunbeam = dir == I16Vec3::Y && light == LIGHT_SUN && def.sunlight_propagates;
                Some(if sunbeam { LIGHT_SUN } else { light.max(d.light_source).saturating_sub(1) })
            };
            let around = I16Vec3::AXES.into_iter().flat_map(|a| [from(a), from(-a)]);
            around.flatten().fold(def.light_source, u8::max)
        };
        bank(0) | bank(4) << 4
    }
}

fn next_packet<'a>(r: &mut Reader<'a>) -> ruanti_proto::Result<(u16, &'a [u8])> {
    Ok((r.get()?, r.bytes32()?))
}

fn index_in_block(pos: I16Vec3) -> usize {
    let p = (pos & 15).as_usizevec3();
    block_index(p.x, p.y, p.z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruanti_types::{CONTENT_AIR, CONTENT_UNKNOWN, NODES_PER_BLOCK};

    /// A zstd frame that holds its data as it is.
    fn zstd(data: &[u8]) -> Vec<u8> {
        let header = (data.len() as u32) << 3 | 1;
        let mut out = b"\x28\xB5\x2F\xFD\x00\x50".to_vec();
        out.extend(&header.to_le_bytes()[..3]);
        out.extend(data);
        out
    }

    /// Payload of a node definition packet that defines nothing.
    fn no_defs() -> Vec<u8> {
        let list = zstd(&[1, 0, 0, 0, 0, 0, 0]);
        [&(list.len() as u32).to_be_bytes()[..], &list].concat()
    }

    fn block_packet(pos: I16Vec3, node: impl Fn(usize) -> MapNode) -> Vec<u8> {
        let nodes: Vec<MapNode> = (0..NODES_PER_BLOCK).map(node).collect();
        // Flags, lighting, widths; then the nodes; then no metadata.
        let mut data = vec![0, 0xFF, 0xFF, 2, 2];
        data.extend(nodes.iter().flat_map(|n| n.content.to_be_bytes()));
        data.extend(nodes.iter().map(|n| n.param1));
        data.extend(nodes.iter().map(|n| n.param2));
        data.push(0);
        let mut out: Vec<u8> = pos.to_array().iter().flat_map(|v| v.to_be_bytes()).collect();
        out.extend(zstd(&data));
        out.push(0);
        out
    }

    fn record(packets: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 50, 29];
        for (command, payload) in packets {
            out.extend(command.to_be_bytes());
            out.extend((payload.len() as u32).to_be_bytes());
            out.extend(payload);
        }
        out
    }

    fn position(pos: I16Vec3) -> Vec<u8> {
        pos.to_array().iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    fn node(content: u16, param1: u8) -> MapNode {
        MapNode { content, param1, param2: 0 }
    }

    #[test]
    fn later_packets_win() {
        let at = I16Vec3::new(-1, 0, 2);
        let floats = |v: [f32; 5]| v.iter().flat_map(|f| f.to_be_bytes()).collect::<Vec<u8>>();
        let r = Recording::parse(&record(&[
            (NODE_DEFS_COMMAND, no_defs()),
            (ITEM_DEFS_COMMAND, vec![1, 2, 3]),
            (0x34, floats([1.0, 2.0, 3.0, 4.0, 5.0])),
            (0x34, floats([10.0, 20.0, 30.0, -15.0, 90.0])),
            (0x20, block_packet(at, |_| node(7, 0))),
            (0x20, block_packet(at, |i| node(i as u16, 0))),
            (0x29, [&24500u16.to_be_bytes()[..], &72f32.to_be_bytes()].concat()),
            (0x50, vec![1, 0x80, 0]),
            (0x33, vec![0, 20]),
            (0x33, vec![0, 19]),
            (0xFFF0, vec![]),
        ]))
        .unwrap();
        assert_eq!((r.protocol, r.ser_version), (50, 29));
        assert_eq!(r.node_defs, NodeDefs::default());
        assert_eq!(r.node_defs_packet, no_defs());
        assert_eq!(r.item_defs_packet.as_deref(), Some(&[1, 2, 3][..]));
        let position = Vec3::new(10.0, 20.0, 30.0);
        assert_eq!(r.player, Some(PlayerPlace { position, yaw: 90.0, pitch: -15.0 }));
        assert_eq!(r.time, Some(TimeOfDay { time: 500, speed: 72.0 }));
        assert_eq!(r.environment.day_night_ratio, Some(0.5));
        assert_eq!(r.blocks.len(), 1);
        // Block (-1, 0, 2) starts at node (-16, 0, 32); the order in it is X, then Y, then Z.
        assert_eq!(r.node(I16Vec3::new(-15, 0, 32)), Some(node(1, 0)));
        assert_eq!(r.node(I16Vec3::new(-16, 3, 34)), Some(node(3 * 16 + 2 * 256, 0)));
        assert_eq!(r.node(I16Vec3::new(0, 0, 32)), None);
        assert_eq!(r.ignored, BTreeMap::from([(0x33, 2), (0xFFF0, 1)]));
        assert!(r.damaged.is_empty() && !r.cut_off);
    }

    #[test]
    fn damaged_packets_are_skipped() {
        let mut bad_block = block_packet(I16Vec3::ZERO, |_| MapNode::AIR);
        bad_block.truncate(5000);
        let good = block_packet(I16Vec3::ONE, |_| MapNode::AIR);
        let data = record(&[
            (NODE_DEFS_COMMAND, no_defs()),
            (0x20, bad_block),
            (0x20, vec![0, 1]),
            (0x34, vec![0; 19]),
            (0x20, good),
        ]);
        let r = Recording::parse(&data).unwrap();
        assert_eq!(r.damaged[&0x20].count, 2);
        assert_eq!(r.damaged[&0x34], Damaged { count: 1, first: Error::Truncated });
        assert_eq!((r.blocks.len(), r.player, r.cut_off), (1, None, false));

        // Wherever it is cut off, what came before counts.
        let defs_end = 3 + 6 + no_defs().len();
        for end in (0..data.len()).step_by(7) {
            match Recording::parse(&data[..end]) {
                Ok(r) => {
                    assert!(end >= defs_end);
                    assert!(r.blocks.is_empty(), "the good block is the last packet");
                }
                Err(RecordingError::NoHeader) => assert!(end < 3),
                Err(e) => {
                    assert_eq!(e, RecordingError::NoNodeDefs);
                    assert!((3..defs_end).contains(&end));
                }
            }
        }
        assert!(Recording::parse(&data[..data.len() - 1]).unwrap().cut_off);
        // A length that no file can keep.
        let endless = [&data[..defs_end], &[0, 0x20, 0xFF, 0xFF, 0xFF, 0xFF, 1]].concat();
        assert!(Recording::parse(&endless).unwrap().cut_off);
    }

    #[test]
    fn useless_recordings() {
        let parse = |data: &[u8]| Recording::parse(data).unwrap_err();
        assert_eq!(parse(b""), RecordingError::NoHeader);
        assert_eq!(parse(&record(&[])), RecordingError::NoNodeDefs);
        let bad = parse(&record(&[(NODE_DEFS_COMMAND, vec![0, 0])]));
        assert_eq!(bad, RecordingError::BadNodeDefs(Error::Truncated));
        parse(b"<!DOCTYPE html><title>404</title>");
    }

    #[test]
    fn single_nodes() {
        // Unknown nodes are solid and unlit. The lower half is made of them, and above it is air
        // in full sunlight, except for the topmost layer, where it is night.
        let block = block_packet(I16Vec3::ZERO, |i| match i / 16 % 16 {
            0..8 => node(CONTENT_UNKNOWN, 0),
            15 => node(CONTENT_AIR, 0),
            _ => node(CONTENT_AIR, 0x0F),
        });
        let remove = |x, y, z| (0x22, position(I16Vec3::new(x, y, z)));
        let add = |x, y, z, content: u16, keep: u8| {
            let [a, b] = content.to_be_bytes();
            (0x21, [position(I16Vec3::new(x, y, z)), vec![a, b, 0, 5, keep]].concat())
        };
        let r = Recording::parse(&record(&[
            (NODE_DEFS_COMMAND, no_defs()),
            (0x20, block),
            // Under the sun: a shaft two nodes deep, then a tunnel from its bottom.
            remove(4, 7, 4),
            remove(4, 6, 4),
            remove(5, 6, 4),
            // Nowhere near any light.
            remove(1, 1, 1),
            add(8, 8, 8, CONTENT_UNKNOWN, 0),
            add(9, 9, 9, CONTENT_AIR, 1),
            // Not in a recorded block.
            remove(-1, 0, 0),
            add(i16::MAX, i16::MIN, 0, 5, 0),
        ]))
        .unwrap();
        let at = |x, y, z| r.node(I16Vec3::new(x, y, z)).unwrap();
        assert_eq!(at(4, 7, 4), node(CONTENT_AIR, 15));
        assert_eq!(at(4, 6, 4), node(CONTENT_AIR, 15));
        assert_eq!(at(5, 6, 4), node(CONTENT_AIR, 14));
        assert_eq!(at(1, 1, 1), node(CONTENT_AIR, 0));
        assert_eq!(at(8, 8, 8), MapNode { content: CONTENT_UNKNOWN, param1: 0, param2: 5 });
        // Air for air keeps its light.
        assert_eq!(at(9, 9, 9), MapNode { content: CONTENT_AIR, param1: 15, param2: 5 });
        assert_eq!((r.blocks.len(), r.damaged.len()), (1, 0));
    }

    #[test]
    fn metadata_goes_with_its_node() {
        let mut r = Recording::default();
        let block = parse_block(&block_packet(I16Vec3::ZERO, |_| MapNode::AIR)[6..], 29).unwrap();
        r.blocks.insert(I16Vec3::NEG_ONE, block);
        let (kept, lost) = (I16Vec3::new(-16, -15, -14), I16Vec3::new(-1, -2, -3));
        for p in [kept, lost] {
            let meta = &mut r.blocks.get_mut(&I16Vec3::NEG_ONE).unwrap().meta;
            meta.insert(p & 15, Default::default());
        }
        r.set_node(kept, MapNode::AIR, true);
        r.set_node(lost, MapNode::AIR, false);
        let meta = &r.blocks[&I16Vec3::NEG_ONE].meta;
        assert_eq!(meta.keys().collect::<Vec<_>>(), [&I16Vec3::new(0, 1, 2)]);
    }
}
