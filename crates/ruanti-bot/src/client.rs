//! A player at the other end of a UDP socket: the session, the game and a clock.
use crate::http;
use log::{Level, LevelFilter, Log, Metadata, Record};
use ruanti_game::{
    Display, FrameOutput, Game, GameEvent, Input, Login, MediaCache, Phase, Settings, Sha1,
};
use ruanti_net::session::End;
use ruanti_net::{Session, SessionConfig, SessionEvent};
use ruanti_proto::ToServer;
use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read};
use std::net::UdpSocket;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Warnings that were logged, by text.
pub static WARNINGS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

struct Logger {
    verbose: bool,
}

impl Log for Logger {
    fn enabled(&self, m: &Metadata) -> bool {
        m.level() <= Level::Info
    }
    fn log(&self, r: &Record) {
        if r.level() <= Level::Warn {
            let text = format!("{}: {}", r.target(), r.args());
            if let Ok(mut warnings) = WARNINGS.lock() {
                *warnings.entry(text).or_default() += 1;
            }
        }
        if self.verbose && self.enabled(r.metadata()) {
            eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

pub fn start_logging(verbose: bool) {
    let logger = Box::leak(Box::new(Logger { verbose }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

/// Mistreats datagrams of one direction: loses some, sends some twice, delays some.
struct Trouble {
    percent: u64,
    state: u64,
    held: Option<Vec<u8>>,
}

impl Trouble {
    fn new(percent: u64, seed: u64) -> Self {
        Trouble { percent, state: seed, held: None }
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.state = self.state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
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

/// Media kept in memory, so that joining again can be tested.
#[derive(Clone, Default)]
pub struct MemoryCache {
    files: Arc<Mutex<HashMap<Sha1, Vec<u8>>>>,
    asked: Vec<Sha1>,
}

impl MemoryCache {
    /// Write everything as a web server needs it: files named by checksum, and their list.
    pub fn save(&self, folder: &std::path::Path) -> Res<()> {
        let files = self.files.lock().map_err(|_| "the cache is broken")?;
        std::fs::create_dir_all(folder)?;
        let mut index = b"MTHS\0\x01".to_vec();
        for (sha1, data) in files.iter() {
            let name: String = sha1.iter().map(|b| format!("{b:02x}")).collect();
            std::fs::write(folder.join(name), data)?;
            index.extend(sha1);
        }
        std::fs::write(folder.join("index.mth"), index)?;
        Ok(())
    }
}

impl MediaCache for MemoryCache {
    fn lookup(&mut self, files: &[Sha1]) {
        self.asked.extend(files);
    }
    fn poll(&mut self) -> Option<(Sha1, Option<Vec<u8>>)> {
        let sha1 = self.asked.pop()?;
        Some((sha1, self.files.lock().ok().and_then(|f| f.get(&sha1).cloned())))
    }
    fn store(&mut self, sha1: &Sha1, data: &[u8]) {
        if let Ok(mut files) = self.files.lock() {
            files.insert(*sha1, data.to_vec());
        }
    }
}

#[derive(Clone)]
pub struct Options {
    pub address: String,
    pub name: String,
    pub password: String,
    /// Percent.
    pub loss: u64,
    pub settings: Settings,
    pub cache: MemoryCache,
    /// Decode blocks late and out of order, and pretend to build meshes.
    pub workers: bool,
    /// Seconds between leaving and joining again.
    pub pause: f32,
}

/// A block that a worker in the browser would be busy with.
struct Encoded {
    due: Duration,
    position: ruanti_types::I16Vec3,
    ticket: u64,
    data: Vec<u8>,
}

type HttpAnswer = (u64, Option<Vec<u8>>);

pub struct Client {
    pub game: Option<Game>,
    pub input: Input,
    /// Events that nobody has looked at yet.
    pub events: Vec<GameEvent>,
    /// Answers of the test mod: topic and values.
    pub answers: Vec<(String, BTreeMap<String, String>)>,
    /// Packets sent, by command, or by action for interactions.
    pub sent: BTreeMap<String, u64>,
    pub received: BTreeMap<u16, u64>,
    pub downloads: usize,
    pub ended: Option<End>,
    pub login_time: Option<Duration>,
    session: Session,
    options: Options,
    socket: UdpSocket,
    start: Instant,
    last_frame: Duration,
    up: Trouble,
    down: Trouble,
    chat_seen: usize,
    http: (Sender<HttpAnswer>, Receiver<HttpAnswer>),
    encoded: Vec<Encoded>,
    serialization: u8,
}

const FRAME: Duration = Duration::from_micros(16_667);

impl Client {
    pub fn connect(options: &Options) -> Res<Self> {
        let mut seed = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.connect(&options.address)?;
        let config = SessionConfig::new(&options.name, &options.password, seed);
        Ok(Client {
            game: None,
            input: Input::default(),
            events: Vec::new(),
            answers: Vec::new(),
            sent: BTreeMap::new(),
            received: BTreeMap::new(),
            downloads: 0,
            ended: None,
            login_time: None,
            session: Session::new(Duration::ZERO, config),
            options: options.clone(),
            socket,
            start: Instant::now(),
            last_frame: Duration::ZERO,
            up: Trouble::new(options.loss, 1),
            down: Trouble::new(options.loss, 2),
            chat_seen: 0,
            http: channel(),
            encoded: Vec::new(),
            serialization: 0,
        })
    }

    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// The game; only call it after joining.
    pub fn game(&mut self) -> &mut Game {
        self.game.as_mut().expect("the game has started")
    }

    fn network(&mut self, wait: Duration) -> Res<()> {
        let output = self.session.poll(self.start.elapsed());
        for datagram in output.datagrams {
            for datagram in self.up.pass(datagram) {
                self.socket.send(&datagram)?;
            }
        }
        for event in output.events {
            match event {
                SessionEvent::LoggedIn(info) => {
                    self.login_time = Some(self.start.elapsed());
                    let login = Login {
                        protocol_version: info.protocol_version,
                        serialization_version: info.serialization_version,
                        send_interval: info.recommended_send_interval,
                    };
                    self.serialization = info.serialization_version;
                    let mut settings = self.options.settings.clone();
                    settings.decode_blocks_elsewhere = self.options.workers;
                    settings.build_meshes = self.options.workers;
                    let mut game =
                        Game::new(&self.options.name, login, settings, Display::default());
                    game.set_media_cache(Box::new(self.options.cache.clone()));
                    self.game = Some(game);
                }
                SessionEvent::Packet { command, payload } => {
                    *self.received.entry(command).or_default() += 1;
                    if let Some(game) = &mut self.game {
                        game.packet(command, &payload);
                    }
                }
                SessionEvent::Ended(end) => self.ended = Some(end),
                _ => {}
            }
        }

        let mut buffer = [0; 2048];
        let wait = wait.max(Duration::from_millis(1));
        self.socket.set_read_timeout(Some(wait))?;
        let mut result = self.socket.recv(&mut buffer);
        self.socket.set_nonblocking(true)?;
        while let Ok(len) = result {
            for datagram in self.down.pass(buffer[..len].to_vec()) {
                // Duplicates and stray datagrams are nobody's fault here.
                let _ = self.session.receive_datagram(self.start.elapsed(), &datagram);
            }
            result = self.socket.recv(&mut buffer);
        }
        self.socket.set_nonblocking(false)?;
        match result {
            Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                std::thread::sleep(Duration::from_millis(20));
                Err(e.into())
            }
            _ => Ok(()),
        }
    }

    /// Run until the next frame is due, then do that frame.
    pub fn step(&mut self) -> Res<()> {
        let due = self.last_frame + FRAME;
        loop {
            self.network(due.saturating_sub(self.start.elapsed()))?;
            if self.start.elapsed() >= due {
                break;
            }
        }
        let now = self.start.elapsed();
        let dtime = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        if self.game.is_some() {
            while let Ok((id, data)) = self.http.1.try_recv() {
                self.game().http_response(id, data);
            }
            self.work(now);
            let input = self.input;
            let output = self.game().frame(now, dtime, &input);
            // Presses last for one frame.
            for button in [&mut self.input.dig, &mut self.input.place] {
                button.pressed = false;
                button.released = false;
            }
            self.input.hotbar_step = 0;
            self.input.hotbar_slot = None;
            self.input.drop = None;
            self.input.turn = Default::default();
            self.handle(output)?;
        }
        Ok(())
    }

    /// What workers would do.
    fn work(&mut self, now: Duration) {
        let serialization = self.serialization;
        let encoded = std::mem::take(&mut self.encoded);
        let (due, rest): (Vec<_>, Vec<_>) = encoded.into_iter().partition(|e| e.due <= now);
        self.encoded = rest;
        for e in due {
            let block = ruanti_proto::parse_block(&e.data, serialization);
            self.game().block_decoded(e.position, e.ticket, block);
        }
        for _ in 0..50 {
            let Some(job) = self.game().mesh_queue.pop() else { break };
            self.game().mesh_built(&job);
        }
    }

    fn handle(&mut self, output: FrameOutput) -> Res<()> {
        for (command, payload) in output.packets {
            self.send_raw(command, &payload)?;
        }
        for request in output.http {
            self.downloads += 1;
            let sender = self.http.0.clone();
            std::thread::spawn(move || {
                let _ = sender.send((request.id, http::get(&request.url())));
            });
        }
        for event in output.events {
            match event {
                GameEvent::EncodedBlock { position, ticket, data } => {
                    let delay = Duration::from_millis(ticket * 37 % 200);
                    let due = self.start.elapsed() + delay;
                    self.encoded.push(Encoded { due, position, ticket, data });
                    continue;
                }
                GameEvent::Chat => self.read_chat(),
                _ => {}
            }
            self.events.push(event);
        }
        // Tests only look at recent events.
        if self.events.len() > 100_000 {
            self.events.drain(..50_000);
        }
        Ok(())
    }

    fn read_chat(&mut self) {
        let lines = &self.game().chat.lines;
        let new: Vec<String> = match lines.back() {
            Some(line) => vec![line.text.clone()],
            None => return,
        };
        // Several lines may have come within a frame.
        let count = self.received.get(&0x2F).copied().unwrap_or(0) as usize;
        let missed = count - self.chat_seen;
        self.chat_seen = count;
        let lines = &self.game().chat.lines;
        let new = if missed > 1 {
            lines.iter().rev().take(missed).rev().map(|l| l.text.clone()).collect()
        } else {
            new
        };
        if missed == 0 {
            return;
        }
        for text in new {
            let Some(rest) = text.strip_prefix("RB ") else { continue };
            let mut words = rest.split(' ');
            let topic = words.next().unwrap_or_default().to_owned();
            let values = words
                .filter_map(|w| w.split_once('='))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            self.answers.push((topic, values));
        }
    }

    fn send_raw(&mut self, command: u16, payload: &[u8]) -> Res<()> {
        let mut name =
            ruanti_net::command::to_server::name(command).unwrap_or("unknown").to_owned();
        if command == ruanti_net::command::to_server::INTERACT {
            let actions = ["start digging", "stop digging", "dug", "place", "use", "activate"];
            let action = payload.first().and_then(|&a| actions.get(usize::from(a)));
            name = format!("{name} ({})", action.unwrap_or(&"?"));
        } else if command == ruanti_net::command::to_server::INVENTORY_ACTION {
            let text = String::from_utf8_lossy(payload);
            name = format!("{name} ({})", text.split(' ').next().unwrap_or("?"));
        }
        *self.sent.entry(name).or_default() += 1;
        self.session.send(self.start.elapsed(), command, payload)?;
        Ok(())
    }

    pub fn send(&mut self, packet: &ToServer) -> Res<()> {
        let (command, payload) = packet.build(50);
        self.send_raw(command, &payload)
    }

    /// Give the test mod an order.
    pub fn order(&mut self, order: &str) -> Res<()> {
        let fields = vec![("ruanti_test".to_owned(), order.as_bytes().to_vec())];
        self.send(&ToServer::InventoryFields { form_name: String::new(), fields })
    }

    pub fn run(&mut self, seconds: f32) -> Res<()> {
        let end = self.now() + Duration::from_secs_f32(seconds);
        while self.now() < end {
            self.alive()?;
            self.step()?;
        }
        Ok(())
    }

    fn alive(&self) -> Res<()> {
        match &self.ended {
            Some(end) => Err(format!("the session ended: {end:?}").into()),
            None => Ok(()),
        }
    }

    /// Run until something is true.
    pub fn until(
        &mut self,
        what: &str,
        seconds: f32,
        mut test: impl FnMut(&mut Client) -> bool,
    ) -> Res<()> {
        let end = self.now() + Duration::from_secs_f32(seconds);
        while !test(self) {
            self.alive()?;
            if self.now() > end {
                return Err(format!("waited {seconds} s for {what}").into());
            }
            self.step()?;
        }
        Ok(())
    }

    /// Wait for the test mod to say something about a topic, and take it.
    pub fn answer(&mut self, topic: &str) -> Res<BTreeMap<String, String>> {
        self.answer_where(topic, |_| true)
    }

    pub fn answer_where(
        &mut self,
        topic: &str,
        test: impl Fn(&BTreeMap<String, String>) -> bool,
    ) -> Res<BTreeMap<String, String>> {
        let mut found = None;
        self.until(&format!("an answer about {topic}"), 20.0, |c| {
            found = c.answers.iter().position(|(t, v)| t == topic && test(v));
            found.is_some()
        })?;
        let index = found.ok_or("no answer")?;
        Ok(self.answers.remove(index).1)
    }

    pub fn ask(&mut self, order: &str) -> Res<BTreeMap<String, String>> {
        let topic = order.split(' ').next().unwrap_or_default().to_owned();
        self.answers.retain(|(t, _)| *t != topic);
        self.order(order)?;
        self.answer(&topic)
    }

    /// Connect and wait until the player stands in a loaded world.
    pub fn join(options: &Options) -> Res<Self> {
        let mut client = Client::connect(options)?;
        client.until("the content", 180.0, |c| {
            c.game.as_ref().is_some_and(|g| g.phase == Phase::Playing)
        })?;
        client.until("the world", 60.0, |c| c.game().is_in_world())?;
        Ok(client)
    }

    pub fn leave(&mut self) -> Res<()> {
        self.session.disconnect(self.start.elapsed());
        let end = self.now() + Duration::from_secs(3);
        while !self.session.is_finished() && self.now() < end {
            self.network(Duration::from_millis(5))?;
        }
        Ok(())
    }

    pub fn network_stats(&self) -> String {
        format!("{:?}", self.session.stats())
    }
}
