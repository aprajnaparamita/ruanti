//! Logs in to a server, sends one of every client packet and records everything received.
//!
//!     capture <address> <output file> [max protocol] [max serialization version] [seconds]
//!
//! The recordings in `tests/data` come from the game in `tests/game`: see `tests/captured.rs`.
//! File format: protocol `u16`, serialization version `u8`, then per packet command `u16`,
//! length `u32` and payload. Big endian.
use glam::{I16Vec3, UVec2, Vec2, Vec3};
use ruanti_net::{Session, SessionConfig, SessionEvent};
use ruanti_proto::*;
use ruanti_types::{Hit, InventoryLocation, PointabilityType, PointedThing};
use std::error::Error;
use std::io::Read;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// Lowers the versions offered in the init packet, which the session does not let us choose.
fn limit_versions(datagram: &mut [u8], protocol: u16, ser_version: u8) {
    // 7 bytes of header, packet type 1 ("original"), command 2.
    if datagram.len() > 17 && datagram[7..10] == [1, 0, 2] {
        datagram[10] = ser_version;
        datagram[15..17].copy_from_slice(&protocol.to_be_bytes());
    }
}

/// Everything a client can send after login, with values the test game reports back.
fn script(pos: PlayerPos, node: I16Vec3) -> Vec<ToServer> {
    let hit = Hit {
        point: Vec3::ZERO,
        normal: Vec3::Y,
        distance_sq: 0.0,
        pointability: PointabilityType::Pointable,
    };
    let pointed = PointedThing::Node {
        under: node,
        above: node + I16Vec3::Y,
        real_under: node,
        box_id: 0,
        hit,
    };
    let interact = |action, wield_index, pointed: &PointedThing| ToServer::Interact {
        action,
        wield_index,
        pointed: pointed.clone(),
        pos,
    };
    let me = InventoryLocation::CurrentPlayer;
    let fields = vec![("a".into(), b"1".to_vec()), ("b".into(), "ü\0".as_bytes().to_vec())];
    vec![
        ToServer::UpdateClientInfo {
            render_size: UVec2::new(1280, 720),
            gui_scaling: 1.5,
            hud_scaling: 1.25,
            max_formspec_size: Vec2::new(20.0, 11.25),
            touch_controls: true,
        },
        ToServer::WieldIndex(8),
        ToServer::PlayerPos(pos),
        ToServer::Damage { hp: 3 },
        ToServer::Chat { message: "state".into() },
        ToServer::Chat { message: "zażółć 🦀".into() },
        ToServer::InventoryAction(InventoryAction::Move {
            count: 2,
            from: me.clone(),
            from_list: "main".into(),
            from_index: 0,
            to: me.clone(),
            to_list: "main".into(),
            to_index: Some(3),
        }),
        ToServer::InventoryAction(InventoryAction::Drop {
            count: 1,
            from: me.clone(),
            from_list: "main".into(),
            from_index: 3,
        }),
        ToServer::InventoryAction(InventoryAction::Move {
            count: 1,
            from: me.clone(),
            from_list: "main".into(),
            from_index: 0,
            to: InventoryLocation::Detached("proto_det".into()),
            to_list: "d".into(),
            to_index: None,
        }),
        ToServer::InventoryAction(InventoryAction::Craft { count: 1, inventory: me }),
        ToServer::InventoryFields { form_name: "proto:form".into(), fields: fields.clone() },
        ToServer::NodeMetaFields { pos: node, form_name: String::new(), fields },
        interact(InteractAction::StartDigging, 0, &pointed),
        interact(InteractAction::StopDigging, 0, &pointed),
        interact(InteractAction::DiggingCompleted, 0, &pointed),
        interact(InteractAction::Place, 0, &pointed),
        interact(InteractAction::Use, 8, &PointedThing::Nothing),
        interact(InteractAction::Activate, 8, &PointedThing::Nothing),
        ToServer::RemovedSounds(vec![1, -1]),
        ToServer::DeletedBlocks(vec![I16Vec3::new(0, 0, 0)]),
        ToServer::ModChannelJoin { channel: "proto".into() },
        ToServer::ModChannelMessage { channel: "proto".into(), message: b"hi".to_vec() },
        ToServer::ModChannelLeave { channel: "proto".into() },
        ToServer::RespawnLegacy,
    ]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [address, output, rest @ ..] = &args[..] else {
        return Err("usage: capture <address> <output> [protocol] [ser. version] [seconds]".into());
    };
    let number = |i: usize, default: u16| rest.get(i).map_or(Ok(default), |s| s.parse());
    let max_protocol = number(0, PROTOCOL_VERSION_MAX)?;
    let max_ser_version = number(1, SER_VERSION_MAX.into())? as u8;
    let duration = Duration::from_secs(number(2, 4)?.into());

    let mut seed = [0; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
    let mut config = SessionConfig::new(&format!("cap{}", std::process::id()), "secret", seed);
    config.language = "de".into();

    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(address)?;
    socket.set_read_timeout(Some(Duration::from_millis(10)))?;
    let start = Instant::now();
    let mut session = Session::new(Duration::ZERO, config);

    let mut protocol = 0;
    let mut record = Vec::new();
    let mut position = Vec3::ZERO;
    let mut ready_at = None;
    let mut last_pos = Duration::ZERO;
    let mut script_sent = false;
    let mut bye_sent = false;
    let mut buffer = [0; 2048];
    let mut outbox: Vec<ToServer> = Vec::new();
    'main: loop {
        while let Ok(n) = socket.recv(&mut buffer) {
            let _ = session.receive_datagram(start.elapsed(), &buffer[..n]);
        }
        let now = start.elapsed();
        let out = session.poll(now);
        for mut datagram in out.datagrams {
            limit_versions(&mut datagram, max_protocol, max_ser_version);
            socket.send(&datagram)?;
        }
        for event in out.events {
            let (command, payload) = match event {
                SessionEvent::LoggedIn(info) => {
                    println!("logged in: {info:?}");
                    protocol = info.protocol_version;
                    record.extend(protocol.to_be_bytes());
                    record.push(info.serialization_version);
                    continue;
                }
                SessionEvent::Packet { command, payload } => (command, payload),
                SessionEvent::Ended(end) => {
                    println!("ended: {end:?}");
                    break 'main;
                }
                other => {
                    println!("{other:?}");
                    continue;
                }
            };
            record.extend(command.to_be_bytes());
            record.extend((payload.len() as u32).to_be_bytes());
            record.extend(&payload);
            match ToClient::parse(command, &payload, protocol) {
                Ok(ToClient::AnnounceMedia { files, .. }) => {
                    let names = files.into_iter().map(|f| f.name).take(20).collect();
                    outbox.push(ToServer::RequestMedia(names));
                    outbox.push(ToServer::ClientReady {
                        version: [5, 17, 0],
                        version_string: "capture".into(),
                    });
                    ready_at = Some(now);
                }
                Ok(ToClient::MovePlayer { position: p, .. }) => position = p,
                Ok(ToClient::BlockData { pos, .. }) => outbox.push(ToServer::GotBlocks(vec![pos])),
                Ok(ToClient::MediaPush(MediaPush {
                    source: MediaPushSource::Token(t), ..
                })) => {
                    outbox.push(ToServer::HaveMedia(vec![t]));
                }
                Ok(_) => {}
                Err(e) => println!("command {command:#04x}, {} bytes: {e}", payload.len()),
            }
        }
        if let Some(ready_at) = ready_at {
            let pos = PlayerPos {
                position,
                speed: Vec3::new(1.0, -2.5, 0.0),
                pitch: -30.0,
                yaw: 90.0,
                keys: keys::UP | keys::JUMP | keys::ZOOM,
                fov: 1.25,
                wanted_range: 100.0,
                camera_inverted: false,
                movement_speed: 0.5,
                movement_direction: 0.25,
            };
            if now - last_pos > Duration::from_millis(100) {
                last_pos = now;
                outbox.push(ToServer::PlayerPos(pos));
            }
            if !script_sent && now - ready_at > Duration::from_millis(2500) {
                script_sent = true;
                outbox.extend(script(pos, I16Vec3::new(3, 5, -2)));
            }
            if !bye_sent && now - ready_at > duration {
                bye_sent = true;
                outbox.push(ToServer::Chat { message: "bye".into() });
            }
            if now - ready_at > duration + Duration::from_secs(1) {
                session.disconnect(now);
                outbox.clear();
            }
        }
        for packet in outbox.drain(..) {
            let (command, payload) = packet.build(protocol);
            session.send(now, command, &payload)?;
        }
    }
    std::fs::write(output, &record)?;
    println!("{} bytes", record.len());
    Ok(())
}
