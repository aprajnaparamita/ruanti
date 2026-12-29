//! From the host and port that the page asks for to an address the gateway may talk to.

use crate::addr;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::timeout;
use url::Host;

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
/// How many names may be looked up at a time. A lookup cannot be stopped: it goes on after the
/// timeout, for as long as the DNS server of that name keeps it waiting.
const LOOKUPS: usize = 16;

/// No public Luanti server uses a port below this one, but DNS, NTP and the like do.
pub const MIN_GAME_PORT: u16 = 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TargetError {
    #[error("The server address is not valid.")]
    Malformed,
    #[error("The server's address or port is not allowed here.")]
    NotAllowed,
    #[error("The server name was not found.")]
    NotFound,
}

type Answer = Result<Vec<IpAddr>, TargetError>;

/// Looks names up. A value rather than a function, so that tests can play a hostile DNS server.
#[derive(Clone)]
pub struct Dns(Arc<dyn Fn(String) -> BoxFuture<'static, Answer> + Send + Sync>);

impl Dns {
    pub fn new(f: impl Fn(String) -> BoxFuture<'static, Answer> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn system() -> Self {
        Self::blocking(|name| Ok((name, 0).to_socket_addrs()?.map(|a| a.ip()).collect()))
    }

    /// Runs `lookup` on threads of its own. The runtime's are for reading files, and names that
    /// take long must not keep the page from being served.
    pub fn blocking(
        lookup: impl Fn(&str) -> io::Result<Vec<IpAddr>> + Send + Sync + 'static,
    ) -> Self {
        let lookup = Arc::new(lookup);
        let places = Arc::new(Semaphore::new(LOOKUPS));
        Self::new(move |name| {
            let (lookup, places) = (lookup.clone(), places.clone());
            let found = async move {
                let place = places.acquire_owned().await.ok()?;
                let (tell, told) = oneshot::channel();
                let work = move || {
                    let _ = tell.send(lookup(&name));
                    drop(place);
                };
                let thread = std::thread::Builder::new().name("lookup".into());
                if let Err(e) = thread.spawn(work) {
                    log::error!("cannot look up a name: {e}");
                }
                told.await.ok()?.ok()
            };
            async move {
                let found = timeout(RESOLVE_TIMEOUT, found).await.ok().flatten();
                found.ok_or(TargetError::NotFound)
            }
            .boxed()
        })
    }

    /// Looks `name` up once and keeps the addresses that may be used.
    pub async fn permitted(&self, name: &str, allow_private: bool) -> Answer {
        permitted((self.0)(name.to_owned()).await?, allow_private)
    }
}

impl fmt::Debug for Dns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dns")
    }
}

/// A checked host name or address, and a port. Not resolved yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: Host,
    pub port: u16,
}

/// Parses a host like a browser does: this also turns odd spellings of IPv4 addresses, such as
/// `0x7f.1`, into addresses, and names with letters beyond ASCII into their DNS form.
pub fn parse_host(host: &str) -> Result<Host, TargetError> {
    if host.is_empty() || host.len() > 253 {
        return Err(TargetError::Malformed);
    }
    if let Ok(ip) = host.parse::<Ipv6Addr>() {
        return Ok(Host::Ipv6(ip));
    }
    Host::parse(host).map_err(|_| TargetError::Malformed)
}

pub fn host_ip(host: &Host) -> Option<IpAddr> {
    match host {
        Host::Domain(_) => None,
        Host::Ipv4(ip) => Some((*ip).into()),
        Host::Ipv6(ip) => Some((*ip).into()),
    }
}

/// How to get to a game server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Written down by the owner of this gateway, so not checked.
    Internal(SocketAddr),
    Public(Target),
}

impl Route {
    pub async fn resolve(
        &self,
        dns: &Dns,
        allow_private: bool,
    ) -> Result<Vec<SocketAddr>, TargetError> {
        match self {
            Self::Internal(addr) => Ok(vec![*addr]),
            Self::Public(target) => target.resolve(dns, allow_private).await,
        }
    }
}

impl Target {
    pub fn new(host: &str, port: u16) -> Result<Self, TargetError> {
        let host = parse_host(host)?;
        if port < MIN_GAME_PORT {
            return Err(TargetError::NotAllowed);
        }
        Ok(Self { host, port })
    }

    pub fn parse(host: &str, port: &str) -> Result<Self, TargetError> {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TargetError::Malformed);
        }
        Self::new(host, port.parse().map_err(|_| TargetError::Malformed)?)
    }

    /// The addresses to try, best first. The caller must use exactly these and not look the name
    /// up again: a second answer could be a different one.
    pub async fn resolve(
        &self,
        dns: &Dns,
        allow_private: bool,
    ) -> Result<Vec<SocketAddr>, TargetError> {
        let ips = match &self.host {
            Host::Domain(name) => dns.permitted(name, allow_private).await?,
            host => permitted(host_ip(host).into_iter().collect(), allow_private)?,
        };
        Ok(ips
            .into_iter()
            .map(|ip| SocketAddr::new(ip, self.port))
            .collect())
    }
}

/// Keeps the addresses that may be used. IPv4 comes first: servers that listen on IPv6 only are
/// rare, while names with an IPv6 address that the server does not listen on are not.
fn permitted(found: Vec<IpAddr>, allow_private: bool) -> Answer {
    if found.is_empty() {
        return Err(TargetError::NotFound);
    }
    let mut ips: Vec<IpAddr> = Vec::new();
    for ip in found.into_iter().map(addr::canonical) {
        if addr::is_allowed(ip, allow_private) && !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    if ips.is_empty() {
        return Err(TargetError::NotAllowed);
    }
    ips.sort_by_key(IpAddr::is_ipv6);
    Ok(ips)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn resolve(host: &str) -> Result<Vec<SocketAddr>, TargetError> {
        Target::parse(host, "30000")?
            .resolve(&Dns::system(), false)
            .await
    }

    #[test]
    fn parses_hosts_and_ports() {
        let ok = |h: &str, p: &str| Target::parse(h, p).unwrap();
        assert_eq!(
            ok("Your-Land.de", "30000").host,
            Host::Domain("your-land.de".to_owned())
        );
        assert_eq!(ok("a_b.example", "1024").port, 1024);
        assert_eq!(ok("[2a01:4f8::1]", "1024"), ok("2a01:4f8::1", "1024"));
        for (h, p) in [
            ("", "1"),
            ("a b", "30000"),
            ("a/b", "30000"),
            ("a:80", "30000"),
            ("u@h", "30000"),
            ("h", ""),
            ("h", "+30000"),
            ("h", "65536"),
            ("h", "x"),
        ] {
            assert_eq!(Target::parse(h, p), Err(TargetError::Malformed), "{h} {p}");
        }
        assert_eq!(Target::parse("h", "53"), Err(TargetError::NotAllowed));
        assert_eq!(Target::parse("h", "0"), Err(TargetError::NotAllowed));
    }

    #[tokio::test]
    async fn refuses_every_spelling_of_loopback() {
        for host in [
            "127.0.0.1",
            "127.1",
            "0x7f.1",
            "2130706433",
            "0177.0.0.1",
            "[::1]",
            "::1",
            "::ffff:127.0.0.1",
            "[::ffff:7f00:1]",
            "64:ff9b::7f00:1",
            "0",
            "0.0.0.0",
            "localhost",
        ] {
            assert_eq!(resolve(host).await, Err(TargetError::NotAllowed), "{host}");
        }
    }

    /// With one thread for files, a page load would have to wait for the first lookup.
    #[test]
    fn slow_names_do_not_stop_the_reading_of_files() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let running = Arc::new(AtomicUsize::new(0));
        let count = running.clone();
        let dns = Dns::blocking(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(1));
            Ok(vec![[8, 8, 8, 8].into()])
        });
        runtime.block_on(async {
            let lookups: Vec<_> = (0..100)
                .map(|_| {
                    let dns = dns.clone();
                    tokio::spawn(async move { dns.permitted("slow.example", false).await })
                })
                .collect();
            tokio::time::sleep(Duration::from_millis(100)).await;
            let file = tokio::fs::read("Cargo.toml");
            timeout(Duration::from_millis(500), file)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(running.load(Ordering::Relaxed), LOOKUPS);
            assert!(lookups.into_iter().next().unwrap().await.unwrap().is_ok());
        });
    }

    #[tokio::test]
    async fn accepts_public_literals() {
        let want: SocketAddr = "8.8.4.4:30000".parse().unwrap();
        assert_eq!(resolve("8.8.4.4").await, Ok(vec![want]));
        assert_eq!(resolve("::ffff:8.8.4.4").await, Ok(vec![want]));
    }

    #[test]
    fn a_mixed_answer_only_yields_its_public_part() {
        let ips = |s: &[&str]| {
            s.iter()
                .map(|s| s.parse().unwrap())
                .collect::<Vec<IpAddr>>()
        };
        assert_eq!(
            permitted(
                ips(&["2a01:4f8::1", "127.0.0.1", "8.8.8.8", "::ffff:8.8.8.8"]),
                false
            ),
            Ok(ips(&["8.8.8.8", "2a01:4f8::1"]))
        );
        assert_eq!(
            permitted(ips(&["10.0.0.1", "fd00::1"]), false),
            Err(TargetError::NotAllowed)
        );
        assert_eq!(permitted(vec![], false), Err(TargetError::NotFound));
    }
}
