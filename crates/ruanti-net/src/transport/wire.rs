//! Byte layout of datagrams.
//!
//! A datagram is a 7 byte base header (`u32` protocol id, `u16` sender peer id, `u8` channel)
//! followed by one packet. A reliable packet wraps another packet.

/// Marks a datagram as belonging to this protocol.
pub const PROTOCOL_ID: u32 = 0x4f45_7403;
/// Largest datagram either side sends, headers included.
pub const MAX_DATAGRAM_SIZE: usize = 512;
/// Number of independent ordered streams.
pub const CHANNEL_COUNT: usize = 3;

/// Peer id of a client that has not been given one yet.
pub const PEER_ID_UNASSIGNED: u16 = 0;
/// Peer id of the server.
pub const PEER_ID_SERVER: u16 = 1;

pub(super) const BASE_HEADER_SIZE: usize = 7;
pub(super) const ORIGINAL_HEADER_SIZE: usize = 1;
pub(super) const RELIABLE_HEADER_SIZE: usize = 3;
pub(super) const SPLIT_HEADER_SIZE: usize = 7;

const TYPE_CONTROL: u8 = 0;
const TYPE_ORIGINAL: u8 = 1;
const TYPE_SPLIT: u8 = 2;
const TYPE_RELIABLE: u8 = 3;

const CONTROL_ACK: u8 = 0;
const CONTROL_SET_PEER_ID: u8 = 1;
const CONTROL_PING: u8 = 2;
const CONTROL_DISCONNECT: u8 = 3;

/// A packet without its base header.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Packet<'a> {
    Ack(u16),
    SetPeerId(u16),
    Ping,
    Disconnect,
    Original(&'a [u8]),
    Split(Chunk<'a>),
    Reliable { seqnum: u16, inner: &'a [u8] },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Chunk<'a> {
    pub seqnum: u16,
    pub count: u16,
    pub index: u16,
    pub data: &'a [u8],
}

/// Why a datagram was ignored. Nothing about the connection changes when this is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DatagramError {
    #[error("datagram is shorter than its headers")]
    TooShort,
    #[error("datagram does not carry the protocol id")]
    WrongProtocol,
    #[error("channel {0} does not exist")]
    BadChannel(u8),
    #[error("datagram claims to come from peer {0}, not from the server")]
    NotFromServer(u16),
    #[error("unknown packet type {0}")]
    BadPacketType(u8),
    #[error("unknown control type {0}")]
    BadControlType(u8),
    #[error("reliable packet inside a reliable packet")]
    NestedReliable,
    #[error("split packet chunk does not fit its message")]
    BadSplit,
}

pub(super) struct Datagram<'a> {
    pub sender: u16,
    pub channel: usize,
    pub body: &'a [u8],
}

pub(super) fn parse_datagram(bytes: &[u8]) -> Result<Datagram<'_>, DatagramError> {
    let Some((header, body)) = bytes.split_first_chunk::<BASE_HEADER_SIZE>() else {
        return Err(DatagramError::TooShort);
    };
    let [p0, p1, p2, p3, s0, s1, channel] = *header;
    if u32::from_be_bytes([p0, p1, p2, p3]) != PROTOCOL_ID {
        return Err(DatagramError::WrongProtocol);
    }
    if usize::from(channel) >= CHANNEL_COUNT {
        return Err(DatagramError::BadChannel(channel));
    }
    Ok(Datagram {
        sender: u16::from_be_bytes([s0, s1]),
        channel: channel.into(),
        body,
    })
}

pub(super) fn parse_packet(body: &[u8]) -> Result<Packet<'_>, DatagramError> {
    let (&packet_type, rest) = body.split_first().ok_or(DatagramError::TooShort)?;
    match packet_type {
        TYPE_CONTROL => match *rest {
            [] => Err(DatagramError::TooShort),
            [CONTROL_ACK, a, b, ..] => Ok(Packet::Ack(u16::from_be_bytes([a, b]))),
            [CONTROL_SET_PEER_ID, a, b, ..] => Ok(Packet::SetPeerId(u16::from_be_bytes([a, b]))),
            [CONTROL_ACK | CONTROL_SET_PEER_ID, ..] => Err(DatagramError::TooShort),
            [CONTROL_PING, ..] => Ok(Packet::Ping),
            [CONTROL_DISCONNECT, ..] => Ok(Packet::Disconnect),
            [other, ..] => Err(DatagramError::BadControlType(other)),
        },
        TYPE_ORIGINAL if rest.is_empty() => Err(DatagramError::TooShort),
        TYPE_ORIGINAL => Ok(Packet::Original(rest)),
        TYPE_SPLIT => {
            let Some((&[s0, s1, c0, c1, i0, i1], data)) = rest.split_first_chunk::<6>() else {
                return Err(DatagramError::TooShort);
            };
            Ok(Packet::Split(Chunk {
                seqnum: u16::from_be_bytes([s0, s1]),
                count: u16::from_be_bytes([c0, c1]),
                index: u16::from_be_bytes([i0, i1]),
                data,
            }))
        }
        TYPE_RELIABLE => {
            let Some((&seqnum, inner)) = rest.split_first_chunk::<2>() else {
                return Err(DatagramError::TooShort);
            };
            Ok(Packet::Reliable {
                seqnum: u16::from_be_bytes(seqnum),
                inner,
            })
        }
        other => Err(DatagramError::BadPacketType(other)),
    }
}

pub(super) fn datagram(sender: u16, channel: usize, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BASE_HEADER_SIZE + body.len());
    out.extend_from_slice(&PROTOCOL_ID.to_be_bytes());
    out.extend_from_slice(&sender.to_be_bytes());
    out.push(channel as u8);
    out.extend_from_slice(body);
    out
}

pub(super) fn ack(seqnum: u16) -> [u8; 4] {
    let [a, b] = seqnum.to_be_bytes();
    [TYPE_CONTROL, CONTROL_ACK, a, b]
}

pub(super) const PING: [u8; 2] = [TYPE_CONTROL, CONTROL_PING];
pub(super) const DISCONNECT: [u8; 2] = [TYPE_CONTROL, CONTROL_DISCONNECT];

pub(super) fn original(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ORIGINAL_HEADER_SIZE + data.len());
    out.push(TYPE_ORIGINAL);
    out.extend_from_slice(data);
    out
}

pub(super) fn split(chunk: &Chunk<'_>) -> Vec<u8> {
    let mut out = Vec::with_capacity(SPLIT_HEADER_SIZE + chunk.data.len());
    out.push(TYPE_SPLIT);
    out.extend_from_slice(&chunk.seqnum.to_be_bytes());
    out.extend_from_slice(&chunk.count.to_be_bytes());
    out.extend_from_slice(&chunk.index.to_be_bytes());
    out.extend_from_slice(chunk.data);
    out
}

pub(super) fn reliable(seqnum: u16, inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(RELIABLE_HEADER_SIZE + inner.len());
    out.push(TYPE_RELIABLE);
    out.extend_from_slice(&seqnum.to_be_bytes());
    out.extend_from_slice(inner);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout_matches_the_reference() {
        assert_eq!(
            datagram(0x1234, 2, &PING),
            [0x4f, 0x45, 0x74, 0x03, 0x12, 0x34, 2, 0, 2]
        );
        assert_eq!(
            reliable(65500, &original(&[0, 0])),
            [3, 0xff, 0xdc, 1, 0, 0]
        );
        let chunk = Chunk {
            seqnum: 0x0102,
            count: 0x0304,
            index: 0x0005,
            data: &[9, 8],
        };
        assert_eq!(split(&chunk), [2, 1, 2, 3, 4, 0, 5, 9, 8]);
        assert_eq!(ack(0xabcd), [0, 0, 0xab, 0xcd]);
    }

    #[test]
    fn rejects_malformed_datagrams() {
        let good = datagram(1, 0, &PING);
        assert!(parse_datagram(&good).is_ok());
        assert_eq!(
            parse_datagram(&good[..6]).err(),
            Some(DatagramError::TooShort)
        );
        let mut wrong = good.clone();
        wrong[0] = 0;
        assert_eq!(
            parse_datagram(&wrong).err(),
            Some(DatagramError::WrongProtocol)
        );
        wrong = good;
        wrong[6] = 3;
        assert_eq!(
            parse_datagram(&wrong).err(),
            Some(DatagramError::BadChannel(3))
        );
    }

    #[test]
    fn rejects_truncated_packets_of_every_type() {
        for body in [
            &[][..],
            &[0],
            &[0, 0, 1],
            &[0, 1, 1],
            &[1],
            &[2, 0, 0, 0, 1, 0],
            &[3, 0],
        ] {
            assert_eq!(parse_packet(body), Err(DatagramError::TooShort), "{body:?}");
        }
        assert_eq!(parse_packet(&[4, 0]), Err(DatagramError::BadPacketType(4)));
        assert_eq!(parse_packet(&[0, 4]), Err(DatagramError::BadControlType(4)));
    }
}
