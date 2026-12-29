//! Bounded decompression. Each function returns the data and how much input it used,
//! because old map blocks hold several streams back to back.
use crate::{Error, Result};
use miniz_oxide::inflate::{TINFLStatus, core as inflate};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
use std::cell::RefCell;

/// Limit for node and item definitions and for all files of one media packet.
pub const MAX_LARGE: usize = 64 * 1024 * 1024;
/// Limit for one map block, a metadata update or a particle batch.
pub const MAX_SMALL: usize = 16 * 1024 * 1024;

/// The decoder reserves the window a frame asks for before it sees any data. Servers
/// compress at level 10 at most, which uses 4 MiB; the format recommends to accept 8.
const MAX_ZSTD_WINDOW: u64 = 8 * 1024 * 1024;

pub fn zstd(input: &[u8], limit: usize) -> Result<(Vec<u8>, usize)> {
    thread_local! {
        // Reused, because its tables and window cost more to set up than a block to decode.
        static DECODER: RefCell<FrameDecoder> = RefCell::new({
            let mut d = FrameDecoder::new();
            d.set_max_window_size(MAX_ZSTD_WINDOW);
            d
        });
    }
    let failed = |e: &dyn std::fmt::Display| Error::Decompress(e.to_string());
    DECODER.with_borrow_mut(|decoder| {
        let mut rest = input;
        let mut out = Vec::new();
        decoder.reset(&mut rest).map_err(|e| failed(&e))?;
        while !decoder.is_finished() {
            decoder
                .decode_blocks(&mut rest, BlockDecodingStrategy::UptoBytes(1 << 17))
                .map_err(|e| failed(&e))?;
            if out.len() + decoder.can_collect() > limit {
                return Err(Error::TooLarge("decompressed data"));
            }
            decoder.collect_to_writer(&mut out).map_err(|e| failed(&e))?;
        }
        if out.len() > limit {
            return Err(Error::TooLarge("decompressed data"));
        }
        Ok((out, input.len() - rest.len()))
    })
}

pub fn zlib(input: &[u8], limit: usize) -> Result<(Vec<u8>, usize)> {
    use inflate::inflate_flags::*;
    let flags = TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut state = Box::<inflate::DecompressorOxide>::default();
    let mut out = vec![0; input.len().saturating_mul(4).clamp(1024.min(limit), limit)];
    let (mut used, mut written) = (0, 0);
    loop {
        let (status, i, o) =
            inflate::decompress(&mut state, &input[used..], &mut out, written, flags);
        used += i;
        written += o;
        match status {
            TINFLStatus::Done => {
                out.truncate(written);
                return Ok((out, used));
            }
            TINFLStatus::HasMoreOutput if out.len() >= limit => {
                return Err(Error::TooLarge("decompressed data"));
            }
            TINFLStatus::HasMoreOutput => {
                out.resize(out.len().saturating_mul(2).clamp(1, limit), 0);
            }
            e => return Err(Error::Decompress(format!("zlib: {e:?}"))),
        }
    }
}

/// Packets switched from zlib to zstd at protocol 48.
pub(crate) fn for_protocol(input: &[u8], protocol: u16) -> Result<Vec<u8>> {
    let f = if protocol >= 48 { zstd } else { zlib };
    f(input, MAX_LARGE).map(|(data, _)| data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zlib_stops_at_stream_end_and_limit() {
        let data = vec![7u8; 100_000];
        let mut packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
        let n = packed.len();
        packed.extend(b"tail");
        assert_eq!(zlib(&packed, 100_000).unwrap(), (data, n));
        assert_eq!(zlib(&packed, 99_999), Err(Error::TooLarge("decompressed data")));
        assert!(zlib(&packed[..n - 6], 1 << 20).is_err());
        packed[n - 1] ^= 1;
        assert!(zlib(&packed, 1 << 20).is_err(), "checksum must be verified");
    }

    #[test]
    fn zstd_stops_at_frame_end_and_limit() {
        use ruzstd::encoding::{CompressionLevel, compress_to_vec};
        let data: Vec<u8> = (0..300_000u32).map(|i| (i / 1000) as u8).collect();
        let mut packed = compress_to_vec(&data[..], CompressionLevel::Fastest);
        let n = packed.len();
        packed.extend(b"tail");
        assert_eq!(zstd(&packed, 300_000).unwrap(), (data, n));
        assert_eq!(zstd(&packed, 299_999), Err(Error::TooLarge("decompressed data")));
        assert!(zstd(&packed[..n / 2], 1 << 20).is_err());
        // Works again after an error.
        assert!(zstd(&packed, 1 << 20).is_ok());
    }

    #[test]
    fn zstd_real_encoder() {
        // `printf 'hello hello hello hello\n' | zstd -c | xxd -i` would do; this is the
        // raw-block form, written out by hand: magic, no flags + 1 MiB window, last raw block.
        let frame = b"\x28\xB5\x2F\xFD\x00\x50\x19\x00\x00abc";
        assert_eq!(zstd(frame, 10).unwrap(), (b"abc".to_vec(), frame.len()));
        // A 128 MiB window must be refused before it is allocated.
        assert!(zstd(b"\x28\xB5\x2F\xFD\x00\x88\x19\x00\x00abc", 10).is_err());
    }
}
