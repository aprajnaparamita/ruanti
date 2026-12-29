//! The connection and the game behind it: what has to go on while the tab is hidden and the
//! browser asks for no frames.
//!
//! This is reached from two places: the frame, and the network worker's messages, which
//! arrive in hidden tabs too. See [`Core::background`].
use super::downloads::Downloads;
use super::sound::Sound;
use crate::web::media_store::MediaStore;
use crate::web::net_link::{Ended, LoginInfo, NetEvent, NetLink, Target};
use ruanti_game::{Display, Game, GameEvent, HttpRequest, Input, Login, Settings};
use std::collections::{HashSet, VecDeque};
use std::time::Duration;

/// Command number of the packet with the node definitions, which the meshing workers need as
/// it came.
const NODE_DEFS: u16 = 0x3A;
/// Milliseconds that taking in packets may take in one go. What is left waits for the next
/// frame, so that the page stays alive when a lot arrives at once.
const PACKET_TIME: f64 = 12.0;
/// The same in a hidden tab, where there is nothing to keep smooth.
const HIDDEN_PACKET_TIME: f64 = 200.0;
/// Milliseconds between steps in a hidden tab, at least.
const HIDDEN_STEP: f64 = 50.0;
/// Seconds without anything from the server after which the player is told. Servers that have
/// nothing to say send a sign of life every five seconds.
const SILENCE: f64 = 8.0;
/// Events that may pile up in a hidden tab before those that say the same twice are left out.
const TIDY_EVENTS: usize = 2000;

/// Milliseconds on the browser's steady clock.
pub fn clock() -> f64 {
    web_sys::window().and_then(|w| w.performance()).map_or(0.0, |p| p.now())
}

pub struct Core {
    pub link: Option<NetLink>,
    /// `None` until the login has succeeded.
    pub game: Option<Game>,
    /// What the frame has to act on, in order.
    pub events: Vec<GameEvent>,
    pub login: Option<LoginInfo>,
    pub ended: Option<Ended>,
    /// The answer to a change of the password: whether the new one was sent.
    pub password_change: Option<bool>,
    pub node_defs_packet: Vec<u8>,
    pub media: MediaStore,
    pub sound: Sound,
    /// The player is looking at the game, and not at another window.
    pub is_active: bool,
    /// When something came from the server last, by [`clock`].
    heard_at: f64,
    pub packets: u64,
    pub blocks: u64,
    name: String,
    settings: Settings,
    display: Display,
    target: Target,
    /// The page's own address without a path.
    origin: String,
    arrived: Vec<NetEvent>,
    waiting: VecDeque<NetEvent>,
    downloads: Downloads,
    /// When the last step was, by [`clock`].
    last: f64,
}

/// Whether an event is worth nothing once its moment has passed.
fn is_fleeting(event: &GameEvent) -> bool {
    use GameEvent as E;
    // One that never ends must be there when the player looks again. The others would all start at
    // once then.
    if let E::AddParticleSpawner(spawner) = event {
        return spawner.time > 0.0;
    }
    matches!(
        event,
        E::Smoke(_)
            | E::SpawnParticle(_)
            | E::NodeCrumb(..)
            | E::NodeDug(..)
            | E::Damaged(_)
            | E::Status(_)
    )
}

/// What an event is about, if only the last one about it counts.
fn subject(event: &GameEvent) -> Option<String> {
    use GameEvent as E;
    match event {
        E::InventoryChanged(_)
        | E::HudChanged(_)
        | E::HudSettingsChanged
        | E::SkyChanged
        | E::SunChanged
        | E::MoonChanged
        | E::StarsChanged
        | E::CloudsChanged
        | E::LightingChanged
        | E::MinimapChanged
        | E::WieldChanged
        | E::PlayerListChanged
        | E::PrivilegesChanged
        | E::Teleported
        | E::BlocksChanged(_) => Some(format!("{event:?}")),
        _ => None,
    }
}

/// Leaves out events that a later one makes pointless.
fn tidy(events: &mut Vec<GameEvent>) {
    let mut seen = HashSet::new();
    events.reverse();
    events.retain(|e| subject(e).is_none_or(|s| seen.insert(s)));
    events.reverse();
}

impl Core {
    pub fn new(target: Target, name: String, settings: Settings, display: Display) -> Self {
        let origin = web_sys::window().and_then(|w| w.location().origin().ok());
        Core {
            link: None,
            game: None,
            events: Vec::new(),
            login: None,
            ended: None,
            password_change: None,
            node_defs_packet: Vec::new(),
            media: MediaStore::default(),
            sound: Sound::default(),
            is_active: true,
            heard_at: clock(),
            packets: 0,
            blocks: 0,
            name,
            settings,
            display,
            target,
            origin: origin.unwrap_or_default(),
            arrived: Vec::new(),
            waiting: VecDeque::new(),
            downloads: Downloads::default(),
            last: clock(),
        }
    }

    /// A note for the player if nothing has come from the server for unusually long.
    pub fn silence(&self) -> Option<String> {
        let seconds = (clock() - self.heard_at) / 1000.0;
        let is_long = self.link.is_some() && seconds >= SILENCE;
        is_long.then(|| format!("The server is not answering. Its last sign of life was {seconds:.0} seconds ago."))
    }

    /// Takes in what the server sent and advances the game to now. Returns the seconds since the
    /// last step.
    pub fn step(&mut self, input: &Input, display: Display) -> f32 {
        self.display = display;
        self.advance(input, PACKET_TIME)
    }

    /// Leaves the server. The end arrives as an event.
    pub fn leave(&mut self) {
        self.sound.end();
        if let Some(link) = &self.link {
            link.disconnect();
        }
    }

    /// The same without a frame, for a hidden tab: nobody touches the keys then.
    pub fn background(&mut self) {
        if clock() - self.last < HIDDEN_STEP {
            return;
        }
        self.is_active = false;
        let kept = self.events.len();
        self.advance(&Input::default(), HIDDEN_PACKET_TIME);
        let new = self.events.split_off(kept);
        self.events.extend(new.into_iter().filter(|e| !is_fleeting(e)));
        if self.events.len() > TIDY_EVENTS {
            tidy(&mut self.events);
        }
    }

    fn advance(&mut self, input: &Input, packet_time: f64) -> f32 {
        let now = clock();
        let dtime = ((now - self.last) / 1000.0).max(0.0) as f32;
        self.last = now;
        self.media.step(now);
        if self.ended.is_some() {
            return dtime;
        }
        if let Some(link) = &mut self.link {
            link.drain(&mut self.arrived);
            if !link.is_running() {
                // It is the page itself that is still loading.
                self.heard_at = now;
            }
        }
        self.waiting.extend(self.arrived.drain(..));
        while clock() - now < packet_time {
            let Some(event) = self.waiting.pop_front() else { break };
            self.take(event);
        }
        for (id, data) in self.downloads.take() {
            if let Some(game) = &mut self.game {
                game.http_response(id, data);
            }
        }
        let Some(game) = &mut self.game else { return dtime };
        game.display = self.display;
        let out = game.frame(Duration::from_secs_f64(now / 1000.0), dtime, input);
        let first = self.events.len();
        self.events.extend(out.events);
        self.sound.step(dtime, self.is_active, &mut self.events, first, game);
        if let Some(link) = &self.link {
            for (command, payload) in &out.packets {
                link.send(*command, payload);
            }
        }
        for request in out.http {
            self.fetch(request);
        }
        dtime
    }

    fn take(&mut self, event: NetEvent) {
        match event {
            NetEvent::LoggedIn(info) => {
                let login = Login {
                    protocol_version: info.protocol_version,
                    serialization_version: info.serialization_version,
                    send_interval: info.recommended_send_interval,
                };
                let mut game = Game::new(&self.name, login, self.settings.clone(), self.display);
                game.set_media_cache(Box::new(self.media.cache()));
                self.game = Some(game);
                self.login = Some(info);
            }
            NetEvent::Packet { command, payload } => {
                self.packets += 1;
                if command == NODE_DEFS {
                    self.node_defs_packet = payload.to_vec();
                }
                if let Some(game) = &mut self.game {
                    game.packet(command, &payload);
                }
            }
            NetEvent::Block(block) => {
                self.blocks += 1;
                let Some(game) = &mut self.game else { return };
                match block.unpack() {
                    Ok(data) => game.decoded_block(block.position, data),
                    Err(e) => log::warn!("the block at {} is damaged: {e}", block.position),
                }
            }
            NetEvent::Ended(ended) => {
                self.sound.end();
                self.ended = Some(ended);
            }
            NetEvent::PasswordChange { sent } => self.password_change = Some(sent),
            NetEvent::Alive => self.heard_at = clock(),
            NetEvent::Stats(_) => {}
        }
    }

    /// Loads a file of a media server through the gateway, because those servers do not let
    /// pages of others read from them.
    fn fetch(&mut self, request: HttpRequest) {
        let url = self.target.media_url(&self.origin, &request.base, &request.file);
        self.downloads.start(request.id, &request.base, url);
    }
}
