//! Drives the whole gateway over real sockets, against servers played by the test.

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::get;
use axum::serve::ListenerExt;
use futures_util::{FutureExt, SinkExt, StreamExt};
use ruanti_gateway::config::{Config, Server};
use ruanti_gateway::http::{Gateway, router};
use ruanti_gateway::limit::Clients;
use ruanti_gateway::stall::Watching;
use ruanti_gateway::target::Dns;
use sha1::{Digest, Sha1};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const ORIGIN: &str = "https://play.example";
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Running {
    addr: SocketAddr,
    clients: Arc<Clients>,
    stop: watch::Sender<bool>,
}

/// A new folder for the secret that every gateway needs.
fn state_dir() -> PathBuf {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ruanti-state-{}-{number}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Everything allowed, as for work on the client.
fn local() -> Config {
    Config {
        state_dir: Some(state_dir()),
        any_server: true,
        allow_private: true,
        origins: vec![ORIGIN.into()],
        max_per_player: 8,
        first_answer: Duration::from_millis(600),
        silence: Duration::from_millis(900),
        rejoin_pause: Duration::ZERO,
        ..Config::default()
    }
}

async fn start(config: Config) -> Running {
    start_with(config, Duration::from_secs(30)).await
}

/// `patience` is how long a connection may be stuck.
async fn start_with(config: Config, patience: Duration) -> Running {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let listener = Watching::with_patience(listener, patience).tap_io(|_| {});
    let (stop, stopped) = watch::channel(false);
    let gateway = Gateway::new(config, stopped).unwrap();
    let clients = gateway.clients.clone();
    let app = router(gateway);
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Running {
        addr,
        clients,
        stop,
    }
}

impl Running {
    async fn connect(&self, host: &str, port: u16) -> Ws {
        self.open(&format!("host={host}&port={port}"), ORIGIN, None)
            .await
            .unwrap()
    }

    /// Joins one of the configured servers.
    async fn join(&self, slug: &str) -> Ws {
        self.open(&format!("server={slug}"), ORIGIN, None)
            .await
            .unwrap()
    }

    async fn open(
        &self,
        query: &str,
        origin: &str,
        forwarded_for: Option<&str>,
    ) -> Result<Ws, tungstenite::Error> {
        let url = format!("ws://{}/ruanti/connect?{query}", self.addr);
        let mut request = url.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
        if let Some(ip) = forwarded_for {
            request
                .headers_mut()
                .insert("x-forwarded-for", ip.parse().unwrap());
        }
        Ok(tokio_tungstenite::connect_async(request).await?.0)
    }

    async fn get(&self, path: &str, headers: &str) -> (u16, String, Vec<u8>) {
        let mut tcp = TcpStream::connect(self.addr).await.unwrap();
        let request = format!("GET {path} HTTP/1.0\r\nHost: x\r\n{headers}\r\n");
        tcp.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        tcp.read_to_end(&mut answer).await.unwrap();
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(answer[..end].to_vec())
            .unwrap()
            .to_lowercase();
        let status = head[9..12].parse().unwrap();
        (status, head, answer[end + 4..].to_vec())
    }
}

fn datagram(rest: &[u8]) -> Vec<u8> {
    [&[0x4f, 0x45, 0x74, 0x03, 0, 0, 0], rest].concat()
}

fn server(slug: &str, address: &str, port: u16) -> Server {
    let (slug, title, address) = (slug.into(), format!("The <{slug}>"), address.into());
    Server {
        slug,
        title,
        address,
        port,
        connect: None,
        max_players: None,
        media: Vec::new(),
    }
}

/// Sends everything back.
async fn echo() -> u16 {
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = udp.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut buf = [0; 2048];
        while let Ok((n, from)) = udp.recv_from(&mut buf).await {
            udp.send_to(&buf[..n], from).await.unwrap();
        }
    });
    port
}

async fn send(ws: &mut Ws, data: Vec<u8>) {
    ws.send(Message::Binary(data.into())).await.unwrap();
}

async fn next_datagram(ws: &mut Ws) -> Vec<u8> {
    loop {
        match timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            Message::Binary(data) => return data.to_vec(),
            Message::Ping(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

async fn close_code(ws: &mut Ws) -> u16 {
    loop {
        match timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            Message::Close(Some(frame)) => {
                assert!(!frame.reason.is_empty());
                return frame.code.into();
            }
            Message::Binary(_) | Message::Ping(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn one_message_is_one_datagram() {
    let gateway = start(local()).await;
    let port = echo().await;
    let mut ws = gateway.connect("127.0.0.1", port).await;
    for i in 0..200u8 {
        let sent = datagram(&vec![i; usize::from(i) * 5]);
        send(&mut ws, sent.clone()).await;
        assert_eq!(next_datagram(&mut ws).await, sent);
    }
    let longest = datagram(&[7; 1393]);
    send(&mut ws, longest.clone()).await;
    assert_eq!(next_datagram(&mut ws).await, longest);
}

#[tokio::test]
async fn a_long_burst_arrives_whole() {
    let game = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut config = local();
    config.servers = vec![server(
        "play",
        "127.0.0.1",
        game.local_addr().unwrap().port(),
    )];
    let running = start(config).await;
    let mut ws = running.join("play").await;
    send(&mut ws, datagram(b"hello")).await;
    let mut buf = [0; 2048];
    let (_, page) = game.recv_from(&mut buf).await.unwrap();
    // Without waiting in between, so that all of them are there when the gateway looks.
    for i in 0..100u8 {
        game.try_send_to(&datagram(&[i]), page).unwrap();
    }
    for i in 0..100u8 {
        assert_eq!(next_datagram(&mut ws).await, datagram(&[i]), "datagram {i}");
    }
}

#[tokio::test]
async fn the_page_can_say_goodbye() {
    let gateway = start(local()).await;
    let mut ws = gateway.connect("127.0.0.1", echo().await).await;
    let code = tungstenite::protocol::frame::coding::CloseCode::Normal;
    ws.close(Some(tungstenite::protocol::CloseFrame {
        code,
        reason: "".into(),
    }))
    .await
    .unwrap();
    loop {
        match timeout(Duration::from_secs(1), ws.next()).await.unwrap() {
            Some(Ok(Message::Ping(_))) => {}
            Some(Ok(Message::Close(Some(frame)))) => return assert_eq!(frame.code, code),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn ipv6_works() {
    let udp = UdpSocket::bind("[::1]:0").await.unwrap();
    let port = udp.local_addr().unwrap().port();
    let gateway = start(local()).await;
    let mut ws = gateway.connect("[::1]", port).await;
    send(&mut ws, datagram(b"six")).await;
    let mut buf = [0; 64];
    let (n, from) = udp.recv_from(&mut buf).await.unwrap();
    assert_eq!(buf[..n], datagram(b"six"));
    udp.send_to(&buf[..n], from).await.unwrap();
    assert_eq!(next_datagram(&mut ws).await, datagram(b"six"));
}

#[tokio::test]
async fn only_luanti_datagrams_from_the_server_itself_pass() {
    let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let gateway = start(local()).await;
    let mut ws = gateway
        .connect("127.0.0.1", server.local_addr().unwrap().port())
        .await;
    send(&mut ws, datagram(b"hi")).await;
    let mut buf = [0; 64];
    let (_, from) = server.recv_from(&mut buf).await.unwrap();
    stranger
        .send_to(&datagram(b"stranger"), from)
        .await
        .unwrap();
    server.send_to(b"something else", from).await.unwrap();
    server.send_to(&datagram(&[1; 1394]), from).await.unwrap();
    server.send_to(&datagram(b"good"), from).await.unwrap();
    assert_eq!(next_datagram(&mut ws).await, datagram(b"good"));
}

#[tokio::test]
async fn bad_messages_close_the_connection() {
    let gateway = start(local()).await;
    let port = echo().await;
    for (message, code) in [
        (Message::Text("hello".into()), 4415),
        (
            Message::Binary(b"GET / HTTP/1.0\r\n\r\n".to_vec().into()),
            4415,
        ),
        (Message::Binary(datagram(b"")[..6].to_vec().into()), 4415),
        (Message::Binary(datagram(&[0; 1394]).into()), 4413),
    ] {
        let mut ws = gateway.connect("127.0.0.1", port).await;
        ws.send(message).await.unwrap();
        assert_eq!(close_code(&mut ws).await, code);
    }
}

#[tokio::test]
async fn private_addresses_are_refused_by_default() {
    let gateway = start(Config {
        allow_private: false,
        ..local()
    })
    .await;
    for host in [
        "127.0.0.1",
        "[::1]",
        "[::ffff:127.0.0.1]",
        "localhost",
        "2130706433",
        "169.254.169.254",
        "10.0.0.1",
        "100.64.0.1",
        "[64:ff9b::7f00:1]",
    ] {
        assert_eq!(
            close_code(&mut gateway.connect(host, 30000).await).await,
            4403,
            "{host}"
        );
    }
    assert_eq!(
        close_code(&mut gateway.connect("8.8.8.8", 53).await).await,
        4403
    );
    assert_eq!(
        close_code(&mut gateway.connect("a%20b", 30000).await).await,
        4400
    );
}

#[tokio::test]
async fn names_that_point_inside_are_refused() {
    let dns = Dns::new(|name| {
        async move {
            Ok(match name.as_str() {
                "inside.example" => vec!["192.168.1.1".parse().unwrap()],
                "metadata.example" => vec!["::ffff:169.254.169.254".parse().unwrap()],
                _ => vec![],
            })
        }
        .boxed()
    });
    let gateway = start(Config {
        allow_private: false,
        dns,
        ..local()
    })
    .await;
    for (host, code) in [
        ("inside.example", 4403),
        ("metadata.example", 4403),
        ("no.example", 4404),
    ] {
        assert_eq!(
            close_code(&mut gateway.connect(host, 30000).await).await,
            code
        );
    }
}

/// A hostile DNS server gives another answer the second time. There must not be a second time.
#[tokio::test]
async fn the_name_is_looked_up_once() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let dns = Dns::new(move |_| {
        let first = count.fetch_add(1, Ordering::SeqCst) == 0;
        let ip = if first { "127.0.0.1" } else { "0.0.0.0" };
        async move { Ok(vec![ip.parse().unwrap()]) }.boxed()
    });
    let gateway = start(Config { dns, ..local() }).await;
    let mut ws = gateway.connect("rebind.example", echo().await).await;
    for _ in 0..20 {
        send(&mut ws, datagram(b"x")).await;
        next_datagram(&mut ws).await;
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn silent_servers_are_given_up() {
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let gateway = start(local()).await;

    // Never answers: only gets a few datagrams.
    let mut ws = gateway.connect("127.0.0.1", port).await;
    for _ in 0..200 {
        send(&mut ws, datagram(b"x")).await;
    }
    assert_eq!(close_code(&mut ws).await, 4408);
    let mut buf = [0; 64];
    let mut got = 0;
    while silent.try_recv_from(&mut buf).is_ok() {
        got += 1;
    }
    assert_eq!(got, 64);

    // Answers once, then stops.
    let mut ws = gateway.connect("127.0.0.1", port).await;
    send(&mut ws, datagram(b"x")).await;
    let (n, from) = silent.recv_from(&mut buf).await.unwrap();
    silent.send_to(&buf[..n], from).await.unwrap();
    assert_eq!(close_code(&mut ws).await, 4410);
}

/// Does not give up on a server that says nothing for a while.
fn patient() -> Config {
    Config {
        silence: Duration::from_secs(9),
        ..local()
    }
}

const HELLO: [u8; 11] = [0x4f, 0x45, 0x74, 0x03, 0, 0, 0, 3, 0xff, 0xdc, 1];

/// A datagram for or from the peer with this id.
fn peer_datagram(peer: u16, packet: &[u8]) -> Vec<u8> {
    let [high, low] = peer.to_be_bytes();
    [&[0x4f, 0x45, 0x74, 0x03, high, low, 0], packet].concat()
}

/// A game server that writes down what it gets, and when. The test plays its answers.
struct Game {
    udp: UdpSocket,
    port: u16,
}

impl Game {
    async fn new() -> Self {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = udp.local_addr().unwrap().port();
        Self { udp, port }
    }

    async fn next(&self) -> (Vec<u8>, SocketAddr) {
        let mut buf = [0; 2048];
        let next = timeout(Duration::from_secs(5), self.udp.recv_from(&mut buf));
        let (n, from) = next.await.unwrap().unwrap();
        (buf[..n].to_vec(), from)
    }

    /// Everything until nothing has come for a while.
    async fn rest(&self) -> Vec<Vec<u8>> {
        let mut got = Vec::new();
        while let Ok((datagram, _)) = timeout(Duration::from_millis(300), self.next()).await {
            got.push(datagram);
        }
        got
    }

    async fn send(&self, to: SocketAddr, packet: &[u8]) {
        self.udp
            .send_to(&peer_datagram(1, packet), to)
            .await
            .unwrap();
    }

    /// Lets a page connect and gives it a peer id, as CONTROLTYPE_SET_PEER_ID does.
    async fn welcome(&self, ws: &mut Ws, peer: u16) -> SocketAddr {
        send(ws, HELLO.to_vec()).await;
        let (hello, from) = self.next().await;
        assert_eq!(hello, HELLO);
        let [high, low] = peer.to_be_bytes();
        self.send(from, &[3, 0xff, 0xdc, 0, 1, high, low]).await;
        next_datagram(ws).await;
        from
    }
}

const PING: [u8; 2] = [0, 2];
const GOODBYE: [u8; 2] = [0, 3];
const MOVE_PLAYER: [u8; 6] = [3, 0xff, 0xdd, 1, 0, 0x34];

/// CONNCMD_DISCONNECT of the reference: base header with the player's peer id, control, disconnect.
#[tokio::test]
async fn a_cut_connection_logs_the_player_out() {
    let game = Game::new().await;
    let gateway = start(patient()).await;
    let mut other = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut other, 0xbeef).await;

    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut ws, 0xca5b).await;
    send(&mut ws, peer_datagram(0xca5b, &PING)).await;
    // Somebody else's id, and that of a new peer on the same socket.
    send(&mut ws, peer_datagram(0xbeef, &PING)).await;
    send(&mut ws, HELLO.to_vec()).await;
    assert_eq!(game.rest().await, [peer_datagram(0xca5b, &PING)]);
    drop(ws);
    assert_eq!(game.rest().await, vec![peer_datagram(0xca5b, &GOODBYE); 3]);

    // Nobody there to say it for.
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    send(&mut ws, HELLO.to_vec()).await;
    drop(ws);
    assert_eq!(game.rest().await, [HELLO]);
}

#[tokio::test]
async fn a_goodbye_ends_the_connection() {
    let game = Game::new().await;
    let gateway = start(patient()).await;
    let goodbyes = vec![peer_datagram(7, &GOODBYE); 3];

    // From the page, plain or in a reliable packet, or for somebody else.
    let mut other = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut other, 8).await;
    for goodbye in [
        peer_datagram(7, &GOODBYE),
        peer_datagram(7, &[3, 0xff, 0xdc, 0, 3]),
        peer_datagram(8, &GOODBYE),
    ] {
        let mut ws = gateway.connect("127.0.0.1", game.port).await;
        game.welcome(&mut ws, 7).await;
        send(&mut ws, goodbye).await;
        // Nothing of this can bring the player back.
        send(&mut ws, HELLO.to_vec()).await;
        send(&mut ws, peer_datagram(7, &PING)).await;
        assert_eq!(game.rest().await, goodbyes);
    }

    // From the server: the page gets everything up to it.
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = game.welcome(&mut ws, 7).await;
    game.send(page, &[1, 0, 0x0a, 9]).await;
    game.send(page, &GOODBYE).await;
    assert_eq!(
        next_datagram(&mut ws).await,
        peer_datagram(1, &[1, 0, 0x0a, 9])
    );
    assert_eq!(next_datagram(&mut ws).await, peer_datagram(1, &GOODBYE));
    assert_eq!(close_code(&mut ws).await, 1000);
    assert_eq!(game.rest().await, goodbyes);
}

/// The server would log the player out itself a bit later, but the gateway could not know when.
#[tokio::test]
async fn a_page_that_sleeps_is_logged_out() {
    let game = Game::new().await;
    let gateway = start(Config {
        page_silence: Duration::from_millis(300),
        silence: Duration::from_secs(9),
        ..local()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut ws, 7).await;
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        send(&mut ws, peer_datagram(7, &PING)).await;
        assert_eq!(game.next().await.0, peer_datagram(7, &PING));
    }
    assert_eq!(close_code(&mut ws).await, 4411);
    assert_eq!(game.rest().await, vec![peer_datagram(7, &GOODBYE); 3]);
}

/// A reliable packet with this number.
fn reliable(number: u16, len: usize) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    let mut packet = vec![3, high, low, 1, 0, 0x38];
    packet.resize(len, 0);
    packet
}

fn ack(peer: u16, channel: u8, number: u16) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    let mut ack = peer_datagram(peer, &[0, 0, high, low]);
    ack[6] = channel;
    ack
}

/// The page acknowledges the first packets itself, up to number 65503 of channel 0.
async fn measure(game: &Game, ws: &mut Ws, peer: u16) -> SocketAddr {
    let page = game.welcome(ws, peer).await;
    for number in 65500..65504 {
        if number > 65500 {
            game.send(page, &reliable(number, 100)).await;
            next_datagram(ws).await;
        }
        send(ws, ack(peer, 0, number)).await;
        assert_eq!(game.rest().await, [ack(peer, 0, number)]);
    }
    page
}

/// The same without looking at what the server gets.
async fn measure_quickly(game: &Game, ws: &mut Ws, peer: u16) -> SocketAddr {
    let page = game.welcome(ws, peer).await;
    for number in 65500..65504 {
        if number > 65500 {
            game.send(page, &reliable(number, 100)).await;
            next_datagram(ws).await;
        }
        send(ws, ack(peer, 0, number)).await;
        game.next().await;
    }
    page
}

#[tokio::test]
async fn acknowledges_for_the_page_until_the_player_joins() {
    let game = Game::new().await;
    let gateway = start(patient()).await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;

    // Past the last number, on every channel.
    for channel in 0..3 {
        for number in [65535, 0, 1] {
            let mut packet = peer_datagram(1, &reliable(number, 100));
            packet[6] = channel;
            game.udp.send_to(&packet, page).await.unwrap();
            assert_eq!(game.next().await.0, ack(7, channel, number));
            assert_eq!(next_datagram(&mut ws).await, packet);
            send(&mut ws, ack(7, channel, number)).await;
            // Again, so our acknowledgement has got lost. The page has the packet already.
            game.udp.send_to(&packet, page).await.unwrap();
            assert_eq!(game.next().await.0, ack(7, channel, number));
        }
    }
    // Neither the page's own acknowledgements nor anything for what is not reliable, but
    // everything else that the page has to say.
    game.send(page, &[1, 0, 0x38, 3, 0, 9]).await;
    next_datagram(&mut ws).await;
    send(&mut ws, peer_datagram(7, &reliable(65501, 50))).await;
    assert_eq!(game.rest().await, [peer_datagram(7, &reliable(65501, 50))]);

    // The page has not acknowledged number 2 when the player joins.
    game.send(page, &reliable(2, 100)).await;
    game.send(page, &[3, 0, 3, 1, 0, 0x34]).await;
    game.send(page, &reliable(4, 100)).await;
    assert_eq!(game.rest().await, [ack(7, 0, 2)]);
    for number in 2..5 {
        next_datagram(&mut ws).await;
        send(&mut ws, ack(7, 0, number)).await;
    }
    assert_eq!(game.rest().await, [ack(7, 0, 3), ack(7, 0, 4)]);
    // The same for a packet from before, but not for one that was the page's to acknowledge.
    game.send(page, &reliable(2, 100)).await;
    assert_eq!(game.rest().await, [ack(7, 0, 2)]);
    game.send(page, &reliable(4, 100)).await;
    assert_eq!(
        next_datagram(&mut ws).await,
        peer_datagram(1, &reliable(4, 100))
    );
    assert!(game.rest().await.is_empty());
}

#[tokio::test]
async fn the_page_can_be_left_to_acknowledge_everything() {
    let game = Game::new().await;
    let gateway = start(Config {
        fast_join: false,
        ..patient()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;
    game.send(page, &reliable(65504, 100)).await;
    next_datagram(&mut ws).await;
    assert!(game.rest().await.is_empty());
    for _ in 0..2 {
        send(&mut ws, ack(7, 0, 65504)).await;
    }
    assert_eq!(game.rest().await, vec![ack(7, 0, 65504); 2]);
}

/// On a slow line, what keeps the page connected must not wait behind a download.
#[tokio::test]
async fn what_the_page_has_no_room_for_is_held() {
    let game = Game::new().await;
    let gateway = start(patient()).await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;
    for number in 0..300 {
        game.send(page, &reliable(number, 500)).await;
        if number % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // The page says nothing about them.
    let first: Vec<_> = (0..64).map(|number| ack(7, 0, number)).collect();
    assert_eq!(game.rest().await, first);
    // More copies change nothing, and what is not reliable goes past all of it.
    for number in 0..300 {
        game.send(page, &reliable(number, 500)).await;
        if number % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    assert_eq!(game.rest().await, first);
    game.send(page, &[0, 0, 0xff, 0xdc]).await;
    for number in 0..64 {
        let expected = peer_datagram(1, &reliable(number, 500));
        assert_eq!(next_datagram(&mut ws).await, expected);
    }
    let overtaking = peer_datagram(1, &[0, 0, 0xff, 0xdc]);
    assert_eq!(next_datagram(&mut ws).await, overtaking);
    // With each that has arrived there is room for others, until the page has all, in order.
    for number in 0..64 {
        send(&mut ws, ack(7, 0, number)).await;
    }
    for number in 64..300 {
        let expected = peer_datagram(1, &reliable(number, 500));
        assert_eq!(next_datagram(&mut ws).await, expected);
        send(&mut ws, ack(7, 0, number)).await;
    }
    let others: Vec<_> = (64..300).map(|number| ack(7, 0, number)).collect();
    assert_eq!(game.rest().await, others);
}

/// Why the server ends the connection is in a reliable packet just before its goodbye.
#[tokio::test]
async fn nothing_is_held_back_when_the_server_says_goodbye() {
    let game = Game::new().await;
    let gateway = start(patient()).await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;
    for number in 0..100 {
        game.send(page, &reliable(number, 100)).await;
    }
    game.send(page, &GOODBYE).await;
    for number in 0..100 {
        let expected = peer_datagram(1, &reliable(number, 100));
        assert_eq!(next_datagram(&mut ws).await, expected);
    }
    assert_eq!(next_datagram(&mut ws).await, peer_datagram(1, &GOODBYE));
    assert_eq!(close_code(&mut ws).await, 1000);
}

/// What the rate limit drops has to be sent again.
#[tokio::test]
async fn what_is_dropped_is_not_acknowledged() {
    let game = Game::new().await;
    let gateway = start(Config {
        max_mbit: 0.8,
        ..patient()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;
    for number in 0..300 {
        game.send(page, &reliable(number, 1300)).await;
        if number % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let acks = game.rest().await;
    let mut expected = Vec::new();
    while let Ok(got) = timeout(Duration::from_millis(300), next_datagram(&mut ws)).await {
        expected.push(ack(7, 0, u16::from_be_bytes([got[8], got[9]])));
    }
    assert!(!acks.is_empty() && acks.len() < 300, "{}", acks.len());
    assert_eq!(acks, expected);
}

/// The server hears from the gateway, so it would not notice that the page is gone.
#[tokio::test]
async fn acknowledging_does_not_hide_that_the_page_sleeps() {
    let game = Game::new().await;
    let gateway = start(Config {
        page_silence: Duration::from_millis(600),
        ..patient()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure(&game, &mut ws, 7).await;
    // Acknowledgements that are not passed on are a sign of life too.
    for number in 0..10 {
        game.send(page, &reliable(number, 100)).await;
        assert_eq!(game.next().await.0, ack(7, 0, number));
        next_datagram(&mut ws).await;
        send(&mut ws, ack(7, 0, number)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for number in 10..14 {
        game.send(page, &reliable(number, 100)).await;
        assert_eq!(game.next().await.0, ack(7, 0, number));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(close_code(&mut ws).await, 4411);
    assert_eq!(game.rest().await, vec![peer_datagram(7, &GOODBYE); 3]);
}

/// Whoever is not let in must not take a place away from players for good.
#[tokio::test]
async fn the_login_may_not_take_forever() {
    let game = Game::new().await;
    let gateway = start(Config {
        login_time: Duration::from_millis(700),
        ..patient()
    })
    .await;
    let mut stuck = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut stuck, 7).await;
    let mut player = gateway.connect("127.0.0.1", game.port).await;
    let page = game.welcome(&mut player, 8).await;
    // TOCLIENT_AUTH_ACCEPT. After it, loading may take minutes.
    game.send(page, &[3, 0xff, 0xdd, 1, 0, 3, 0, 0]).await;
    next_datagram(&mut player).await;
    let started = Instant::now();
    assert_eq!(close_code(&mut stuck).await, 4412);
    assert!(started.elapsed() < Duration::from_millis(800));
    game.rest().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    send(&mut player, peer_datagram(8, &PING)).await;
    assert_eq!(game.next().await.0, peer_datagram(8, &PING));
}

/// The page's messages only count if they get through to the server.
#[tokio::test]
async fn what_the_server_does_not_hear_is_no_sign_of_life() {
    let game = Game::new().await;
    let gateway = start(Config {
        page_silence: Duration::from_millis(500),
        ..patient()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    let page = measure_quickly(&game, &mut ws, 7).await;
    game.send(page, &reliable(1, 100)).await;
    next_datagram(&mut ws).await;
    let started = Instant::now();
    let (mut tx, mut rx) = ws.split();
    // The gateway has acknowledged this packet itself, so it does not pass this on.
    let talk = async {
        loop {
            let _ = tx.send(Message::Binary(ack(7, 0, 1).into())).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let end = async {
        while let Some(Ok(message)) = rx.next().await {
            if let Message::Close(Some(frame)) = message {
                return u16::from(frame.code);
            }
        }
        0
    };
    tokio::select! {
        () = talk => {}
        code = timeout(Duration::from_secs(3), end) => assert_eq!(code, Ok(4411)),
    }
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// One who downloads as fast as possible must not take away what the others need to play.
#[tokio::test]
async fn everybody_has_a_little_of_their_own() {
    let game = Game::new().await;
    let gateway = start(Config {
        max_mbit: 0.8,
        ..patient()
    })
    .await;
    let mut greedy = gateway.connect("127.0.0.1", game.port).await;
    let greedy_page = game.welcome(&mut greedy, 7).await;
    let mut player = gateway.connect("127.0.0.1", game.port).await;
    let page = game.welcome(&mut player, 8).await;
    for number in 0..400u16 {
        game.send(greedy_page, &reliable(number, 1300)).await;
        if number % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    for number in 0..40u8 {
        let mut payload = [0; 1000];
        payload[..4].copy_from_slice(&[1, 0, 0x38, number]);
        game.send(page, &payload).await;
        assert_eq!(next_datagram(&mut player).await, peer_datagram(1, &payload));
    }
}

/// The server gets a moment to finish with a player who has left.
#[tokio::test]
async fn joining_again_has_to_wait() {
    const PAUSE: Duration = Duration::from_millis(500);
    let (game, other_game) = (Game::new().await, Game::new().await);
    let started = Instant::now();
    let gateway = start(Config {
        rejoin_pause: PAUSE,
        max_per_player: 3,
        first_answer: Duration::from_millis(200),
        trusted_proxies: vec!["127.0.0.1".parse().unwrap()],
        ..local()
    })
    .await;
    let connect = async |ip: &str, game: &Game| {
        let query = format!("host=127.0.0.1&port={}", game.port);
        gateway.open(&query, ORIGIN, Some(ip)).await.unwrap()
    };

    // The gateway may have been restarted, which logs everybody out.
    let mut first = connect("8.8.8.8", &game).await;
    let first_page = game.welcome(&mut first, 1).await;
    assert!(started.elapsed() >= PAUSE);
    // Three tabs: one plays already, one is about to join.
    let mut playing = connect("8.8.8.8", &game).await;
    let playing_page = game.welcome(&mut playing, 2).await;
    game.send(playing_page, &MOVE_PLAYER).await;
    next_datagram(&mut playing).await;
    let mut joining = connect("8.8.8.8", &game).await;
    game.welcome(&mut joining, 3).await;

    drop(first);
    for _ in 0..3 {
        assert_eq!(game.next().await, (peer_datagram(1, &GOODBYE), first_page));
    }
    let left = Instant::now();
    // The reloaded page takes the first one's place, and no more pages fit.
    let mut again = connect("8.8.8.8", &game).await;
    send(&mut again, HELLO.to_vec()).await;
    assert_eq!(close_code(&mut connect("8.8.8.8", &game).await).await, 4429);
    send(&mut joining, peer_datagram(3, &PING)).await;
    // All these do not have to wait.
    send(&mut playing, peer_datagram(2, &PING)).await;
    assert_eq!(game.next().await.0, peer_datagram(2, &PING));
    let mut neighbour = connect("9.9.9.9", &game).await;
    game.welcome(&mut neighbour, 4).await;
    let mut elsewhere = connect("9.9.9.9", &other_game).await;
    other_game.welcome(&mut elsewhere, 1).await;
    assert!(left.elapsed() < PAUSE * 4 / 5, "{:?}", left.elapsed());

    let mut held = [game.next().await.0, game.next().await.0];
    // The last goodbye may have come a moment before this was measured.
    assert!(left.elapsed() > PAUSE * 9 / 10, "{:?}", left.elapsed());
    held.sort();
    assert_eq!(held, [HELLO.to_vec(), peer_datagram(3, &PING)]);
}

/// Somebody who reloads a page impatiently waits, and leaves nothing behind.
#[tokio::test]
async fn a_page_that_waits_can_leave() {
    let game = Game::new().await;
    let gateway = start(Config {
        rejoin_pause: Duration::from_secs(20),
        ..local()
    })
    .await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    send(&mut ws, HELLO.to_vec()).await;
    drop(ws);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(gateway.clients.open(), 0);
    assert!(game.rest().await.is_empty());
}

#[tokio::test]
async fn a_closed_port_is_reported() {
    let port = {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        udp.local_addr().unwrap().port()
    };
    let gateway = start(local()).await;
    let mut ws = gateway.connect("127.0.0.1", port).await;
    send(&mut ws, datagram(b"x")).await;
    assert_eq!(close_code(&mut ws).await, 4502);
}

#[tokio::test]
async fn connections_are_counted() {
    let port = echo().await;
    let gateway = start(Config {
        max_connections: 3,
        max_per_player: 2,
        trusted_proxies: vec!["127.0.0.1".parse().unwrap()],
        ..local()
    })
    .await;
    let query = format!("host=127.0.0.1&port={port}");
    let connect = async |ip: &str| {
        let mut ws = gateway.open(&query, ORIGIN, Some(ip)).await.unwrap();
        send(&mut ws, datagram(b"x")).await;
        ws
    };
    let mut a = connect("8.8.8.8").await;
    let mut b = connect("8.8.8.8").await;
    next_datagram(&mut a).await;
    next_datagram(&mut b).await;
    assert_eq!(close_code(&mut connect("8.8.8.8").await).await, 4429);
    // Made up by the player, and followed by what the proxy saw.
    assert_eq!(
        close_code(&mut connect("1.2.3.4, 8.8.8.8").await).await,
        4429
    );
    let mut c = connect("9.9.9.9").await;
    next_datagram(&mut c).await;
    assert_eq!(close_code(&mut connect("7.7.7.7").await).await, 4503);
    assert_eq!(gateway.get("/ruanti/healthz", "").await.2, b"ok\n");
}

/// Without a trusted proxy, everybody could claim to be somebody else.
#[tokio::test]
async fn the_header_is_ignored_from_others() {
    let gateway = start(Config {
        max_per_player: 1,
        ..local()
    })
    .await;
    let query = format!("host=127.0.0.1&port={}", echo().await);
    let _first = gateway.open(&query, ORIGIN, Some("8.8.8.8")).await.unwrap();
    let mut second = gateway.open(&query, ORIGIN, Some("9.9.9.9")).await.unwrap();
    assert_eq!(close_code(&mut second).await, 4429);
}

#[tokio::test]
async fn other_origins_are_refused() {
    let gateway = start(local()).await;
    let refused = gateway
        .open("host=127.0.0.1&port=30000", "https://evil.example", None)
        .await;
    assert!(matches!(refused, Err(tungstenite::Error::Http(r)) if r.status() == 403));
}

/// As on the real machine: nothing is allowed but the servers in the config.
#[tokio::test]
async fn only_configured_servers_can_be_joined() {
    let port = echo().await;
    let inside = Server {
        connect: Some(SocketAddr::from(([127, 0, 0, 1], port))),
        max_players: Some(1),
        ..server("play", "game.example", 30000)
    };
    let gateway = start(Config {
        any_server: false,
        allow_private: false,
        // An address in this machine is only reached through `connect`.
        servers: vec![inside, server("loop", "127.0.0.1", port)],
        ..local()
    })
    .await;

    let mut ws = gateway.join("play").await;
    send(&mut ws, datagram(b"x")).await;
    assert_eq!(next_datagram(&mut ws).await, datagram(b"x"));
    assert_eq!(close_code(&mut gateway.join("play").await).await, 4409);
    drop(ws);

    assert_eq!(close_code(&mut gateway.join("loop").await).await, 4403);
    assert_eq!(close_code(&mut gateway.join("other").await).await, 4404);
    assert_eq!(
        close_code(&mut gateway.connect("127.0.0.1", port).await).await,
        4403
    );
    assert_eq!(
        close_code(&mut gateway.connect("8.8.8.8", 30000).await).await,
        4403
    );
    assert_eq!(gateway.get("/ruanti/list", "").await.0, 404);

    let (status, _, body) = gateway.get("/ruanti/servers.json", "").await;
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, 200);
    assert!(body.starts_with(
        r#"{"servers":[{"slug":"play","title":"The <play>","address":"game.example","port":30000},"#
    ));
    assert!(body.ends_with(r#""any_server":false}"#));
}

/// Players may reach the machine's own public address, where not only Luanti may listen.
#[tokio::test]
async fn other_udp_services_stay_hidden() {
    // Answers everything, as DNS, NTP or SNMP would, but not in Luanti's protocol.
    let service = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = service.local_addr().unwrap().port();
    let got = tokio::spawn(async move {
        let mut buf = [0; 2048];
        let mut got = Vec::new();
        while let Ok(Ok((n, from))) =
            timeout(Duration::from_millis(500), service.recv_from(&mut buf)).await
        {
            got.push(buf[..n].to_vec());
            service.send_to(b"\x4f\x45\x74 secret", from).await.unwrap();
        }
        got
    });
    let gateway = start(local()).await;
    let mut ws = gateway.connect("127.0.0.1", port).await;
    for _ in 0..500 {
        send(&mut ws, datagram(b"probe")).await;
    }
    loop {
        match timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            Message::Close(Some(frame)) => {
                assert_eq!(u16::from(frame.code), 4408);
                break;
            }
            Message::Ping(_) => {}
            other => panic!("the page saw {other:?}"),
        }
    }
    let got = got.await.unwrap();
    assert_eq!(got, vec![datagram(b"probe"); 64]);

    // What such a service would understand does not get there at all.
    let mut ws = gateway.connect("127.0.0.1", port).await;
    let query = b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07version\x04bind\x00";
    send(&mut ws, query.to_vec()).await;
    assert_eq!(close_code(&mut ws).await, 4415);
}

#[tokio::test]
async fn all_players_share_the_total_rate() {
    // 100 kB at once, and as much every second.
    let gateway = start(Config {
        max_mbit: 0.8,
        ..local()
    })
    .await;
    let port = echo().await;
    let mut sockets = [
        gateway.connect("127.0.0.1", port).await,
        gateway.connect("127.0.0.1", port).await,
    ];
    let mut got = 0;
    'full: loop {
        for ws in &mut sockets {
            send(ws, datagram(&[0; 993])).await;
            match timeout(Duration::from_millis(100), ws.next()).await {
                Ok(Some(Ok(message))) => got += usize::from(message.is_binary()),
                _ => break 'full,
            }
        }
    }
    // Each kB is counted on the way there and on the way back. Each connection also has 65 kB
    // of its own.
    assert!((105..150).contains(&got), "{got}");
}

#[tokio::test]
async fn stopping_tells_the_page_and_the_server() {
    let game = Game::new().await;
    let gateway = start(local()).await;
    let mut ws = gateway.connect("127.0.0.1", game.port).await;
    game.welcome(&mut ws, 0xca5b).await;
    gateway.stop.send_replace(true);
    assert_eq!(close_code(&mut ws).await, 1001);
    assert_eq!(game.next().await.0, peer_datagram(0xca5b, &GOODBYE));
}

/// SHA-1 of "abc", from FIPS 180.
const ABC: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
/// In the index, but the file has another content.
const WRONG: &str = "0000000000000000000000000000000000000000";
/// Not in the index.
const UNLISTED: &str = "1111111111111111111111111111111111111111";

/// Returns its address and what it was asked for, with the referer.
async fn media_server() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let redirect = |to: &'static str| async move { (StatusCode::FOUND, [(header::LOCATION, to)]) };
    let index = async || {
        let abc: [u8; 20] = Sha1::digest(b"abc").into();
        [&b"MTHS\0\x01"[..], &abc, &[0; 20]].concat()
    };
    let mut app = Router::new()
        .route(&format!("/m/{ABC}"), get(async || "abc"))
        .route(
            &format!("/m/{WRONG}"),
            get(async || "<html>an internal page</html>"),
        )
        .route(&format!("/m/{UNLISTED}"), get(async || "x"))
        .route(
            &format!("/moved/{ABC}"),
            get(move || redirect("/m/a9993e364706816aba3e25717850c26c9cd0d89d")),
        )
        .route(
            &format!("/inside/{ABC}"),
            get(move || redirect("http://0.0.0.0:8000/")),
        )
        .route(
            &format!("/ssh/{ABC}"),
            get(move || redirect("http://127.0.0.1:22/")),
        )
        .route(
            "/page/index.mth",
            get(async || "<html>an internal page</html>"),
        )
        .route("/loop/index.mth", get(move || redirect("/loop/index.mth")))
        .route(
            &format!("/away/{ABC}"),
            get(move || redirect("/other/a9993e364706816aba3e25717850c26c9cd0d89d")),
        )
        .route(&format!("/other/{ABC}"), get(async || "abc"))
        .route("/list", get(async || r#"{"list":[]}"#));
    for dir in ["m", "moved", "inside", "ssh", "away"] {
        app = app.route(&format!("/{dir}/index.mth"), get(index));
    }
    let app = app.layer(axum::middleware::map_request(
        move |headers: HeaderMap, request: axum::extract::Request| {
            let referer = headers.get("referer").map_or("-", |r| r.to_str().unwrap());
            let line = format!("{} {referer}", request.uri().path());
            log.lock().unwrap().push(line);
            async move { request }
        },
    ));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, asked)
}

#[tokio::test]
async fn media_is_only_for_players_and_only_from_the_index() {
    let (media, asked) = media_server().await;
    let dirs = ["m", "moved", "inside", "ssh", "loop", "page", "away"];
    let play = Server {
        connect: Some(SocketAddr::from(([127, 0, 0, 1], echo().await))),
        media: dirs.map(|d| format!("http://{media}/{d}/")).into(),
        ..server("play", "game.example", 30000)
    };
    let bare = Server {
        connect: play.connect,
        ..server("bare", "game.example", 30000)
    };
    let gateway = start(Config {
        any_server: false,
        servers: vec![play, bare],
        ..local()
    })
    .await;
    let get = async |dir: &str, file: &str| {
        let path = format!("/ruanti/media?server=play&base=http://{media}/{dir}/&file={file}");
        gateway.get(&path, "Sec-Fetch-Site: same-origin\r\n").await
    };

    assert_eq!(get("m", ABC).await.0, 403);
    assert!(asked.lock().unwrap().is_empty());

    let mut ws = gateway.join("play").await;
    send(&mut ws, datagram(b"x")).await;
    next_datagram(&mut ws).await;

    let (status, head, body) = get("m", ABC).await;
    assert_eq!((status, &body[..]), (200, &b"abc"[..]));
    assert!(
        head.contains("immutable") && head.contains("nosniff"),
        "{head}"
    );
    let (status, _, body) = get("m", "index.mth").await;
    assert_eq!(
        (status, body.len(), &body[..6]),
        (200, 46, &b"MTHS\0\x01"[..])
    );
    assert_eq!(get("m", UNLISTED).await.0, 404);
    // The index is asked for once, and nothing that is not in it.
    let wanted = [
        "/m/index.mth minetest://game.example:30000".to_owned(),
        format!("/m/{ABC} -"),
    ];
    assert_eq!(*asked.lock().unwrap(), wanted);

    let (status, _, body) = get("m", WRONG).await;
    assert_eq!(status, 502);
    assert!(!String::from_utf8(body).unwrap().contains("internal"));
    assert_eq!(get("moved", ABC).await.2, b"abc");
    assert_eq!(get("inside", ABC).await.0, 403);
    assert_eq!(get("ssh", ABC).await.0, 403);
    assert_eq!(get("loop", ABC).await.0, 502);
    // To another folder of the same media server, which is not on the list.
    asked.lock().unwrap().clear();
    assert_eq!(get("away", ABC).await.0, 403);
    assert!(!asked.lock().unwrap().iter().any(|l| l.contains("other")));

    // Nothing else is ever asked for, and nobody runs into a limit by trying.
    asked.lock().unwrap().clear();
    let refused = [
        format!("server=play&base=http://{media}/other/"),
        format!("server=play&base=http://{media}/m"),
        format!("server=play&base=http://{media}/m/../other/"),
        format!("server=play&base=http://{media}/m/x/"),
        "server=play&base=http://third.example/".into(),
        format!("server=bare&base=http://{media}/m/"),
    ];
    for query in refused.iter().cycle().take(100) {
        for file in ["index.mth", ABC] {
            let path = format!("/ruanti/media?{query}&file={file}");
            assert_eq!(gateway.get(&path, "").await.0, 403, "{query}");
        }
    }
    assert!(asked.lock().unwrap().is_empty());

    asked.lock().unwrap().clear();
    for _ in 0..3 {
        assert_eq!(get("page", ABC).await.0, 502);
    }
    assert_eq!(asked.lock().unwrap().len(), 1);

    let path = format!("/ruanti/media?server=play&base=http://{media}/m/&file={ABC}");
    assert_eq!(
        gateway.get(&path, "Sec-Fetch-Site: cross-site\r\n").await.0,
        403
    );
    assert_eq!(gateway.get(&path.replace("play", "other"), "").await.0, 403);
    drop(ws);
}

#[tokio::test]
async fn media_addresses_are_checked() {
    let dns = Dns::new(|_| async { Ok(vec!["192.168.1.1".parse().unwrap()]) }.boxed());
    let port = echo().await;
    let bases = [
        "http://inside.example/",
        "http://127.0.0.1/",
        "http://169.254.169.254/x?",
    ];
    // Even if the owner has listed them.
    let play = Server {
        connect: Some(SocketAddr::from(([127, 0, 0, 1], port))),
        media: bases.map(String::from).into(),
        ..server("play", "game.example", 30000)
    };
    let config = Config {
        any_server: false,
        allow_private: false,
        servers: vec![play],
        dns,
        ..local()
    };
    let gateway = start(config).await;
    let mut ws = gateway.join("play").await;
    send(&mut ws, datagram(b"x")).await;
    next_datagram(&mut ws).await;
    for base in bases {
        let path = format!("/ruanti/media?server=play&base={base}&file=index.mth");
        assert_eq!(gateway.get(&path, "").await.0, 403, "{base}");
    }
}

/// Opens a request and does not read the answer.
async fn unread(gateway: &Running, visitor: &str, path: &str) -> TcpStream {
    let mut tcp = TcpStream::connect(gateway.addr).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: x\r\nX-Forwarded-For: {visitor}\r\n\
         Sec-Fetch-Site: same-origin\r\n\r\n"
    );
    tcp.write_all(request.as_bytes()).await.unwrap();
    tcp
}

/// The status of an answer that has been asked for with `unread`.
async fn status(tcp: &mut TcpStream, wait: Duration) -> Option<u16> {
    let mut head = [0; 12];
    let head_read = timeout(wait, tcp.read_exact(&mut head));
    head_read.await.ok()?.ok()?;
    std::str::from_utf8(&head[9..]).ok()?.parse().ok()
}

#[tokio::test]
async fn unread_downloads_do_not_lock_others_out() {
    let dir = std::env::temp_dir().join(format!("ruanti-unread-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<head><title>x</title></head>").unwrap();
    std::fs::write(dir.join("big.wasm"), vec![1; 8 << 20]).unwrap();
    std::fs::write(dir.join("small.js"), "1").unwrap();
    let config = Config {
        serve_dir: Some(dir.clone()),
        servers: vec![server("play", "a.example", 30000)],
        trusted_proxies: vec![[127, 0, 0, 1].into()],
        ..local()
    };
    let gateway = start_with(config, Duration::from_secs(2)).await;
    let wait = Duration::from_secs(1);
    let get = async |visitor: &str, path: &str| {
        status(&mut unread(&gateway, visitor, path).await, wait).await
    };
    let mut held = Vec::new();
    for i in 0..30 {
        let mut tcp = unread(&gateway, "8.8.8.8", "/ruanti/big.wasm").await;
        let expected = if i < 24 { 200 } else { 429 };
        assert_eq!(status(&mut tcp, wait).await, Some(expected), "{i}");
        held.push(tcp);
    }
    // Others notice nothing, and even this visitor still gets the page.
    assert_eq!(get("9.9.9.9", "/ruanti/small.js").await, Some(200));
    assert_eq!(get("8.8.8.8", "/play").await, Some(200));
    // Many visitors together, all of whose places are taken.
    for i in 0..104 {
        held.push(unread(&gateway, &format!("7.7.{i}.7"), "/ruanti/big.wasm").await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(get("9.9.9.9", "/ruanti/small.js").await, Some(503));
    assert_eq!(get("9.9.9.9", "/ruanti/healthz").await, Some(200));
    // They lose their places, though none of them has closed the connection.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(get("9.9.9.9", "/ruanti/small.js").await, Some(200));
    assert_eq!(get("8.8.8.8", "/ruanti/small.js").await, Some(200));
    drop(held);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Files that somebody does not read stay in memory, of which there is not much.
#[tokio::test]
async fn unread_media_files_do_not_lock_others_out() {
    let big: &'static [u8] = vec![7; 31 << 20].leak();
    let hex = |hash: [u8; 20]| hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let hash: [u8; 20] = Sha1::digest(big).into();
    let index = [&b"MTHS\0\x01"[..], &hash, &Sha1::digest(b"abc")].concat();
    let files = Router::new()
        .route("/index.mth", get(async move || index))
        .route(&format!("/{}", hex(hash)), get(async move || big))
        .route(&format!("/{ABC}"), get(async || "abc"));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, files).await.unwrap() });

    let gateway = start(Config {
        servers: vec![Server {
            connect: Some(SocketAddr::from(([127, 0, 0, 1], echo().await))),
            media: vec![base.clone()],
            ..server("play", "game.example", 30000)
        }],
        trusted_proxies: vec![[127, 0, 0, 1].into()],
        ..patient()
    })
    .await;
    let mut players = Vec::new();
    for visitor in ["8.8.8.8", "9.9.9.9"] {
        let ws = gateway.open("server=play", ORIGIN, Some(visitor)).await;
        let ws = ws.unwrap();
        players.push(ws);
    }
    let path = |file: &str| format!("/ruanti/media?server=play&base={base}&file={file}");
    let mut held = Vec::new();
    for _ in 0..7 {
        held.push(unread(&gateway, "8.8.8.8", &path(&hex(hash))).await);
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut other = unread(&gateway, "9.9.9.9", &path(ABC)).await;
    let wait = Duration::from_secs(1);
    assert_eq!(status(&mut other, wait).await, Some(200));
    // One has arrived, and the others have been told that they did not wait for nothing.
    let mut statuses = Vec::new();
    for tcp in &mut held {
        statuses.push(status(tcp, Duration::from_secs(12)).await.unwrap());
    }
    statuses.sort();
    assert_eq!(statuses, [200, 502, 502, 502, 502, 502, 502]);
}

#[tokio::test]
async fn serves_the_pages() {
    let dir = std::env::temp_dir().join(format!("ruanti-gateway-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("index.html"), "<head><title>x</title></head>").unwrap();
    std::fs::write(dir.join("assets/a.wasm"), "wasm").unwrap();
    std::fs::write(dir.join("assets/a.wasm.br"), "br").unwrap();
    let gateway = start(Config {
        serve_dir: Some(dir.clone()),
        server_list: format!("http://{}/list", media_server().await.0),
        servers: vec![
            server("play", "a.example", 30000),
            server("other", "b.example", 30000),
        ],
        ..local()
    })
    .await;

    let (status, head, body) = gateway.get("/other", "").await;
    assert_eq!(status, 200);
    assert_eq!(
        body,
        b"<head>\n<base href=\"/ruanti/\"><title>The &lt;other></title></head>"
    );
    assert!(
        head.contains("content-security-policy") && head.contains("no-cache"),
        "{head}"
    );
    assert_eq!(gateway.get("/nothing", "").await.0, 404);
    for (from, to) in [("/", "/play"), ("/other/", "/other")] {
        let (status, head, _) = gateway.get(from, "").await;
        assert_eq!(status, 303);
        assert!(head.contains(&format!("location: {to}\r\n")), "{head}");
    }
    assert!(
        gateway
            .get("/ruanti/", "")
            .await
            .2
            .ends_with(b"<title>ruanti</title></head>")
    );

    let (status, head, body) = gateway.get("/ruanti/list", "").await;
    assert_eq!((status, &body[..]), (200, &br#"{"list":[]}"#[..]));
    assert!(head.contains("application/json"));

    let wasm = "/ruanti/assets/a.wasm";
    let (_, head, body) = gateway.get(wasm, "Accept-Encoding: br\r\n").await;
    assert_eq!(body, b"br");
    assert!(
        head.contains("application/wasm") && head.contains("immutable"),
        "{head}"
    );
    let etag = head.lines().find_map(|l| l.strip_prefix("etag: ")).unwrap();
    let again = format!("Accept-Encoding: br\r\nIf-None-Match: {etag}\r\n");
    assert_eq!(gateway.get(wasm, &again).await.0, 304);
    let (status, head, _) = gateway.get("/ruanti/assets/none.wasm", "").await;
    assert_eq!(status, 404);
    assert!(!head.contains("immutable"));
    assert_eq!(gateway.get("/ruanti/../Cargo.toml", "").await.0, 404);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A game server on this machine tells web players apart, and knows them again after a restart.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_here_sees_an_address_for_each_visitor() {
    use std::net::IpAddr;

    // As the real one: it listens on all addresses and answers from whichever the system picks.
    let game = UdpSocket::bind("0.0.0.0:0").await.unwrap();
    let port = game.local_addr().unwrap().port();
    let (seen, mut sources) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut buf = [0; 2048];
        while let Ok((n, from)) = game.recv_from(&mut buf).await {
            seen.send(from.ip()).unwrap();
            game.send_to(&buf[..n], from).await.unwrap();
        }
    });
    let here = |connect: &str| Server {
        connect: Some(format!("{connect}:{port}").parse().unwrap()),
        ..server("play", "game.example", 30000)
    };
    let dir = state_dir();
    let config = |connect: &str, state_dir: &PathBuf, proxy: &str| Config {
        any_server: false,
        allow_private: false,
        servers: vec![here(connect)],
        state_dir: Some(state_dir.clone()),
        trusted_proxies: vec![proxy.parse().unwrap()],
        ..local()
    };
    let mut visit = async |gateway: &Running, ip: &str| -> IpAddr {
        let mut ws = gateway.open("server=play", ORIGIN, Some(ip)).await.unwrap();
        send(&mut ws, datagram(b"x")).await;
        assert_eq!(next_datagram(&mut ws).await, datagram(b"x"));
        sources.recv().await.unwrap()
    };

    let gateway = start(config("127.0.0.1", &dir, "127.0.0.1")).await;
    let first = visit(&gateway, "8.8.8.8").await;
    let IpAddr::V4(v4) = first else {
        panic!("{first}");
    };
    assert!(v4.is_loopback() && v4.octets()[1] != 0, "{first}");
    assert_eq!(visit(&gateway, "8.8.8.8").await, first);
    assert_eq!(visit(&gateway, "::ffff:8.8.8.8").await, first);
    let second = visit(&gateway, "9.9.9.9").await;
    assert_ne!(second, first);
    let v6 = visit(&gateway, "2a01:4f8:1:2::1").await;
    assert!(v6.is_ipv4() && v6 != first && v6 != second);
    assert_eq!(visit(&gateway, "2a01:4f8:1:2:a:b:c:d").await, v6);
    // The last address is the one that the proxy saw.
    assert_eq!(visit(&gateway, "8.8.8.8, 9.9.9.9").await, second);

    // The same after a restart, also if the config writes the address in another way.
    gateway.stop.send_replace(true);
    let gateway = start(config("[::ffff:127.0.0.1]", &dir, "127.0.0.1")).await;
    assert_eq!(visit(&gateway, "8.8.8.8").await, first);
    assert_eq!(visit(&gateway, "9.9.9.9").await, second);
    // Another gateway's addresses tell nothing about these.
    let gateway = start(config("127.0.0.1", &state_dir(), "127.0.0.1")).await;
    assert_ne!(visit(&gateway, "8.8.8.8").await, first);

    // Nobody chooses their own address if the header does not come from the proxy.
    let gateway = start(config("127.0.0.1", &dir, "10.0.0.1")).await;
    let honest = visit(&gateway, "8.8.8.8").await;
    assert_ne!(honest, first);
    assert_eq!(visit(&gateway, "9.9.9.9").await, honest);
}

/// Everybody as 127.0.0.1 would bring back the ban that hits all.
#[cfg(target_os = "linux")]
#[test]
fn does_not_start_without_its_secret() {
    let start = |state_dir: Option<PathBuf>| {
        let play = Server {
            connect: Some(SocketAddr::from(([127, 0, 0, 1], 30000))),
            ..server("play", "game.example", 30000)
        };
        let config = Config {
            servers: vec![play],
            state_dir,
            ..local()
        };
        Gateway::new(config, watch::channel(false).1).map(|_| ())
    };
    let dir = state_dir();
    assert!(start(None).is_err());
    assert!(start(Some(dir.join("nothing"))).is_err());
    assert!(start(Some(dir.clone())).is_ok());
    std::fs::write(dir.join("visitor-key"), "damaged").unwrap();
    assert!(start(Some(dir)).is_err());
}
