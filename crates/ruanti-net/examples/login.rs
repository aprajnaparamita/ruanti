//! Logs in to a real server over UDP and reports what arrives.
//!
//! ```text
//! login ADDRESS NAME PASSWORD [--seconds N] [--loss PERCENT] [--protocol MAXIMUM]
//!     [--new-password PASSWORD] [--media]
//! ```
//!
//! `--loss` drops that share of the datagrams in both directions, duplicates half as many and
//! delays half as many so that later ones overtake them.
//!
//! `--media` downloads all media files, to move a large amount of data. It needs `--protocol 47`
//! or less, because newer servers compress the list of files.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{ErrorKind, Read};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

use ruanti_net::command::{to_client, to_server};
use ruanti_net::{Session, SessionConfig, SessionEvent};

struct Options {
    address: String,
    name: String,
    password: String,
    seconds: u64,
    loss: u64,
    protocol: Option<u16>,
    new_password: Option<String>,
    media: bool,
}

fn parse_options() -> Result<Options, Box<dyn Error>> {
    let mut positional = Vec::new();
    let (mut seconds, mut loss, mut protocol, mut new_password) = (5, 0, None, None);
    let mut media = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match &*arg {
            "--seconds" => seconds = value()?.parse()?,
            "--loss" => loss = value()?.parse()?,
            "--protocol" => protocol = Some(value()?.parse()?),
            "--new-password" => new_password = Some(value()?),
            "--media" => media = true,
            _ => positional.push(arg),
        }
    }
    let [address, name, password] =
        <[String; 3]>::try_from(positional).map_err(|_| "usage: login ADDRESS NAME PASSWORD")?;
    Ok(Options {
        address,
        name,
        password,
        seconds,
        loss,
        protocol,
        new_password,
        media,
    })
}

/// Mistreats datagrams of one direction.
struct Trouble {
    percent: u64,
    state: u64,
    held: Option<Vec<u8>>,
}

impl Trouble {
    fn chance(&mut self, percent: u64) -> bool {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.state >> 33) % 100 < percent
    }

    fn pass(&mut self, datagram: Vec<u8>) -> Vec<Vec<u8>> {
        if self.chance(self.percent) {
            return Vec::new();
        }
        if self.held.is_none() && self.chance(self.percent / 2) {
            self.held = Some(datagram);
            return Vec::new();
        }
        let mut out = vec![datagram];
        if self.chance(self.percent / 2) {
            out.push(out[0].clone());
        }
        out.extend(self.held.take());
        out
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = parse_options()?;
    let mut seed = [0; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;

    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(&options.address)?;
    let start = Instant::now();
    let mut config = SessionConfig::new(&options.name, &options.password, seed);
    if let Some(maximum) = options.protocol {
        config.protocol_versions = *config.protocol_versions.start()..=maximum;
    }
    let mut session = Session::new(start.elapsed(), config);
    let mut up = Trouble {
        percent: options.loss,
        state: 1,
        held: None,
    };
    let mut down = Trouble {
        percent: options.loss,
        state: 2,
        held: None,
    };

    let mut packets: BTreeMap<u16, (usize, usize, usize)> = BTreeMap::new();
    let mut ready = false;
    let mut leave_at = None;
    let mut new_password = options.new_password;
    let mut buffer = [0; 1500];

    loop {
        let now = start.elapsed();
        if leave_at.is_some_and(|at| now >= at) {
            session.disconnect(now);
            leave_at = None;
        }
        // Once all definitions are there, claim to have loaded everything. That makes the
        // server spawn the player and send the map.
        let needed = [
            to_client::ITEMDEF,
            to_client::NODEDEF,
            to_client::ANNOUNCE_MEDIA,
        ];
        if !ready && needed.iter().all(|c| packets.contains_key(c)) {
            ready = true;
            let version = b"ruanti";
            let mut payload = vec![5, 17, 0, 0, 0, version.len() as u8];
            payload.extend(version);
            payload.extend(11u16.to_be_bytes()); // formspec version
            session.send(now, to_server::CLIENT_READY, &payload)?;
        }
        // The server refuses a password change until it regards the player as active.
        if packets.contains_key(&to_client::MOVE_PLAYER)
            && let Some(password) = new_password.take()
        {
            session.change_password(now, &options.password, &password)?;
        }

        let output = session.poll(now);
        for datagram in output.datagrams {
            for datagram in up.pass(datagram) {
                socket.send(&datagram)?;
            }
        }
        // Handling events may lead to sending, which needs another poll before waiting.
        let busy = !output.events.is_empty();
        for event in output.events {
            match event {
                SessionEvent::LoggedIn(info) => {
                    println!("{:.3}s {info:?}", now.as_secs_f32());
                    leave_at = Some(now + Duration::from_secs(options.seconds));
                }
                SessionEvent::Packet { command, payload } => {
                    let (count, bytes, largest) = packets.entry(command).or_default();
                    *count += 1;
                    *bytes += payload.len();
                    *largest = payload.len().max(*largest);
                    if command == to_client::ANNOUNCE_MEDIA && options.media {
                        let request = media_request(&payload).ok_or("bad media list")?;
                        session.send(now, to_server::REQUEST_MEDIA, &request)?;
                    }
                    if command == to_client::CHAT_MESSAGE {
                        println!("{:.3}s chat {:?}", now.as_secs_f32(), readable(&payload));
                    }
                }
                SessionEvent::Ended(end) => println!("{:.3}s {end:?}", now.as_secs_f32()),
                other => println!("{:.3}s {other:?}", now.as_secs_f32()),
            }
        }
        if session.is_finished() {
            break;
        }

        if busy {
            continue;
        }

        let deadline = output.next_deadline.into_iter().chain(leave_at).min();
        let wait = deadline.map_or(Duration::ZERO, |d| d.saturating_sub(start.elapsed()));
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        // Wait for the first datagram, then take what else is there.
        let mut result = socket.recv(&mut buffer);
        socket.set_nonblocking(true)?;
        while let Ok(len) = result {
            for datagram in down.pass(buffer[..len].to_vec()) {
                if let Err(error) = session.receive_datagram(start.elapsed(), &datagram) {
                    println!("ignored a datagram: {error}");
                }
            }
            result = socket.recv(&mut buffer);
        }
        socket.set_nonblocking(false)?;
        if let Err(error) = result
            && !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
        {
            println!("socket: {error}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    for (command, (count, bytes, largest)) in packets {
        let name = to_client::name(command).unwrap_or("?");
        println!("{name:30} {count:5} packets {bytes:9} bytes, largest {largest}");
    }
    println!("{:?}", session.stats());
    Ok(())
}

/// Turns the list of files (`u16` count, then name and hash of each) into a request for all.
fn media_request(mut list: &[u8]) -> Option<Vec<u8>> {
    let string = |list: &mut &[u8]| {
        let (len, _) = list.split_first_chunk()?;
        let (text, rest) = list.split_at_checked(2 + usize::from(u16::from_be_bytes(*len)))?;
        *list = rest;
        Some(text.to_vec())
    };
    let (count, rest) = list.split_first_chunk::<2>()?;
    list = rest;
    let mut request = count.to_vec();
    for _ in 0..u16::from_be_bytes(*count) {
        request.extend(string(&mut list)?);
        string(&mut list)?;
    }
    Some(request)
}

/// The printable part of a packet that contains UTF-16.
fn readable(payload: &[u8]) -> String {
    payload
        .iter()
        .filter(|b| (b' '..=b'~').contains(*b))
        .map(|&b| char::from(b))
        .collect()
}
