//! The routes of `web/PROTOCOL.md`.

use crate::config::{Config, Server, media_urls};
use crate::door::Doors;
use crate::limit::{self, Bucket, Clients, Place, Refusal};
use crate::media::{FetchError, Fetcher, File};
use crate::relay::{self, End, Visit};
use crate::target::{Route, Target};
use crate::visitor::{self, Addresses};
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use http_body::{Frame, SizeHint};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Instant;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;
use url::Url;

/// `wasm-unsafe-eval` allows WebAssembly, not `eval`. `deploy/ruanti.caddy` has the same policy.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; \
    worker-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; \
    form-action 'none'; frame-ancestors 'none'";
/// Names under this path change with the content.
const HASHED: &str = "/assets/";
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
/// Far above any real message, so that ours, with a reason, is the limit that is met first.
const MAX_MESSAGE: usize = 64 * 1024;
/// Page files that may be on their way at a time. Each needs an open file and a socket.
const FILES: usize = 128;

#[derive(Debug)]
pub struct Gateway {
    pub clients: Arc<Clients>,
    config: Config,
    /// How to reach each of the servers in the config.
    routes: Vec<Route>,
    /// Only if one of them runs on this machine.
    addresses: Option<Addresses>,
    fetcher: Fetcher,
    /// The media servers of each server in the config, and those of all others.
    media: Vec<Vec<Url>>,
    other_media: Vec<Url>,
    files: Arc<Semaphore>,
    doors: Doors,
    /// What all game connections together may still transfer.
    total: Mutex<Bucket>,
    shutdown: watch::Receiver<bool>,
}

impl Gateway {
    pub fn new(
        config: Config,
        shutdown: watch::Receiver<bool>,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let rate = config.total_rate();
        let routes = config
            .servers
            .iter()
            .map(Server::route)
            .collect::<Result<Vec<_>, _>>()?;
        let addresses = match (&config.state_dir, routes.iter().any(is_here)) {
            (_, false) => None,
            (_, true) if !visitor::SUPPORTED => {
                log::warn!(
                    "only Linux can give each web player an address of their own: \
                     a game server on this machine sees them all as 127.0.0.1, \
                     and banning one by address bans all"
                );
                None
            }
            (Some(dir), true) => Some(Addresses::load(dir)?),
            (None, true) => return Err("a server is on 127.0.0.1: give a --state-dir".into()),
        };
        Ok(Arc::new(Self {
            clients: Clients::new(config.limits()),
            routes,
            addresses,
            fetcher: Fetcher::new(&config)?,
            media: config
                .servers
                .iter()
                .map(|s| media_urls(&s.media))
                .collect::<Result<_, _>>()?,
            other_media: media_urls(&config.media)?,
            files: Arc::new(Semaphore::new(FILES)),
            doors: Doors::new(config.rejoin_pause),
            total: Mutex::new(Bucket::new(rate, rate, Instant::now())),
            config,
            shutdown,
        }))
    }

    fn player(&self, peer: SocketAddr, headers: &HeaderMap) -> Player {
        let peer = peer.ip().to_canonical();
        Player(match self.config.trusted_proxies.contains(&peer) {
            true => forwarded_for(headers).unwrap_or(peer),
            false => peer,
        })
    }

    fn server(&self, slug: &str) -> Option<(usize, &Server)> {
        self.config
            .servers
            .iter()
            .enumerate()
            .find(|(_, s)| s.slug == slug)
    }
}

/// Whether the server is one of the config that is reached through 127.0.0.0/8.
fn is_here(route: &Route) -> bool {
    matches!(route, Route::Internal(SocketAddr::V4(addr)) if addr.ip().is_loopback())
}

/// The player's address.
#[derive(Debug, Clone, Copy)]
struct Player(IpAddr);

pub fn router(gateway: Arc<Gateway>) -> Router {
    let mut api = Router::new()
        .route("/connect", get(connect))
        .route("/media", get(media));
    if gateway.config.any_server {
        api = api.route("/list", get(list).layer(CompressionLayer::new()));
    }
    let mut ours = api
        .layer(middleware::from_fn_with_state(gateway.clone(), guard))
        .route("/servers.json", get(servers))
        .route("/healthz", get(async || "ok\n"));
    if gateway.config.any_server {
        ours = ours.route("/", get(any_page));
    }
    if let Some(dir) = &gateway.config.serve_dir {
        let files = ServeDir::new(dir)
            .append_index_html_on_directories(false)
            .precompressed_br()
            .precompressed_gzip();
        let files = Router::new().fallback_service(files);
        let limited = middleware::from_fn_with_state(gateway.clone(), limit_files);
        ours = ours.fallback_service(
            files
                .layer(limited)
                .layer(middleware::from_fn(cache_headers)),
        );
    }
    Router::new()
        .route("/", get(start))
        .route("/{slug}", get(page))
        .route("/{slug}/", get(without_slash))
        .nest_service("/ruanti", ours.with_state(gateway.clone()))
        .layer(middleware::map_response(security_headers))
        .with_state(gateway)
}

/// Lets only our own page in, and finds out who asks.
async fn guard(
    State(gateway): State<Arc<Gateway>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    if !origin_allowed(headers, &gateway.config.origins) {
        return (StatusCode::FORBIDDEN, "This origin is not allowed.").into_response();
    }
    let player = gateway.player(peer, headers);
    request.extensions_mut().insert(player);
    next.run(request).await
}

/// A response's body that gives back its place among the downloads when it is done.
struct Counted {
    body: Body,
    _places: [OwnedSemaphorePermit; 2],
}

impl HttpBody for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// Nobody can keep the others from the page by opening many downloads.
async fn limit_files(
    State(gateway): State<Arc<Gateway>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let Player(player) = gateway.player(peer, request.headers());
    let share = gateway.clients.share(player);
    let Ok(own) = share.files.try_acquire_owned() else {
        return (StatusCode::TOO_MANY_REQUESTS, "Too many downloads at once.").into_response();
    };
    let Ok(all) = gateway.files.clone().try_acquire_owned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "The gateway is busy.").into_response();
    };
    next.run(request).await.map(|body| {
        Body::new(Counted {
            body,
            _places: [own, all],
        })
    })
}

/// The last entry is the one that the proxy itself added. Whatever stands before it may have been
/// made up by the player.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all(FORWARDED_FOR).iter().next_back()?;
    last.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()
}

/// Browsers send `Origin` with every WebSocket, but not when a page loads from its own origin;
/// then `Sec-Fetch-Site` tells.
fn origin_allowed(headers: &HeaderMap, allowed: &[String]) -> bool {
    let text = |name: HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    let Some(origin) = text(header::ORIGIN) else {
        let site = headers.get("sec-fetch-site").map(HeaderValue::as_bytes);
        let upgrade = headers.contains_key(header::UPGRADE);
        return !upgrade && matches!(site, None | Some(b"same-origin" | b"none"));
    };
    if !allowed.is_empty() {
        return allowed.iter().any(|o| o == origin);
    }
    // Comparing with `Host` alone would let in a foreign name that points to this machine.
    origin.parse::<Uri>().is_ok_and(|uri| {
        matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && uri.authority().map(|a| a.as_str()) == text(header::HOST)
    })
}

/// A game server is named by its slug, or by host and port if every server is allowed.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ServerQuery {
    server: Option<String>,
    host: String,
    port: String,
}

impl Gateway {
    /// Finds the server, with its number and limit if it is one of the config.
    fn find(&self, query: &ServerQuery) -> Result<(Route, Option<(usize, usize)>), End> {
        if let Some(slug) = &query.server {
            let (i, server) = self.server(slug).ok_or(End::NotFound)?;
            return Ok((self.routes[i].clone(), Some((i, server.max_players()))));
        }
        if !self.config.any_server {
            return Err(End::NotAllowed);
        }
        Ok((
            Route::Public(Target::parse(&query.host, &query.port)?),
            None,
        ))
    }

    /// Where the server should see this player, if that is up to us.
    fn source(&self, player: IpAddr, route: &Route) -> Option<Ipv4Addr> {
        let addresses = self.addresses.as_ref().filter(|_| is_here(route))?;
        Some(addresses.of(player))
    }

    fn admit(&self, player: IpAddr, query: &ServerQuery) -> Result<(Route, Place), End> {
        let (route, limit) = self.find(query)?;
        let place = self
            .clients
            .connect(player, limit, Instant::now())
            .map_err(|r| match r {
                Refusal::Full => End::Full,
                Refusal::ServerFull => End::ServerFull,
                Refusal::Client => End::TooMany,
            })?;
        Ok((route, place))
    }
}

async fn connect(
    State(gateway): State<Arc<Gateway>>,
    Extension(Player(player)): Extension<Player>,
    Query(query): Query<ServerQuery>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let ready = gateway.admit(player, &query);
    upgrade
        .max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(async move |mut ws| match ready {
            Ok((route, _place)) => {
                let visit = Visit {
                    visitor: limit::key(player),
                    source: gateway.source(player, &route),
                    route,
                };
                let shutdown = gateway.shutdown.clone();
                let Gateway {
                    config,
                    doors,
                    total,
                    ..
                } = &*gateway;
                relay::run(ws, visit, config, doors, total, shutdown).await;
            }
            // A page cannot read the status of a refused upgrade, but it can read a close code.
            Err(end) => relay::close(&mut ws, end).await,
        })
}

#[derive(Debug, Deserialize)]
struct MediaQuery {
    base: String,
    file: String,
    server: Option<String>,
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: String,
}

async fn media(
    State(gateway): State<Arc<Gateway>>,
    Extension(Player(player)): Extension<Player>,
    Query(MediaQuery {
        base,
        file,
        server,
        host,
        port,
    }): Query<MediaQuery>,
) -> Result<Response, FetchError> {
    let file = File::parse(&file)?;
    // The address as a native client would know it, for the `Referer`.
    let (address, allowed) = match server.as_deref().map(|slug| gateway.server(slug)) {
        Some(Some((i, server))) => (Target::new(&server.address, server.port), &gateway.media[i]),
        None if gateway.config.any_server => (Target::parse(&host, &port), &gateway.other_media),
        _ => return Err(FetchError::NotAllowed),
    };
    let address = address.map_err(|_| FetchError::Malformed)?;
    let address = format!("{}:{}", address.host, address.port);
    let base = Url::parse(&base).map_err(|_| FetchError::Malformed)?;
    if !allowed.contains(&base) {
        return Err(FetchError::NotAllowed);
    }

    let clients = &gateway.clients;
    if !clients.is_playing(player) {
        return Err(FetchError::NotAllowed);
    }
    if !clients.request(player, Instant::now()) {
        return Err(FetchError::TooMany);
    }
    let share = clients.share(player);
    let data = gateway
        .fetcher
        .media(&base, allowed, file, &address, &share)
        .await?;
    let cache = match file {
        File::Index => "private, max-age=60",
        File::Hash(_) => "private, max-age=31536000, immutable",
    };
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CACHE_CONTROL, cache),
    ];
    Ok((headers, data).into_response())
}

async fn list(State(gateway): State<Arc<Gateway>>) -> Result<Response, FetchError> {
    let data = gateway.fetcher.server_list().await?;
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "public, max-age=60"),
    ];
    Ok((headers, data).into_response())
}

impl IntoResponse for FetchError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Malformed => StatusCode::BAD_REQUEST,
            Self::NotAllowed => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::TooMany => StatusCode::TOO_MANY_REQUESTS,
            Self::Upstream(_) => StatusCode::BAD_GATEWAY,
        };
        (status, self.to_string()).into_response()
    }
}

#[derive(Debug, Serialize)]
struct ServerInfo<'a> {
    slug: &'a str,
    title: &'a str,
    address: &'a str,
    port: u16,
}

#[derive(Debug, Serialize)]
struct Servers<'a> {
    servers: Vec<ServerInfo<'a>>,
    any_server: bool,
}

/// What the page needs to know. Not where a server is really reached: that is ours to know.
async fn servers(State(gateway): State<Arc<Gateway>>) -> Response {
    let servers = gateway.config.servers.iter().map(|s| ServerInfo {
        slug: &s.slug,
        title: &s.title,
        address: &s.address,
        port: s.port,
    });
    let servers = servers.collect();
    let any_server = gateway.config.any_server;
    (
        [(header::CACHE_CONTROL, "no-cache")],
        Json(Servers {
            servers,
            any_server,
        }),
    )
        .into_response()
}

async fn start(State(gateway): State<Arc<Gateway>>) -> Redirect {
    match gateway.config.servers.first() {
        Some(server) => Redirect::to(&format!("/{}", server.slug)),
        None => Redirect::to("/ruanti/"),
    }
}

async fn without_slash(State(gateway): State<Arc<Gateway>>, Path(slug): Path<String>) -> Response {
    match gateway.server(&slug) {
        Some((_, server)) => Redirect::to(&format!("/{}", server.slug)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn page(State(gateway): State<Arc<Gateway>>, Path(slug): Path<String>) -> Response {
    match gateway.server(&slug) {
        Some((_, server)) => render(&gateway, &server.title).await,
        None => (StatusCode::NOT_FOUND, "There is no such page.").into_response(),
    }
}

async fn any_page(State(gateway): State<Arc<Gateway>>) -> Response {
    render(&gateway, "ruanti").await
}

async fn render(gateway: &Gateway, title: &str) -> Response {
    let Some(dir) = &gateway.config.serve_dir else {
        return (StatusCode::NOT_FOUND, "This gateway has no page.").into_response();
    };
    match tokio::fs::read_to_string(dir.join("index.html")).await {
        Ok(html) => (
            [(header::CACHE_CONTROL, "no-cache")],
            Html(with_title(&html, title)),
        )
            .into_response(),
        Err(e) => {
            log::error!("index.html: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Puts in the server's title, and makes relative links work from every page's path.
fn with_title(html: &str, title: &str) -> String {
    let mut escaped = String::new();
    for c in title.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            c => escaped.push(c),
        }
    }
    let html = html.replacen("<head>", "<head>\n<base href=\"/ruanti/\">", 1);
    match (html.find("<title>"), html.find("</title>")) {
        (Some(from), Some(to)) if from < to => {
            format!("{}<title>{escaped}{}", &html[..from], &html[to..])
        }
        _ => html,
    }
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Files with a hash in their path never change. The browser asks again for all others, and
/// mostly hears that they are the same.
async fn cache_headers(request: Request, next: Next) -> Response {
    let hashed = request.uri().path().starts_with(HASHED);
    let mut response = next.run(request).await;
    let found = !response.status().is_client_error();
    let value = if hashed && found {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&'static str, &'static str)]) -> HeaderMap {
        list.iter()
            .map(|(k, v)| (HeaderName::from_static(k), HeaderValue::from_static(v)))
            .collect()
    }

    #[test]
    fn origins() {
        let local = |o, h| origin_allowed(&headers(&[("origin", o), ("host", h)]), &[]);
        assert!(local("http://localhost:8080", "localhost:8080"));
        assert!(local("http://127.0.0.1:8080", "127.0.0.1:8080"));
        assert!(!local("http://localhost:9090", "localhost:8080"));
        // A foreign name that was pointed at this machine.
        assert!(!local("http://evil.example:8080", "evil.example:8080"));
        assert!(!local("null", "localhost:8080"));

        let listed = ["https://a.example".to_owned()];
        let listed = |list: &[_]| origin_allowed(&headers(list), &listed);
        assert!(listed(&[("origin", "https://a.example")]));
        assert!(!listed(&[("origin", "https://b.example")]));
        assert!(!listed(&[("origin", "https://a.example.b")]));
        assert!(!listed(&[
            ("origin", "http://localhost"),
            ("host", "localhost")
        ]));
        assert!(!listed(&[("upgrade", "websocket")]));
        assert!(listed(&[("sec-fetch-site", "same-origin")]));
        assert!(!listed(&[("sec-fetch-site", "cross-site")]));
    }

    #[test]
    fn only_the_proxys_own_entry_counts() {
        let from = |v| forwarded_for(&headers(&[("x-forwarded-for", v)]));
        assert_eq!(from("8.8.8.8"), "8.8.8.8".parse().ok());
        assert_eq!(
            from("1.1.1.1, 10.0.0.1,2606:4700::1"),
            "2606:4700::1".parse().ok()
        );
        assert_eq!(from("1.1.1.1, unknown"), None);
        let mut two = headers(&[("x-forwarded-for", "1.1.1.1")]);
        two.append(FORWARDED_FOR, HeaderValue::from_static("8.8.8.8"));
        assert_eq!(forwarded_for(&two), "8.8.8.8".parse().ok());
    }

    /// On a server, Caddy sends the files and the gateway the page itself.
    #[test]
    fn caddy_has_the_same_policy() {
        let caddy = include_str!("../../../deploy/ruanti.caddy");
        let line = format!("Content-Security-Policy \"{CONTENT_SECURITY_POLICY}\"");
        assert!(caddy.contains(&line), "{line}");
    }

    #[test]
    fn titles_are_text() {
        let page = "<html><head><title>x</title></head></html>";
        assert_eq!(
            with_title(page, "A & <b>"),
            "<html><head>\n<base href=\"/ruanti/\"><title>A &amp; &lt;b></title></head></html>"
        );
        assert_eq!(with_title("<p>", "A"), "<p>");
    }
}
