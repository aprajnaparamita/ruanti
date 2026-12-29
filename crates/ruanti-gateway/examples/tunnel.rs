//! Lets a native Luanti client or a test program play through a gateway, as the page would.
//!
//! ```text
//! tunnel LISTEN SITE SERVER
//! tunnel 127.0.0.1:30500 https://example.org play
//! tunnel 127.0.0.1:30500 http://localhost:8080 127.0.0.1:30101
//! ```
//!
//! SERVER is the name of a page, or an address if the gateway allows every server.
//! Then join 127.0.0.1:30500. Serves one client, and ends when the gateway closes the connection.

use futures_util::{SinkExt, StreamExt};
use std::error::Error;
use tokio::net::UdpSocket;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [listen, site, server] = args.as_slice() else {
        return Err("usage: tunnel LISTEN SITE SERVER".into());
    };
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    provider
        .install_default()
        .map_err(|_| "TLS is already set up")?;

    let origin = url::Url::parse(site)?.origin().ascii_serialization();
    let socket_origin = origin.replacen("http", "ws", 1);
    let query = match server.rsplit_once(':') {
        Some((host, port)) => format!("host={host}&port={port}"),
        None => format!("server={server}"),
    };
    let url = format!("{socket_origin}/ruanti/connect?{query}");
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("origin", origin.parse()?);

    let udp = UdpSocket::bind(listen).await?;
    let mut buf = [0; 2048];
    // Connect only when somebody wants to play, or the gateway would give up waiting.
    udp.peek_from(&mut buf).await?;
    let (ws, _) = tokio_tungstenite::connect_async_with_config(request, None, true).await?;
    let (mut tx, mut rx) = ws.split();
    let mut client = None;
    loop {
        tokio::select! {
            received = udp.recv_from(&mut buf) => {
                let (len, from) = received?;
                client = Some(from);
                tx.send(Message::Binary(buf[..len].to_vec().into())).await?;
            }
            message = rx.next() => match message.transpose()? {
                Some(Message::Binary(data)) => {
                    if let Some(client) = client {
                        udp.send_to(&data, client).await?;
                    }
                }
                Some(Message::Close(frame)) => {
                    println!("{frame:?}");
                    return Ok(());
                }
                Some(_) => {}
                None => return Ok(()),
            },
        }
    }
}
