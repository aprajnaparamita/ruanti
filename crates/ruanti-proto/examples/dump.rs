//! Prints the packets of a recording made by `capture`.
use ruanti_proto::{ToClient, parse_block};

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump <recording>");
    let data = std::fs::read(path).expect("cannot read recording");
    let protocol = u16::from_be_bytes([data[0], data[1]]);
    let mut rest = &data[3..];
    while let Some((head, tail)) = rest.split_first_chunk::<6>() {
        let command = u16::from_be_bytes([head[0], head[1]]);
        let len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
        let (payload, tail) = tail.split_at(len as usize);
        rest = tail;
        match ToClient::parse(command, payload, protocol) {
            Ok(ToClient::BlockData { pos, data: block }) => {
                let block = parse_block(&block, data[2]).map(|b| (b.nodes[0], b.meta));
                println!("{command:#04x} block {pos}: {block:?}");
            }
            packet => println!("{command:#04x} {packet:?}"),
        }
    }
}
