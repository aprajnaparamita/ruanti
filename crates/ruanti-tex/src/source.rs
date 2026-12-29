//! `TextureSource`: texture strings to images, cached.

use crate::generate::{Generator, MeshFilter, Store};
use crate::image::{Image, Limits};
use crate::media::{MediaError, MediaStore};
use crate::{average_color, decode};
use ruanti_types::Color;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub const DEFAULT_CACHE_BUDGET: usize = 96 * 1024 * 1024;

/// The 256 colours a `param2` value indexes.
pub type Palette = [Color; 256];

/// Approximate bookkeeping bytes per cache entry, so that many tiny entries are still bounded.
const ENTRY_OVERHEAD: usize = 96;

struct Entry {
    image: Option<Arc<Image>>,
    sources: Arc<[String]>,
    tick: u64,
}

/// Least recently used cache with a byte budget.
struct Cache {
    entries: HashMap<Arc<str>, Entry>,
    order: BTreeMap<u64, Arc<str>>,
    bytes: usize,
    budget: usize,
    tick: u64,
}

fn cost(key: &str, entry: &Entry) -> usize {
    let sources: usize = entry.sources.iter().map(|s| s.len() + 24).sum();
    ENTRY_OVERHEAD + key.len() + sources + entry.image.as_ref().map_or(0, |i| i.rgba.len())
}

impl Cache {
    fn new(budget: usize) -> Self {
        Cache { entries: HashMap::new(), order: BTreeMap::new(), bytes: 0, budget, tick: 0 }
    }

    fn get(&mut self, key: &str) -> Option<&Entry> {
        let entry = self.entries.get_mut(key)?;
        self.tick += 1;
        if let Some(k) = self.order.remove(&entry.tick) {
            self.order.insert(self.tick, k);
        }
        entry.tick = self.tick;
        Some(entry)
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.order.remove(&entry.tick);
            self.bytes -= cost(key, &entry);
        }
    }

    fn insert(&mut self, key: &str, image: Option<Arc<Image>>, sources: Arc<[String]>) {
        self.remove(key);
        self.tick += 1;
        let entry = Entry { image, sources, tick: self.tick };
        let size = cost(key, &entry);
        if size > self.budget {
            return;
        }
        let key: Arc<str> = key.into();
        self.order.insert(self.tick, key.clone());
        self.entries.insert(key, entry);
        self.bytes += size;
        self.trim();
    }

    fn trim(&mut self) {
        while self.bytes > self.budget {
            let Some((_, key)) = self.order.pop_first() else { break };
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes -= cost(&key, &entry);
            }
        }
    }
}

struct Images {
    media: MediaStore,
    limits: Limits,
    /// Decoded files.
    files: Cache,
    /// Finished texture strings, failures included.
    built: Cache,
}

impl Store for Images {
    fn source_image(&mut self, name: &str) -> Option<Arc<Image>> {
        if let Some(entry) = self.files.get(name) {
            return entry.image.clone();
        }
        let data = self.media.find(name)?;
        let image = match decode(data, &self.limits) {
            Ok(image) => Some(Arc::new(image)),
            Err(e) => {
                log::warn!("{name:?}: {e}");
                None
            }
        };
        self.files.insert(name, image.clone(), Arc::new([]));
        image
    }

    fn built(&mut self, name: &str) -> Option<(Arc<Image>, Arc<[String]>)> {
        let entry = self.built.get(name)?;
        Some((entry.image.clone()?, entry.sources.clone()))
    }
}

/// Builds and caches the image for any texture string.
pub struct TextureSource {
    images: Images,
    palettes: HashMap<String, (Arc<Palette>, Arc<[String]>)>,
    mesh_filter: MeshFilter,
}

impl Default for TextureSource {
    fn default() -> Self {
        Self::new(MediaStore::new())
    }
}

impl TextureSource {
    pub fn new(media: MediaStore) -> Self {
        let mut source = TextureSource {
            images: Images {
                media,
                limits: Limits::default(),
                files: Cache::new(0),
                built: Cache::new(0),
            },
            palettes: HashMap::new(),
            mesh_filter: MeshFilter::default(),
        };
        source.set_cache_budget(DEFAULT_CACHE_BUDGET);
        source
    }

    /// Splits `bytes` between decoded files (a quarter) and finished textures.
    pub fn set_cache_budget(&mut self, bytes: usize) {
        self.images.files.budget = bytes / 4;
        self.images.built.budget = bytes - bytes / 4;
        self.images.files.trim();
        self.images.built.trim();
    }

    pub fn cached_bytes(&self) -> usize {
        self.images.files.bytes + self.images.built.bytes
    }

    pub fn set_limits(&mut self, limits: Limits) {
        self.images.limits = limits;
        self.clear_cache();
    }

    pub fn set_mesh_filter(&mut self, filter: MeshFilter) {
        self.mesh_filter = filter;
        self.clear_cache();
    }

    pub fn clear_cache(&mut self) {
        let budget = self.images.files.budget + self.images.built.budget;
        self.images.files = Cache::new(0);
        self.images.built = Cache::new(0);
        self.palettes.clear();
        self.set_cache_budget(budget);
    }

    pub fn media(&self) -> &MediaStore {
        &self.images.media
    }

    /// Forgets server media and everything built, for a new connection.
    pub fn clear_server_media(&mut self) {
        self.images.media.clear_server();
        self.clear_cache();
    }

    /// Adds server media and drops everything built from that name. Returns the texture strings
    /// that were dropped, which the caller should build again if it shows them.
    pub fn insert_media(&mut self, name: &str, data: Vec<u8>) -> Vec<String> {
        if self.images.media.insert(name, data) { self.invalidate(name) } else { Vec::new() }
    }

    /// [`insert_media`](Self::insert_media) with the server's SHA-1 checked first.
    pub fn insert_media_checked(
        &mut self,
        name: &str,
        data: Vec<u8>,
        sha1: &[u8; 20],
    ) -> Result<Vec<String>, MediaError> {
        let added = self.images.media.insert_checked(name, data, sha1)?;
        Ok(if added { self.invalidate(name) } else { Vec::new() })
    }

    pub fn insert_texture_pack(&mut self, name: &str, data: Vec<u8>) -> Vec<String> {
        self.images.media.insert_texture_pack(name, data);
        self.invalidate(name)
    }

    pub fn insert_base(&mut self, name: &str, data: Vec<u8>) -> Vec<String> {
        self.images.media.insert_base(name, data);
        self.invalidate(name)
    }

    fn invalidate(&mut self, file: &str) -> Vec<String> {
        let uses = |sources: &[String]| sources.iter().any(|s| MediaStore::affects(file, s));
        let images = &mut self.images;
        let files: Vec<Arc<str>> =
            images.files.entries.keys().filter(|k| MediaStore::affects(file, k)).cloned().collect();
        for key in files {
            images.files.remove(&key);
        }
        let stale: Vec<Arc<str>> = images
            .built
            .entries
            .iter()
            .filter(|(_, e)| uses(&e.sources))
            .map(|(k, _)| k.clone())
            .collect();
        for key in &stale {
            images.built.remove(key);
        }
        self.palettes.retain(|_, (_, sources)| !uses(sources));
        stale.iter().map(|k| k.to_string()).collect()
    }

    fn build(&mut self, name: &str) -> (Option<Arc<Image>>, Arc<[String]>) {
        if let Some(entry) = self.images.built.get(name) {
            return (entry.image.clone(), entry.sources.clone());
        }
        // A lone file name needs no copy of the decoded file.
        let plain = !name.starts_with('[') && !name.contains(['^', '(', ')']);
        let direct = if plain { self.images.source_image(name) } else { None };
        let (image, sources): (_, Arc<[String]>) = match direct {
            Some(image) => (Some(image), Arc::new([name.to_owned()])),
            None => {
                let limits = self.images.limits;
                let mut generator = Generator::new(&mut self.images, limits, self.mesh_filter);
                let image = generator.generate(name, 0).map(Arc::new);
                (image, generator.sources.into())
            }
        };
        self.images.built.insert(name, image.clone(), sources.clone());
        (image, sources)
    }

    /// The image for a texture string, or `None` if it produces none. A missing file becomes a
    /// one-pixel dummy, and a broken modifier is skipped, as in the reference.
    pub fn get(&mut self, name: &str) -> Option<Arc<Image>> {
        if name.is_empty() {
            return None;
        }
        self.build(name).0
    }

    /// The string to use for a texture applied to a mesh.
    pub fn mesh_texture_name(&self, name: &str) -> String {
        if self.mesh_filter == MeshFilter::default() || name.is_empty() {
            name.to_owned()
        } else {
            format!("{name}^[applyfiltersformesh")
        }
    }

    pub fn is_known_source_image(&self, name: &str) -> bool {
        self.images.media.contains(name)
    }

    pub fn dimensions(&mut self, name: &str) -> Option<(u32, u32)> {
        self.get(name).map(|i| (i.width, i.height))
    }

    /// The minimap colour of a texture; transparent if there is no image.
    pub fn average_color(&mut self, name: &str) -> Color {
        self.get(name).map_or(Color::TRANSPARENT, |i| average_color(&i))
    }

    /// The first 256 pixels of the image, each repeated to fill 256 entries; leftovers are white.
    pub fn palette(&mut self, name: &str) -> Option<Arc<Palette>> {
        if let Some((palette, _)) = self.palettes.get(name) {
            return Some(palette.clone());
        }
        if name.is_empty() {
            return None;
        }
        let (image, sources) = self.build(name);
        let image = image?;
        let area = image.pixels().min(256) as usize;
        let step = 256 / area.max(1);
        let mut palette = [Color::WHITE; 256];
        for (i, p) in image.rgba.as_chunks::<4>().0.iter().take(area).enumerate() {
            let c = Color::argb(p[3], p[0], p[1], p[2]);
            palette[i * step..(i + 1) * step].fill(c);
        }
        let palette = Arc::new(palette);
        self.palettes.insert(name.to_owned(), (palette.clone(), sources));
        Some(palette)
    }
}
