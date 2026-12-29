//! The game on a small made-up world.
use crate::*;
use glam::{I16Vec3, Vec2, Vec3};
use ruanti_proto::*;
use ruanti_sim::objects::SmokePuff;
use ruanti_types::*;
use std::collections::HashMap;
use std::time::Duration;

const STONE: u16 = 1;
const CHEST: u16 = 2;

pub(crate) fn block_of(node: MapNode) -> MapBlock {
    MapBlock {
        nodes: vec![node; NODES_PER_BLOCK].into_boxed_slice().try_into().unwrap(),
        is_underground: false,
        generated: true,
        lighting_complete: 0xFFFF,
        meta: HashMap::new(),
    }
}

fn stack(name: &str, count: u16) -> ItemStack {
    ItemStack { name: name.into(), count, ..Default::default() }
}

/// Settings and commands that matter to one test, and a game that has started.
struct Scene {
    game: Game,
    now: f32,
    sent: Vec<ToServerSeen>,
    events: Vec<GameEvent>,
}

type ToServerSeen = (u16, Vec<u8>);

mod command {
    pub const PLAYERPOS: u16 = 0x23;
    pub const GOTBLOCKS: u16 = 0x24;
    pub const INVENTORY_ACTION: u16 = 0x31;
    pub const CHAT: u16 = 0x32;
    pub const DAMAGE: u16 = 0x35;
    pub const PLAYERITEM: u16 = 0x37;
    pub const RESPAWN_LEGACY: u16 = 0x38;
    pub const INTERACT: u16 = 0x39;
    pub const NODEMETA_FIELDS: u16 = 0x3b;
    pub const INVENTORY_FIELDS: u16 = 0x3c;
    pub const REQUEST_MEDIA: u16 = 0x40;
    pub const CLIENT_READY: u16 = 0x43;
    pub const UPDATE_CLIENT_INFO: u16 = 0x53;
}

const LOGIN: Login =
    Login { protocol_version: 50, serialization_version: 29, send_interval: 0.09 };

fn node_defs() -> NodeDefs {
    let mut defs = NodeDefs::default();
    let air = NodeDef {
        name: "air".into(),
        param_type: ParamType::Light,
        drawtype: DrawType::Airlike,
        light_propagates: true,
        sunlight_propagates: true,
        walkable: false,
        pointable: PointabilityType::Not,
        buildable_to: true,
        ..Default::default()
    };
    defs.insert(CONTENT_AIR, air);
    let stone = NodeDef {
        name: "test:stone".into(),
        groups: [("dig_immediate".into(), 3)].into(),
        walkable: true,
        diggable: true,
        pointable: PointabilityType::Pointable,
        node_dig_prediction: "air".into(),
        sound_dug: SoundSpec { name: "crash".into(), ..Default::default() },
        ..Default::default()
    };
    defs.insert(CHEST, NodeDef { name: "test:chest".into(), ..stone.clone() });
    defs.insert(STONE, stone);
    defs
}

fn item_defs() -> ItemDefs {
    let mut defs = ItemDefs::default();
    for name in ["", "unknown", "air", "ignore"] {
        defs.items.insert(name.into(), ItemDef { name: name.into(), ..Default::default() });
    }
    let stone = ItemDef {
        kind: ItemType::Node,
        name: "test:stone".into(),
        node_placement_prediction: "test:stone".into(),
        ..Default::default()
    };
    defs.items.insert("test:stone".into(), stone);
    defs.aliases.insert("old:stone".into(), "test:stone".into());
    defs
}

impl Scene {
    fn loading(settings: Settings) -> Self {
        let game = Game::new("sam", LOGIN, settings, Display::default());
        Scene { game, now: 0.0, sent: Vec::new(), events: Vec::new() }
    }

    /// Standing on a stone floor whose top is at y = 0.5 nodes, looking along +Z.
    fn new() -> Self {
        Self::with(Settings::default())
    }

    fn with(settings: Settings) -> Self {
        let mut s = Self::loading(settings);
        s.game.handle(ToClient::ItemDefs(Box::new(item_defs())));
        s.game.handle(ToClient::NodeDefs(Box::new(node_defs())));
        s.game.handle(ToClient::AnnounceMedia { files: vec![], remote_servers: vec![] });
        assert_eq!(s.game.phase, Phase::Playing);
        for x in -2..2 {
            for z in -2..2 {
                for y in -1..2 {
                    let bp = I16Vec3::new(x, y, z);
                    let light = MapNode { content: CONTENT_AIR, param1: 15, param2: 0 };
                    let node = if y < 0 { MapNode::new(STONE) } else { light };
                    s.game.map.insert_block(bp, block_of(node));
                }
            }
        }
        s.game.handle(ToClient::Privileges(vec!["interact".into()]));
        s.game.handle(ToClient::Hp { hp: 20, damage_effect: false });
        s.game.handle(ToClient::Movement(ruanti_sim::defaults::movement()));
        s.game.handle(ToClient::MovePlayer { position: Vec3::Y * -5.0, pitch: 0.0, yaw: 0.0 });
        s.add_object(1, "sam", true, Vec3::ZERO);
        let main = InventoryList {
            name: "main".into(),
            width: 8,
            items: vec![stack("test:stone", 5), stack("", 0), stack("test:stone", 1)],
        };
        s.game.inventory.set_from_server(Inventory { lists: vec![main] });
        s.idle(0.3);
        s.sent.clear();
        s.events.clear();
        s
    }

    fn add_object(&mut self, id: u16, name: &str, is_player: bool, position: Vec3) {
        let properties = ObjectProperties {
            stepheight: 0.6,
            collisionbox: Aabb::new(Vec3::new(-0.3, 0.0, -0.3), Vec3::new(0.3, 1.77, 0.3)),
            hp_max: 20,
            ..Default::default()
        };
        let properties = Box::new(properties);
        let messages = vec![
            ObjectMessage::SetProperties { properties, minimap_sent: true },
            // Servers always send this, and objects are invisible before.
            ObjectMessage::AttachTo {
                parent: 0,
                bone: String::new(),
                position: Vec3::ZERO,
                rotation: Vec3::ZERO,
                force_visible: false,
            },
        ];
        let name = name.into();
        let rotation = Vec3::ZERO;
        let init = ObjectInit { name, is_player, id, position, rotation, hp: 20, messages };
        self.game.handle(ToClient::Objects { removed: vec![], added: vec![init] });
    }

    fn frame(&mut self, input: Input) {
        self.now += 0.02;
        let out = self.game.frame(Duration::from_secs_f32(self.now), 0.02, &input);
        self.sent.extend(out.packets);
        self.events.extend(out.events);
    }

    fn run(&mut self, seconds: f32, input: Input) {
        (0..(seconds / 0.02).round() as u32).for_each(|_| self.frame(input));
    }

    fn idle(&mut self, seconds: f32) {
        self.run(seconds, Input::default());
    }

    fn count(&self, command: u16) -> usize {
        self.sent.iter().filter(|(c, _)| *c == command).count()
    }

    fn payloads(&self, command: u16) -> Vec<&[u8]> {
        self.sent.iter().filter(|(c, _)| *c == command).map(|(_, p)| p.as_slice()).collect()
    }
}

const PRESS: Button = Button { down: true, pressed: true, released: false };

#[test]
fn joining() {
    let mut s = Scene::loading(Settings { start_at_once: false, ..Default::default() });
    assert_eq!(s.game.progress().fraction, 0.25);
    s.game.handle(ToClient::ItemDefs(Box::new(item_defs())));
    assert_eq!(s.game.progress().text, "Node definitions...");
    let mut nodes = node_defs();
    let water = NodeDef { liquid_alternative_flowing: "old:stone".into(), ..Default::default() };
    nodes.insert(9, water);
    s.game.handle(ToClient::NodeDefs(Box::new(nodes)));
    let file = |name: &str| MediaAnnounce { name: name.into(), sha1: checksum(name.as_bytes()) };
    let files = vec![file("a.png"), file("b.ogg")];
    s.game.handle(ToClient::AnnounceMedia { files, remote_servers: vec![] });
    s.idle(0.1);
    // Two files, each with a length.
    assert_eq!(s.payloads(command::REQUEST_MEDIA), [b"\0\x02\0\x05a.png\0\x05b.ogg"]);
    let file = |name: &str| MediaFile { name: name.into(), data: name.into() };
    let media = |name| ToClient::Media { num_bunches: 2, bunch: 0, files: vec![file(name)] };
    s.game.handle(media("a.png"));
    // 30 + ceil(17.5 + 0.5)
    assert_eq!(s.game.progress().fraction, 0.48);
    assert_eq!(s.game.progress().text, "Media... 50%");
    s.game.handle(media("b.ogg"));
    assert_eq!(s.game.phase, Phase::Prepared);
    s.idle(0.1);
    assert_eq!(s.count(command::CLIENT_READY), 0);
    assert_eq!(s.count(command::PLAYERPOS), 0);
    s.game.start();
    s.idle(0.4);
    assert_eq!(s.count(command::CLIENT_READY), 1);
    assert_eq!(s.count(command::UPDATE_CLIENT_INFO), 1);
    let kinds: Vec<_> = s.events.iter().map(std::mem::discriminant).collect();
    let is = |e: &GameEvent| std::mem::discriminant(e);
    let ready = kinds.iter().position(|k| *k == is(&GameEvent::ContentReceived)).unwrap();
    assert_eq!(kinds[ready + 1], is(&GameEvent::Started));
    assert_eq!(ready, 2);
    // Aliases work for nodes too, also where a liquid names one.
    assert_eq!(s.game.nodes.id("old:stone"), Some(STONE));
    assert_eq!(s.game.nodes.get(9).liquid_alternative_flowing_id, STONE);
}

#[test]
fn walking_is_reported() {
    let mut s = Scene::new();
    let z = s.game.player.position().z;
    s.run(1.0, Input { up: 1.0, ..Default::default() });
    let walked = s.game.player.position().z - z;
    assert!((30.0..41.0).contains(&walked), "{walked}");
    // Every 0.1 s: the interval of 0.09 s ends within the fifth frame.
    assert_eq!(s.count(command::PLAYERPOS), 10);
    s.sent.clear();
    // Standing still is repeated a few times only.
    s.idle(3.0);
    assert!((4..=9).contains(&s.count(command::PLAYERPOS)), "{}", s.count(command::PLAYERPOS));
    s.sent.clear();
    s.frame(Input { turn: Vec2::new(90.0, 200.0), ..Default::default() });
    assert_eq!((s.game.player.yaw, s.game.player.pitch), (90.0, 90.0));
    s.idle(0.2);
    assert!(s.count(command::PLAYERPOS) > 0);
}

#[test]
fn a_stick_walks_too() {
    let mut s = Scene::new();
    let quarter = std::f32::consts::FRAC_PI_2;
    s.run(1.0, Input { stick: Some((0.5, quarter)), ..Default::default() });
    let p = s.game.player.position();
    assert!(p.x > 13.0 && p.x < 21.0 && p.z.abs() < 0.1, "{p}");
}

#[test]
fn dig_and_place() {
    let mut s = Scene::new();
    s.game.look(0.0, 90.0);
    s.idle(0.1);
    let below = I16Vec3::new(0, -1, 0);
    assert!(matches!(s.game.pointed, PointedThing::Node { under, .. } if under == below));
    s.frame(Input { dig: PRESS, ..Default::default() });
    // The key is let go behind a menu, so there is no event for it.
    s.idle(0.1);
    let actions: Vec<_> = s.payloads(command::INTERACT).iter().map(|p| p[0]).collect();
    assert_eq!(actions, [0, 2]);
    assert_eq!(s.game.map.node(below).content, CONTENT_AIR);
    let dug = |e: &GameEvent| matches!(e, GameEvent::NodeDug(p, _) if *p == below);
    assert!(s.events.iter().any(dug));
    let crash =
        |e: &GameEvent| matches!(e, GameEvent::LocalSound { sound, .. } if sound.name == "crash");
    assert!(s.events.iter().any(crash));
    s.idle(0.5);
    s.sent.clear();
    s.game.look(0.0, 60.0);
    s.frame(Input { place: PRESS, ..Default::default() });
    assert_eq!(s.payloads(command::INTERACT)[0][0], 3);
}

#[test]
fn hotbar_and_dropping() {
    let mut s = Scene::new();
    s.frame(Input { hotbar_step: -1, ..Default::default() });
    assert_eq!(s.game.inventory.wield_index(), 2);
    s.frame(Input { hotbar_slot: Some(0), ..Default::default() });
    s.frame(Input { hotbar_slot: Some(30), ..Default::default() });
    assert_eq!(s.payloads(command::PLAYERITEM), [[0, 2], [0, 0]]);
    s.frame(Input { drop: Some(Drop::One), ..Default::default() });
    s.frame(Input { drop: Some(Drop::Stack), ..Default::default() });
    let text: Vec<_> = s.payloads(command::INVENTORY_ACTION);
    assert_eq!(text, [&b"Drop 1 current_player main 0"[..], b"Drop 0 current_player main 0"]);
}

#[test]
fn moving_items_is_predicted() {
    let mut s = Scene::new();
    let player = InventoryLocation::CurrentPlayer;
    s.game.inventory_action(InventoryAction::Move {
        count: 2,
        from: player.clone(),
        from_list: "main".into(),
        from_index: 0,
        to: player.clone(),
        to_list: "main".into(),
        to_index: Some(1),
    });
    let counts = |s: &Scene| {
        let list = s.game.inventory_at(&player).unwrap().list("main").unwrap();
        list.items.iter().map(|i| i.count).collect::<Vec<_>>()
    };
    assert_eq!(counts(&s), [3, 2, 1]);
    // The server never agreed.
    s.idle(10.1);
    assert_eq!(counts(&s), [5, 0, 1]);
}

#[test]
fn blocks_are_acknowledged() {
    let mut s = Scene::new();
    let at = I16Vec3::new(5, 0, 0);
    s.game.block_loaded_for_test(at);
    s.idle(0.02);
    assert_eq!(s.payloads(command::GOTBLOCKS), [[1, 0, 5, 0, 0, 0, 0]]);

    let mut s = Scene::with(Settings { build_meshes: true, ..Default::default() });
    s.game.mesh_queue.clear();
    s.game.block_loaded_for_test(at);
    s.idle(0.02);
    assert_eq!(s.count(command::GOTBLOCKS), 0);
    while let Some(job) = s.game.mesh_queue.pop() {
        s.game.mesh_built(&job);
    }
    s.idle(0.02);
    assert_eq!(s.payloads(command::GOTBLOCKS), [[1, 0, 5, 0, 0, 0, 0]]);
}

#[test]
fn blocks_decoded_elsewhere() {
    let mut s = Scene::with(Settings { decode_blocks_elsewhere: true, ..Default::default() });
    let pos = I16Vec3::ZERO;
    let mut tickets = Vec::new();
    for _ in 0..2 {
        s.game.handle(ToClient::BlockData { pos, data: vec![1, 2, 3] });
        s.idle(0.02);
        let Some(GameEvent::EncodedBlock { ticket, data, .. }) = s.events.pop() else { panic!() };
        assert_eq!(data, [1, 2, 3]);
        tickets.push(ticket);
    }
    // Changes that arrive meanwhile show at once, and survive the block.
    let at = I16Vec3::new(3, 4, 5);
    let node = MapNode::new(CHEST);
    s.game.handle(ToClient::AddNode { pos: at, node, keep_metadata: false });
    assert_eq!(s.game.map.node(at).content, CHEST);
    let mut meta = NodeMeta::default();
    meta.fields.insert("formspec".into(), b"size[1,1]".to_vec());
    s.game.handle(ToClient::NodeMetaChanged([(at, meta)].into()));
    let block = || Ok(block_of(MapNode { content: CONTENT_AIR, param1: 7, param2: 0 }));
    s.game.block_decoded(pos, tickets[0], block());
    assert_eq!(s.game.map.node(I16Vec3::ONE).param1, 15);
    s.game.block_decoded(pos, tickets[1], block());
    assert_eq!(s.game.map.node(I16Vec3::ONE).param1, 7);
    assert_eq!(s.game.map.node(at).content, CHEST);
    assert!(s.game.map.meta(at).is_some());
    // An answer that comes twice is ignored.
    s.game.block_decoded(pos, tickets[1], block());
    assert_eq!(s.game.map.node(at).content, CHEST);
}

#[test]
fn damage_and_death() {
    let mut s = Scene::new();
    s.game.handle(ToClient::Hp { hp: 15, damage_effect: true });
    s.idle(0.02);
    assert!(s.game.hurt.flash_alpha() > 0);
    assert!(s.events.iter().any(|e| matches!(e, GameEvent::Damaged(5))));
    s.game.handle(ToClient::Hp { hp: 0, damage_effect: true });
    s.idle(0.2);
    assert!(s.game.is_dead());
    s.sent.clear();
    s.game.look(50.0, 0.0);
    s.idle(0.5);
    assert_eq!(s.count(command::PLAYERPOS), 0);
    s.game.handle(ToClient::DeathScreen);
    assert_eq!(s.game.forms.open.as_ref().unwrap().source, FormSource::DeathScreen);
    s.game.send_fields([("btn".into(), "".into())]);
    s.game.send_fields([("quit".into(), "true".into())]);
    s.game.close_form();
    s.idle(0.02);
    assert_eq!(s.count(command::RESPAWN_LEGACY), 1);
}

#[test]
fn falling_hurts() {
    let mut s = Scene::new();
    s.game.handle(ToClient::MovePlayer { position: Vec3::Y * 150.0, pitch: 0.0, yaw: 0.0 });
    s.idle(3.0);
    // sqrt(2 * 2 * 9.81 * 15.5) = 24.7 nodes per second, 14 are free.
    let hp = s.game.player.hp;
    assert!((9..=11).contains(&hp), "{hp}");
    assert_eq!(s.payloads(command::DAMAGE), [(20 - hp).to_be_bytes()]);
}

#[test]
fn forms() {
    let mut s = Scene::new();
    let at = I16Vec3::new(0, -1, 0);
    let mut meta = NodeMeta::default();
    meta.fields.insert("formspec".into(), b"size[1,1]".to_vec());
    s.game.handle(ToClient::NodeMetaChanged([(at, meta.clone())].into()));
    s.game.look(0.0, 90.0);
    s.idle(0.3);
    s.frame(Input { place: PRESS, ..Default::default() });
    let open = s.game.forms.open.clone().unwrap();
    assert_eq!(open.source.context(), InventoryLocation::NodeMeta(at));
    s.game.send_fields([("a".into(), "b".into())]);
    meta.fields.insert("formspec".into(), b"size[2,2]".to_vec());
    s.game.handle(ToClient::NodeMetaChanged([(at, meta)].into()));
    s.idle(0.02);
    assert_eq!(s.game.forms.open.as_ref().unwrap().formspec, "size[2,2]");
    s.game.handle(ToClient::RemoveNode { pos: at });
    s.idle(0.02);
    assert!(s.game.forms.open.is_none());
    let form = |s: &str| ToClient::ShowFormspec { formspec: s.into(), name: "x:y".into() };
    s.game.handle(form("size[3,3]"));
    s.game.send_fields([("quit".into(), "true".into())]);
    s.idle(0.02);
    // The position, no name, one field "a" with a long string.
    let fields = [&[0, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 1, 0, 1][..], b"a\0\0\0\x01b"].concat();
    assert_eq!(s.payloads(command::NODEMETA_FIELDS), [fields]);
    let fields = b"\0\x03x:y\0\x01\0\x04quit\0\0\0\x04true";
    assert_eq!(s.payloads(command::INVENTORY_FIELDS), [fields]);
}

#[test]
fn chat_and_players() {
    let mut s = Scene::new();
    s.game.send_chat("hello");
    s.game.send_chat("");
    s.idle(0.1);
    assert_eq!(s.count(command::CHAT), 1);
    let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect();
    let list = |kind, n: &[&str]| ToClient::PlayerList { kind, names: names(n) };
    s.game.handle(list(PlayerListKind::Init, &["sam", "kim"]));
    s.game.handle(list(PlayerListKind::Remove, &["kim"]));
    assert_eq!(s.game.players.iter().collect::<Vec<_>>(), ["sam"]);
}

#[test]
fn hud() {
    let mut s = Scene::new();
    let element = |text: &str| {
        Box::new(HudElement {
            kind: HudKind::Text,
            pos: Vec2::ZERO,
            name: String::new(),
            scale: Vec2::ONE,
            text: text.into(),
            number: 0,
            item: 0,
            dir: 0,
            align: Vec2::ZERO,
            offset: Vec2::ZERO,
            world_pos: Vec3::ZERO,
            size: Vec2::ZERO,
            z_index: 0,
            text2: String::new(),
            style: 0,
            hideable: true,
        })
    };
    s.game.handle(ToClient::HudAdd { id: 3, element: element("a") });
    s.game.handle(ToClient::HudAdd { id: 3, element: element("b") });
    assert_eq!(s.game.hud[&3].text, "a");
    s.game.handle(ToClient::HudChange { id: 3, change: HudChange::Text("c".into()) });
    s.game.handle(ToClient::HudChange { id: 4, change: HudChange::Text("c".into()) });
    assert_eq!(s.game.hud[&3].text, "c");
    s.game.handle(ToClient::HudRemove { id: 3 });
    assert!(s.game.hud.is_empty());
    s.game.handle(ToClient::HudSetFlags { flags: 0, mask: hud_flags::HOTBAR });
    assert_eq!(s.game.hud_flags & hud_flags::HOTBAR, 0);
    s.game.handle(ToClient::HudSetParam(HudParam::HotbarItemCount(2)));
    s.game.handle(ToClient::HudSetParam(HudParam::HotbarItemCount(33)));
    assert_eq!(s.game.inventory.hotbar_count(), 2);
}

#[test]
fn punching_an_object() {
    let mut s = Scene::new();
    s.add_object(7, "", false, Vec3::new(0.0, 11.0, 20.0));
    s.idle(0.1);
    assert!(matches!(s.game.pointed, PointedThing::Object { id: 7, .. }));
    s.frame(Input { dig: PRESS, ..Default::default() });
    assert_eq!(s.payloads(command::INTERACT)[0][0], 0);
    s.game.handle(ToClient::ObjectMessages(vec![(7, ObjectMessage::Punched { hp: 0 })]));
    s.idle(0.02);
    let smoke = |e: &GameEvent| matches!(e, GameEvent::Smoke(SmokePuff { .. }));
    assert!(s.events.iter().any(smoke));
    s.game.handle(ToClient::Objects { removed: vec![7], added: vec![] });
    s.idle(0.1);
    assert!(!matches!(s.game.pointed, PointedThing::Object { .. }));
}

#[test]
fn toggles() {
    let mut s = Scene::with(Settings { doubletap_jump: true, ..Default::default() });
    let jump = Input { jump: true, ..Default::default() };
    s.frame(jump);
    s.idle(0.1);
    assert!(!s.game.settings.movement.free_move);
    s.frame(jump);
    assert!(s.game.settings.movement.free_move && !s.game.is_flying());
    let text = |e: &GameEvent| match e {
        GameEvent::Status(text) => Some(text.clone()),
        _ => None,
    };
    let text: Vec<_> = s.events.iter().filter_map(text).collect();
    assert_eq!(text, ["Fly mode enabled (note: no 'fly' privilege)"]);
    s.game.handle(ToClient::Privileges(vec!["fly".into()]));
    assert!(s.game.is_flying());

    let mut s = Scene::with(Settings { toggle_sneak: true, ..Default::default() });
    let sneak = Input { sneak: true, ..Default::default() };
    s.run(0.1, sneak);
    s.idle(0.1);
    assert!(s.game.player.control.sneak);
    s.run(0.1, sneak);
    assert!(!s.game.player.control.sneak);
}

#[test]
fn rubbish_is_counted() {
    let mut s = Scene::new();
    for command in 0..0x70 {
        s.game.packet(command, &[]);
        s.game.packet(command, &[0xFF; 7]);
    }
    s.idle(0.1);
    assert!(s.game.stats.broken > 20);
    assert!(s.game.stats.unknown_commands.contains(&0x6F));
}

#[test]
fn can_be_shared_between_threads() {
    fn check<T: Send + Sync>() {}
    check::<Game>();
}

#[test]
fn blocks_from_the_session() {
    let mut s = Scene::with(Settings { decode_blocks_elsewhere: true, ..Default::default() });
    let at = I16Vec3::new(2, 0, 0);
    // What is still being decoded for the same place is older and must not win.
    s.game.handle(ToClient::BlockData { pos: at, data: vec![1, 2, 3] });
    let old = s.game.next_ticket;
    s.game.decoded_block(at, block_of(MapNode::new(2)));
    s.game.block_decoded(at, old, Ok(block_of(MapNode::new(1))));
    assert_eq!(s.game.map.node(at * 16).content, 2);
    let out = s.game.flush();
    assert!(out.events.iter().any(|e| matches!(e, GameEvent::BlockLoaded(p) if *p == at)));
}
