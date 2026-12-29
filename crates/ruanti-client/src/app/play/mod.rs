//! Playing on a game server: joins the connection, the game, the view, the sound and the menus.
//!
//! [`core`] holds what goes on in a hidden tab too. Everything else happens once per frame, in
//! [`run`].
mod controls;
mod core;
mod downloads;
mod prepare;
mod sound;
mod ui;

use super::gameview::GameView;
use super::hud::{HudLayer, Media};
use super::input::InputState;
use super::page::{Page, Stats};
use super::touch;
use super::view::{MapView, Workers};
use crate::gpu::Gpu;
use crate::web::net_link::{
    Cause, DenyCode, EndKind, Ended, Login, LoginMode, NetLink, Retry, left_recently,
};
pub use crate::web::net_link::Target;
use bevy::prelude::*;
use controls::{Aim, Controls, Look};
use core::{Core, clock};
use glam::I16Vec3;
use prepare::Preparation;
use ruanti_gui::font::FontSettings;
use ruanti_game::{Display, Game, GameEvent, MediaKind, Phase, Settings};
use ruanti_sim::map::MeshJob;
use ruanti_types::{ItemType, PointedThing};
use ruanti_worker::net::wipe;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;
use ui::{Around, Ui, Wish};

/// Who joins which server.
#[derive(Clone)]
pub struct Join {
    pub target: Target,
    pub name: String,
    pub password: String,
    /// Language code for texts that the server translates. May be empty.
    pub language: String,
}

/// The join the page asked for, until the first frame takes it.
#[derive(Resource)]
struct Pending(Mutex<Option<Join>>);

/// Seconds after which the server hears that a block has arrived even if there is no mesh for
/// it, so that a block that cannot be meshed does not hold up the others.
const MESH_PATIENCE: f64 = 10.0;
/// Seconds after joining at which the loading screen goes even if there is nothing to see: the
/// player may be in an empty world.
const VIEW_PATIENCE: f64 = 5.0;
/// The same if there is something to see already, but more is being made.
const SETTLE_PATIENCE: f64 = 1.5;
/// How often, and after how many milliseconds, the page tries again by itself if the server says
/// that the player is there already.
const KNOCKS: u32 = 2;
const KNOCK_PAUSE: f64 = 2500.0;

/// The game being played. Not `Send`: it holds browser objects.
#[derive(Default)]
struct Session {
    core: Option<Rc<RefCell<Core>>>,
    preparation: Preparation,
    controls: Controls,
    ui: Ui,
    /// Blocks whose mesh the server waits for, and since when.
    unconfirmed: HashMap<I16Vec3, f64>,
    /// When the world began, by [`clock`].
    started: Option<f64>,
    /// What the loading screen says.
    shown_status: (String, i32),
    is_over: bool,
    /// Who joins, until the server has let them in.
    join: Option<Join>,
    /// How often the page has tried again by itself, and when it does so next, by [`clock`].
    knocks: u32,
    knock_at: Option<f64>,
    /// The game has the player's settings.
    is_set_up: bool,
}

fn settings() -> Settings {
    Settings { build_meshes: true, start_at_once: false, ..Default::default() }
}

fn display(input: &InputState) -> Display {
    Display {
        size: input.size.max(UVec2::ONE),
        density: input.scale_factor.max(0.5),
        touch: input.has_touch_controls,
        ..Default::default()
    }
}

fn connect(
    pending: Res<Pending>,
    mut session: NonSendMut<Session>,
    mut workers: NonSendMut<Workers>,
    page: NonSend<Page>,
) {
    let Some(join) = pending.0.lock().ok().and_then(|mut p| p.take()) else { return };
    workers.start(&page.base);
    begin(&mut session, &page, join);
}

fn begin(session: &mut Session, page: &Page, join: Join) {
    page.hooks.status("Connecting", None);
    let login = Login {
        name: join.name.clone(),
        password: join.password.clone(),
        language: join.language.clone(),
        mode: LoginMode::Any,
    };
    let link = match NetLink::connect(&page.base, &join.target, login) {
        Ok(link) => link,
        Err(e) => {
            page.hooks.ended(&format!("The connection cannot be started: {e:?}"), "no", 0);
            return;
        }
    };
    let core = Core::new(join.target.clone(), join.name.clone(), settings(), Display::default());
    let core = Rc::new(RefCell::new(core));
    let hidden = core.clone();
    link.on_arrival(move || {
        let is_hidden = web_sys::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
        // Busy only if a message could arrive in the middle of a frame, which cannot happen.
        if is_hidden && let Ok(mut core) = hidden.try_borrow_mut() {
            core.background();
        }
    });
    core.borrow_mut().link = Some(link);
    let blind = core.clone();
    page.on_graphics_lost(move || {
        // Never in the middle of a frame, like any event of the browser.
        if let Ok(mut core) = blind.try_borrow_mut() {
            core.leave();
        }
    });
    session.core = Some(core);
    session.join = Some(join);
}

/// Whether to knock again without a word: the server still counts the player as present because
/// they left a moment ago.
fn should_knock_again(session: &Session, ended: &Ended) -> bool {
    ended.cause == Cause::Session(EndKind::Denied(DenyCode::AlreadyConnected))
        && session.knocks < KNOCKS
        && session.join.is_some()
        && left_recently()
}

fn report_end(page: &Page, ended: &Ended) {
    let retry = match ended.retry {
        Retry::No => "no",
        Retry::OtherLogin => "login",
        Retry::ByHand => "hand",
        Retry::Soon => "soon",
    };
    let code = match &ended.cause {
        Cause::Gateway { code, .. } => *code,
        _ => 0,
    };
    let message = ruanti_gui::text::strip_escapes(&ended.message);
    page.hooks.ended(&message, retry, code);
}

/// Bevy allows a system sixteen parameters at most; these belong together anyway.
#[derive(bevy::ecs::system::SystemParam)]
struct Screen<'w> {
    view: ResMut<'w, MapView>,
    game_view: ResMut<'w, GameView>,
    media: ResMut<'w, Media>,
    layer: ResMut<'w, HudLayer>,
    workers: NonSendMut<'w, Workers>,
    gpu: Res<'w, Gpu>,
}

fn run(
    mut session: NonSendMut<Session>,
    mut page: NonSendMut<Page>,
    mut screen: Screen,
    mut stats: ResMut<Stats>,
    input: Res<InputState>,
    time: Res<Time<Real>>,
) {
    let session = &mut *session;
    if session.knock_at.is_some_and(|at| clock() >= at) {
        session.knock_at = None;
        if let Some(join) = session.join.take() {
            begin(session, &page, join);
        }
    }
    let Some(shared) = session.core.clone() else { return };
    if session.is_over {
        return;
    }
    let mut core = shared.borrow_mut();
    let core = &mut *core;
    let mut display = display(&input);
    let (menus, hud) = match input.has_touch_controls {
        true => touch::fit(display.size.as_vec2() / display.density),
        false => (1.0, 1.0),
    };
    display.gui_scaling = session.ui.options.gui_scale as f32 / 100.0 * menus;
    display.hud_scaling = session.ui.options.hud_scale as f32 / 100.0 * hud;
    core.is_active = input.focused;
    let Screen { view, game_view, media, layer, workers, gpu } = &mut screen;

    // Input.
    let mut wishes = Vec::new();
    let mut player = None;
    session.ui.begin(&display, clock(), time.delta_secs());
    let is_playing = page.is_ready();
    if let Some(game) = core.game.as_mut().filter(|_| is_playing) {
        let sound = &mut core.sound;
        let mut around = Around { game, media, fonts: &layer.fonts, sound, page: &page };
        wishes = session.ui.input(&input, &mut around);
        let ui = &session.ui;
        if !ui.has_keyboard() {
            let look = Look {
                degrees: ui.mouse_sensitivity(),
                zoom: around.game.sensitivity(),
                invert: ui.options.invert_mouse,
            };
            let (aim, labels) = aim(around.game);
            page.set_aim(labels);
            let keys = ui.world_keys();
            player = Some(session.controls.read(&input, keys, look, aim, clock()));
        }
        page.want_pointer(!ui.has_keyboard());
        page.set_open(ui.open());
    }
    // Lets go of the buttons, so only if nobody has just read them.
    let player = player.unwrap_or_else(|| session.controls.release());

    let dtime = core.step(&player, display);
    if core.login.is_some()
        && let Some(join) = session.join.take()
    {
        wipe(&mut join.password.into_bytes());
    }
    if let Some(ended) = &core.ended {
        if should_knock_again(session, ended) {
            page.hooks.status("Waiting for the server to notice that you had left", None);
            session.knocks += 1;
            session.knock_at = Some(clock() + KNOCK_PAUSE);
            session.core = None;
            core.link = None;
            return;
        }
        session.is_over = true;
        if let Some(join) = session.join.take() {
            wipe(&mut join.password.into_bytes());
        }
        page.want_pointer(false);
        page.text_field(None);
        report_end(&page, ended);
        core.link = None;
        return;
    }
    if let Some(sent) = core.password_change.take() {
        session.ui.password_answer(sent);
    }

    let silence = core.silence();
    let Core { game, events, node_defs_packet, sound, link, .. } = core;
    let Some(game) = game else {
        show_status(&mut session.shown_status, &page, &silence, "Connecting", None);
        return;
    };
    if !session.is_set_up {
        session.is_set_up = true;
        if input.has_touch_controls {
            session.ui.suit_small_devices();
        }
        session.ui.apply_options(game, sound);
    }
    // Walking up a step needs a thumb that is busy already.
    game.settings.movement.autojump = input.has_touch_controls;

    for mut event in events.drain(..) {
        match &mut event {
            GameEvent::Media(item) => {
                let data = std::mem::take(&mut item.data);
                match item.kind {
                    MediaKind::Image => {
                        let changed = media.source.insert_media(&item.name, data);
                        if item.pushed {
                            layer.invalidate(changed.iter().map(String::as_str), gpu);
                        }
                    }
                    MediaKind::Model => {
                        media.models.insert(item.name.clone(), data);
                    }
                    MediaKind::Translation => session.ui.add_translation(&item.name, &data),
                    MediaKind::Sound | MediaKind::Font => {}
                }
            }
            GameEvent::BlockLoaded(block) => view.block_loaded(*block),
            GameEvent::BlocksUnloaded(blocks) => {
                for block in blocks {
                    session.unconfirmed.remove(block);
                    view.block_removed(*block, gpu);
                }
            }
            event => session.ui.event(event, game),
        }
        game_view.event(&event, game);
    }
    session.ui.take_chat(game);

    // Loading.
    match game.phase {
        Phase::Loading => {
            let progress = game.progress();
            show_status(&mut session.shown_status, &page, &silence, &progress.text, Some(progress.fraction));
        }
        Phase::Prepared => {
            let ready = session.preparation.step(
                game,
                node_defs_packet,
                view,
                game_view,
                media,
                workers,
                gpu,
            );
            let progress = game.progress();
            let done = progress.fraction + (1.0 - progress.fraction) * session.preparation.fraction();
            show_status(&mut session.shown_status, &page, &silence, &progress.text, Some(done));
            if ready {
                layer.invalidate_all(gpu);
                node_defs_packet.clear();
                game.start();
            }
        }
        Phase::Playing => {}
    }
    if game.phase != Phase::Playing {
        return;
    }

    // Meshes: the game says which, the view has them made, the server hears when they are done.
    let now = clock() / 1000.0;
    let started = *session.started.get_or_insert(now);
    while let Some(job) = game.mesh_queue.pop() {
        if job.ack {
            session.unconfirmed.entry(job.block).or_insert(now);
        }
        view.request_mesh(job.block, job.urgent);
    }
    game_view.show_hud = session.ui.shows_hud();
    game_view.frame(dtime, game, media, view, workers.usable(), gpu);
    let mut confirm = |block| game.mesh_built(&MeshJob { block, urgent: false, ack: true });
    for block in view.take_finished() {
        if session.unconfirmed.remove(&block).is_some() {
            confirm(block);
        }
    }
    session.unconfirmed.retain(|block, since| {
        let keep = now - *since < MESH_PATIENCE;
        if !keep {
            confirm(*block);
        }
        keep
    });

    let scale = session.ui.font_scale();
    if layer.fonts.settings().scale != scale {
        let settings = FontSettings { scale, ..layer.fonts.settings().clone() };
        layer.fonts.set_settings(settings);
    }
    let mut around = Around { game, media, fonts: &layer.fonts, sound, page: &page };
    let needs_click = is_playing && !input.pointer_locked && !input.has_touch_controls;
    let notice = match &silence {
        Some(silence) => Some(silence.as_str()),
        // The browser waits for a click before it hands out the pointer.
        None => needs_click.then_some("Click to play"),
    };
    let list = session.ui.draw(&mut around, dtime, notice, &mut wishes);
    layer.list = list;
    let (min, max) = touch::set_slots(&session.ui.hotbar_places(), display.density);
    page.set_hotbar([min.x, min.y, max.x, max.y]);
    for wish in wishes {
        match (wish, &*link) {
            // The end of the session arrives as an event.
            (Wish::Leave, Some(link)) => link.disconnect(),
            (Wish::ChangePassword { old, new }, Some(link)) => {
                link.change_password(&old, &new);
                wipe(&mut old.into_bytes());
                wipe(&mut new.into_bytes());
            }
            (_, None) => {}
        }
    }

    // The loading screen goes when there is something to see.
    if !page.is_ready() {
        let (waiting, flying) = view.pipeline().waiting();
        let has_ground = view.map_stats().meshes > 0;
        let is_settled = waiting + flying == 0 || now - started > SETTLE_PATIENCE;
        let is_shown = has_ground && is_settled || now - started > VIEW_PATIENCE;
        if gpu.stats().waiting_pipelines == 0 && is_shown {
            page.ready();
        } else {
            show_status(&mut session.shown_status, &page, &silence, "Building the world", Some(1.0));
        }
    }
    report(&mut stats, core, session, view, now - started);
}

/// What the player points at, and what the page should write on its two buttons for that: `use`,
/// `hit` or `dig` on the first, `use`, `item` or `place` on the second.
fn aim(game: &Game) -> (Aim, [&'static str; 2]) {
    let aim = match game.pointed {
        PointedThing::Node { under, .. } if !game.player.control.sneak => {
            let is_usable = game.nodes.get(game.map.node(under).content).rightclickable
                || game.map.meta(under).is_some_and(|m| m.fields.contains_key("formspec"));
            if is_usable { Aim::Usable } else { Aim::Other }
        }
        PointedThing::Object { .. } => Aim::Object,
        _ => Aim::Other,
    };
    let (item, _) = game.inventory.wielded();
    let is_block = item.is_empty()
        || game.items.items.get(&item.name).is_none_or(|def| def.kind == ItemType::Node);
    let first = match aim {
        Aim::Usable => "use",
        Aim::Object => "hit",
        Aim::Other => "dig",
    };
    let second = match aim {
        Aim::Object => "use",
        _ if is_block => "place",
        _ => "item",
    };
    (aim, [first, second])
}

/// Says on the loading screen what is being done, or that the server has fallen silent.
fn show_status(
    shown: &mut (String, i32),
    page: &Page,
    silence: &Option<String>,
    doing: &str,
    fraction: Option<f32>,
) {
    let text = silence.as_deref().unwrap_or(doing);
    let percent = fraction.map_or(-1, |f| (f * 100.0) as i32);
    if shown.0 != text || shown.1 != percent {
        *shown = (text.to_owned(), percent);
        match silence {
            Some(_) => page.hooks.stuck(text, fraction),
            None => page.hooks.status(text, fraction),
        }
    }
}

/// Numbers for tests and for curious people.
fn report(stats: &mut Stats, core: &Core, session: &Session, view: &MapView, playing: f64) {
    let Some(game) = &core.game else { return };
    let (waiting, flying) = view.pipeline().waiting();
    let position = game.player.position() / ruanti_types::BS;
    let (sounds, audible) = core.sound.counts();
    for (name, value) in [
        ("playing", playing),
        ("packets", core.packets as f64),
        ("net_blocks", core.blocks as f64),
        ("blocks", game.map.len() as f64),
        ("meshes", f64::from(view.map_stats().meshes)),
        ("mesh_waiting", (waiting + flying) as f64),
        ("mesh_failed", view.pipeline().stats().failed as f64),
        ("unconfirmed", session.unconfirmed.len() as f64),
        ("x", f64::from(position.x)),
        ("y", f64::from(position.y)),
        ("z", f64::from(position.z)),
        ("yaw", f64::from(game.player.yaw)),
        ("pitch", f64::from(game.player.pitch)),
        ("hp", f64::from(game.player.hp)),
        ("objects", game.objects.len() as f64),
        ("wield", f64::from(game.inventory.wield_index())),
        ("broken_packets", game.stats.broken as f64),
        ("unknown_packets", game.stats.unknown_commands.len() as f64),
        ("breath", f64::from(game.player.breath)),
        ("open", f64::from(session.ui.open())),
        ("chat_lines", game.chat.lines.len() as f64),
        ("sounds", sounds as f64),
        ("audible", audible as f64),
        ("camera", f64::from(game.camera_mode as u8)),
        ("fov", f64::from(game.view.fov_y.to_degrees())),
        ("minimap", f64::from(u8::from(game.minimap.current().is_some()))),
        ("media_unsaved", core.media.unsaved() as f64),
    ] {
        stats.set(name, value);
    }
}

pub struct PlayPlugin(Mutex<Option<Join>>);

impl PlayPlugin {
    pub fn new(join: Join) -> Self {
        PlayPlugin(Mutex::new(Some(join)))
    }
}

impl Plugin for PlayPlugin {
    fn build(&self, app: &mut App) {
        let join = self.0.lock().ok().and_then(|mut j| j.take());
        app.insert_resource(Pending(Mutex::new(join)))
            .insert_resource(GameView::new())
            .insert_non_send(Session::default())
            .add_systems(Startup, connect)
            .add_systems(Update, run);
    }
}
