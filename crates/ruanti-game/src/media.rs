//! Getting the server's media files: from the cache, from web servers, and at last from
//! the game server itself.
//!
//! Follows `clientmedia.cpp`. Everything that takes time is passed out as a value and
//! answered later, so the same code works with files, IndexedDB or nothing at all.

use log::{info, warn};
use ruanti_proto::{MediaAnnounce, MediaFile, MediaPush, MediaPushSource};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

pub type Sha1 = [u8; 20];

/// Most downloads to have running at once. Below the limit of the gateway (web/PROTOCOL.md), which
/// is shared by all tabs of a player and lets what goes beyond it wait.
const MAX_FETCHES: usize = 24;

/// Files kept between sessions, by SHA-1. Lookups may take their time.
pub trait MediaCache {
    /// Start looking for these files. Each must be answered once through [`poll`](Self::poll).
    fn lookup(&mut self, files: &[Sha1]);
    /// The next answer that has arrived; `None` as contents means the file is not there.
    fn poll(&mut self) -> Option<(Sha1, Option<Vec<u8>>)>;
    fn store(&mut self, sha1: &Sha1, data: &[u8]);
}

/// A cache that never has anything.
#[derive(Default)]
pub struct NoCache {
    asked: Vec<Sha1>,
}

impl MediaCache for NoCache {
    fn lookup(&mut self, files: &[Sha1]) {
        self.asked.extend(files);
    }
    fn poll(&mut self) -> Option<(Sha1, Option<Vec<u8>>)> {
        self.asked.pop().map(|sha1| (sha1, None))
    }
    fn store(&mut self, _: &Sha1, _: &[u8]) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Sound,
    Model,
    Font,
    Translation,
}

impl MediaKind {
    /// By file name, as `Client::loadMedia` does it. `None` for files no client can use.
    pub fn of(name: &str) -> Option<Self> {
        let is = |list: &[&str]| list.iter().any(|e| name.len() > e.len() && name.ends_with(e));
        if is(&[".png", ".jpg", ".tga"]) {
            Some(Self::Image)
        } else if is(&[".ogg"]) {
            Some(Self::Sound)
        } else if is(&[".x", ".b3d", ".obj", ".gltf", ".glb"]) {
            Some(Self::Model)
        } else if is(&[".tr", ".po", ".mo"]) {
            Some(Self::Translation)
        } else if is(&[".ttf", ".woff"]) {
            Some(Self::Font)
        } else {
            None
        }
    }
}

/// A file that has arrived and matches its checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub name: String,
    pub kind: MediaKind,
    pub data: Vec<u8>,
    /// Sent while playing; it may replace a file that is in use.
    pub pushed: bool,
}

/// A file to download with a plain GET from [`url`](Self::url), or through a gateway that
/// takes the two parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// To be given back with the answer.
    pub id: u64,
    /// The web server as the game server announced it, normally ending in a slash.
    pub base: String,
    /// `index.mth`, or a SHA-1 in lower case hex.
    pub file: String,
}

impl HttpRequest {
    pub fn url(&self) -> String {
        format!("{}{}", self.base, self.file)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaProgress {
    /// Files that were not in the cache and have arrived since.
    pub received: usize,
    /// Files that were not in the cache.
    pub total: usize,
    pub received_bytes: usize,
}

struct File {
    name: String,
    sha1: Sha1,
    received: bool,
    /// Web servers that have the file and were not tried yet.
    remotes: Vec<usize>,
    /// The web server it is being downloaded from.
    current: Option<usize>,
}

/// A file sent after joining.
struct Push {
    name: String,
    sha1: Sha1,
    cached: bool,
    tokens: Vec<u32>,
    stage: PushStage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushStage {
    Cache,
    /// Being downloaded from this web server.
    Remote(usize),
    /// Asked for from the game server.
    Server,
}

enum Fetch {
    Index { remote: usize },
    File { index: usize },
    Push { name: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The server has not said yet what there is.
    Waiting,
    Cache,
    Remote,
    Server,
    Done,
}

/// What came out of a call.
#[derive(Default)]
pub(crate) struct MediaOutput {
    pub loaded: Vec<MediaItem>,
    pub http: Vec<HttpRequest>,
    /// Files to ask the game server for, one packet for each list.
    pub request: Vec<Vec<String>>,
    /// Pushed files to confirm.
    pub have: Vec<u32>,
}

pub(crate) struct MediaLoader {
    stage: Stage,
    /// Sorted by name.
    files: Vec<File>,
    by_name: HashMap<String, usize>,
    /// Hashes the cache was asked for and has not answered, with the files that have them.
    lookups: HashMap<Sha1, Vec<usize>>,
    /// Files before this one need no more attention from the web downloader.
    first_open: usize,
    servers: Vec<String>,
    active: Vec<usize>,
    waiting_for_index: usize,
    fetches: HashMap<u64, Fetch>,
    next_fetch: u64,
    pushes: Vec<Push>,
    progress: MediaProgress,
    pub out: MediaOutput,
}

impl MediaLoader {
    pub fn new() -> Self {
        MediaLoader {
            stage: Stage::Waiting,
            files: Vec::new(),
            by_name: HashMap::new(),
            lookups: HashMap::new(),
            first_open: 0,
            servers: Vec::new(),
            active: Vec::new(),
            waiting_for_index: 0,
            fetches: HashMap::new(),
            next_fetch: 0,
            pushes: Vec::new(),
            progress: MediaProgress::default(),
            out: MediaOutput::default(),
        }
    }

    pub fn is_done(&self) -> bool {
        self.stage == Stage::Done
    }

    /// `None` until the server has listed its files.
    pub fn progress(&self) -> Option<MediaProgress> {
        (self.stage != Stage::Waiting).then_some(self.progress)
    }

    pub fn announce(
        &mut self,
        list: Vec<MediaAnnounce>,
        servers: Vec<String>,
        cache: &mut dyn MediaCache,
    ) {
        if self.stage != Stage::Waiting {
            warn!("ignoring another media announcement");
            return;
        }
        for MediaAnnounce { name, sha1 } in list {
            if !is_allowed(&name) {
                warn!("ignoring media file with illegal name {name:?}");
            } else if self.by_name.insert(name.clone(), 0).is_some() {
                warn!("ignoring duplicate media file {name:?}");
            } else {
                let remotes = Vec::new();
                self.files.push(File { name, sha1, received: false, remotes, current: None });
            }
        }
        self.files.sort_by(|a, b| a.name.cmp(&b.name));
        for (i, f) in self.files.iter().enumerate() {
            self.by_name.insert(f.name.clone(), i);
        }
        self.active = vec![0; servers.len()];
        self.servers = servers;
        self.stage = Stage::Cache;
        for (i, f) in self.files.iter().enumerate() {
            self.lookups.entry(f.sha1).or_default().push(i);
        }
        let wanted: Vec<_> = self.lookups.keys().copied().collect();
        cache.lookup(&wanted);
        self.poll_cache(cache);
        self.cache_answered();
    }

    /// Take in what the cache has found.
    pub fn poll_cache(&mut self, cache: &mut dyn MediaCache) {
        while let Some((sha1, data)) = cache.poll() {
            let data = data.filter(|d| {
                let good = checksum(d) == sha1;
                if !good {
                    info!("a cached media file is damaged: {}", hex(&sha1));
                }
                good
            });
            if let Some(files) = self.lookups.remove(&sha1)
                && let Some(data) = &data
            {
                for i in files {
                    self.files[i].received = true;
                    self.load(i, data.clone());
                }
            }
            for i in (0..self.pushes.len()).rev() {
                let push = &self.pushes[i];
                if push.stage == PushStage::Cache && push.sha1 == sha1 {
                    match &data {
                        Some(data) => self.finish_push(i, Some(data.clone())),
                        None => self.next_remote_for_push(i, 0),
                    }
                }
            }
        }
        if self.stage == Stage::Cache {
            self.cache_answered();
        }
    }

    /// Goes on once the cache has answered for every file.
    fn cache_answered(&mut self) {
        if self.stage != Stage::Cache || !self.lookups.is_empty() {
            return;
        }
        self.progress.total = self.files.iter().filter(|f| !f.received).count();
        info!("{} of {} media files are not cached", self.progress.total, self.files.len());
        if self.progress.total == 0 || self.servers.is_empty() {
            self.ask_server();
            return;
        }
        self.stage = Stage::Remote;
        for remote in 0..self.servers.len() {
            self.waiting_for_index += 1;
            self.fetch(remote, "index.mth".into(), Fetch::Index { remote });
        }
    }

    fn fetch(&mut self, remote: usize, file: String, what: Fetch) {
        let id = self.next_fetch;
        self.next_fetch += 1;
        self.fetches.insert(id, what);
        self.out.http.push(HttpRequest { id, base: self.servers[remote].clone(), file });
    }

    /// The answer to a request; `None` if it failed.
    pub fn http_response(&mut self, id: u64, data: Option<Vec<u8>>, cache: &mut dyn MediaCache) {
        match self.fetches.remove(&id) {
            None => return,
            Some(Fetch::Push { name }) => {
                let Some(i) = self.pushes.iter().position(|p| p.name == name) else { return };
                let PushStage::Remote(remote) = self.pushes[i].stage else { return };
                match data.filter(|d| checksum(d) == self.pushes[i].sha1) {
                    Some(data) => {
                        self.store_push(i, &data, cache);
                        self.finish_push(i, Some(data));
                    }
                    None => self.next_remote_for_push(i, remote + 1),
                }
                return;
            }
            Some(Fetch::Index { remote }) => {
                self.waiting_for_index -= 1;
                match data.as_deref().map(parse_index) {
                    Some(Some(set)) => {
                        for f in self.files.iter_mut().filter(|f| !f.received) {
                            if set.contains(&f.sha1) {
                                f.remotes.push(remote);
                            }
                        }
                    }
                    Some(None) => info!("bad file index from {}", self.servers[remote]),
                    None => info!("no file index from {}", self.servers[remote]),
                }
            }
            Some(Fetch::File { index }) => {
                let f = &mut self.files[index];
                if let Some(remote) = f.current.take() {
                    self.active[remote] -= 1;
                }
                if let Some(data) = data
                    && self.accept(index, data, cache)
                {
                    self.files[index].received = true;
                }
            }
        }
        if self.stage == Stage::Remote {
            self.start_fetches();
            let busy = self
                .fetches
                .values()
                .any(|f| matches!(f, Fetch::Index { .. } | Fetch::File { .. }));
            if !busy {
                self.ask_server();
            }
        }
    }

    fn start_fetches(&mut self) {
        let mut running = self.fetches.len();
        let mut all_closed = true;
        for i in self.first_open..self.files.len() {
            if running >= MAX_FETCHES {
                break;
            }
            let f = &mut self.files[i];
            if !f.received && f.current.is_none() {
                // The least busy server that is said to have it.
                let best = (0..f.remotes.len()).min_by_key(|&r| self.active[f.remotes[r]]);
                if let Some(best) = best {
                    let remote = f.remotes.remove(best);
                    f.current = Some(remote);
                    self.active[remote] += 1;
                    let file = hex(&f.sha1);
                    self.fetch(remote, file, Fetch::File { index: i });
                    running += 1;
                }
            }
            let f = &self.files[i];
            let closed = f.received || (f.current.is_none() && self.waiting_for_index == 0);
            all_closed &= closed;
            if all_closed {
                self.first_open = i + 1;
            }
        }
    }

    /// Request everything still missing from the game server.
    fn ask_server(&mut self) {
        let missing: Vec<_> =
            self.files.iter().filter(|f| !f.received).map(|f| f.name.clone()).collect();
        if missing.is_empty() {
            self.finish();
        } else {
            self.stage = Stage::Server;
            info!("requesting {} media files from the server", missing.len());
            for part in missing.chunks(usize::from(u16::MAX)) {
                self.out.request.push(part.to_vec());
            }
        }
    }

    fn finish(&mut self) {
        self.stage = Stage::Done;
        self.files = Vec::new();
        self.by_name = HashMap::new();
    }

    /// Files from the game server.
    pub fn receive(&mut self, files: Vec<MediaFile>, cache: &mut dyn MediaCache) {
        for MediaFile { name, data } in files {
            if self.stage == Stage::Server {
                match self.by_name.get(&name).copied() {
                    None => warn!("the server sent {name:?}, which it had not announced"),
                    Some(i) if self.files[i].received => {
                        warn!("the server sent {name:?} again")
                    }
                    Some(i) => {
                        // Nobody else has a better copy, so even a bad one counts as done.
                        self.files[i].received = true;
                        if !self.accept(i, data, cache) {
                            self.progress.received += 1;
                        }
                    }
                }
            } else if let Some(i) =
                self.pushes.iter().position(|p| p.name == name && p.stage == PushStage::Server)
            {
                let good = checksum(&data) == self.pushes[i].sha1;
                if good {
                    self.store_push(i, &data, cache);
                } else {
                    warn!("the server sent {name:?} with a wrong checksum");
                }
                self.finish_push(i, good.then_some(data));
            } else {
                warn!("the server sent {name:?}, which was not asked for");
            }
        }
        if self.stage == Stage::Server && self.files.iter().all(|f| f.received) {
            self.finish();
        }
    }

    /// Check and load an announced file from the network.
    fn accept(&mut self, index: usize, data: Vec<u8>, cache: &mut dyn MediaCache) -> bool {
        let f = &self.files[index];
        if checksum(&data) != f.sha1 {
            info!("media file {:?} does not match its checksum", f.name);
            return false;
        }
        cache.store(&f.sha1, &data);
        self.progress.received += 1;
        self.progress.received_bytes += data.len();
        self.load(index, data);
        true
    }

    fn load(&mut self, index: usize, data: Vec<u8>) {
        let name = self.files[index].name.clone();
        match MediaKind::of(&name) {
            Some(kind) => self.out.loaded.push(MediaItem { name, kind, data, pushed: false }),
            None => warn!("don't know what to do with media file {name:?}"),
        }
    }

    // -- files sent while playing --

    pub fn push(&mut self, push: MediaPush, cache: &mut dyn MediaCache) {
        let MediaPush { name, sha1, cached, source } = push;
        match source {
            MediaPushSource::Data(data) => {
                if checksum(&data) != sha1 {
                    info!("pushed media file {name:?} does not match its checksum");
                    return;
                }
                if cached {
                    cache.store(&sha1, &data);
                }
                self.load_pushed(name, data);
            }
            MediaPushSource::Token(token) => {
                if let Some(p) = self.pushes.iter_mut().find(|p| p.name == name) {
                    p.tokens.push(token);
                    return;
                }
                let stage = PushStage::Cache;
                self.pushes.push(Push { name, sha1, cached, tokens: vec![token], stage });
                // A lookup that is on its way already answers for this file as well.
                if !self.lookups.contains_key(&sha1) {
                    cache.lookup(&[sha1]);
                }
                self.poll_cache(cache);
            }
        }
    }

    fn load_pushed(&mut self, name: String, data: Vec<u8>) {
        match MediaKind::of(&name) {
            // The reference does not take translations this way.
            None | Some(MediaKind::Translation) => warn!("cannot use pushed file {name:?}"),
            Some(kind) => self.out.loaded.push(MediaItem { name, kind, data, pushed: true }),
        }
    }

    fn next_remote_for_push(&mut self, i: usize, remote: usize) {
        let name = self.pushes[i].name.clone();
        if remote < self.servers.len() {
            self.pushes[i].stage = PushStage::Remote(remote);
            self.fetch(remote, hex(&self.pushes[i].sha1), Fetch::Push { name });
        } else {
            self.pushes[i].stage = PushStage::Server;
            self.out.request.push(vec![name]);
        }
    }

    fn store_push(&self, i: usize, data: &[u8], cache: &mut dyn MediaCache) {
        if self.pushes[i].cached {
            cache.store(&self.pushes[i].sha1, data);
        }
    }

    fn finish_push(&mut self, i: usize, data: Option<Vec<u8>>) {
        let push = self.pushes.remove(i);
        if let Some(data) = data {
            self.load_pushed(push.name, data);
        }
        self.out.have.extend(push.tokens);
    }
}

/// The names Luanti allows for media files.
fn is_allowed(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// The set of files a web server has: `MTHS`, a version, then the hashes.
fn parse_index(data: &[u8]) -> Option<HashSet<Sha1>> {
    let (hashes, []) = data.strip_prefix(b"MTHS\0\x01")?.as_chunks::<20>() else { return None };
    Some(hashes.iter().copied().collect())
}

/// The checksum the server and the cache know a file by.
pub fn checksum(data: &[u8]) -> Sha1 {
    sha1_smol::Sha1::from(data).digest().bytes()
}

fn hex(sha1: &Sha1) -> String {
    sha1.iter().fold(String::with_capacity(40), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestCache {
        files: HashMap<Sha1, Vec<u8>>,
        asked: Vec<Sha1>,
        /// Hold answers back, as a browser does.
        slow: bool,
    }

    impl MediaCache for TestCache {
        fn lookup(&mut self, files: &[Sha1]) {
            self.asked.extend(files);
        }
        fn poll(&mut self) -> Option<(Sha1, Option<Vec<u8>>)> {
            if self.slow {
                return None;
            }
            self.asked.pop().map(|h| (h, self.files.get(&h).cloned()))
        }
        fn store(&mut self, sha1: &Sha1, data: &[u8]) {
            self.files.insert(*sha1, data.to_vec());
        }
    }

    fn announced(names: &[&str]) -> Vec<MediaAnnounce> {
        let announce = |n: &&str| MediaAnnounce { name: n.to_string(), sha1: checksum(n.as_bytes()) };
        names.iter().map(announce).collect()
    }

    fn file(name: &str) -> MediaFile {
        MediaFile { name: name.into(), data: name.into() }
    }

    fn index(names: &[&str]) -> Vec<u8> {
        let mut data = b"MTHS\0\x01".to_vec();
        names.iter().for_each(|n| data.extend(checksum(n.as_bytes())));
        data
    }

    fn loaded(m: &mut MediaLoader) -> Vec<String> {
        let mut names: Vec<_> = m.out.loaded.drain(..).map(|i| i.name).collect();
        names.sort();
        names
    }

    #[test]
    fn cache_then_server() {
        let mut cache = TestCache { slow: true, ..Default::default() };
        cache.store(&checksum(b"a.png"), b"a.png");
        // Damaged: must be fetched again.
        cache.store(&checksum(b"b.ogg"), b"rubbish");
        let mut m = MediaLoader::new();
        m.announce(announced(&["c.x", "a.png", "b.ogg", "a.png", "../d.png"]), vec![], &mut cache);
        assert!(m.out.request.is_empty() && m.out.loaded.is_empty());
        cache.slow = false;
        m.poll_cache(&mut cache);
        assert_eq!(loaded(&mut m), ["a.png"]);
        assert_eq!(m.out.request, [["b.ogg", "c.x"]]);
        assert_eq!(m.progress(), Some(MediaProgress { received: 0, total: 2, received_bytes: 0 }));
        m.receive(vec![file("b.ogg"), file("nonsense.png")], &mut cache);
        assert!(!m.is_done());
        // A wrong file ends the wait too, since there is nowhere else to get it.
        m.receive(vec![MediaFile { name: "c.x".into(), data: vec![1] }], &mut cache);
        assert!(m.is_done());
        assert_eq!(loaded(&mut m), ["b.ogg"]);
        assert_eq!(cache.files[&checksum(b"b.ogg")], b"b.ogg");
    }

    #[test]
    fn everything_cached_or_nothing_announced() {
        let mut cache = TestCache::default();
        cache.store(&checksum(b"a.png"), b"a.png");
        let mut m = MediaLoader::new();
        m.announce(announced(&["a.png"]), vec!["http://x/".into()], &mut cache);
        assert!(m.is_done() && m.out.http.is_empty());
        let mut m = MediaLoader::new();
        m.announce(vec![], vec![], &mut cache);
        assert!(m.is_done() && m.out.request.is_empty());
    }

    #[test]
    fn web_servers_then_server() {
        let mut cache = TestCache::default();
        let mut m = MediaLoader::new();
        let servers = vec!["http://one/".into(), "http://two/".into()];
        m.announce(announced(&["a.png", "b.png", "c.png"]), servers, &mut cache);
        let urls: Vec<_> = m.out.http.drain(..).map(|r| r.url()).collect();
        assert_eq!(urls, ["http://one/index.mth", "http://two/index.mth"]);

        m.http_response(0, Some(index(&["a.png", "b.png"])), &mut cache);
        let requests = std::mem::take(&mut m.out.http);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].url(), format!("http://one/{}", hex(&checksum(b"a.png"))));
        m.http_response(1, Some(index(&["a.png"])), &mut cache);
        // The first copy is broken, so the other server gets its chance.
        m.http_response(requests[0].id, Some(b"broken".to_vec()), &mut cache);
        let retry = m.out.http.pop().unwrap();
        assert_eq!(retry.url(), format!("http://two/{}", hex(&checksum(b"a.png"))));
        m.http_response(retry.id, Some(b"a.png".to_vec()), &mut cache);
        assert!(m.out.request.is_empty());
        // The last download fails: the rest comes from the game server.
        m.http_response(requests[1].id, None, &mut cache);
        assert_eq!(m.out.request, [["b.png", "c.png"]]);
        assert_eq!(loaded(&mut m), ["a.png"]);
        m.receive(vec![file("b.png"), file("c.png")], &mut cache);
        assert!(m.is_done());
        assert_eq!(m.progress().unwrap().received, 3);
    }

    #[test]
    fn many_files_do_not_start_at_once() {
        let mut cache = TestCache::default();
        let names: Vec<_> = (0..200).map(|i| format!("{i}.png")).collect();
        let names: Vec<_> = names.iter().map(|n| n.as_str()).collect();
        let mut m = MediaLoader::new();
        m.announce(announced(&names), vec!["http://x/".into()], &mut cache);
        m.out.http.clear();
        m.http_response(0, Some(index(&names)), &mut cache);
        assert_eq!(m.out.http.len(), MAX_FETCHES);
        let mut count = 0;
        while let Some(r) = m.out.http.pop() {
            count += 1;
            assert_eq!(r.base, "http://x/");
            let name = names.iter().find(|n| hex(&checksum(n.as_bytes())) == r.file).unwrap();
            m.http_response(r.id, Some(name.as_bytes().to_vec()), &mut cache);
        }
        assert_eq!(count, 200);
        assert!(m.is_done());
    }

    #[test]
    fn broken_index() {
        assert!(parse_index(&index(&["a"])).is_some_and(|s| s.contains(&checksum(b"a"))));
        assert!(parse_index(b"MTHS\0\x01").is_some_and(|s| s.is_empty()));
        assert!(parse_index(b"MTHS\0\x02").is_none());
        assert!(parse_index(b"").is_none());
        assert!(parse_index(b"MTHS\0\x01abc").is_none());
    }

    #[test]
    fn pushed_files() {
        let push = |token| MediaPush {
            name: "new.png".into(),
            sha1: checksum(b"new.png"),
            cached: true,
            source: MediaPushSource::Token(token),
        };
        let mut cache = TestCache::default();
        let mut m = MediaLoader::new();
        m.announce(vec![], vec!["http://x/".into()], &mut cache);
        m.push(push(7), &mut cache);
        m.push(push(8), &mut cache);
        let r = m.out.http.pop().unwrap();
        assert!(m.out.http.is_empty());
        m.http_response(r.id, None, &mut cache);
        assert_eq!(m.out.request, [["new.png"]]);
        m.receive(vec![file("new.png")], &mut cache);
        assert_eq!(m.out.have, [7, 8]);
        assert!(m.out.loaded.pop().unwrap().pushed);
        // The second time it is in the cache.
        m.push(push(9), &mut cache);
        assert_eq!(m.out.have, [7, 8, 9]);
        assert!(m.out.http.is_empty());
        assert_eq!(loaded(&mut m), ["new.png"]);
    }

    #[test]
    fn kinds() {
        assert_eq!(MediaKind::of("a.3.ogg"), Some(MediaKind::Sound));
        assert_eq!(MediaKind::of("a.b3d"), Some(MediaKind::Model));
        assert_eq!(MediaKind::of("mod.de.tr"), Some(MediaKind::Translation));
        assert_eq!(MediaKind::of(".png"), None);
        assert_eq!(MediaKind::of("a.lua"), None);
    }
}
