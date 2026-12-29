//! The one file a demo needs. All numbers are big endian:
//!
//! ```text
//! magic       8 bytes, "ruantidm"
//! version     u16, 1
//! recording   bytes
//! media       file list
//! base        file list
//!
//! file list   count u32, then per file: name (bytes, UTF-8), contents (bytes)
//! bytes       length u32, then as many bytes
//! ```
//!
//! Nothing is compressed, because the web server does that.
use ruanti_proto::Reader;
use ruanti_tex::TextureSource;
use std::collections::BTreeMap;

const MAGIC: [u8; 8] = *b"ruantidm";
const VERSION: u16 = 1;

/// Files by name.
pub type Files<'a> = BTreeMap<&'a str, &'a [u8]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BundleError {
    #[error("this is not a demo bundle")]
    NotABundle,
    #[error("the demo bundle has version {0}, and only version {VERSION} can be read")]
    Version(u16),
    #[error("the demo bundle is damaged or cut off")]
    Damaged,
    #[error("a file is too large for a demo bundle")]
    TooLarge,
}

/// What a file is good for, going by its name like the reference client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Model,
}

impl MediaKind {
    /// `None` for sounds, translations and fonts, which a demo does without.
    pub fn of(name: &str) -> Option<MediaKind> {
        let is = |endings: &[&str]| endings.iter().any(|e| name.ends_with(e) && name != *e);
        if is(&[".png", ".jpg", ".tga"]) {
            Some(MediaKind::Image)
        } else if is(&[".x", ".b3d", ".obj", ".gltf", ".glb"]) {
            Some(MediaKind::Model)
        } else {
            None
        }
    }
}

/// A recording and the files it takes to draw it. The contents stay where they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle<'a> {
    /// For [`Recording::parse`](super::Recording::parse).
    pub recording: &'a [u8],
    /// What the server offered.
    pub media: Files<'a>,
    /// Luanti's own `textures/base/pack`. Names may be the same as in `media`.
    pub base: Files<'a>,
}

impl<'a> Bundle<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, BundleError> {
        let r = &mut Reader::new(data);
        if r.take(MAGIC.len()) != Ok(&MAGIC) {
            return Err(BundleError::NotABundle);
        }
        let version = r.get().map_err(|_| BundleError::Damaged)?;
        if version != VERSION {
            return Err(BundleError::Version(version));
        }
        let bundle = Bundle { recording: bytes(r)?, media: files(r)?, base: files(r)? };
        if r.has_more() { Err(BundleError::Damaged) } else { Ok(bundle) }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, BundleError> {
        let mut out = MAGIC.to_vec();
        out.extend(VERSION.to_be_bytes());
        put_bytes(&mut out, self.recording)?;
        for files in [&self.media, &self.base] {
            put_length(&mut out, files.len())?;
            for (name, contents) in files {
                put_bytes(&mut out, name.as_bytes())?;
                put_bytes(&mut out, contents)?;
            }
        }
        Ok(out)
    }

    /// Adds all images to those that texture strings can name.
    pub fn fill_textures(&self, textures: &mut TextureSource) {
        for (name, data) in &self.media {
            // The source would drop the models, but only after they have been copied.
            if MediaKind::of(name) == Some(MediaKind::Image) {
                textures.insert_media(name, data.to_vec());
            }
        }
        for (name, data) in &self.base {
            textures.insert_base(name, data.to_vec());
        }
    }
}

fn bytes<'a>(r: &mut Reader<'a>) -> Result<&'a [u8], BundleError> {
    let length = r.get::<u32>().map_err(|_| BundleError::Damaged)?;
    r.take(length as usize).map_err(|_| BundleError::Damaged)
}

fn files<'a>(r: &mut Reader<'a>) -> Result<Files<'a>, BundleError> {
    let count = r.get::<u32>().map_err(|_| BundleError::Damaged)?;
    let mut out = Files::new();
    for _ in 0..count {
        let name = std::str::from_utf8(bytes(r)?).map_err(|_| BundleError::Damaged)?;
        out.insert(name, bytes(r)?);
    }
    Ok(out)
}

fn put_length(out: &mut Vec<u8>, length: usize) -> Result<(), BundleError> {
    let length = u32::try_from(length).map_err(|_| BundleError::TooLarge)?;
    out.extend(length.to_be_bytes());
    Ok(())
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), BundleError> {
    put_length(out, bytes.len())?;
    out.extend(bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Vec<u8> {
        let bundle = Bundle {
            recording: b"packets",
            media: [("a.png", &b"server's"[..]), ("b.obj", b"v 0 0 0"), ("ü.png", b"")].into(),
            base: [("a.png", &b"base"[..])].into(),
        };
        let bytes = bundle.to_bytes().unwrap();
        assert_eq!(Bundle::parse(&bytes).unwrap(), bundle);
        bytes
    }

    #[test]
    fn layout() {
        let media: Files = [("a", &b"xy"[..])].into();
        let bytes = Bundle { recording: b"r", media, base: Files::new() }.to_bytes().unwrap();
        let expected = b"ruantidm\0\x01\0\0\0\x01r\0\0\0\x01\0\0\0\x01a\0\0\0\x02xy\0\0\0\0";
        assert_eq!(bytes, expected);
        let view = Bundle::parse(&bytes).unwrap();
        assert!(bytes.as_ptr_range().contains(&view.media["a"].as_ptr()), "not a copy");
    }

    #[test]
    fn bad_bundles() {
        let good = example();
        for end in 0..good.len() {
            let expected = if end < 8 { BundleError::NotABundle } else { BundleError::Damaged };
            assert_eq!(Bundle::parse(&good[..end]), Err(expected), "cut off at {end}");
        }
        assert_eq!(Bundle::parse(&[&good[..], b"x"].concat()), Err(BundleError::Damaged));
        assert_eq!(Bundle::parse(b"<!DOCTYPE html>"), Err(BundleError::NotABundle));
        let mut newer = good.clone();
        newer[9] = 2;
        assert_eq!(Bundle::parse(&newer), Err(BundleError::Version(2)));
        // Any single wrong byte gives another bundle or an error, but no panic.
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xFF;
            let _ = Bundle::parse(&bad);
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(MediaKind::of("default_dirt.png"), Some(MediaKind::Image));
        assert_eq!(MediaKind::of("a.b.b3d"), Some(MediaKind::Model));
        for name in ["", ".png", "dirt.PNG", "dig.ogg", "mod.de.tr", "png"] {
            assert_eq!(MediaKind::of(name), None, "{name}");
        }
    }
}
