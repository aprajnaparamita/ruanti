//! Map blocks and node metadata.
use crate::compress::{MAX_SMALL, zlib, zstd};
use crate::item::{InventoryUpdate, slot_budget};
use crate::{Error, Reader, Result};
use ruanti_types::*;
use std::collections::HashMap;

/// Oldest block format we read. Servers with protocol 37 or later cannot write anything
/// below 24, so the conversions for even older blocks would never run.
pub const SER_VERSION_MIN: u8 = 23;
/// Newest block format we read, and the version to offer in `ToServer::Init`.
pub const SER_VERSION_MAX: u8 = 29;

/// Parses the `data` of `ToClient::BlockData`. `version` is the serialization version the
/// server chose in its hello packet.
pub fn parse_block(data: &[u8], version: u8) -> Result<MapBlock> {
    if !(SER_VERSION_MIN..=SER_VERSION_MAX).contains(&version) {
        return Err(Error::Unsupported { what: "map block", version });
    }
    let unpacked;
    // Since version 29 one zstd frame holds everything but the network-only tail.
    // Before that, the nodes and the metadata were separate zlib streams.
    let mut r = Reader::new(data);
    let mut outer = r;
    if version >= 29 {
        let (bytes, used) = zstd(data, MAX_SMALL)?;
        unpacked = bytes;
        r = Reader::new(&unpacked);
        outer.take(used)?;
    }
    let flags = r.get::<u8>()?;
    let lighting_complete = if version >= 27 { r.get()? } else { 0xFFFF };
    let content_width = r.get::<u8>()?;
    let params_width = r.get::<u8>()?;
    if !matches!(content_width, 1 | 2) || params_width != 2 {
        return Err(Error::Invalid("bad node width in map block"));
    }

    let nodes;
    let meta;
    if version >= 29 {
        nodes = read_nodes(&mut r, content_width)?;
        meta = parse_node_metas(r.rest(), false);
    } else {
        let (bytes, used) = zlib(r.peek_rest(), MAX_SMALL)?;
        r.take(used)?;
        nodes = read_nodes(&mut Reader::new(&bytes), content_width)?;
        meta = zlib(r.peek_rest(), MAX_SMALL).and_then(|(bytes, used)| {
            r.take(used)?;
            parse_node_metas(&bytes, false)
        });
        outer = r;
    }
    let meta = meta.unwrap_or_else(|e| {
        // The nodes are still good, and a missing block is worse than a missing sign text.
        log::warn!("ignoring broken node metadata in map block: {e}");
        HashMap::new()
    });
    // A version byte for network-only data, of which there is none yet.
    outer.get::<u8>()?;
    outer.finish("map block");
    Ok(MapBlock {
        nodes,
        is_underground: flags & 1 != 0,
        generated: flags & 8 == 0,
        lighting_complete,
        meta,
    })
}

fn read_nodes(r: &mut Reader, content_width: u8) -> Result<Box<[MapNode; NODES_PER_BLOCK]>> {
    let content = r.take(NODES_PER_BLOCK * content_width as usize)?;
    let param1 = r.take(NODES_PER_BLOCK)?;
    let param2 = r.take(NODES_PER_BLOCK)?;
    let mut nodes = Vec::with_capacity(NODES_PER_BLOCK);
    for i in 0..NODES_PER_BLOCK {
        let (param1, mut param2) = (param1[i], param2[i]);
        let content = if content_width == 2 {
            u16::from_be_bytes([content[i * 2], content[i * 2 + 1]])
        } else {
            // One-byte ids above 0x7F borrow four more bits from param2.
            let mut c = u16::from(content[i]);
            if c > 0x7F {
                c = c << 4 | u16::from(param2 >> 4);
                param2 &= 0x0F;
            }
            c
        };
        nodes.push(MapNode { content, param1, param2 });
    }
    nodes.into_boxed_slice().try_into().map_err(|_| Error::Truncated)
}

/// Parses a decompressed metadata list. Positions are inside the block, or world positions
/// when `absolute` is set, as in `ToClient::NodeMetaChanged`.
pub fn parse_node_metas(data: &[u8], absolute: bool) -> Result<HashMap<I16Vec3, NodeMeta>> {
    let mut metas = HashMap::new();
    let r = &mut Reader::new(data);
    let version = r.get::<u8>()?;
    if version > 2 {
        return Err(Error::Unsupported { what: "node metadata", version });
    }
    if version > 0 {
        let mut slots = slot_budget(data.len());
        for _ in 0..r.get::<u16>()? {
            let pos = if absolute {
                r.get()?
            } else {
                let p = r.get::<u16>()? as i16;
                if p >= NODES_PER_BLOCK as i16 || p < 0 {
                    return Err(Error::Invalid("node metadata position outside block"));
                }
                I16Vec3::new(p & 15, p >> 4 & 15, p >> 8)
            };
            let meta = read_node_meta(r, version, &mut slots)?;
            metas.entry(pos).or_insert(meta);
        }
    }
    r.finish("node metadata");
    Ok(metas)
}

fn read_node_meta(r: &mut Reader, version: u8, slots: &mut usize) -> Result<NodeMeta> {
    let mut meta = NodeMeta::default();
    for _ in 0..r.get::<u32>()? {
        let name = r.get::<String>()?;
        let value = r.bytes32()?.to_vec();
        if version >= 2 && r.get::<u8>()? == 1 {
            meta.private.insert(name.clone());
        }
        meta.fields.insert(name, value);
    }
    meta.inventory = InventoryUpdate::read(r, slots)?.into_inventory();
    Ok(meta)
}
