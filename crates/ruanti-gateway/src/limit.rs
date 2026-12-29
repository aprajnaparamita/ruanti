//! Rates and counts.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use tokio::sync::Semaphore;

/// Fills at `rate` per second up to `burst`.
#[derive(Debug, Clone)]
pub struct Bucket {
    rate: f64,
    burst: f64,
    level: f64,
    at: Instant,
}

impl Bucket {
    pub fn new(rate: f64, burst: f64, now: Instant) -> Self {
        Self {
            rate,
            burst,
            level: burst,
            at: now,
        }
    }

    fn fill(&mut self, now: Instant) {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        self.level = (self.level + dt * self.rate).min(self.burst);
        self.at = now;
    }

    pub fn take(&mut self, amount: f64, now: Instant) -> bool {
        self.fill(now);
        let ok = self.level >= amount;
        if ok {
            self.level -= amount;
        }
        ok
    }

    pub fn add(&mut self, amount: f64) {
        self.level = (self.level + amount).min(self.burst);
    }

    fn is_full(&mut self, now: Instant) -> bool {
        self.fill(now);
        self.level >= self.burst
    }
}

/// Limits datagrams and bytes together.
#[derive(Debug, Clone)]
pub struct Flow {
    pub count: Bucket,
    pub bytes: Bucket,
}

impl Flow {
    pub fn new(count: f64, bytes: f64, now: Instant) -> Self {
        Self {
            count: Bucket::new(count, count, now),
            bytes: Bucket::new(bytes, bytes, now),
        }
    }

    pub fn take(&mut self, len: usize, now: Instant) -> bool {
        self.count.take(1.0, now) && self.bytes.take(len as f64, now)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub connections: usize,
    pub connections_per_client: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The whole gateway.
    Full,
    /// All places on this game server.
    ServerFull,
    Client,
}

/// Page files that one visitor may be loading at a time. A browser asks for six.
const FILES: usize = 24;
/// Media files that one visitor may be loading at a time. The page asks for up to 24.
const MEDIA: usize = 32;
/// Memory for media files on their way to one visitor, in units of `MEMORY_UNIT`: 48 MiB, enough
/// for one of any size.
const MEDIA_MEMORY: usize = 48 * 1024 * 1024 / MEMORY_UNIT;
pub const MEMORY_UNIT: usize = 64 * 1024;

/// What one visitor may do at the same time.
#[derive(Debug, Clone)]
pub struct Share {
    pub files: Arc<Semaphore>,
    pub media: Arc<Semaphore>,
    pub media_memory: Arc<Semaphore>,
}

impl Share {
    fn new() -> Self {
        Self {
            files: Arc::new(Semaphore::new(FILES)),
            media: Arc::new(Semaphore::new(MEDIA)),
            media_memory: Arc::new(Semaphore::new(MEDIA_MEMORY)),
        }
    }

    fn is_idle(&self) -> bool {
        // Every permit, and everybody who waits for one, holds on to the semaphore.
        [&self.files, &self.media, &self.media_memory]
            .iter()
            .all(|s| Arc::strong_count(s) == 1)
    }
}

#[derive(Debug)]
struct Client {
    open: usize,
    /// New connections. Every one may send a few datagrams to a server that did not ask for them.
    opened: Bucket,
    requests: Bucket,
    share: Share,
}

impl Client {
    fn new(now: Instant) -> Self {
        Self {
            open: 0,
            opened: Bucket::new(0.5, 15.0, now),
            // A server can have thousands of media files, all wanted at once.
            requests: Bucket::new(100.0, 5000.0, now),
            share: Share::new(),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    open: usize,
    clients: HashMap<IpAddr, Client>,
    /// Players on each server that has its own page.
    servers: HashMap<usize, usize>,
}

/// Counts what every client address has open.
#[derive(Debug)]
pub struct Clients {
    limits: Limits,
    state: Mutex<State>,
}

/// One open connection; gives its place back when dropped.
#[derive(Debug)]
pub struct Place {
    clients: Arc<Clients>,
    key: IpAddr,
    server: Option<usize>,
}

/// How many bits of an IPv6 address tell who somebody is. Many homes get a /56, and can use every
/// address in it.
const HOME: u32 = 56;

/// All addresses of one household are one visitor.
pub fn key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() >> (128 - HOME) << (128 - HOME)).into(),
        ip => ip,
    }
}

impl Clients {
    /// Forgetting idle clients costs a walk over all of them, so do it only when there are many.
    const TIDY_ABOVE: usize = 1024;

    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tidy(state: &mut State, now: Instant) {
        if state.clients.len() > Self::TIDY_ABOVE {
            state.clients.retain(|_, c| {
                let idle = [&mut c.opened, &mut c.requests];
                c.open > 0 || !c.share.is_idle() || !idle.into_iter().all(|b| b.is_full(now))
            });
        }
    }

    pub fn open(&self) -> usize {
        self.lock().open
    }

    /// Takes a place, on `server` if it is one with a limit of its own: its number and the limit.
    pub fn connect(
        self: &Arc<Self>,
        ip: IpAddr,
        server: Option<(usize, usize)>,
        now: Instant,
    ) -> Result<Place, Refusal> {
        let key = key(ip);
        let mut state = self.lock();
        let state = &mut *state;
        Self::tidy(state, now);
        if state.open >= self.limits.connections {
            return Err(Refusal::Full);
        }
        let client = state.clients.entry(key).or_insert_with(|| Client::new(now));
        if client.open >= self.limits.connections_per_client || !client.opened.take(1.0, now) {
            return Err(Refusal::Client);
        }
        if let Some((server, limit)) = server {
            let players = state.servers.entry(server).or_default();
            if *players >= limit {
                return Err(Refusal::ServerFull);
            }
            *players += 1;
        }
        client.open += 1;
        state.open += 1;
        Ok(Place {
            clients: Arc::clone(self),
            key,
            server: server.map(|(server, _)| server),
        })
    }

    /// Whether this address is playing right now. Nobody else needs media.
    pub fn is_playing(&self, ip: IpAddr) -> bool {
        self.lock()
            .clients
            .get(&key(ip))
            .is_some_and(|c| c.open > 0)
    }

    pub fn request(&self, ip: IpAddr, now: Instant) -> bool {
        self.lock()
            .clients
            .get_mut(&key(ip))
            .is_some_and(|c| c.requests.take(1.0, now))
    }

    pub fn share(&self, ip: IpAddr) -> Share {
        let now = Instant::now();
        let mut state = self.lock();
        Self::tidy(&mut state, now);
        let client = state.clients.entry(key(ip));
        client.or_insert_with(|| Client::new(now)).share.clone()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut state = self.clients.lock();
        state.open -= 1;
        if let Some(client) = state.clients.get_mut(&self.key) {
            client.open -= 1;
        }
        if let Some(players) = self
            .server
            .and_then(|server| state.servers.get_mut(&server))
        {
            *players -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn bucket_refills() {
        let t = Instant::now();
        let mut b = Bucket::new(10.0, 5.0, t);
        assert!((0..5).all(|_| b.take(1.0, t)));
        assert!(!b.take(1.0, t));
        assert!(b.take(1.0, t + Duration::from_millis(100)));
        assert!(!b.take(6.0, t + Duration::from_secs(60)));
    }

    #[test]
    fn places_are_counted_and_given_back() {
        let t = Instant::now();
        let clients = Clients::new(Limits {
            connections: 3,
            connections_per_client: 2,
        });
        let a: IpAddr = "2a01:4f8:1:1::1".parse().unwrap();
        // Another network of the same home.
        let a2: IpAddr = "2a01:4f8:1:ff:ffff::2".parse().unwrap();
        let b: IpAddr = "8.8.8.8".parse().unwrap();
        let first = clients.connect(a, None, t).unwrap();
        let _second = clients.connect(a2, None, t).unwrap();
        assert_eq!(clients.connect(a, None, t).unwrap_err(), Refusal::Client);
        let _third = clients.connect(b, None, t).unwrap();
        assert_eq!(clients.connect(b, None, t).unwrap_err(), Refusal::Full);
        drop(first);
        assert!(clients.connect(a, None, t).is_ok());
    }

    #[test]
    fn a_home_is_one_visitor() {
        let key = |ip: &str| key(ip.parse().unwrap()).to_string();
        assert_eq!(key("2a01:4f8:1:12ab::1"), "2a01:4f8:1:1200::");
        assert_eq!(key("::ffff:8.8.8.8"), "8.8.8.8");
    }

    #[test]
    fn a_share_is_kept_while_it_is_used() {
        let clients = Clients::new(Limits {
            connections: 1,
            connections_per_client: 1,
        });
        let ip: IpAddr = "8.8.8.8".parse().unwrap();
        let permits = clients.share(ip).files.try_acquire_many_owned(20).unwrap();
        for i in 0..3000 {
            clients.share(std::net::Ipv4Addr::from_bits(i << 8).into());
        }
        assert!(clients.lock().clients.len() < 1100);
        assert_eq!(clients.share(ip).files.available_permits(), FILES - 20);
        drop(permits);
        assert_eq!(clients.share(ip).files.available_permits(), FILES);
    }

    #[test]
    fn every_server_has_its_own_places() {
        let t = Instant::now();
        let clients = Clients::new(Limits {
            connections: 9,
            connections_per_client: 9,
        });
        let ip: IpAddr = "8.8.8.8".parse().unwrap();
        let place = clients.connect(ip, Some((0, 1)), t).unwrap();
        assert_eq!(
            clients.connect(ip, Some((0, 1)), t).unwrap_err(),
            Refusal::ServerFull
        );
        assert!(clients.connect(ip, Some((1, 1)), t).is_ok());
        assert!(clients.is_playing(ip));
        drop(place);
        assert!(!clients.is_playing(ip));
        assert!(clients.connect(ip, Some((0, 1)), t).is_ok());
    }

    #[test]
    fn reconnecting_quickly_is_limited() {
        let t = Instant::now();
        let clients = Clients::new(Limits {
            connections: 100,
            connections_per_client: 100,
        });
        let ip: IpAddr = "8.8.8.8".parse().unwrap();
        let ok = (0..50)
            .filter(|_| clients.connect(ip, None, t).is_ok())
            .count();
        assert_eq!(ok, 15);
        assert!(
            clients
                .connect(ip, None, t + Duration::from_secs(2))
                .is_ok()
        );
    }
}
