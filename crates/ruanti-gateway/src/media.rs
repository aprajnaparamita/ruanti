//! Fetches servers' remote media, and the public server list, for the page.
//!
//! Only from the media servers that the owner of this gateway has listed for the game server, and
//! redirects have to stay with them: otherwise anybody could make this machine send requests to
//! anywhere. Files are handed out only if they are in the media server's index and their SHA-1 is
//! right.

use crate::addr;
use crate::config::Config;
use crate::limit::{MEMORY_UNIT, Share};
use crate::target::{Dns, MIN_GAME_PORT, TargetError, host_ip};
use axum::body::Bytes;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{LOCATION, REFERER};
use reqwest::{Client, Response, StatusCode, redirect};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use url::{Host, Url};

pub type Hash = [u8; 20];

const MIB: usize = 1024 * 1024;
const INDEX: &str = "index.mth";
/// Signature and version 1.
const INDEX_HEADER: &[u8] = b"MTHS\0\x01";
/// 100000 files. The largest known servers have 60000.
const MAX_INDEX: usize = 2 * MIB;
const MAX_FILE: usize = 32 * MIB;
const MAX_LIST: usize = 8 * MIB;
const MAX_REDIRECTS: usize = 5;
/// Memory for all files that are on their way to a page, in units of `MEMORY_UNIT`: 192 MiB.
const BUDGET: usize = 192 * MIB / MEMORY_UNIT;
/// How long a request may wait for others to be done.
const WAIT: Duration = Duration::from_secs(10);

const INDEX_FRESH: Duration = Duration::from_secs(300);
/// How long to remember that a base URL has no index.
const FAILURE_FRESH: Duration = Duration::from_secs(60);
const LIST_FRESH: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FetchError {
    #[error("malformed request")]
    Malformed,
    #[error("not allowed")]
    NotAllowed,
    #[error("not found")]
    NotFound,
    #[error("too many requests")]
    TooMany,
    #[error("the other server failed: {0}")]
    Upstream(&'static str),
}

/// The file of a media server that the page wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    Index,
    Hash(Hash),
}

impl File {
    pub fn parse(name: &str) -> Result<Self, FetchError> {
        if name == INDEX {
            return Ok(Self::Index);
        }
        let digits = name.as_bytes();
        let lower_hex = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if digits.len() != 40 || !digits.iter().all(lower_hex) {
            return Err(FetchError::Malformed);
        }
        let mut hash = [0; 20];
        for (byte, i) in hash.iter_mut().zip((0..40).step_by(2)) {
            *byte = u8::from_str_radix(&name[i..i + 2], 16).map_err(|_| FetchError::Malformed)?;
        }
        Ok(Self::Hash(hash))
    }
}

/// The hashes that a media server has, as it sent them.
#[derive(Debug, Clone)]
struct Index(Bytes);

impl Index {
    fn parse(data: Bytes) -> Result<Self, FetchError> {
        let hashes = data.strip_prefix(INDEX_HEADER);
        if hashes.is_none_or(|h| h.len() % size_of::<Hash>() != 0) {
            return Err(FetchError::Upstream("not a list of media"));
        }
        Ok(Self(data))
    }

    fn contains(&self, hash: &Hash) -> bool {
        let (hashes, _) = self.0[INDEX_HEADER.len()..].as_chunks();
        hashes.contains(hash)
    }
}

type Slot = Arc<Mutex<Option<(Instant, Result<Index, FetchError>)>>>;

/// Looks names up for the HTTP client, which connects to exactly the addresses it gets.
struct Filtered {
    dns: Dns,
    allow_private: bool,
    allow_own: bool,
}

impl Resolve for Filtered {
    fn resolve(&self, name: Name) -> Resolving {
        let (dns, allow_private, allow_own) =
            (self.dns.clone(), self.allow_private, self.allow_own);
        Box::pin(async move {
            let mut ips = dns.permitted(name.as_str(), allow_private).await?;
            ips.retain(|ip| allow_own || !addr::is_own(*ip));
            if ips.is_empty() {
                return Err(TargetError::NotAllowed.into());
            }
            Ok(Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0))) as Addrs)
        })
    }
}

#[derive(Debug)]
pub struct Fetcher {
    /// For the ports of the web, where a server on this very machine is meant to be public.
    web: Client,
    /// For other ports. Never talks to this machine itself: something there may be shielded by a
    /// firewall that only looks at what comes from outside.
    other: Client,
    allow_private: bool,
    budget: Arc<Semaphore>,
    /// By base URL.
    indexes: Mutex<HashMap<Url, Slot>>,
    list_url: String,
    list: Mutex<Option<(Instant, Bytes)>>,
}

impl Fetcher {
    pub fn new(config: &Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Deprecated for its lack of post-quantum key exchange, which these public downloads can do
        // without. The alternative needs a full C toolchain for the static build.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots: rustls::RootCertStore = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let client = |allow_own: bool| {
            let filtered = Filtered {
                dns: config.dns.clone(),
                allow_private: config.allow_private,
                allow_own: allow_own || config.allow_private,
            };
            Client::builder()
                .tls_backend_preconfigured(tls.clone())
                .dns_resolver(Arc::new(filtered))
                // Every hop has to pass `client_for`.
                .redirect(redirect::Policy::none())
                .no_proxy()
                .user_agent(concat!("ruanti-gateway/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(60))
                .build()
        };
        Ok(Self {
            web: client(true)?,
            other: client(false)?,
            allow_private: config.allow_private,
            budget: Arc::new(Semaphore::new(BUDGET)),
            indexes: Mutex::default(),
            list_url: config.server_list.clone(),
            list: Mutex::default(),
        })
    }

    /// Checks what the resolver does not see: addresses written as numbers, ports and schemes.
    fn client_for(&self, url: &Url) -> Result<&Client, FetchError> {
        let known_scheme = matches!(url.scheme(), "http" | "https");
        if !known_scheme || !url.username().is_empty() || url.password().is_some() {
            return Err(FetchError::Malformed);
        }
        let host: Host = url.host().ok_or(FetchError::Malformed)?.to_owned();
        let port = url.port_or_known_default().ok_or(FetchError::Malformed)?;
        let is_web = matches!(port, 80 | 443);
        let ip_ok = host_ip(&host).map(addr::canonical).is_none_or(|ip| {
            addr::is_allowed(ip, self.allow_private)
                && (is_web || self.allow_private || !addr::is_own(ip))
        });
        if !ip_ok || !(is_web || port >= MIN_GAME_PORT) {
            return Err(FetchError::NotAllowed);
        }
        Ok(if is_web { &self.web } else { &self.other })
    }

    /// `within` is where the URL and all redirects have to lead, if that is limited.
    async fn get(
        &self,
        url: &str,
        within: Option<&[Url]>,
        referer: Option<&str>,
    ) -> Result<Response, FetchError> {
        let mut url = Url::parse(url).map_err(|_| FetchError::Malformed)?;
        for _ in 0..=MAX_REDIRECTS {
            // Parsing has already followed every `..`.
            let below = |base: &Url| url.as_str().starts_with(base.as_str());
            if within.is_some_and(|bases| !bases.iter().any(below)) {
                return Err(FetchError::NotAllowed);
            }
            let mut request = self.client_for(&url)?.get(url.clone());
            if let Some(referer) = referer {
                request = request.header(REFERER, referer);
            }
            let response = request.send().await.map_err(|e| from_reqwest(&e))?;
            let status = response.status();
            if status.is_redirection() {
                let next = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|l| l.to_str().ok());
                let next = next.ok_or(FetchError::Upstream("redirect without a target"))?;
                url = url
                    .join(next)
                    .map_err(|_| FetchError::Upstream("malformed redirect"))?;
                continue;
            }
            return match status {
                StatusCode::OK => Ok(response),
                StatusCode::NOT_FOUND | StatusCode::GONE | StatusCode::FORBIDDEN => {
                    Err(FetchError::NotFound)
                }
                _ => Err(FetchError::Upstream("unexpected status")),
            };
        }
        Err(FetchError::Upstream("too many redirects"))
    }

    async fn index(
        &self,
        base: &Url,
        allowed: &[Url],
        game_server: &str,
    ) -> Result<Index, FetchError> {
        let slot = self
            .indexes
            .lock()
            .await
            .entry(base.clone())
            .or_default()
            .clone();
        // Holding the lock makes others wait for the one request instead of sending their own.
        let mut slot = slot.lock().await;
        if let Some((at, index)) = &*slot {
            let fresh = if index.is_ok() {
                INDEX_FRESH
            } else {
                FAILURE_FRESH
            };
            if at.elapsed() < fresh {
                return index.clone();
            }
        }
        let fetched = async {
            let referer = format!("minetest://{game_server}");
            let url = format!("{base}{INDEX}");
            let response = self.get(&url, Some(allowed), Some(&referer)).await?;
            Index::parse(read(response, MAX_INDEX).await?)
        };
        let index = fetched.await;
        *slot = Some((Instant::now(), index.clone()));
        index
    }

    /// Gets a file from the media server at `base`, which must be one of `allowed`, for a visitor
    /// with this `share`. `game_server` is the one that has announced it.
    pub async fn media(
        &self,
        base: &Url,
        allowed: &[Url],
        file: File,
        game_server: &str,
        share: &Share,
    ) -> Result<Bytes, FetchError> {
        const BUSY: FetchError = FetchError::Upstream("too many files under way");
        let place = timeout(WAIT, share.media.clone().acquire_owned()).await;
        let mut permits: Vec<_> = place.map_err(|_| BUSY)?.into_iter().collect();
        let index = self.index(base, allowed, game_server).await?;
        let data = match file {
            File::Index => index.0,
            File::Hash(hash) => {
                if !index.contains(&hash) {
                    return Err(FetchError::NotFound);
                }
                let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
                let url = format!("{base}{name}");
                let response = self.get(&url, Some(allowed), None).await?;
                let size = response
                    .content_length()
                    .map_or(MAX_FILE, |len| (len as usize).min(MAX_FILE));
                let units = (size / MEMORY_UNIT) as u32 + 1;
                // The visitor's own share first, so that they wait for themselves and not in
                // everybody's way.
                let memory = async {
                    for semaphore in [&share.media_memory, &self.budget] {
                        permits.extend(semaphore.clone().acquire_many_owned(units).await);
                    }
                };
                timeout(WAIT, memory).await.map_err(|_| BUSY)?;
                let data = read(response, MAX_FILE).await?;
                if Sha1::digest(&data)[..] != hash[..] {
                    return Err(FetchError::Upstream("not the file that was asked for"));
                }
                data
            }
        };
        Ok(Bytes::from_owner(Held {
            data,
            _permits: permits,
        }))
    }

    pub async fn server_list(&self) -> Result<Bytes, FetchError> {
        let mut list = self.list.lock().await;
        if let Some((at, data)) = &*list
            && at.elapsed() < LIST_FRESH
        {
            return Ok(data.clone());
        }
        let fresh =
            async { read(self.get(&self.list_url, None, None).await?, MAX_LIST).await }.await;
        let data = match (fresh, &*list) {
            (Ok(data), _) if data.starts_with(b"{") => data,
            // An old list is better than none, and is kept for another round.
            (_, Some((_, old))) => old.clone(),
            (Ok(_), None) => return Err(FetchError::Upstream("not a server list")),
            (Err(e), None) => return Err(e),
        };
        *list = Some((Instant::now(), data.clone()));
        Ok(data)
    }
}

/// A file with its share of the limits, which it keeps until the page has got it.
struct Held {
    data: Bytes,
    _permits: Vec<OwnedSemaphorePermit>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

async fn read(mut response: Response, limit: usize) -> Result<Bytes, FetchError> {
    const TOO_LARGE: FetchError = FetchError::Upstream("too large");
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(TOO_LARGE);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| from_reqwest(&e))? {
        if data.len() + chunk.len() > limit {
            return Err(TOO_LARGE);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data.into())
}

/// Finds out whether our own resolver stopped the request.
fn from_reqwest(e: &reqwest::Error) -> FetchError {
    let mut source = std::error::Error::source(e);
    while let Some(e) = source {
        if let Some(TargetError::NotAllowed) = e.downcast_ref() {
            return FetchError::NotAllowed;
        }
        source = e.source();
    }
    FetchError::Upstream(if e.is_timeout() {
        "timeout"
    } else {
        "connection failed"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_file_names() {
        let hash = "a9993e364706816aba3e25717850c26c9cd0d89d";
        assert!(matches!(
            File::parse(hash),
            Ok(File::Hash([0xa9, 0x99, .., 0xd8, 0x9d]))
        ));
        assert_eq!(File::parse("index.mth"), Ok(File::Index));
        let long = "ä".repeat(20);
        for bad in [
            "",
            "index.mth/../x",
            "../index.mth",
            &hash[1..],
            &hash.to_uppercase(),
            &long,
        ] {
            assert_eq!(File::parse(bad), Err(FetchError::Malformed), "{bad}");
        }
    }

    #[test]
    fn parses_indexes() {
        let data = [INDEX_HEADER, &[1; 20], &[2; 20]].concat();
        let index = Index::parse(data.clone().into()).unwrap();
        assert!(index.contains(&[1; 20]) && index.contains(&[2; 20]) && !index.contains(&[3; 20]));
        // Not at the start of an entry.
        assert!(!index.contains(&[&[1; 10][..], &[2; 10]].concat().try_into().unwrap()));
        assert!(Index::parse(INDEX_HEADER.into()).is_ok());
        for bad in [&b""[..], b"MTHS", b"MTHS\0\x02", &data[1..], &data[..30]] {
            assert!(Index::parse(Bytes::copy_from_slice(bad)).is_err());
        }
    }

    #[test]
    fn checks_urls_written_with_numbers() {
        let fetcher = Fetcher::new(&Config::default()).unwrap();
        let check = |u: &str| fetcher.client_for(&Url::parse(u).unwrap()).map(|_| ());
        assert_eq!(check("http://example.org/media/"), Ok(()));
        assert_eq!(check("https://8.8.8.8:8443/"), Ok(()));
        for bad in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://[::1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://169.254.169.254/latest/",
            "http://0/",
            "http://example.org:22/",
            "http://example.org:25/",
            "http://100.100.100.200/",
        ] {
            assert_eq!(check(bad), Err(FetchError::NotAllowed), "{bad}");
        }
        for bad in [
            "file:///etc/passwd",
            "ftp://example.org/",
            "http://a:b@example.org/",
        ] {
            assert_eq!(check(bad), Err(FetchError::Malformed), "{bad}");
        }
    }
}
