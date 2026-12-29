//! Ogg Vorbis decoding in Rust, for browsers that cannot do it themselves.

use std::io::Cursor;

use lewton::inside_ogg::OggStreamReader;

/// A file is refused past this many samples over all channels (256 MiB of `f32`).
pub const MAX_DECODED_SAMPLES: usize = 64 << 20;

#[derive(Debug)]
pub enum DecodeError {
    Vorbis(lewton::VorbisError),
    TooLong,
    Empty,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Vorbis(e) => write!(f, "bad Ogg Vorbis: {e}"),
            DecodeError::TooLong => f.write_str("sound is too long"),
            DecodeError::Empty => f.write_str("no audio"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Debug)]
pub struct Decoded {
    pub rate: u32,
    /// One vector per channel, all of the same length.
    pub channels: Vec<Vec<f32>>,
}

/// Decodes a bounded amount per call, so that a long track does not stall a frame.
pub struct Decoder {
    reader: OggStreamReader<Cursor<Vec<u8>>>,
    out: Vec<Vec<f32>>,
}

impl Decoder {
    pub fn new(data: Vec<u8>) -> Result<Self, DecodeError> {
        let reader = OggStreamReader::new(Cursor::new(data)).map_err(DecodeError::Vorbis)?;
        let channels = usize::from(reader.ident_hdr.audio_channels);
        // Web Audio buffers take up to 32 channels.
        if !(1..=32).contains(&channels) || reader.ident_hdr.audio_sample_rate == 0 {
            return Err(DecodeError::Empty);
        }
        Ok(Decoder {
            reader,
            out: vec![Vec::new(); channels],
        })
    }

    /// Decode until at least `samples` more per channel exist. Returns the result
    /// once the file is finished.
    pub fn step(&mut self, samples: usize) -> Result<Option<Decoded>, DecodeError> {
        let goal = self.out[0].len().saturating_add(samples);
        while self.out[0].len() < goal {
            let packet = self
                .reader
                .read_dec_packet_generic::<Vec<Vec<f32>>>()
                .map_err(DecodeError::Vorbis)?;
            let Some(packet) = packet else {
                if self.out[0].is_empty() {
                    return Err(DecodeError::Empty);
                }
                // A short file's end is not trimmed by lewton: cut it to the
                // length the last page states.
                if let Some(length) = self.reader.get_last_absgp() {
                    let length = usize::try_from(length).unwrap_or(usize::MAX);
                    if length > 0 {
                        self.out.iter_mut().for_each(|c| c.truncate(length));
                    }
                }
                return Ok(Some(Decoded {
                    rate: self.reader.ident_hdr.audio_sample_rate,
                    channels: std::mem::take(&mut self.out),
                }));
            };
            for (out, part) in self.out.iter_mut().zip(packet) {
                out.extend(part);
            }
            if self.out[0].len() * self.out.len() > MAX_DECODED_SAMPLES {
                return Err(DecodeError::TooLong);
            }
        }
        Ok(None)
    }
}
