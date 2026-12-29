//! Command line and config file. `deploy/gateway.example.toml` explains the settings.

use crate::limit::Limits;
use crate::target::{Dns, Route, Target};
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use url::Url;

/// Bytes per second.
const MBIT: f64 = 1e6 / 8.0;

/// Everything of ours that is not a server's page lives below this path.
pub const PREFIX: &str = "ruanti";

pub const USAGE: &str = "\
Usage: ruanti-gateway [options]

  --config FILE     Settings and game servers; see deploy/gateway.example.toml
  --serve-dir DIR   The built page (dist/)
  --state-dir DIR   Where a secret is kept that has to survive updates. Needed on Linux
                    if a server's `connect` is on 127.0.0.1
  --listen ADDR     Address to listen on, instead of the one in the file
                    (default 127.0.0.1:8080)

For work on this machine, not for a gateway that others can reach:

  --any-server      Let the page join every server, not only those in the file.
                    The page is then also at /ruanti/
  --allow-private   Also allow servers on this machine and in private networks
";

/// A game server that has its own page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// The page's path.
    pub slug: String,
    pub title: String,
    /// The public address, as players of the native client would type it.
    pub address: String,
    pub port: u16,
    /// Where the gateway really connects to. Not checked, so it may be on this machine.
    pub connect: Option<SocketAddr>,
    pub max_players: Option<usize>,
    /// Media servers that it announces and that we may ask for its players.
    #[serde(default)]
    pub media: Vec<String>,
}

impl Server {
    pub fn route(&self) -> Result<Route, String> {
        match self.connect {
            Some(addr) => Ok(Route::Internal(
                (addr.ip().to_canonical(), addr.port()).into(),
            )),
            None => Target::new(&self.address, self.port)
                .map(Route::Public)
                .map_err(|e| format!("server \"{}\": {e}", self.slug)),
        }
    }

    /// All web players come from our one address. Owners of other servers may mind many of them.
    pub fn max_players(&self) -> usize {
        self.max_players
            .unwrap_or(if self.connect.is_some() { 30 } else { 10 })
    }
}

/// Reads the base URLs of media servers. A file's name is appended to them as they are.
pub fn media_urls(list: &[String]) -> Result<Vec<Url>, String> {
    let one = |text: &String| match Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.fragment().is_none() => Ok(url),
        _ => Err(format!("\"{text}\" is not the URL of a media server")),
    };
    list.iter().map(one).collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    /// Origins of our page. If empty, only one that this gateway itself serves on localhost.
    pub origins: Vec<String>,
    /// Whose `X-Forwarded-For` is believed.
    pub trusted_proxies: Vec<IpAddr>,
    pub max_connections: usize,
    pub max_per_player: usize,
    /// All game connections together, in Mbit/s.
    pub max_mbit: f64,
    /// See [`crate::early`].
    pub fast_join: bool,
    pub any_server: bool,
    pub allow_private: bool,
    /// Like `Server::media`, for servers that are not in `servers`.
    pub media: Vec<String>,
    #[serde(rename = "server")]
    pub servers: Vec<Server>,

    #[serde(skip)]
    pub serve_dir: Option<PathBuf>,
    #[serde(skip)]
    pub state_dir: Option<PathBuf>,
    /// How long a server may take to send its first datagram.
    #[serde(skip)]
    pub first_answer: Duration,
    /// How long a server that has answered before may stay silent.
    #[serde(skip)]
    pub silence: Duration,
    /// How long a visitor who left a server has to stay away from it; see [`crate::door`].
    #[serde(skip)]
    pub rejoin_pause: Duration,
    /// How long the page may be silent before the player is logged out.
    #[serde(skip)]
    pub page_silence: Duration,
    /// How long the login may take. Not the loading after it, which can take minutes.
    #[serde(skip)]
    pub login_time: Duration,
    #[serde(skip)]
    pub server_list: String,
    #[serde(skip)]
    pub dns: Dns,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8080)),
            origins: Vec::new(),
            trusted_proxies: Vec::new(),
            max_connections: 64,
            max_per_player: 4,
            max_mbit: 200.0,
            fast_join: true,
            any_server: false,
            allow_private: false,
            media: Vec::new(),
            servers: Vec::new(),
            serve_dir: None,
            state_dir: None,
            first_answer: Duration::from_secs(10),
            silence: Duration::from_secs(40),
            // Enough for a server to finish with a player who has left.
            rejoin_pause: Duration::from_secs(2),
            // Luanti does so itself after 30 seconds, but then nobody here would know when.
            page_silence: Duration::from_secs(27),
            login_time: Duration::from_secs(60),
            server_list: "https://servers.luanti.org/list".into(),
            dns: Dns::system(),
        }
    }
}

impl Config {
    /// Reads the arguments, without the program's name, and the file that they name.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let (mut file, mut serve_dir, mut state_dir, mut listen) = (None, None, None, None);
        let (mut any_server, mut allow_private) = (false, false);
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or(format!("{arg} needs a value"));
            match arg.as_str() {
                "--config" => file = Some(PathBuf::from(value()?)),
                "--serve-dir" => serve_dir = Some(PathBuf::from(value()?)),
                "--state-dir" => state_dir = Some(PathBuf::from(value()?)),
                "--listen" => {
                    let addr = value()?;
                    listen = Some(
                        addr.parse()
                            .map_err(|_| format!("cannot listen on {addr}"))?,
                    );
                }
                "--any-server" => any_server = true,
                "--allow-private" => allow_private = true,
                _ => return Err(format!("unknown option {arg}")),
            }
        }
        let mut config = match file {
            None => Self::default(),
            Some(file) => std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| Self::from_toml(&text))
                .map_err(|e| format!("{}: {e}", file.display()))?,
        };
        config.listen = listen.unwrap_or(config.listen);
        config.state_dir = state_dir;
        config.any_server |= any_server;
        config.allow_private |= allow_private;
        if let Some(dir) = serve_dir {
            // A deployment replaces a link on this path. Until the restart, keep to the old files.
            let real = dir
                .canonicalize()
                .map_err(|e| format!("{}: {e}", dir.display()))?;
            config.serve_dir = Some(real);
        }
        if config.servers.is_empty() && !config.any_server {
            return Err("there is no server to play on: give a --config or --any-server".into());
        }
        Ok(config)
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        for origin in &mut config.origins {
            match Url::parse(origin).map(|u| u.origin()) {
                Ok(o) if o.is_tuple() => *origin = o.ascii_serialization(),
                _ => return Err(format!("\"{origin}\" is not an origin")),
            }
        }
        for (i, server) in config.servers.iter().enumerate() {
            let slug = &server.slug;
            let plain = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-');
            if slug.is_empty() || !slug.bytes().all(plain) || slug == PREFIX {
                return Err(format!("\"{slug}\" cannot be a page: use a-z, 0-9 and -"));
            }
            if config.servers[..i].iter().any(|s| s.slug == *slug) {
                return Err(format!("there are two servers \"{slug}\""));
            }
            server.route()?;
            media_urls(&server.media)?;
        }
        media_urls(&config.media)?;
        if !config.max_mbit.is_finite() || config.max_mbit <= 0.0 {
            return Err("max_mbit must be above 0".into());
        }
        Ok(config)
    }

    pub fn limits(&self) -> Limits {
        Limits {
            connections: self.max_connections,
            connections_per_client: self.max_per_player,
        }
    }

    /// Bytes per second of all game connections together.
    pub fn total_rate(&self) -> f64 {
        self.max_mbit * MBIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/gateway.example.toml");

    #[test]
    fn defaults_are_closed() {
        let c = Config::default();
        assert!(!c.allow_private && !c.any_server);
        assert!(c.listen.ip().is_loopback());
        assert!(Config::from_args([]).is_err());
    }

    #[test]
    fn the_example_is_valid() {
        let c = Config::from_toml(EXAMPLE).unwrap();
        assert!(!c.allow_private && !c.any_server);
        assert_eq!(c.trusted_proxies, vec![IpAddr::from([127, 0, 0, 1])]);
        assert_eq!(c.servers.len(), 2);
        assert!(matches!(c.servers[0].route(), Ok(Route::Internal(a)) if a.ip().is_loopback()));
        assert!(matches!(c.servers[1].route(), Ok(Route::Public(_))));
        assert_eq!(
            (c.servers[0].max_players(), c.servers[1].max_players()),
            (30, 10)
        );
    }

    #[test]
    fn mistakes_are_found_at_the_start() {
        let server = |slug: &str, rest: &str| {
            format!("[[server]]\nslug = \"{slug}\"\ntitle = \"T\"\n{rest}\n")
        };
        let good = "address = \"a.example\"\nport = 30000";
        assert!(Config::from_toml(&server("play", good)).is_ok());
        for bad in [
            server("ruanti", good),
            server("a/b", good),
            server("", good),
            server("a", good) + &server("a", good),
            server("a", "address = \"a b\"\nport = 30000"),
            server("a", "address = \"a.example\"\nport = 53"),
            server("a", "address = \"a.example\""),
            server("a", &format!("{good}\nmedia = [\"example.org/media/\"]")),
            "media = [\"file:///etc/\"]".into(),
            "origins = [\"example.org\"]".into(),
            "max_mbit = 0".into(),
            "anyserver = true".into(),
        ] {
            assert!(Config::from_toml(&bad).is_err(), "{bad}");
        }
        assert!(Config::from_args(["--nope".to_owned()]).is_err());
        assert!(Config::from_args(["--listen".to_owned()]).is_err());
    }
}
