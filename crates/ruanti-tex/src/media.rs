//! Image files by name, and the order in which a name is looked up (`texturepaths.cpp`,
//! `SourceImageCache`).

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("media file {0:?} does not match its announced SHA-1")]
    Checksum(String),
}

/// Extensions tried, in this order, for files of a texture pack or the base pack.
const EXTENSIONS: [&str; 3] = [".png", ".jpg", ".tga"];

pub fn sha1(data: &[u8]) -> [u8; 20] {
    sha1_smol::Sha1::from(data).digest().bytes()
}

fn stem(name: &str) -> &str {
    let stripped = EXTENSIONS.iter().find_map(|e| name.strip_suffix(e));
    stripped.filter(|s| !s.is_empty()).unwrap_or(name)
}

/// Files of a local pack, keyed by name without extension, then by extension rank.
type Pack = HashMap<String, [Option<Arc<[u8]>>; 3]>;

/// The image files available to texture strings.
///
/// Lookup order: the user's texture pack (any extension), then server media (exact name), then
/// the base pack shipped with the client (any extension).
#[derive(Default)]
pub struct MediaStore {
    server: HashMap<String, Arc<[u8]>>,
    pack: Pack,
    base: Pack,
}

fn insert_pack(pack: &mut Pack, name: &str, data: Vec<u8>) {
    let Some(rank) = EXTENSIONS.iter().position(|e| name.ends_with(e)) else {
        return;
    };
    pack.entry(stem(name).to_owned()).or_default()[rank] = Some(data.into());
}

fn find_pack<'a>(pack: &'a Pack, name: &str) -> Option<&'a Arc<[u8]>> {
    pack.get(stem(name))?.iter().flatten().next()
}

impl MediaStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file sent by the server. Only `.png`, `.jpg` and `.tga` names are images; others
    /// are ignored and `false` is returned.
    pub fn insert(&mut self, name: &str, data: Vec<u8>) -> bool {
        let image = EXTENSIONS.iter().any(|e| name.ends_with(e));
        if image {
            self.server.insert(name.to_owned(), data.into());
        }
        image
    }

    /// Like [`insert`](Self::insert), after checking the hash the server announced.
    pub fn insert_checked(
        &mut self,
        name: &str,
        data: Vec<u8>,
        expected: &[u8; 20],
    ) -> Result<bool, MediaError> {
        if sha1(&data) != *expected {
            return Err(MediaError::Checksum(name.to_owned()));
        }
        Ok(self.insert(name, data))
    }

    pub fn insert_texture_pack(&mut self, name: &str, data: Vec<u8>) {
        insert_pack(&mut self.pack, name, data);
    }

    pub fn insert_base(&mut self, name: &str, data: Vec<u8>) {
        insert_pack(&mut self.base, name, data);
    }

    pub fn find(&self, name: &str) -> Option<&Arc<[u8]>> {
        find_pack(&self.pack, name)
            .or_else(|| self.server.get(name))
            .or_else(|| find_pack(&self.base, name))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// Whether a change to the file `changed` can change what `name` resolves to.
    pub(crate) fn affects(changed: &str, name: &str) -> bool {
        stem(changed) == stem(name)
    }

    /// Forgets server media, for a new connection.
    pub fn clear_server(&mut self) {
        self.server.clear();
    }
}
