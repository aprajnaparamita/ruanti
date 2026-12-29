//! Plays through everything a player can do and compares with what the test mod says the
//! server saw.
use crate::client::{Client, Options, Res};
use ruanti_game::{Button, Drop, FormSource, Game, GameEvent, Input};
use ruanti_proto::{CameraMode, InventoryAction};
use ruanti_types::{BS, I16Vec3, InventoryLocation, PointedThing, Vec2, Vec3, hud_flags};
use std::collections::BTreeMap;

type Values = BTreeMap<String, String>;

/// Fails with the compared values.
type Test = fn(&mut Client) -> Res<String>;

macro_rules! check {
    ($condition:expr $(, $value:expr)* $(,)?) => {
        let holds: bool = $condition;
        if !holds {
            #[allow(unused_mut)]
            let mut text = format!("line {}: not {}", line!(), stringify!($condition));
            $(text += &format!("; {} = {:?}", stringify!($value), $value);)*
            return Err(text.into());
        }
    };
}

const PRESS: Button = Button { down: true, pressed: true, released: false };
const WALK: Input = Input {
    up: 1.0,
    ..STILL
};
const STILL: Input = Input {
    up: 0.0,
    down: 0.0,
    left: 0.0,
    right: 0.0,
    stick: None,
    jump: false,
    sneak: false,
    aux1: false,
    zoom: false,
    dig: Button { down: false, pressed: false, released: false },
    place: Button { down: false, pressed: false, released: false },
    turn: Vec2::ZERO,
    hotbar_step: 0,
    hotbar_slot: None,
    drop: None,
};
/// Centre of the arena's floor.
const ORIGIN: Vec3 = Vec3::new(0.0, 100.0, 0.0);

fn number(values: &Values, key: &str) -> Res<f32> {
    Ok(values.get(key).ok_or(format!("no {key} in {values:?}"))?.parse()?)
}

fn text<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).map_or("", |v| v)
}

/// An accident in one test should not spoil the others.
fn revive(c: &mut Client) -> Res<()> {
    if c.game().is_dead() {
        println!("      (dead, respawning)");
        c.game().send_fields([("quit".into(), "true".into())]);
        c.game().close_form();
        c.until("being alive", 5.0, |c| !c.game().is_dead())?;
        c.run(1.0)?;
    }
    Ok(())
}

/// How far client and server disagree about the player's position, in nodes.
fn position_error(c: &mut Client) -> Res<f32> {
    let state = c.ask("state")?;
    let server = Vec3::new(number(&state, "x")?, number(&state, "y")?, number(&state, "z")?);
    Ok(server.distance(c.game().player.position() / BS))
}

fn item_count(game: &Game, list: &str, name: &str) -> u32 {
    let list = game.inventory.current.list(list);
    let items = list.into_iter().flat_map(|l| &l.items);
    items.filter(|i| i.name == name).map(|i| u32::from(i.count)).sum()
}

/// The server's list as `name:count,...`, and ours in the same form.
fn compare_list(c: &mut Client, list: &str) -> Res<String> {
    // The server's answer may overtake the inventory.
    compare_list_now(c, list).or_else(|_| {
        c.run(0.5)?;
        compare_list_now(c, list)
    })
}

fn compare_list_now(c: &mut Client, list: &str) -> Res<String> {
    let server = c.ask(&format!("list {list}"))?;
    let ours: Vec<_> = c
        .game()
        .inventory
        .current
        .list(list)
        .ok_or("no such list")?
        .items
        .iter()
        .map(|i| if i.is_empty() { "-".into() } else { format!("{}:{}", i.name, i.count) })
        .collect();
    let ours = ours.join(",");
    check!(ours == text(&server, "items"), ours, server);
    Ok(ours)
}

fn go(c: &mut Client, place: &str) -> Res<()> {
    c.input = STILL;
    c.ask(&format!("go {place}"))?;
    c.run(0.7)
}

pub struct Report {
    pub passed: Vec<String>,
    pub failed: Vec<String>,
}

impl Report {
    fn run(&mut self, c: &mut Client, name: &str, test: fn(&mut Client) -> Res<String>) {
        let mut attempt = 1;
        let result = loop {
            c.input = STILL;
            c.events.clear();
            match revive(c).and_then(|()| test(c)) {
                // Games set the sky and physics on their own time, in between our orders.
                Err(e) if attempt < 3 && c.ended.is_none() => {
                    println!("      {name}, attempt {attempt}: {e}");
                    attempt += 1;
                }
                result => break result,
            }
        };
        c.input = STILL;
        let cheats: Vec<_> =
            c.answers.iter().filter(|(t, _)| t == "cheat").map(|(_, v)| v.clone()).collect();
        c.answers.clear();
        let result = match result {
            Ok(_) if !cheats.is_empty() => Err(format!("the server saw {cheats:?}").into()),
            r => r,
        };
        self.add(name, result);
    }

    pub fn add(&mut self, name: &str, result: Res<String>) {
        match result {
            Ok(detail) => {
                println!("ok    {name}: {detail}");
                self.passed.push(name.to_owned());
            }
            Err(e) => {
                println!("FAIL  {name}: {e}");
                self.failed.push(name.to_owned());
            }
        }
    }
}

pub fn run(options: &Options, only: Option<&str>, report: &mut Report) -> Res<Client> {
    let mut c = Client::join(options)?;
    let login = c.login_time.unwrap_or_default();
    println!(
        "joined after {:.1} s ({:.1} s to log in), {} blocks, {} nodes, {} items",
        c.now().as_secs_f32(),
        login.as_secs_f32(),
        c.game().map.len(),
        c.game().nodes.iter().count(),
        c.game().items.items.len(),
    );
    // Some games dress their players a moment after they join.
    c.run(2.0)?;
    c.ask("arena")?;
    c.run(2.0)?;

    let tests: &[(&str, Test)] = &[
        ("definitions", definitions),
        ("map blocks", map_blocks),
        ("client information", information),
        ("walk", walk),
        ("walk with a stick", stick),
        ("jump and step up", steps),
        ("sneak at an edge", sneak),
        ("look around", look),
        ("climb", climb),
        ("swim", swim),
        ("fly and fast", fly),
        ("inventory from the server", inventory),
        ("dig", dig),
        ("place", place),
        ("place and dig in a row", quick),
        ("node changes", node_changes),
        ("forget blocks", forget),
        ("views from outside", outside),
        ("move items", move_items),
        ("craft", craft),
        ("drop and pick up", drop_items),
        ("use an item", use_item),
        ("inventory form", inventory_form),
        ("node form and inventory", node_form),
        ("server form", server_form),
        ("chat", chat),
        ("objects", objects),
        ("attachments", attachments),
        ("heads-up display", hud),
        ("sky and light", sky),
        ("camera", camera),
        ("physics", physics),
        ("sounds and particles", effects),
        ("detached inventory", detached),
        ("pushed media", pushed_media),
        ("mod channel", mod_channel),
        ("privileges", privileges),
        ("damage", damage),
        ("fall damage", fall),
        ("die and respawn", death),
    ];
    for (name, test) in tests {
        if only.is_none_or(|o| name.contains(o)) {
            report.run(&mut c, name, *test);
        }
        if let Some(end) = &c.ended {
            return Err(format!("the server ended the session: {end:?}").into());
        }
    }
    Ok(c)
}

fn definitions(c: &mut Client) -> Res<String> {
    let defs = c.ask("defs")?;
    let game = c.game();
    let items = number(&defs, "items")? as usize;
    check!(game.items.items.len() == items, game.items.items.len(), items);
    let mut nodes = 0;
    while nodes < number(&defs, "nodes")? as usize {
        let part = c.answer("def_ids")?;
        let game = c.game();
        for entry in text(&part, "ids").split(',') {
            let (id, name) = entry.split_once(':').ok_or("bad id")?;
            let id: u16 = id.parse()?;
            check!(game.nodes.id(name) == Some(id), name, id, game.nodes.id(name));
            check!(game.nodes.get(id).name == name, name, game.nodes.get(id).name);
            nodes += 1;
        }
    }
    Ok(format!("{items} items and {nodes} node numbers agree"))
}

/// Compares nodes, light and rotation of the blocks around the player.
fn map_blocks(c: &mut Client) -> Res<String> {
    let mut compared = 0;
    let mut light = 0;
    for x in -1..=0 {
        for y in 5..=6 {
            for z in -1..=0 {
                // Servers leave out blocks that nobody could see.
                if c.game().map.block(I16Vec3::new(x, y, z)).is_none() {
                    continue;
                }
                let answer = c.ask(&format!("block {x} {y} {z}"))?;
                let base = I16Vec3::new(x, y, z) * 16;
                let nodes: Vec<_> = text(&answer, "nodes").split(',').collect();
                check!(nodes.len() == 4096, nodes.len());
                for (i, node) in nodes.iter().enumerate() {
                    let i = i as i16;
                    let at = base + I16Vec3::new(i % 16, i / 16 % 16, i / 256);
                    let ours = c.game().map.node(at);
                    let mut parts = node.split('.').map(str::parse::<u16>);
                    let mut part = || parts.next().ok_or("missing part");
                    let theirs = (part()??, part()??, part()??);
                    let same = (ours.content, u16::from(ours.param2)) == (theirs.0, theirs.2);
                    check!(same, at, ours, theirs);
                    light += usize::from(u16::from(ours.param1) == theirs.1);
                    compared += 1;
                }
            }
        }
    }
    check!(light == compared && compared >= 4 * 4096, light, compared);
    Ok(format!("{compared} nodes agree in content, param2 and light"))
}

fn information(c: &mut Client) -> Res<String> {
    c.input.sneak = true;
    c.run(0.5)?;
    let state = c.ask("state")?;
    check!(text(&state, "version").starts_with("ruanti"), state);
    check!(text(&state, "sneak") == "true", state);
    check!(number(&state, "width")? == 1280.0, state);
    check!((number(&state, "formspec_width")? - 24.0024).abs() < 0.01, state);
    check!(number(&state, "hp")? == f32::from(c.game().player.hp), state);
    check!(number(&state, "breath")? == f32::from(c.game().player.breath), state);
    Ok(format!("protocol {}, {}", text(&state, "protocol"), text(&state, "version")))
}

fn walk(c: &mut Client) -> Res<String> {
    go(c, "0 1 -12")?;
    let from = c.game().player.position().z / BS;
    c.input = WALK;
    c.run(3.0)?;
    c.input = STILL;
    c.run(1.0)?;
    let distance = c.game().player.position().z / BS - from;
    check!(distance > 9.0 && distance < 16.0, distance);
    let error = position_error(c)?;
    check!(error < 0.02, error);
    Ok(format!("{distance:.2} nodes, server differs by {error:.4}"))
}

fn stick(c: &mut Client) -> Res<String> {
    go(c, "0 1 0")?;
    let from = c.game().player.position() / BS;
    c.input.stick = Some((0.5, std::f32::consts::FRAC_PI_2));
    c.run(1.5)?;
    let speed = number(&c.ask("state")?, "speed").unwrap_or(-1.0);
    c.input = STILL;
    c.run(1.0)?;
    let moved = c.game().player.position() / BS - from;
    check!(moved.x > 2.0 && moved.z.abs() < 0.1, moved);
    let error = position_error(c)?;
    check!(error < 0.02, error);
    Ok(format!("{:.2} nodes to the right, server saw speed {speed:.2}", moved.x))
}

fn steps(c: &mut Client) -> Res<String> {
    // Up a slab and a block without jumping, then over a block with a jump.
    go(c, "6 1 -9")?;
    c.input = WALK;
    c.until("the top of the steps", 5.0, |c| {
        let p = c.game().player.position() / BS;
        p.y > ORIGIN.y + 1.4 && p.z > -5.0
    })?;
    c.until("the block in the way", 8.0, |c| c.game().player.position().z / BS > 1.1)?;
    c.run(0.5)?;
    let stopped = c.game().player.position().z / BS;
    check!(stopped < 1.3, stopped);
    c.input.jump = true;
    c.until("the other side", 5.0, |c| c.game().player.position().z / BS > 3.0)?;
    c.input = STILL;
    c.run(1.0)?;
    let jumps = c.events.iter().any(
        |e| matches!(e, GameEvent::LocalSound { sound, .. } if sound.name == "player_jump"),
    );
    check!(jumps);
    let error = position_error(c)?;
    check!(error < 0.02, error);
    Ok(format!("over slab, step and block, server differs by {error:.4}"))
}

fn sneak(c: &mut Client) -> Res<String> {
    go(c, "-14 1 15")?;
    c.input = Input { sneak: true, ..WALK };
    c.run(3.0)?;
    let p = c.game().player.position() / BS;
    check!(p.z > 16.3 && p.z < 17.0 && (p.y - 100.5).abs() < 0.01, p);
    c.input = STILL;
    let error = position_error(c)?;
    check!(error < 0.02, error);
    Ok(format!("held at z = {:.3}", p.z))
}

fn look(c: &mut Client) -> Res<String> {
    go(c, "0 1 0")?;
    for (yaw, pitch) in [(45.0, 30.0), (200.0, -60.0), (359.0, 89.0)] {
        c.game().look(yaw, pitch);
        c.run(0.6)?;
        let state = c.ask("state")?;
        let (y, p) = (number(&state, "yaw")?, number(&state, "pitch")?);
        check!((y - yaw).abs() < 0.05 && (p - pitch).abs() < 0.05, state, yaw, pitch);
    }
    c.input.turn = Vec2::new(-10.0, -20.0);
    c.run(0.1)?;
    let p = &c.game().player;
    let (yaw, pitch) = (p.yaw, p.pitch);
    check!(yaw == 349.0 && pitch == 69.0, yaw, pitch);
    // The server turns the player.
    c.ask("go 0 1 0 90 10")?;
    c.until("the server's direction", 3.0, |c| {
        let p = &c.game().player;
        (p.yaw - 90.0).abs() < 0.05 && (p.pitch - 10.0).abs() < 0.05
    })?;
    Ok("both ways".into())
}

fn climb(c: &mut Client) -> Res<String> {
    go(c, "-6 1 -6")?;
    c.input = WALK;
    c.run(0.7)?;
    c.input = Input { jump: true, ..WALK };
    c.until("the top of the ladder", 8.0, |c| {
        c.game().player.position().y / BS > ORIGIN.y + 6.5
    })?;
    c.run(0.2)?;
    c.input = STILL;
    c.run(1.0)?;
    let p = c.game().player.position() / BS;
    check!(p.y > ORIGIN.y + 6.4, p);
    let error = position_error(c)?;
    check!(error < 0.02, error);
    Ok(format!("stands at {p}"))
}

fn swim(c: &mut Client) -> Res<String> {
    go(c, "12 1 -6")?;
    c.run(1.5)?;
    let under = c.game().player.position().y / BS;
    check!(under < ORIGIN.y + 0.2, under);
    c.input = Input { jump: true, ..WALK };
    c.run(3.0)?;
    let p = c.game().player.position() / BS;
    c.input = STILL;
    check!(p.z > -4.0, p);
    c.run(2.0)?;
    let error = position_error(c)?;
    check!(error < 0.3, error);
    Ok(format!("sank to y = {under:.2}, swam to {p}"))
}

fn fly(c: &mut Client) -> Res<String> {
    c.ask("grant interact shout fly fast noclip")?;
    go(c, "0 1 -12")?;
    c.game().toggle_fly();
    c.game().toggle_fast();
    check!(c.game().is_flying());
    c.input = Input { jump: true, aux1: true, ..STILL };
    c.run(1.0)?;
    c.input = STILL;
    c.run(1.5)?;
    let high = c.game().player.position().y / BS - ORIGIN.y;
    let error = position_error(c)?;
    c.game().toggle_fly();
    c.game().toggle_fast();
    check!(!c.game().is_flying());
    go(c, "0 1 0")?;
    check!(high > 8.0, high);
    check!(error < 0.02, error);
    Ok(format!("{high:.1} nodes up, server differs by {error:.4}"))
}

fn inventory(c: &mut Client) -> Res<String> {
    let sizes = c.ask("items")?;
    c.until("the items", 5.0, |c| {
        // The server gave them under an old name.
        item_count(c.game(), "main", "ruanti_test:block") == 20
    })?;
    let main = c.game().inventory.current.list("main").ok_or("no main list")?.items.len();
    check!(main as f32 == number(&sizes, "main")?, main, sizes);
    compare_list(c, "main")
}

/// Stand on the arena and look at a node of its floor.
fn aim(c: &mut Client, place: &str) -> Res<I16Vec3> {
    go(c, place)?;
    match c.game().pointed {
        PointedThing::Node { under, .. } => Ok(under),
        _ => Err("points at nothing".into()),
    }
}

fn dig(c: &mut Client) -> Res<String> {
    let under = aim(c, "-10 1 8 0 60")?;
    c.input.hotbar_slot = Some(7);
    c.run(0.1)?;
    c.input.dig = PRESS;
    // The hole shows before the server can have answered.
    c.until("the hole", 5.0, |c| c.game().map.node(under).content == ruanti_types::CONTENT_AIR)?;
    c.input.dig = Button::default();
    let dug = c.answer("dug")?;
    let at = format!("({},{},{})", under.x, under.y, under.z);
    check!(text(&dug, "pos") == at && text(&dug, "node") == "ruanti_test:block", dug, at);
    c.run(0.5)?;
    let theirs = c.ask(&format!("node {} {} {}", under.x, under.y, under.z))?;
    check!(text(&theirs, "name") == "air", theirs);
    check!(c.game().map.node(under).content == ruanti_types::CONTENT_AIR);
    check!(c.events.iter().any(|e| matches!(e, GameEvent::NodeDug(p, _) if *p == under)));
    Ok(at)
}

fn place(c: &mut Client) -> Res<String> {
    c.ask("items")?;
    let under = aim(c, "-10 1 4 0 60")?;
    let above = under + I16Vec3::Y;
    c.input.hotbar_slot = Some(0);
    c.run(0.5)?;
    let state = c.ask("state")?;
    check!(number(&state, "wield")? == 1.0, state);
    c.input.place = PRESS;
    let block = c.game().nodes.id("ruanti_test:block").ok_or("no block")?;
    c.step()?;
    check!(c.game().map.node(above).content == block, c.game().map.node(above));
    c.input.place = Button::default();
    let placed = c.answer("placed")?;
    let at = format!("({},{},{})", above.x, above.y, above.z);
    check!(text(&placed, "pos") == at, placed, at);
    c.run(0.5)?;
    check!(c.game().map.node(above).content == block);
    compare_list(c, "main")
}

/// Hold the keys, so that the client's rhythm meets the server's checks.
fn quick(c: &mut Client) -> Res<String> {
    c.ask("items")?;
    aim(c, "-10 1 -4 0 60")?;
    c.input.hotbar_slot = Some(0);
    c.run(0.2)?;
    c.input.place = PRESS;
    for _ in 0..80 {
        c.input.turn = Vec2::new(2.0, 0.0);
        c.step()?;
    }
    c.input.place = Button::default();
    c.run(0.5)?;
    let placed = c.answers.iter().filter(|(t, _)| t == "placed").count();
    check!(placed >= 3, placed);
    c.input.dig = PRESS;
    c.run(3.0)?;
    c.input.dig = Button::default();
    c.run(0.5)?;
    let dug = c.answers.iter().filter(|(t, _)| t == "dug").count();
    check!(dug >= 4, dug);
    compare_list(c, "main")?;
    map_blocks(c).map(|same| format!("placed {placed}, dug {dug}, {same}"))
}

fn node_changes(c: &mut Client) -> Res<String> {
    go(c, "0 1 0")?;
    let at = I16Vec3::new(3, 101, 3);
    let id = |c: &mut Client, name: &str| c.game().nodes.id(name);
    c.ask("put 3 1 3 ruanti_test:ladder 3")?;
    let ladder = id(c, "ruanti_test:ladder");
    c.until("the ladder", 3.0, |c| {
        let n = c.game().map.node(at);
        Some(n.content) == ladder && n.param2 == 3
    })?;
    c.ask("put 3 1 3 ruanti_test:chest")?;
    c.until("the chest's metadata", 3.0, |c| {
        c.game().map.meta(at).is_some_and(|m| m.fields.contains_key("infotext"))
    })?;
    c.ask("swap 3 1 3 ruanti_test:slab")?;
    let slab = id(c, "ruanti_test:slab");
    c.until("the slab", 3.0, |c| Some(c.game().map.node(at).content) == slab)?;
    check!(c.game().map.meta(at).is_some());
    c.ask("put 3 1 3 air")?;
    c.until("nothing", 3.0, |c| {
        c.game().map.node(at).content == ruanti_types::CONTENT_AIR && c.game().map.meta(at).is_none()
    })?;
    map_blocks(c)
}

/// Unused blocks are dropped, and the server sends them again when they are needed.
fn forget(c: &mut Client) -> Res<String> {
    go(c, "0 1 0")?;
    let settings = c.game().settings.clone();
    c.game().settings.unload_timeout = 0.5;
    c.game().settings.viewing_range = 20.0;
    let mut gone = 0;
    c.until("blocks to go", 15.0, |c| {
        let lost = |e: &GameEvent| match e {
            GameEvent::BlocksUnloaded(b) => b.len(),
            _ => 0,
        };
        gone = c.events.iter().map(lost).sum();
        gone > 0
    })?;
    let left = c.game().map.len();
    c.game().settings = settings;
    // The server only sends what the player can see, so look around.
    let wait = c.until("them to come back", 30.0, |c| {
        c.input.turn = Vec2::new(1.0, 0.0);
        c.game().map.len() > left + gone / 5
    });
    let back = c.game().map.len();
    if wait.is_err() {
        return Err(format!("{gone} gone, {left} left, but only {back} came back").into());
    }
    map_blocks(c).map(|same| format!("{gone} gone, {left} left, then {back}; {same}"))
}

fn outside(c: &mut Client) -> Res<String> {
    go(c, "0 1 0 0 50")?;
    c.game().next_camera_mode();
    c.run(0.3)?;
    let g = c.game();
    check!(g.camera_mode == ruanti_fx::CameraMode::Third, g.camera_mode);
    check!(matches!(g.pointed, PointedThing::Node { .. }), g.pointed);
    let distance = g.view.position.distance(g.player.eye_position());
    check!(distance > 9.0, distance);
    g.next_camera_mode();
    c.run(0.3)?;
    let g = c.game();
    check!(g.pointed == PointedThing::Nothing && g.view.direction.z < 0.0, g.view.direction);
    g.next_camera_mode();
    check!(g.camera_mode == ruanti_fx::CameraMode::First);
    Ok(format!("{distance:.1} units behind the head"))
}

fn move_action(
    count: u16,
    from: (InventoryLocation, &str, i16),
    to: (InventoryLocation, &str, Option<i16>),
) -> InventoryAction {
    InventoryAction::Move {
        count,
        from: from.0,
        from_list: from.1.into(),
        from_index: from.2,
        to: to.0,
        to_list: to.1.into(),
        to_index: to.2,
    }
}

fn move_items(c: &mut Client) -> Res<String> {
    use InventoryLocation::CurrentPlayer as Me;
    c.ask("items")?;
    c.run(0.5)?;
    c.game().inventory_action(move_action(7, (Me, "main", 0), (Me, "main", Some(5))));
    let list = &c.game().inventory.current.list("main").ok_or("no main list")?.items;
    let predicted = (list[0].count, list[5].count);
    check!(predicted == (13, 7), predicted);
    let action = c.answer("inventory_action")?;
    check!(text(&action, "count") == "7" && text(&action, "action") == "move", action);
    // Swap, then a move without a slot, as shift and click does.
    c.game().inventory_action(move_action(0, (Me, "main", 5), (Me, "main", Some(1))));
    c.run(0.5)?;
    compare_list(c, "main")?;
    c.game().inventory_action(move_action(7, (Me, "main", 1), (Me, "craft", None)));
    c.run(0.5)?;
    let craft = compare_list(c, "craft")?;
    check!(craft.starts_with("ruanti_test:block:7"), craft);
    c.game().inventory_action(move_action(7, (Me, "craft", 0), (Me, "main", None)));
    c.run(0.5)?;
    compare_list(c, "craft")?;
    compare_list(c, "main")
}

fn craft(c: &mut Client) -> Res<String> {
    use InventoryLocation::CurrentPlayer as Me;
    c.ask("items")?;
    c.run(0.5)?;
    c.game().inventory_action(move_action(2, (Me, "main", 1), (Me, "craft", Some(0))));
    c.game().inventory_action(move_action(2, (Me, "main", 1), (Me, "craft", Some(1))));
    c.until("the preview", 5.0, |c| {
        item_count(c.game(), "craftpreview", "ruanti_test:whole") == 2
    })?;
    c.game().inventory_action(InventoryAction::Craft { count: 1, inventory: Me });
    let crafted = c.answer("crafted")?;
    check!(text(&crafted, "item") == "ruanti_test:whole", crafted);
    c.until("the result", 5.0, |c| {
        let g = c.game();
        item_count(g, "main", "ruanti_test:whole") + item_count(g, "craftresult", "ruanti_test:whole")
            == 2
    })?;
    compare_list(c, "craft")
}

fn drop_items(c: &mut Client) -> Res<String> {
    c.ask("items")?;
    go(c, "-4 1 10 0 20")?;
    c.input.hotbar_slot = Some(1);
    c.run(0.3)?;
    let known: Vec<_> = c.game().objects.iter().map(|o| o.id).collect();
    c.input.drop = Some(Drop::One);
    c.run(0.1)?;
    let left = item_count(c.game(), "main", "ruanti_test:part");
    check!(left == 5, left);
    let mut id = 0;
    c.until("the item on the ground", 5.0, |c| {
        let new = c.game().objects.iter().find(|o| !known.contains(&o.id));
        id = new.map_or(0, |o| o.id);
        id != 0
    })?;
    let item = c.game().objects.get(id).map(|o| o.properties.wield_item.clone());
    compare_list(c, "main")?;
    // With an empty hand, because the other items have their own use.
    c.input.hotbar_slot = Some(7);
    c.run(1.0)?;
    // Some games pick up what is close, others what is punched.
    c.until("the item back", 10.0, |c| {
        let Some(item) = c.game().objects.get(id).map(|o| o.position()) else { return true };
        let to = item + Vec3::Y * 1.5 - c.game().player.eye_position();
        let flat = to.x.hypot(to.z);
        let yaw = (-to.x).atan2(to.z).to_degrees();
        c.game().look(yaw, (-to.y).atan2(flat).to_degrees());
        c.input.up = f32::from(flat > 15.0);
        let aimed = matches!(c.game().pointed, PointedThing::Object { id: i, .. } if i == id);
        let down = aimed && !c.input.dig.down;
        c.input.dig = Button { down, pressed: down, released: !down };
        false
    })?;
    c.input = STILL;
    c.run(0.5)?;
    let count = item_count(c.game(), "main", "ruanti_test:part");
    check!(count == 6, count);
    compare_list(c, "main")?;
    Ok(format!("{item:?} fell and came back"))
}

fn use_item(c: &mut Client) -> Res<String> {
    c.ask("items")?;
    go(c, "0 1 0 0 60")?;
    c.input.hotbar_slot = Some(1);
    c.run(0.3)?;
    c.input.dig = PRESS;
    c.step()?;
    c.input.dig = Button::default();
    let used = c.answer("use")?;
    check!(text(&used, "type") == "node", used);
    c.game().look(0.0, -80.0);
    c.run(0.3)?;
    c.input.place = PRESS;
    c.step()?;
    c.input.place = Button::default();
    let used = c.answer("secondary_use")?;
    check!(text(&used, "type") == "nothing", used);
    Ok("on a node, and into the air".into())
}

fn inventory_form(c: &mut Client) -> Res<String> {
    c.game().open_inventory();
    let open = c.game().forms.open.clone().ok_or("the inventory did not open")?;
    check!(open.source == FormSource::Inventory && open.formspec.contains("list["));
    c.game().send_fields([("quit".into(), "true".into())]);
    c.game().close_form();
    let fields = c.answer_where("fields", |v| text(v, "form").is_empty())?;
    check!(text(&fields, "quit") == "true", fields);
    Ok(format!("{} bytes", open.formspec.len()))
}

fn node_form(c: &mut Client) -> Res<String> {
    c.ask("items")?;
    c.ask("put 0 1 6 ruanti_test:chest")?;
    let at = I16Vec3::new(0, 101, 6);
    go(c, "0 1 4 0 25")?;
    check!(matches!(c.game().pointed, PointedThing::Node { under, .. } if under == at));
    check!(c.game().infotext == "Test chest", c.game().infotext);
    c.input.place = PRESS;
    c.step()?;
    c.input.place = Button::default();
    c.until("the form", 3.0, |c| c.game().forms.open.is_some())?;
    let open = c.game().forms.open.clone().ok_or("no form")?;
    check!(open.source == FormSource::Node(at), open);
    c.game().send_fields([("text".into(), "abc".into()), ("ok".into(), "OK".into())]);
    let fields = c.answer("node_fields")?;
    check!(text(&fields, "text") == "abc" && text(&fields, "ok") == "OK", fields);

    let chest = InventoryLocation::NodeMeta(at);
    let me = InventoryLocation::CurrentPlayer;
    let to = (chest.clone(), "main", Some(2));
    c.game().inventory_action(move_action(4, (me.clone(), "main", 0), to));
    let put = c.answer("node_put")?;
    check!(text(&put, "count") == "4" && text(&put, "index") == "3", put);
    c.until("the items in the chest", 3.0, |c| {
        let list = c.game().inventory_at(&chest).and_then(|i| i.list("main"));
        list.is_some_and(|l| l.items.get(2).is_some_and(|i| i.count == 4))
    })?;
    compare_list(c, "main")?;
    let from = (chest.clone(), "main", 2);
    c.game().inventory_action(move_action(4, from, (me, "main", None)));
    c.answer("node_take")?;
    c.run(0.5)?;
    compare_list(c, "main")?;
    c.ask("put 0 1 6 air")?;
    c.until("the form to close", 3.0, |c| c.game().forms.open.is_none())?;
    Ok("opened, answered, filled, emptied, removed".into())
}

fn server_form(c: &mut Client) -> Res<String> {
    let open = |c: &mut Client| {
        let form = c.game().forms.open.as_ref();
        form.is_some_and(|f| f.source == FormSource::Server("ruanti_test:form".into()))
    };
    c.ask("form")?;
    c.until("the form", 3.0, open)?;
    c.game().send_fields([("name".into(), "xyz".into()), ("quit".into(), "true".into())]);
    c.game().close_form();
    let fields = c.answer_where("fields", |v| text(v, "form") == "ruanti_test:form")?;
    check!(text(&fields, "name") == "xyz", fields);
    c.ask("form")?;
    c.until("the form", 3.0, open)?;
    c.ask("close_form")?;
    c.until("the form to close", 3.0, |c| c.game().forms.open.is_none())?;
    Ok("answered, and closed by the server".into())
}

fn chat(c: &mut Client) -> Res<String> {
    c.game().send_chat("grüße_von_mir");
    let heard = c.answer("heard")?;
    check!(text(&heard, "message") == "grüße_von_mir", heard);
    // Fourteen letters, two of three with an umlaut being two bytes long.
    check!(text(&heard, "length") == "15", heard);
    let own = format!("<{}> grüße_von_mir", c.game().player_name);
    c.until("our own line", 3.0, |c| c.game().chat.lines.iter().any(|l| l.text.ends_with(&own)))?;
    c.ask("chatter")?;
    c.until("coloured text", 3.0, |c| {
        c.game().chat.lines.iter().any(|l| l.text.contains("\u{1b}(c@#ff0000)in colour"))
    })?;
    // More than the server allows at once.
    for i in 0..14 {
        c.game().send_chat(&format!("m{i}"));
    }
    c.answer_where("heard", |v| text(v, "message") == "m13")?;
    let me = c.game().player_name.clone();
    check!(c.game().players.contains(&me), c.game().players);
    Ok("unicode, colour, and 14 lines in a row".into())
}

fn objects(c: &mut Client) -> Res<String> {
    // One may be left from an attempt that failed.
    c.order("mob_remove")?;
    go(c, "0 1 0")?;
    c.input.hotbar_slot = Some(7);
    c.ask("mob 0 2 2")?;
    c.run(0.5)?;
    let mob = c.game().objects.iter().find(|o| o.properties.infotext == "Test mob");
    let (id, hp, name) =
        mob.map(|o| (o.id, o.hp, o.properties.nametag.clone())).ok_or("the mob is missing")?;
    check!(name == "Bob" && hp == 10, name, hp);
    let mob = c.game().objects.get(id).ok_or("gone")?;
    check!(mob.texture_modifier() == "^[brighten", mob.texture_modifier());
    let bone = mob.bones.get("Head").map(|b| b.position.target);
    check!(bone == Some(Vec3::new(1.0, 2.0, 3.0)), bone);
    let error = mob.position().distance((ORIGIN + Vec3::new(0.0, 2.0, 2.0)) * BS);
    check!(error < 0.01, error);
    check!(matches!(c.game().pointed, PointedThing::Object { id: i, .. } if i == id));
    c.input.dig = PRESS;
    c.step()?;
    c.input.dig = Button::default();
    let punched = c.answer("mob_punched")?;
    // In some games the bare hand does no harm.
    let left = 10 - number(&punched, "damage")? as u16;
    c.until("its health to drop", 3.0, |c| {
        c.game().objects.get(id).is_some_and(|o| o.hp == left)
    })?;
    let hp = c.game().objects.get(id).map(|o| o.hp);
    c.input.place = PRESS;
    c.step()?;
    c.input.place = Button::default();
    c.answer("mob_clicked")?;
    c.ask("mob_remove")?;
    c.until("the mob to go", 3.0, |c| c.game().objects.get(id).is_none())?;
    Ok(format!("damage {}, health {hp:?}", text(&punched, "damage")))
}

fn attachments(c: &mut Client) -> Res<String> {
    c.order("mob_remove")?;
    go(c, "0 1 0")?;
    c.ask("mob 0 2 2")?;
    c.ask("mob_attach")?;
    c.run(0.5)?;
    let game = c.game();
    let me = game.objects.local().map(|o| o.id).ok_or("no player object")?;
    let mob = game.objects.iter().find(|o| o.properties.infotext == "Test mob").ok_or("no mob")?;
    let (id, parent) = (mob.id, mob.attachment.as_ref().map(|a| a.parent));
    check!(parent == Some(me), parent, me);
    // Now the player rides the mob, which moves.
    c.ask("ride")?;
    c.run(0.5)?;
    let from = c.game().player.position().z;
    c.run(1.0)?;
    let moved = (c.game().player.position().z - from) / BS;
    let attached = c.game().objects.parent(me).map(|o| o.id);
    check!(attached == Some(id) && moved > 1.0, attached, moved);
    c.ask("unride")?;
    c.until("being let go", 3.0, |c| c.game().objects.parent(me).is_none())?;
    c.ask("mob_remove")?;
    c.run(1.0)?;
    let error = position_error(c)?;
    check!(error < 0.05, error);
    Ok(format!("rode {moved:.2} nodes, then differs by {error:.4}"))
}

fn hud(c: &mut Client) -> Res<String> {
    let ids = c.ask("hud")?;
    c.run(0.3)?;
    let id = |key| number(&ids, key).map(|n| n as u32);
    let (a, b, d) = (id("a")?, id("b")?, id("c")?);
    let game = c.game();
    let e = game.hud.get(&a).ok_or("the text is missing")?;
    check!(e.text == "changed" && e.pos == Vec2::new(0.75, 0.5), e);
    check!((e.number, e.z_index, e.style) == (0xFF00FF, 7, 5), e);
    check!(e.align == Vec2::new(1.0, -1.0) && e.offset == Vec2::new(3.0, 4.0), e);
    check!(!game.hud.contains_key(&b));
    check!(game.hud.get(&d).is_some_and(|e| e.world_pos == Vec3::new(4.0, 5.0, 6.0)), game.hud.get(&d));
    check!(game.hud_flags & hud_flags::CROSSHAIR == 0, game.hud_flags);
    check!(game.hud_flags & hud_flags::MINIMAP_RADAR != 0, game.hud_flags);
    check!(game.inventory.hotbar_size == 7, game.inventory.hotbar_size);
    check!(game.hotbar_image == "ruanti_test_block.png", game.hotbar_image);
    check!(game.hotbar_selected_image.contains("invert"), game.hotbar_selected_image);
    check!(game.minimap.modes.len() == 4 && game.minimap.selected == 1, game.minimap);
    check!(game.minimap.current().is_some_and(|m| m.size == 200), game.minimap);
    let count = game.hud.len();
    c.ask("hud_reset")?;
    c.run(0.3)?;
    check!(c.game().hud.len() == count - 2 && c.game().inventory.hotbar_size == 9);
    Ok(format!("{count} elements at most"))
}

fn sky(c: &mut Client) -> Res<String> {
    c.ask("sky")?;
    c.run(0.3)?;
    let g = c.game();
    check!(g.sky.kind == "plain" && !g.sky.clouds && g.sky.fog_distance == 80, g.sky);
    check!(g.sky.fog_start == 0.25 && g.view_range == 80.0, g.sky, g.view_range);
    check!(!g.sun.visible && g.sun.scale == 2.0, g.sun);
    check!(g.moon.texture == "ruanti_test_block.png" && g.moon.scale == 3.0, g.moon);
    check!(g.stars.count == 77 && g.stars.scale == 0.5, g.stars);
    check!(g.clouds.height == 200.0 && g.clouds.speed == Vec2::new(3.0, -4.0), g.clouds);
    check!(g.lighting.saturation == 0.5 && g.lighting.shadow_intensity == 0.25, g.lighting);
    check!(g.lighting.volumetric_light_strength == 0.5, g.lighting);
    // A quarter becomes 16383 of 65535 on the way, and that is rounded down.
    check!(g.clock.daynight_ratio() == 249, g.clock.daynight_ratio());
    check!(g.clock.time() == 12000, g.clock.time());
    c.ask("sky_reset")?;
    c.run(0.3)?;
    let g = c.game();
    check!(g.sky.kind == "regular" && g.sun.visible && g.view_range > 100.0, g.sky);
    check!(g.clock.daynight_ratio() == 1000, g.clock.daynight_ratio());
    Ok("sky, sun, moon, stars, clouds, light, time".into())
}

fn camera(c: &mut Client) -> Res<String> {
    let can = c.ask("camera")?;
    c.run(0.3)?;
    let g = c.game();
    check!((g.view.fov_y.to_degrees() - 50.0).abs() < 0.01, g.view.fov_y);
    let eyes = g.eye_offsets;
    check!(eyes.first == Vec3::new(1.0, 2.0, 3.0), eyes);
    check!(eyes.third_front == Vec3::new(-1.0, -2.0, -3.0), eyes);
    if text(&can, "can_set") == "true" {
        check!(g.camera_mode == ruanti_fx::CameraMode::Third, g.camera_mode);
        check!(g.allowed_camera == CameraMode::Third);
    }
    check!(g.forms.prepend.contains("#123456"), g.forms.prepend);
    check!(g.forms.inventory.starts_with("size[3,2]"), g.forms.inventory);
    c.ask("camera_reset")?;
    c.run(0.3)?;
    let g = c.game();
    check!((g.view.fov_y.to_degrees() - 72.0).abs() < 0.01, g.view.fov_y);
    while c.game().camera_mode != ruanti_fx::CameraMode::First {
        c.game().next_camera_mode();
    }
    Ok("view angle, eyes, mode, form texts".into())
}

fn physics(c: &mut Client) -> Res<String> {
    go(c, "0 1 -10")?;
    let from = c.game().player.position() / BS;
    c.ask("move")?;
    c.run(0.2)?;
    let p = c.game().player.position() / BS;
    let physics = c.game().player.physics;
    check!((physics.speed, physics.jump, physics.gravity) == (1.5, 1.25, 0.5), physics);
    check!(p.y > from.y + 0.3 && (p.x - from.x - 1.0).abs() < 0.01, from, p);
    c.run(3.0)?;
    c.input = WALK;
    c.run(1.5)?;
    c.input = STILL;
    c.run(1.0)?;
    let walked = c.game().player.position().z / BS - from.z;
    let error = position_error(c)?;
    c.ask("move_reset")?;
    check!(walked > 7.0 && error < 0.02, walked, error);
    Ok(format!("{walked:.2} nodes at 1.5 times the speed"))
}

fn effects(c: &mut Client) -> Res<String> {
    let ids = c.ask("sound")?;
    let spawner = number(&c.ask("particles")?, "id")? as u32;
    c.run(0.3)?;
    let mut sounds = Vec::new();
    let (mut fade, mut stop, mut particle, mut add, mut remove) = Default::default();
    for e in &c.events {
        match e {
            GameEvent::PlaySound(s) if s.spec.name == "ruanti_test_none" => {
                sounds.push((s.id, s.spec.looped, s.ephemeral, s.spec.pitch));
            }
            GameEvent::FadeSound { gain, .. } => fade = *gain == 0.25,
            GameEvent::StopSound(_) => stop = true,
            GameEvent::SpawnParticle(p) => particle |= p.size == 3.0 && p.common.glow == 5,
            GameEvent::AddParticleSpawner(s) => add |= s.id == spawner && s.attached_id != 0,
            GameEvent::RemoveParticleSpawner(id) => remove |= *id == spawner,
            _ => {}
        }
    }
    // Which one comes first is up to the network.
    check!(sounds.len() == 3 && sounds.iter().any(|s| s.1), sounds);
    check!(sounds.iter().any(|s| s.2 && s.3 == 2.0), sounds);
    // Stopping a sound that already fades is the server's to decide.
    check!(fade && particle && add && remove, fade, stop, particle, add, remove);
    let id = number(&ids, "short")? as i32;
    check!(sounds.iter().any(|s| s.0 == id), sounds, id);
    c.game().sounds_removed(vec![id]);
    c.run(0.2)?;
    Ok(format!("3 sounds, fade, {}particles", if stop { "stop, " } else { "" }))
}

fn detached(c: &mut Client) -> Res<String> {
    use InventoryLocation::CurrentPlayer as Me;
    c.ask("items")?;
    c.ask("detached")?;
    c.run(0.3)?;
    check!(!c.game().detached.contains_key("ruanti_test_gone"));
    let at = InventoryLocation::Detached("ruanti_test".into());
    let count = |c: &mut Client| {
        let list = c.game().inventory_at(&at).and_then(|i| i.list("main"));
        list.and_then(|l| l.items.get(1)).map(|i| i.count)
    };
    check!(count(c) == Some(3), count(c));
    let from = (at.clone(), "main", 1);
    c.game().inventory_action(move_action(2, from, (Me, "main", Some(6))));
    c.until("the items", 3.0, |c| count(c) == Some(1))?;
    compare_list(c, "main")
}

fn pushed_media(c: &mut Client) -> Res<String> {
    let name = c.ask("push_media")?;
    let name = text(&name, "name").to_owned();
    c.answer_where("media_received", |v| text(v, "name") == name)?;
    let got = c.events.iter().any(|e| {
        matches!(e, GameEvent::Media(m) if m.name == name && m.pushed
            && m.data.starts_with(b"\x89PNG"))
    });
    check!(got);
    Ok(name)
}

fn mod_channel(c: &mut Client) -> Res<String> {
    c.game().join_mod_channel("ruanti_test");
    c.run(0.5)?;
    c.ask("channel")?;
    c.game().send_mod_channel("ruanti_test", b"from_the_client".to_vec());
    let heard = c.answer("channel_heard")?;
    check!(text(&heard, "message") == "from_the_client", heard);
    c.run(0.5)?;
    let received = c.events.iter().any(|e| {
        matches!(e, GameEvent::ModChannelMessage { message, .. } if message == b"from the server")
    });
    let joined = c.events.iter().any(|e| matches!(e, GameEvent::ModChannelSignal { .. }));
    check!(received && joined, received, joined);
    c.game().leave_mod_channel("ruanti_test");
    c.run(0.3)?;
    Ok("joined, both directions, left".into())
}

fn privileges(c: &mut Client) -> Res<String> {
    c.ask("grant shout")?;
    c.run(0.3)?;
    check!(!c.game().privileges.contains("interact"));
    let under = aim(c, "-10 1 12 0 60")?;
    c.input.hotbar_slot = Some(7);
    c.input.dig = PRESS;
    c.run(0.5)?;
    c.input.dig = Button::default();
    c.run(0.5)?;
    let node = c.game().map.node(under).content;
    c.ask("grant interact shout fly fast noclip")?;
    check!(node != ruanti_types::CONTENT_AIR);
    c.run(0.3)?;
    check!(c.game().privileges.contains("interact"));
    Ok("without interact nothing is dug".into())
}

fn damage(c: &mut Client) -> Res<String> {
    c.order("hp 20")?;
    c.until("full health", 5.0, |c| c.game().player.hp == 20)?;
    c.order("hp 13")?;
    // The game may heal a point or two before the server gets to tell us.
    c.until("the damage", 5.0, |c| (13..=15).contains(&c.game().player.hp))?;
    c.step()?;
    check!(c.events.iter().any(|e| matches!(e, GameEvent::Damaged(5..=7))));
    check!(c.game().hurt.flash_alpha() > 0);
    c.order("hp 20")?;
    c.until("full health", 5.0, |c| c.game().player.hp == 20)?;
    Ok("20 to 13 and back".into())
}

fn fall(c: &mut Client) -> Res<String> {
    c.order("hp 20")?;
    go(c, "0 1 10")?;
    c.answers.clear();
    c.ask("go 0 13 10")?;
    c.until("the ground", 8.0, |c| {
        c.game().player.touching_ground && c.game().player.position().y / BS < ORIGIN.y + 2.0
    })?;
    let ours = c.game().player.hp;
    let change = c.answer_where("hpchange", |v| text(v, "type") == "fall")?;
    let theirs = number(&change, "change")?;
    check!(f32::from(ours) == 20.0 + theirs || theirs < 0.0, ours, theirs);
    c.run(1.0)?;
    let state = c.ask("state")?;
    let hp = c.game().player.hp;
    check!(number(&state, "hp")? == f32::from(hp), state, hp);
    Ok(format!("lost {} by our count, {theirs} by the server's", 20 - ours))
}

fn death(c: &mut Client) -> Res<String> {
    go(c, "0 1 0")?;
    c.order("hp 0")?;
    c.answer("died")?;
    c.until("being dead", 5.0, |c| c.game().is_dead())?;
    c.until("the form", 5.0, |c| c.game().forms.open.is_some())?;
    let source = c.game().forms.open.as_ref().map(|f| f.source.clone());
    c.run(1.0)?;
    c.game().send_fields([("btn_respawn".into(), "".into()), ("quit".into(), "true".into())]);
    c.game().close_form();
    c.answer("respawned")?;
    c.until("being alive", 5.0, |c| !c.game().is_dead() && c.game().player.hp > 0)?;
    c.run(1.0)?;
    let error = position_error(c)?;
    check!(error < 0.05, error);
    Ok(format!("through {source:?}, health {}", c.game().player.hp))
}

/// Leave and come back; the media must come from the cache.
pub fn rejoin(options: &Options, mut c: Client) -> Res<String> {
    let place = c.game().player.position();
    c.leave()?;
    let end = c.ended.clone();
    std::thread::sleep(std::time::Duration::from_secs_f32(options.pause));
    let mut c = Client::join(options)?;
    let time = c.now().as_secs_f32();
    let media = c.received.get(&0x38).copied().unwrap_or(0);
    check!(media == 0, media);
    let moved = c.game().player.position().distance(place) / BS;
    check!(moved < 1.0, moved);
    c.order("kick")?;
    let kicked = c.until("being thrown out", 5.0, |_| false);
    let reason = c.ended.as_ref().map(|e| e.reason.clone()).unwrap_or_default();
    // The server hangs up right after giving the reason, which is gone if it gets lost.
    check!(kicked.is_err() && (options.loss > 0 || reason.contains("out you go")), reason);
    Ok(format!("{end:?}; back after {time:.1} s without a download, then kicked: {reason:?}"))
}
