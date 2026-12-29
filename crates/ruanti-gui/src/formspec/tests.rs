use super::*;
use crate::ctx::{Fields, GuiContext};
use crate::event::{Binding, InputEvent, Key, KeyEvent, MouseButton};
use crate::paint::TextureSizes;
use crate::widgets::testing::FONTS;
use ruanti_proto::InventoryAction;
use ruanti_types::{DrawCmd, DrawList, I16Vec3, Inventory, InventoryList, ItemDef, ItemDefs, ItemStack, Vec2};
use std::collections::HashMap;

const PLAYER: InventoryLocation = InventoryLocation::CurrentPlayer;

struct Ctx {
    inventories: HashMap<InventoryLocation, Inventory>,
    items: ItemDefs,
}

impl TextureSizes for Ctx {
    fn texture_size(&self, _: &str) -> Option<UVec2> {
        Some(UVec2::new(16, 32))
    }
}

impl GuiContext for Ctx {
    fn inventory(&self, at: &InventoryLocation) -> Option<&Inventory> {
        self.inventories.get(at)
    }
    fn items(&self) -> &ItemDefs {
        &self.items
    }
    fn resolve_text(&self, node: I16Vec3, text: &str) -> Option<String> {
        (text == "${infotext}" && node.x == 1).then(|| "from the node".into())
    }
    fn mesh_frames(&self, mesh: &str) -> Option<f32> {
        (mesh != "missing").then_some(100.0)
    }
}

fn stack(s: &str) -> ItemStack {
    crate::item::parse(s, &ItemDefs::default())
}

/// A form with everything around it.
struct T {
    ctx: Ctx,
    settings: GuiSettings,
    screen: UVec2,
    now: u64,
    m: FormMenu,
}

impl T {
    fn new(formspec: &str) -> T {
        T::from(FormSource { name: "f".into(), formspec: formspec.into(), ..Default::default() })
    }

    fn from(source: FormSource) -> T {
        let mut items = ItemDefs::default();
        for (name, max) in [("stone", 99), ("dirt", 99), ("pick", 1)] {
            let def = ItemDef { stack_max: max, description: format!("A {name}"), ..Default::default() };
            items.items.insert(name.into(), def);
        }
        let mut t = T {
            ctx: Ctx { inventories: HashMap::new(), items },
            settings: GuiSettings { smooth_scrolling: false, ..Default::default() },
            screen: UVec2::new(1920, 1080),
            now: 1000,
            m: FormMenu::new(source),
        };
        t.tick();
        t
    }

    fn view(&self) -> View<'_> {
        View { ctx: &self.ctx, fonts: &FONTS, settings: &self.settings, screen: self.screen, now: self.now }
    }

    fn tick(&mut self) -> Vec<GuiAction> {
        let v = View { ctx: &self.ctx, fonts: &FONTS, settings: &self.settings, screen: self.screen, now: self.now };
        self.m.tick(&v)
    }

    /// Pass input on and carry out inventory actions as a server would.
    fn send(&mut self, ev: InputEvent) -> Vec<GuiAction> {
        let v = View { ctx: &self.ctx, fonts: &FONTS, settings: &self.settings, screen: self.screen, now: self.now };
        let out = self.m.handle(&v, &ev);
        for a in &out {
            if let GuiAction::Inventory(a) = a {
                self.apply(a);
            }
        }
        out
    }

    fn apply(&mut self, a: &InventoryAction) {
        let InventoryAction::Move { count, from, from_list, from_index, to, to_list, to_index } = a else { return };
        let defs = &self.ctx.items;
        let slot = |i: i16| usize::try_from(i).unwrap();
        let source = self.ctx.inventories.get_mut(from).unwrap().list_mut(from_list).unwrap();
        let source = &mut source.items[slot(*from_index)];
        let taken = ruanti_sim::inventory::take_from_stack(source, u32::from(*count));
        let list = self.ctx.inventories.get_mut(to).unwrap().list_mut(to_list).unwrap();
        let rest = match to_index {
            Some(i) => {
                let target = &mut list.items[slot(*i)];
                let rest = ruanti_sim::inventory::add_to_stack(target, taken.clone(), defs);
                // Nothing fits: swap.
                if rest == taken { std::mem::replace(target, taken) } else { rest }
            }
            None => ruanti_sim::inventory::add_to_list(list, taken, defs),
        };
        let source = self.ctx.inventories.get_mut(from).unwrap().list_mut(from_list).unwrap();
        ruanti_sim::inventory::add_to_stack(&mut source.items[slot(*from_index)], rest, defs);
    }

    fn node(&self, name: &str) -> &tree::Node {
        let f = self.m.form.fields.iter().find(|f| f.name == name && f.node.is_some()).unwrap();
        &self.m.form.nodes[f.node.unwrap()]
    }

    /// Place of an element relative to the form.
    fn rect(&self, name: &str) -> [i32; 4] {
        let r = self.node(name).rel;
        [r.min.x, r.min.y, r.width(), r.height()]
    }

    fn center(&self, name: &str) -> IVec2 {
        self.node(name).abs.center()
    }

    fn down(&mut self, pos: IVec2, button: MouseButton, shift: bool) -> Vec<GuiAction> {
        self.send(InputEvent::MouseDown { pos, button, shift, ctrl: false })
    }
    fn up(&mut self, pos: IVec2, button: MouseButton, shift: bool) -> Vec<GuiAction> {
        self.send(InputEvent::MouseUp { pos, button, shift, ctrl: false })
    }
    fn move_to(&mut self, pos: IVec2, shift: bool) -> Vec<GuiAction> {
        self.send(InputEvent::MouseMove { pos, shift })
    }

    fn click_at(&mut self, pos: IVec2) -> Vec<GuiAction> {
        // Not a double click.
        self.now += 1000;
        let mut out = self.move_to(pos, false);
        out.extend(self.down(pos, MouseButton::Left, false));
        out.extend(self.up(pos, MouseButton::Left, false));
        out
    }

    fn click(&mut self, name: &str) -> Vec<GuiAction> {
        self.click_at(self.center(name))
    }

    fn press(&mut self, key: Key) -> Vec<GuiAction> {
        let mut out = self.send(InputEvent::Key(KeyEvent::press(key)));
        out.extend(self.send(InputEvent::Key(KeyEvent::release(key))));
        out
    }

    fn focused(&self) -> &str {
        self.m.form.nodes[self.m.focus].field.map_or("", |f| &self.m.form.fields[f].name)
    }

    fn draw(&self) -> DrawList {
        let mut out = vec![];
        self.m.draw(&self.view(), &mut out);
        out
    }

    fn texts(&self) -> Vec<String> {
        let texts = self.draw().into_iter().filter_map(|c| match c {
            DrawCmd::Text { text, color, .. } if color.a() == 255 => Some(text),
            _ => None,
        });
        texts.collect()
    }
}

/// `a=1 b=2`, sorted by name; `!` marks a close.
fn sent(actions: &[GuiAction]) -> String {
    let show = |f: &Fields| f.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
    let parts = actions.iter().map(|a| match a {
        GuiAction::Fields(f) => show(f),
        GuiAction::Close => "!".into(),
        GuiAction::OpenUrl(u) => format!("<{u}>"),
        GuiAction::Sound(s) => format!("~{}", s.name),
        a => format!("{a:?}"),
    });
    parts.collect::<Vec<_>>().join(" | ")
}

// 64 pixels per slot at 1920x1080, see the tests of the layout.
const V6: &str = "formspec_version[6]size[10,10]";
const V1: &str = "size[8,9]";

// ---- layout ----

#[test]
fn real_coordinates() {
    let mut t = T::new(&format!(
        "{V6}container[1,0.5]button[1,1;3,0.8;b;B]field[1,3;3,0.8;f;Label;x]container_end[]\
         dropdown[0,1;2;d;a,b;1]checkbox[1,5;c;Check]scrollbar[1,6;4,0.5;horizontal;s;0]\
         tabheader[0,0;1;t;a,b;1;true;false]tabheader[0,0;2,1;u;a,b;1;true;false]\
         image_button[2,2;1,1;x.png;i;]pwdfield[0,8;2,0.5;p;]textarea[0,8;2,1;a;;]"
    ));
    // (1 + 1) * 64, (0.5 + 1) * 64, 3 * 64, 0.8 * 64 = 51.2.
    assert_eq!(t.rect("b"), [128, 96, 192, 51]);
    assert_eq!(t.rect("f"), [128, 224, 192, 51]);
    // The height is one slot if it is missing.
    assert_eq!(t.rect("d"), [0, 64, 128, 64]);
    let width = FONTS.width(FONTS.default_font(), "Check".chars());
    let height = FONTS.line_height(FONTS.default_font()).max(17);
    let half = (height + 1) / 2;
    assert_eq!(t.rect("c"), [64, 320 - half, width + 17 + 7, half * 2]);
    assert_eq!(t.rect("s"), [64, 384, 256, 32]);
    // Tab headers are placed by their bottom; the width is that of the form.
    assert_eq!(t.rect("t"), [0, -64, 640, 64]);
    assert_eq!(t.rect("u"), [0, -64, 128, 64]);
    assert_eq!(t.rect("i"), [128, 128, 64, 64]);
    assert_eq!(t.rect("p"), [0, 512, 128, 32]);
    assert_eq!(t.rect("a"), [0, 512, 128, 64]);
    assert_eq!(t.m.problems(), [""; 0]);
    // Another screen: 800x600 leaves 720x540, 540/15 = 36 is less than the fixed 53.328,
    // and 540/10 = 54 is more.
    t.screen = UVec2::new(800, 600);
    t.tick();
    assert_eq!(t.rect("b"), [106, 79, 159, 42]);
}

#[test]
fn legacy_coordinates() {
    // Slot 64, spacing 80 x 73.846, padding 24, half button height 25.
    let t = T::new(&format!(
        "{V1}button[1,2;3,1;b;B]field[1,2;3,1;f;;]textarea[1,2;3,4;a;;]image_button[1,2;2,1;x;i;]\
         dropdown[1,2;3;d;a;1]table[1,2;3,4;t;;]tabheader[0,0;h;a,b;1]checkbox[1,2;c;]\
         pwdfield[1,2;3,1;p;]hypertext[1,2;3,4;y;]scrollbar[1,2;3,0.5;vertical;s;0]"
    ));
    // x = 24 + 80, y = 24 + 147.69 = 171, + 32 - 25; width 3 * 80 - 16.
    assert_eq!(t.rect("b"), [104, 178, 224, 50]);
    assert_eq!(t.rect("f"), [80, 154, 224, 50]);
    assert_eq!(t.rect("p"), [80, 154, 224, 50]);
    // y = 171 - 24 + 25, height 4 * 64 - 9.846.
    assert_eq!(t.rect("a"), [80, 172, 224, 246]);
    assert_eq!(t.rect("y"), [80, 172, 224, 246]);
    assert_eq!(t.rect("i"), [104, 171, 144, 64]);
    // The width of drop-down menus counts in vertical units: 3 * 73.846.
    assert_eq!(t.rect("d"), [104, 171, 221, 50]);
    assert_eq!(t.rect("t"), [104, 171, 240, 295]);
    assert_eq!(t.rect("s"), [104, 171, 240, 36]);
    assert_eq!(t.rect("h"), [0, -50, 672, 50]);
    assert_eq!(t.rect("c")[..2], [104, 171 + 32 - (FONTS.line_height(FONTS.default_font()).max(17) + 1) / 2]);
}

fn labels(t: &T) -> Vec<[i32; 4]> {
    let nodes = t.m.form.nodes.iter().filter(|n| matches!(n.kind, Kind::Label(_)));
    nodes.map(|n| [n.rel.min.x, n.rel.min.y, n.rel.width(), n.rel.height()]).collect()
}

#[test]
fn label_positions() {
    let w = |s: &str| FONTS.width(FONTS.default_font(), s.chars());
    // Centred at y = 2 * 64, half a slot between the lines.
    let t = T::new(&format!("{V6}label[1,2;ab\ncde]label[1,1;2,3;sized]"));
    assert_eq!(labels(&t), [[64, 96, w("ab"), 64], [64, 128, w("cde"), 64], [64, 64, 128, 192]]);
    // y = 24 + (2 + 7/30) * 73.846 = 188.9, then two fifths of 73.846 per line.
    let t = T::new(&format!("{V1}label[1,2;ab\ncde]"));
    assert_eq!(labels(&t), [[104, 163, w("ab"), 50], [104, 192, w("cde"), 50]]);
    let line = FONTS.line_height(FONTS.default_font());
    let t = T::new(&format!("{V6}vertlabel[1,2;abc]"));
    assert_eq!(labels(&t), [[32, 128, 64, line * 3]]);
    let t = T::new(&format!("{V1}vertlabel[1,2;abc]"));
    assert_eq!(labels(&t), [[104, 171 + 7, 15, line * 4]]);
}

#[test]
fn label_colors() {
    // With or without a size, a label has the colour of its style, and the text's own wins.
    for size in ["", "4,1;"] {
        let style = "style_type[label;textcolor=#323232]";
        let t = T::new(&format!("{V6}{style}label[1,1;{size}ab \u{1b}(c@#ff0000)cd]"));
        let colors: Vec<_> = t.draw().iter().filter_map(|c| match c {
            DrawCmd::Text { text, color, .. } if color.r() > 0 => Some((text.trim().to_string(), color.r())),
            _ => None,
        }).collect();
        assert_eq!(colors, [("ab".to_string(), 0x32), ("cd".to_string(), 0xff)], "{size:?}");
    }
}

#[test]
fn model_rotation() {
    // The first rotation is a turn from zero. Up to 60 degrees each way, 90 and more is the
    // other side.
    let pitch = |s: &str| {
        let t = T::new(&format!("{V6}model[1,1;2,2;m;mesh;a.png;{s},200]"));
        t.draw().iter().find_map(|c| match c {
            DrawCmd::Model { rotation, .. } => Some(*rotation),
            _ => None,
        }).unwrap()
    };
    for (given, shown) in [("-10", -10.0), ("45", 45.0), ("80", 60.0), ("100", -60.0), ("330", -30.0), ("-80", -60.0)] {
        assert_eq!(pitch(given), Vec2::new(shown, 200.0), "{given}");
    }
}

#[test]
fn inventory_lists() {
    let grid = |t: &T| {
        let n = &t.m.form.nodes[t.m.form.lists[0]];
        let Kind::Slots(g) = &n.kind else { panic!() };
        ([n.rel.min.x, n.rel.min.y, n.rel.width(), n.rel.height()], g.size, g.spacing)
    };
    // One and a quarter slots from one to the next: 7 * 80 + 64.
    let t = T::new(&format!("{V6}list[current_player;main;1,1;8,4;]"));
    assert_eq!(grid(&t), ([64, 64, 624, 304], IVec2::splat(64), Vec2::splat(80.0)));
    let t = T::new(&format!("{V6}style_type[list;size=0.5,2;spacing=0.25]list[current_player;main;1,1;2,2;]"));
    assert_eq!(grid(&t), ([64, 64, 80, 272], IVec2::new(32, 128), Vec2::new(48.0, 144.0)));
    // 24, 24 + 73.846 = 97; 3 * 73.846 + 64 = 285.5 from there.
    let t = T::new(&format!("{V1}list[current_player;main;0,1;8,4;]"));
    let (rect, size, spacing) = grid(&t);
    assert_eq!((rect, size, spacing.x), ([24, 97, 624, 285], IVec2::splat(64), 80.0));
}

#[test]
fn scroll_containers() {
    let mut t = T::new(
        "formspec_version[6]size[10,12]scroll_container[1,1;4,4;s;vertical;0.1;0.5]button[0,0;2,1;top;]button[0,9;2,1;end;]\
         scroll_container_end[]scrollbar[5,1;0.5,4;vertical;s;0]"
    );
    // Contents 10 slots and a half of padding, 4 visible: 6.5 / 0.1 steps.
    let bar = |t: &T| match &t.node("s").kind {
        Kind::Bar(b) => (b.min(), b.max(), b.pos(), b.page_size),
        _ => panic!(),
    };
    assert_eq!(bar(&t), (0, 65, 0, Some(10 * 64 + 32)));
    let form = t.m.form.nodes[ROOT].abs.min;
    assert_eq!(t.node("top").abs.min, form + 64);
    // What is out of sight cannot be clicked.
    let end = t.center("end");
    assert_eq!(sent(&t.click_at(end)), "");
    // The wheel over the contents turns the bar, which reports it.
    let pos = t.center("top");
    let moved = t.send(InputEvent::Wheel { pos, up: -1.0, shift: false });
    let (_, _, at, _) = bar(&t);
    assert!(at > 0);
    assert_eq!(sent(&moved), format!("s=CHG:{at}"));
    let offset = (at as f32 * -6.4) as i32;
    assert_eq!(t.node("top").abs.min, form + IVec2::new(64, 64 + offset));
    // With the tab key hidden elements come into view.
    t.m.show_focus = true;
    t.m.focus = t.m.form.nodes.iter().position(|n| n.abs == t.node("end").abs).unwrap();
    t.tick();
    let n = t.node("end");
    assert_eq!(n.abs, n.clip);
    assert_eq!(sent(&t.click("end")), format!("end= s=VAL:{}", bar(&t).2));
}

#[test]
fn legacy_drawing_order() {
    let elements = "label[0,0;l]image[0,0;1,1;i]box[0,0;1,1;red]button[0,0;1,1;b;]list[current_player;main;0,0;1,1;]";
    let order = |t: &T| -> Vec<i32> {
        let children = &t.m.form.nodes[ROOT].children;
        children.iter().filter_map(|c| Some(t.m.form.fields[t.m.form.nodes[*c].field?].priority)).collect()
    };
    let t = T::new(&format!("{V1}{elements}"));
    assert_eq!(order(&t), [-2, 0, 1, 3, 4]);
    let t = T::new(&format!("formspec_version[3]{V1}{elements}"));
    assert_eq!(order(&t), [4, 1, -2, 0, 3]);
}

// ---- header and prepend ----

#[test]
fn prepends() {
    let source = |formspec: &str| FormSource {
        name: "f".into(),
        formspec: formspec.into(),
        prepend: "bgcolor[#112233]button[1,2;3,1;p;]".into(),
        ..Default::default()
    };
    // The prepend uses legacy coordinates even in a form with real ones.
    let t = T::from(source(&format!("{V6}button[1,2;3,1;b;]")));
    assert_eq!(t.rect("b"), [64, 128, 192, 64]);
    assert_eq!(t.rect("p"), [104, 178, 224, 50]);
    assert_eq!(t.m.form.background, Some(ruanti_types::Color(0xFF11_2233)));
    let t = T::from(source(&format!("{V6}no_prepend[]button[1,2;3,1;b;]")));
    assert_eq!(t.m.value("p"), None);
    assert_eq!(t.m.form.background, Some(ruanti_types::Color(0x8C00_0000)));
}

#[test]
fn backgrounds() {
    let look = |s: &str| {
        let t = T::new(&format!("{V6}{s}"));
        (t.m.form.background.map(|c| c.0), t.m.form.fullscreen_background.map(|c| c.0))
    };
    let (normal, full) = (Some(0x8C00_0000), Some(0x8C00_0000));
    assert_eq!(look(""), (normal, None));
    assert_eq!(look("bgcolor[#010203]"), (Some(0xFF01_0203), None));
    assert_eq!(look("bgcolor[;true]"), (None, full));
    assert_eq!(look("bgcolor[;both;#040506]"), (normal, Some(0xFF04_0506)));
    assert_eq!(look("bgcolor[;neither]"), (None, None));
    // An automatic background follows the form: smaller by the offset with real
    // coordinates, larger by as many pixels with legacy ones.
    let backdrop = |s: &str| {
        let t = T::new(s);
        let r = t.m.rect();
        let found = t.draw().into_iter().find_map(|c| match c {
            DrawCmd::NineSlice { rect, middle, .. } => Some((rect.min - r.min, r.max - rect.max, middle)),
            _ => None,
        });
        found.unwrap()
    };
    let middle = Rect::new(Vec2::splat(4.0), Vec2::new(12.0, 28.0));
    let by = Vec2::new(32.0, 16.0);
    assert_eq!(backdrop(&format!("{V6}background9[0.5,0.25;0,0;b.png;true;4]")), (by, by, middle));
    let by = Vec2::new(-5.0, -3.0);
    assert_eq!(backdrop(&format!("{V1}background9[5,3;0,0;b.png;true;4]")), (by, by, middle));
}

#[test]
fn broken_forms() {
    let t = T::new(&format!(
        "{V6}button[1;2;b;]nonsense[1]list[current_player;main;0,0;-1,1;]container_end[]\
         scroll_container_end[]model[0,0;1,1;m;missing;t]label[]image_button[0,0;1,1;a;b;c;d]"
    ));
    assert_eq!(t.m.problems().len(), 8, "{:?}", t.m.problems());
    for s in ["", "]", "[", "size[", "size[]", "size[1]", "size[nan,inf]", "\\", "size[1e30,1e30]button[1e30,0;1e30,1;a;]",
        "size[5,5]container[1,1]", "size[1,1]scroll_container[0,0;1,1;a;vertical]", "field[a;b;c]field[]",
        "size[0,0]list[current_player;main;0,0;99999,99999;]", "size[5,5]table[0,0;1,1;t;a,b,c;99]textlist[0,0;0,0;;,;-5]"]
    {
        let mut t = T::new(s);
        t.click_at(IVec2::new(960, 540));
        t.press(Key::Tab);
        t.press(Key::Down);
        t.draw();
    }
    let deep = "scroll_container[0,0;9,9;s;vertical]".repeat(100_000);
    T::new(&format!("{V6}{deep}")).draw();
}

// ---- submissions ----

#[test]
fn buttons() {
    let mut t = T::new(&format!(
        "{V6}style[b;sound=click]button[0,0;1,1;b;La\\;bel]button[1,0;1,1;c;C]field[0,2;3,1;f;;te\\]xt]\
         button_url[2,0;1,1;u;U;https://a]button_exit[3,0;1,1;e;E]button_url_exit[4,0;1,1;v;V;https://b]"
    ));
    // Only the button that was pressed is in the fields.
    assert_eq!(sent(&t.click("b")), "~click | b=La;bel f=te]xt");
    assert_eq!(sent(&t.click("u")), "<https://a> | f=te]xt u=U");
    assert_eq!(sent(&t.click("e")), "e=E f=te]xt quit=true | !");
    assert!(t.m.is_closed());
    assert_eq!(sent(&t.click("b")), "");
    let mut t = T::new(&format!("{V6}allow_close[false]button_url_exit[4,0;1,1;v;V;https://b]"));
    assert_eq!(sent(&t.click("v")), "<https://b> | quit=true v=V | !", "exit buttons always close");
    let mut t = T::new(&format!(
        "{V6}image_button[0,0;1,1;a.png;i;L]image_button_exit[1,0;1,1;a.png;x;]item_image_button[2,0;1,1;stone;s;S]"
    ));
    assert_eq!(sent(&t.click("i")), "i=L");
    assert_eq!(sent(&t.click("s")), "s=S");
    assert_eq!(sent(&t.click("x")), "quit=true x= | !");
}

#[test]
fn check_boxes_and_tabs() {
    let mut t = T::new(&format!(
        "{V6}checkbox[1,1;c;Check;true]checkbox[1,3;d;D]tabheader[0,0;1;t;a,b,c;2;false;true]field[0,5;1,1;f;;]"
    ));
    // Neither is sent with anything else.
    assert_eq!(sent(&t.click("c")), "c=false f=");
    assert_eq!(sent(&t.click("c")), "c=true f=");
    assert_eq!(sent(&t.click("d")), "d=true f=");
    let r = t.node("t").abs;
    assert_eq!(sent(&t.click_at(r.min + 10)), "f= t=1");
    let tab = |shift| InputEvent::Key(KeyEvent { ctrl: true, shift, ..KeyEvent::press(Key::Tab) });
    assert_eq!(sent(&t.send(tab(false))), "f= t=2");
    assert_eq!(sent(&t.send(tab(true))), "f= t=1");
    assert_eq!(sent(&t.send(tab(true))), "f= t=3");
}

#[test]
fn drop_down_menus() {
    let mut t = T::new(&format!(
        "{V6}dropdown[1,1;3,1;d;one,t\\,wo,three;2]dropdown[1,5;3,1;i;a,b;1;true]button[5,5;1,1;b;B]"
    ));
    assert_eq!(sent(&t.click("b")), "b=B d=t,wo i=1");
    t.click("d");
    // The list is under the menu; the first row is chosen. The other menu is not sent.
    let r = t.node("d").abs;
    assert_eq!(sent(&t.click_at(IVec2::new(r.min.x + 10, r.max.y + 5))), "d=one");
    t.click("i");
    t.press(Key::Down);
    let done = t.press(Key::Enter);
    assert_eq!(sent(&done), "i=2");
    // The first escape goes to the form even with an open list.
    t.click("i");
    assert_eq!(sent(&t.press(Key::Escape)), "quit=true | !");
}

#[test]
fn tables_and_lists() {
    let mut t = T::new(&format!(
        "{V6}tablecolumns[text;text]table[0,0;4,4;t;a,b,c,d;1]textlist[5,0;4,4;l;x,y,z;2]button[0,8;1,1;b;B]"
    ));
    let row = |t: &T, name: &str, n: i32| t.node(name).abs.min + IVec2::new(8, n * 19 + 8);
    let p = row(&t, "t", 1);
    assert_eq!(sent(&t.click_at(p)), "t=CHG:2:1");
    // The second press in time is a double click.
    t.now += 100;
    let twice = t.down(p, MouseButton::Left, false);
    assert!(sent(&twice).ends_with("t=DCL:2:1"), "{}", sent(&twice));
    t.up(p, MouseButton::Left, false);
    let p = row(&t, "l", 0);
    assert_eq!(sent(&t.click_at(p)), "l=CHG:1");
    assert_eq!(sent(&t.click("b")), "b=B");
    // The selection outlives an update of the same form, and that is not sent.
    let old = t.m.source().formspec.clone();
    t.m.update(&old.replace(";1]textlist", ";]textlist").replace(";2]button", ";0]label[0,0;x]button"));
    assert_eq!(sent(&t.tick()), "");
    let selected = |t: &T, n: &str| match &t.node(n).kind {
        Kind::Table(x) => x.selected(),
        _ => panic!(),
    };
    assert_eq!((selected(&t, "t"), selected(&t, "l")), (2, 1));
    // Another form starts anew.
    let mut other = t.m.source().clone();
    other.name = "g".into();
    other.formspec += "label[0,0;y]";
    t.m.show(other);
    t.tick();
    assert_eq!((selected(&t, "t"), selected(&t, "l")), (0, 0));
}

#[test]
fn scroll_bars_and_animations() {
    let mut t = T::new(&format!(
        "{V6}scrollbaroptions[min=10;max=20;smallstep=2;arrows=show]scrollbar[0,0;4,0.5;horizontal;s;12]\
         animated_image[0,2;1,1;a;x.png;4;100;2]animated_image[0,2;1,1;;y.png;4;100]button[5,5;1,1;b;B]"
    ));
    assert_eq!(sent(&t.click("b")), "=1 a=2 b=B s=VAL:12");
    // The arrow at the right end.
    let r = t.node("s").abs;
    t.down(r.max - 8, MouseButton::Left, false);
    assert_eq!(sent(&t.tick()), "=1 a=2 s=CHG:14");
    t.up(r.max - 8, MouseButton::Left, false);
    // 1000 ms on from the second of four frames, then two more.
    assert_eq!(t.m.value("a").unwrap(), "4");
    t.now += 200;
    t.tick();
    assert_eq!(t.m.value("a").unwrap(), "2");
}

#[test]
fn text_fields() {
    let mut t = T::new(&format!(
        "{V6}field[0,1;3,1;f;F;abc]field[0,3;3,1;g;;]field_close_on_enter[g;false]pwdfield[0,5;3,1;p;P]\
         textarea[5,1;3,3;a;;two\nlines]textarea[5,5;3,3;;read only;]"
    ));
    // The first empty field gets the keyboard.
    assert_eq!(t.focused(), "g");
    t.send(InputEvent::Text("héy".into()));
    let all = "a=two\nlines f=abc g=héy";
    assert_eq!(sent(&t.press(Key::Enter)), format!("{all} key_enter=true key_enter_field=g p="));
    t.click("p");
    t.send(InputEvent::Text("secret".into()));
    assert!(t.texts().contains(&"******".to_owned()), "{:?}", t.texts());
    assert!(t.texts().contains(&"read only".to_owned()));
    assert_eq!(
        sent(&t.press(Key::Enter)),
        format!("{all} key_enter=true key_enter_field=p p=secret quit=true | !")
    );
}

#[test]
fn composing_text() {
    let fields = "field[0,1;5,1;f;;ab]pwdfield[0,3;5,1;p;]button[0,5;2,1;b;B]textarea[6,1;3,3;;;read only]";
    let mut t = T::new(&format!("{V6}{fields}set_focus[f;true]"));
    t.click("f");
    t.press(Key::End);
    let start = t.m.caret(&t.view()).unwrap();
    assert!(!start.password && start.height > 0);
    // It is shown at the cursor and underlined, but not part of the text.
    let fills = t.draw().iter().filter(|c| matches!(c, DrawCmd::Fill { .. })).count();
    t.send(InputEvent::Compose("にほ".into()));
    t.send(InputEvent::Compose("にほん".into()));
    assert!(t.texts().contains(&"abにほん".to_owned()), "{:?}", t.texts());
    assert_eq!(t.draw().iter().filter(|c| matches!(c, DrawCmd::Fill { .. })).count(), fills + 1);
    assert_eq!(t.m.value("f").as_deref(), Some("ab"));
    // The list of choices stays where it opened.
    assert_eq!(t.m.caret(&t.view()), Some(start.clone()));
    t.send(InputEvent::Compose(String::new()));
    t.send(InputEvent::Text("日本".into()));
    assert_eq!(t.m.value("f").as_deref(), Some("ab日本"));
    let after = t.m.caret(&t.view()).unwrap();
    assert!(after.min.x > start.min.x && after.min.y == start.min.y);
    // Nobody may read a password over the shoulder.
    t.click("p");
    assert!(t.m.caret(&t.view()).unwrap().password);
    t.send(InputEvent::Compose("´".into()));
    assert!(t.texts().contains(&"*".to_owned()), "{:?}", t.texts());
    t.press(Key::Tab);
    assert_eq!(t.focused(), "b");
    assert_eq!(t.m.caret(&t.view()), None);
    assert!(!t.texts().contains(&"*".to_owned()));
}

#[test]
fn clipboard() {
    let mut t = T::new(&format!("{V6}field[0,1;3,1;f;F;abc]"));
    let ctrl = |key| InputEvent::Key(KeyEvent { ctrl: true, ..KeyEvent::press(key) });
    t.send(ctrl(Key::A));
    assert_eq!(t.send(ctrl(Key::C)), [GuiAction::Copy("abc".into())]);
    assert_eq!(t.send(ctrl(Key::V)), [GuiAction::RequestPaste]);
    t.send(InputEvent::Paste("xyz".into()));
    assert_eq!(t.m.value("f").unwrap(), "xyz");
}

#[test]
fn hypertext_links() {
    let mut t = T::new(&format!(
        "{V6}style[h;sound=s]hypertext[0,0;5,5;h;<action name=go url=https://c>Link</action>]field[0,8;1,1;f;;]"
    ));
    let p = t.node("h").abs.min + 10;
    assert_eq!(sent(&t.click_at(p)), "~s | f= h=action:go | <https://c>");
    assert_eq!(t.m.cursor(), Cursor::Hand);
}

#[test]
fn key_buttons() {
    let mut t = T::new(&format!("{V6}button_key[0,0;3,1;k;SYSTEM_SCANCODE_26]"));
    t.click("k");
    assert!(t.texts().contains(&"Press Button".to_owned()));
    let key = |pressed| KeyEvent { pressed, symbol: "SYSTEM_SCANCODE_4".into(), ..Default::default() };
    t.send(InputEvent::Key(key(true)));
    assert_eq!(sent(&t.send(InputEvent::Key(key(false)))), "k=SYSTEM_SCANCODE_4");
}

#[test]
fn form_keys_and_closing() {
    let form = |s: &str| T::new(&format!("{V6}field[0,1;3,1;;Just a label;]button[0,0;1,1;b;B]{s}"));
    // Nothing but `quit` when closing without submitting.
    assert_eq!(sent(&form("textarea[0,2;1,1;a;;x]").press(Key::Escape)), "quit=true | !");
    assert_eq!(sent(&form("").press(Key::Up)), "key_up=true");
    assert_eq!(sent(&form("").press(Key::Down)), "key_down=true");
    // A focused button takes the enter key.
    assert_eq!(sent(&form("").press(Key::Enter)), "b=B");
    let mut t = form("checkbox[5,5;c;C]");
    t.click("c");
    assert_eq!(sent(&t.press(Key::Enter)), "key_enter=true quit=true | !");
    let bound = |binding| InputEvent::Key(KeyEvent { binding: Some(binding), ..KeyEvent::press(Key::Other) });
    assert_eq!(sent(&form("").send(bound(Binding::Inventory))), "quit=true | !");
    assert_eq!(sent(&form("").send(bound(Binding::Pause))), "quit=true | !");
    assert_eq!(form("").send(bound(Binding::Screenshot)), [GuiAction::Screenshot]);
    // Forms that must stay open only tell that somebody tried.
    let mut t = form("allow_close[false]");
    assert_eq!(sent(&t.press(Key::Escape)), "try_quit=true");
    assert!(!t.m.is_closed());
    // Clicking next to the form is like escape.
    let mut t = form("");
    assert_eq!(sent(&t.click_at(IVec2::new(3, 3))), "quit=true | !");
    let mut t = form("");
    t.down(IVec2::new(3, 3), MouseButton::Left, false);
    t.now += 500;
    assert_eq!(sent(&t.up(IVec2::new(3, 3), MouseButton::Left, false)), "", "too slow");
}

#[test]
fn sizeless_forms() {
    let mut t = T::new("field[a;First;x]field[b;Second;${text}]");
    // 580 wide; fields 300 wide, 60 apart, starting at 120.
    let height = (f64::from(FONTS.line_height(FONTS.default_font())) * 0.875) as i32 * 2;
    assert_eq!(t.rect("a"), [140, 120, 300, height]);
    assert_eq!(t.rect("b"), [140, 180, 300, height]);
    assert_eq!(t.m.rect(), Rect::new(Vec2::new(670.0, 390.0), Vec2::new(1250.0, 780.0)));
    let proceed = &t.m.form.nodes[t.m.form.proceed.unwrap()];
    assert_eq!((proceed.rel.min, proceed.rel.width()), (IVec2::new(220, 240), 140));
    let p = proceed.abs.center();
    assert_eq!(sent(&t.click_at(p)), "a=x b=${text} quit=true | !");
}

#[test]
fn node_forms() {
    let mut t = T::from(FormSource {
        formspec: "size[8,9]field[1,1;3,1;text;T;${infotext}]list[context;main;0,3;1,1;]".into(),
        location: Some(InventoryLocation::NodeMeta(I16Vec3::new(1, 2, 3))),
        ..Default::default()
    });
    assert_eq!(t.m.value("text").unwrap(), "from the node");
    let Kind::Slots(g) = &t.m.form.nodes[t.m.form.lists[0]].kind else { panic!() };
    assert_eq!(g.at, InventoryLocation::NodeMeta(I16Vec3::new(1, 2, 3)));
    // Typed text is lost when the form changes, as the reference has it.
    t.click("text");
    t.send(InputEvent::Text("x".into()));
    t.m.update("size[8,9]field[1,1;3,1;text;T;new]");
    t.tick();
    assert_eq!((t.m.value("text").unwrap().as_str(), t.focused()), ("new", "text"));
}

// ---- focus ----

#[test]
fn focus() {
    let focused = |s: &str| T::new(&format!("{V6}{s}")).focused().to_owned();
    let all = "button[0,0;1,1;b;]button[1,0;1,1;c;]textlist[3,0;1,1;t;a]field[4,0;1,1;f;;x]field[5,0;1,1;g;;]";
    assert_eq!(focused(all), "g");
    assert_eq!(focused(&all.replace("field[5,0;1,1;g;;]", "")), "f");
    assert_eq!(focused("button[0,0;1,1;b;]button[1,0;1,1;c;]textlist[3,0;1,1;t;a]"), "t");
    assert_eq!(focused("button[0,0;1,1;b;]button[1,0;1,1;c;]label[0,0;x]"), "c");
    assert_eq!(focused("checkbox[0,0;b;]"), "");
    // It has to come before the element.
    assert_eq!(focused(&format!("set_focus[b]{all}")), "b");
    assert_eq!(focused(&format!("{all}set_focus[b]")), "g");
    let mut t = T::new(&format!("{V6}set_focus[b]{all}checkbox[0,5;d;]"));
    for want in ["c", "t", "f", "g", "d", "b"] {
        t.press(Key::Tab);
        assert_eq!(t.focused(), want);
    }
    t.send(InputEvent::Key(KeyEvent { shift: true, ..KeyEvent::press(Key::Tab) }));
    assert_eq!(t.focused(), "d");
    // Without force only a new form moves the focus; so does the screen size.
    let s = t.m.source().formspec.clone();
    t.m.update(&format!("{s}label[0,0;x]"));
    t.tick();
    assert_eq!(t.focused(), "d");
    t.m.update(&s.replace("set_focus[b]", "set_focus[b;true]"));
    t.tick();
    assert_eq!(t.focused(), "b");
    t.press(Key::Tab);
    t.screen = UVec2::new(1000, 1000);
    t.tick();
    assert_eq!(t.focused(), "c");
}

#[test]
fn presets() {
    let pause = preset::PauseMenu { info: "v[1]", exit_to_os: true, ..Default::default() };
    let mut t = T::from(pause.source());
    assert_eq!(t.m.problems(), [""; 0]);
    assert_eq!(sent(&t.click("btn_settings")), "btn_settings=Settings");
    assert_eq!(sent(&t.click("btn_exit_menu")), "btn_exit_menu=Exit to Menu quit=true | !");
    let mut m = FormMenu::new(preset::PauseMenu { singleplayer: true, ..pause }.source());
    m.focus_on("btn_continue");
    t.m = m;
    t.tick();
    assert_eq!(t.focused(), "btn_continue");
    let mut t = T::from(preset::death_screen(""));
    assert_eq!(sent(&t.press(Key::Enter)), "btn_respawn=Respawn quit=true | !");
}

// ---- tooltips ----

#[test]
fn tooltips() {
    let mut t = T::new(&format!(
        "{V6}button[1,1;1,1;b;]tooltip[b;Of the button]tooltip[3,3;1,1;Of the area]button[5,5;1,1;h;]\
         hypertip[h;;10;x;<b>Rich</b>]hypertip[7,7;1,1;1,1;10;y;Fixed]"
    ));
    let p = t.center("b");
    t.move_to(p, false);
    t.tick();
    assert_eq!(t.texts(), [""; 0]);
    t.now += 399;
    t.tick();
    assert_eq!(t.texts(), [""; 0]);
    t.now += 1;
    t.tick();
    assert_eq!(t.texts(), ["Of the button"]);
    let origin = t.m.form.nodes[ROOT].abs.min;
    t.move_to(origin + 3 * 64 + 5, false);
    t.tick();
    assert_eq!(t.texts(), ["Of the area"]);
    t.move_to(origin + 5 * 64 + 5, false);
    t.tick();
    t.now += 400;
    t.tick();
    assert_eq!(t.texts(), ["Rich"]);
    t.move_to(origin + 7 * 64 + 5, false);
    t.tick();
    assert_eq!(t.texts(), ["Fixed"]);
}

// ---- inventories ----

const SLOTS: &str = "formspec_version[6]size[10,10]list[current_player;main;0,0;4,2;]\
                     list[current_player;chest;0,5;4,1;]listring[]";

fn slots(main: &[&str], chest: &[&str]) -> T {
    let mut t = T::new(SLOTS);
    let list = |name: &str, n: usize, items: &[&str]| {
        let mut items: Vec<ItemStack> = items.iter().map(|s| stack(s)).collect();
        items.resize(n, ItemStack::default());
        InventoryList { name: name.into(), width: 0, items }
    };
    let lists = vec![list("main", 8, main), list("chest", 4, chest)];
    t.ctx.inventories.insert(PLAYER, Inventory { lists });
    t.tick();
    t
}

/// The middle of slot `i` of the main list, or of the other one from 100 on.
fn slot(t: &T, i: i32) -> IVec2 {
    let (row, i) = if i >= 100 { (320, i - 100) } else { (80 * (i / 4), i % 4) };
    t.m.form.nodes[ROOT].abs.min + IVec2::new(i * 80 + 32, row + 32)
}

fn contents(t: &T, list: &str) -> String {
    let l = t.ctx.inventories[&PLAYER].list(list).unwrap();
    let show = |s: &ItemStack| if s.is_empty() { "-".into() } else { format!("{}{}", &s.name[..1], s.count) };
    l.items.iter().map(show).collect::<Vec<String>>().join(" ")
}

/// Inventory actions in the form they are sent in.
fn wire(actions: &[GuiAction]) -> Vec<String> {
    let text = |a: &GuiAction| {
        let GuiAction::Inventory(a) = a else { return format!("{a:?}") };
        String::from_utf8(ruanti_proto::ToServer::InventoryAction(a.clone()).build(48).1).unwrap()
    };
    actions.iter().map(text).collect()
}

use MouseButton::{Left, Middle, Right};

impl T {
    fn slot_click(&mut self, i: i32, button: MouseButton, shift: bool) -> Vec<GuiAction> {
        self.now += 1000;
        let p = slot(self, i);
        let mut out = self.move_to(p, shift);
        out.extend(self.down(p, button, shift));
        out.extend(self.up(p, button, shift));
        out
    }
    fn hand(&self) -> u16 {
        self.m.hand.selected.as_ref().map_or(0, |_| self.m.hand.amount)
    }
}

#[test]
fn moving_items() {
    let mut t = slots(&["stone 10", "dirt 5"], &[]);
    // Taking something up is not sent, putting it down is.
    assert!(t.slot_click(0, Left, false).is_empty());
    assert_eq!(t.hand(), 10);
    assert_eq!(wire(&t.slot_click(3, Left, false)), ["Move 10 current_player main 0 current_player main 3"]);
    assert_eq!((t.hand(), contents(&t, "main")), (0, "- d5 - s10 - - - -".into()));
    // The right button takes half, rounded up, and puts down one at a time.
    t.slot_click(1, Right, false);
    assert_eq!(t.hand(), 3);
    assert_eq!(wire(&t.slot_click(0, Right, false)), ["Move 1 current_player main 1 current_player main 0"]);
    assert_eq!(t.hand(), 2);
    // Back into the slot it came from: nothing to send.
    assert!(t.slot_click(1, Left, false).is_empty());
    assert_eq!((t.hand(), contents(&t, "main")), (0, "d1 d4 - s10 - - - -".into()));
    // A different item is swapped and then in the hand.
    t.slot_click(1, Left, false);
    assert_eq!(wire(&t.slot_click(3, Left, false)), ["Move 4 current_player main 1 current_player main 3"]);
    t.tick();
    assert_eq!((t.hand(), contents(&t, "main")), (10, "d1 s10 - d4 - - - -".into()));
    // The middle button takes ten.
    let mut t = slots(&["stone 40"], &[]);
    t.slot_click(0, Middle, false);
    assert_eq!(t.hand(), 10);
    let p = slot(&t, 0);
    t.send(InputEvent::Wheel { pos: p, up: -1.0, shift: false });
    assert_eq!(t.hand(), 11, "the wheel takes one more");
    let p = slot(&t, 1);
    let one = t.send(InputEvent::Wheel { pos: p, up: 1.0, shift: false });
    assert_eq!(wire(&one), ["Move 1 current_player main 0 current_player main 1"]);
}

#[test]
fn dragging_and_dropping() {
    let mut t = slots(&["stone 10"], &[]);
    let (a, b) = (slot(&t, 0), slot(&t, 5));
    t.down(a, Left, false);
    t.move_to(b, false);
    assert_eq!(wire(&t.up(b, Left, false)), ["Move 10 current_player main 0 current_player main 5"]);
    // Outside of the form it is dropped, and the form stays open.
    t.down(b, Left, false);
    t.move_to(IVec2::new(3, 3), false);
    assert_eq!(wire(&t.up(IVec2::new(3, 3), Left, false)), ["Drop 10 current_player main 5"]);
    let mut t = slots(&["stone 10"], &[]);
    t.slot_click(0, Left, false);
    t.down(IVec2::new(3, 3), Right, false);
    let one = t.up(IVec2::new(3, 3), Right, false);
    assert!(one.is_empty() && t.hand() == 9 && !t.m.is_closed());
}

#[test]
fn spreading_items() {
    let mut t = slots(&["stone 10", "stone 98"], &[]);
    t.slot_click(0, Left, false);
    t.now += 1000;
    let p = |t: &T, i| slot(t, i);
    let (a, b, c) = (p(&t, 1), p(&t, 2), p(&t, 3));
    t.move_to(a, false);
    t.down(a, Left, false);
    assert!(t.m.holds_inventory());
    for q in [b, c] {
        assert!(t.move_to(q, false).is_empty());
    }
    // 10 / 3 each; only one fits on the 98, the rest stays in the hand.
    assert_eq!(t.hand(), 10 - 1 - 3 - 3);
    let drawn: Vec<u16> = t.draw().iter().filter_map(|c| match c {
        DrawCmd::Item { stack, .. } => Some(stack.count),
        _ => None,
    }).collect();
    assert_eq!(drawn, [99, 3, 3, 3], "what the slots will hold, and the hand");
    assert_eq!(wire(&t.up(c, Left, false)), [
        "Move 1 current_player main 0 current_player main 1",
        "Move 3 current_player main 0 current_player main 2",
        "Move 3 current_player main 0 current_player main 3",
    ]);
    assert_eq!((t.hand(), contents(&t, "main")), (3, "s3 s99 s3 s3 - - - -".into()));
    // Dragging with the right button puts one into each slot.
    let mut t = slots(&["stone 10"], &[]);
    t.slot_click(0, Left, false);
    let (a, b) = (p(&t, 1), p(&t, 2));
    let mut out = t.down(a, Right, false);
    out.extend(t.move_to(b, false));
    out.extend(t.up(b, Right, false));
    assert_eq!(contents(&t, "main"), "s8 s1 s1 - - - - -");
    assert_eq!((out.len(), t.hand()), (2, 8));
}

#[test]
fn shift_and_double_clicks() {
    let mut t = slots(&["stone 10", "stone 20", "dirt 5", "stone 3"], &["stone 1"]);
    assert_eq!(wire(&t.slot_click(2, Left, true)), ["MoveSomewhere 5 current_player main 2 current_player chest"]);
    assert_eq!(wire(&t.slot_click(0, Right, true)), ["MoveSomewhere 1 current_player main 0 current_player chest"]);
    // From the last list of the ring back to the first.
    assert_eq!(wire(&t.slot_click(100, Left, true)), ["MoveSomewhere 2 current_player chest 0 current_player main"]);
    // The second click of a double click collects the rest of the list.
    let mut t = slots(&["stone 10", "stone 20", "dirt 5", "stone 3"], &[]);
    let p = slot(&t, 0);
    t.down(p, Left, false);
    t.up(p, Left, false);
    t.now += 100;
    let all = t.down(p, Left, false);
    assert_eq!(wire(&all), [
        "Move 20 current_player main 1 current_player main 0",
        "Move 3 current_player main 3 current_player main 0",
    ]);
    t.up(p, Left, false);
    assert_eq!((t.hand(), contents(&t, "main")), (33, "s33 - d5 - - - - -".into()));
    // Shift-click with something in the hand moves everything like it.
    let mut t = slots(&["stone 10", "stone 20", "dirt 5", "stone 3"], &[]);
    t.slot_click(0, Left, false);
    assert_eq!(wire(&t.slot_click(1, Left, true)), [
        "MoveSomewhere 20 current_player main 1 current_player chest",
        "MoveSomewhere 3 current_player main 3 current_player chest",
    ]);
}

#[test]
fn crafting() {
    let mut t = T::new(&format!("{V6}list[current_player;craftpreview;0,0;1,1;]list[current_player;craft;0,2;1,1;]\
        list[current_player;main;0,5;4,1;]listring[current_player;main]listring[current_player;craft]"));
    let list = |name: &str, items: &[&str]| {
        InventoryList { name: name.into(), width: 0, items: items.iter().map(|s| stack(s)).collect() }
    };
    let lists = vec![list("craftpreview", &["stone 4"]), list("craftresult", &[""]), list("craft", &["dirt"]),
        list("main", &["", "", "", ""])];
    t.ctx.inventories.insert(PLAYER, Inventory { lists });
    let craft = |t: &mut T, button, shift| wire(&t.slot_click(0, button, shift));
    assert_eq!(craft(&mut t, Left, false), ["Craft 1 current_player "]);
    assert_eq!(craft(&mut t, Middle, false), ["Craft 10 current_player "]);
    // The result goes into the hand by itself.
    let result = |t: &mut T, s: &str| {
        t.ctx.inventories.get_mut(&PLAYER).unwrap().list_mut("craftresult").unwrap().items[0] = stack(s);
    };
    result(&mut t, "stone 4");
    t.tick();
    assert_eq!(t.hand(), 4);
    result(&mut t, "stone 8");
    t.tick();
    assert_eq!(t.hand(), 8);
    result(&mut t, "");
    t.tick();
    assert_eq!(t.hand(), 0);
    // With shift as many as fit into one stack, and on to the list after `craft`.
    assert_eq!(craft(&mut t, Left, true), ["Craft 99 current_player "]);
    result(&mut t, "stone 8");
    assert_eq!(wire(&t.tick()), ["MoveSomewhere 8 current_player craftresult 0 current_player main"]);
}

#[test]
fn item_tooltips_and_looks() {
    let mut t = slots(&["stone 10"], &[]);
    t.settings.tooltip_append_itemname = true;
    let p = slot(&t, 0);
    t.move_to(p, false);
    assert_eq!(t.texts(), ["10", "A stone", "[stone]"]);
    t.down(p, Left, false);
    // The slot looks empty while its items are in the hand.
    assert_eq!(t.texts(), ["10"]);
    let kinds: Vec<_> = t.draw().iter().filter_map(|c| match c {
        DrawCmd::Item { rotation, .. } => Some(*rotation),
        _ => None,
    }).collect();
    assert_eq!(kinds, [ruanti_types::ItemRotation::Dragged]);
    let fills = |s: &str| {
        let mut t = T::new(&format!("{V6}{s}list[current_player;main;1,1;1,1;]"));
        t.ctx.inventories = slots(&["stone"], &[]).ctx.inventories;
        t.draw().iter().filter(|c| matches!(c, DrawCmd::Fill { .. })).count()
    };
    assert_eq!(fills("listcolors[red;blue;green]") - fills("listcolors[red;blue]"), 4, "a border");
}

#[test]
fn fingers() {
    let mut t = slots(&["stone 10", "stone 20"], &["dirt 5"]);
    t.settings.touch = true;
    let tap = |t: &mut T, i: i32, after: u64, off: i32| {
        t.now += after;
        let p = slot(t, i) + off;
        let mut out = t.move_to(p, false);
        out.extend(t.down(p, Left, false));
        out.extend(t.up(p, Left, false));
        wire(&out)
    };
    // The name of what is held, above the finger.
    assert!(tap(&mut t, 0, 1000, 0).is_empty());
    assert_eq!((t.hand(), t.texts()), (10, vec!["20".into(), "5".into(), "A stone".into(), "10".into()]));
    // The second tap sends it to the other list, though it is not in quite the same place.
    assert_eq!(tap(&mut t, 0, 200, 12), ["MoveSomewhere 10 current_player main 0 current_player chest"]);
    assert_eq!((t.hand(), contents(&t, "chest")), (0, "d5 s10 - -".into()));
    // And back.
    tap(&mut t, 100, 1000, 0);
    assert_eq!(tap(&mut t, 100, 200, 0), ["MoveSomewhere 5 current_player chest 0 current_player main"]);
    // Slow taps take up and put back.
    tap(&mut t, 1, 1000, 0);
    assert!(tap(&mut t, 1, 1000, 0).is_empty());
    assert_eq!((t.hand(), contents(&t, "main")), (0, "d5 s20 - - - - - -".into()));
    // Two quick taps to put something down only do that.
    tap(&mut t, 1, 1000, 0);
    assert_eq!(tap(&mut t, 3, 1000, 0), ["Move 20 current_player main 1 current_player main 3"]);
    assert!(tap(&mut t, 3, 200, 0).is_empty());
}

// ---- real forms ----

/// Open, draw and use every form in a file made by `tools/dump_forms`.
fn try_forms(text: &str) -> usize {
    let mut forms = vec![];
    for part in text.strip_prefix("===== ").unwrap_or(text).split("\n===== ") {
        let (name, form) = part.split_once('\n').unwrap_or((part, ""));
        forms.push((name, form.strip_suffix('\n').unwrap_or(form)));
    }
    let prepend = forms.iter().find(|f| f.0 == "PREPEND").map_or("", |f| f.1);
    for (name, form) in &forms {
        let inventories = slots(&["stone 10", "dirt 5"], &["stone"]).ctx.inventories;
        let mut t = T::from(FormSource {
            name: (*name).to_owned(),
            formspec: (*form).to_owned(),
            prepend: prepend.to_owned(),
            location: Some(PLAYER),
        });
        t.ctx.inventories = inventories;
        assert_eq!(t.m.problems(), [""; 0], "{name}: {form}");
        assert!(t.m.form.nodes.len() > 2, "{name} is empty: {form}");
        t.tick();
        assert!(!t.draw().is_empty());
        for i in 0..t.m.form.nodes.len() {
            let Some(n) = t.m.form.nodes.get(i) else { break };
            let p = n.clip.center();
            t.click_at(p);
            t.tick();
            t.draw();
            if t.m.is_closed() {
                break;
            }
        }
    }
    forms.len()
}

#[test]
fn devtest_forms() {
    assert_eq!(try_forms(include_str!("../../tests/data/devtest_forms.txt")), 34);
}

/// Forms of other games are not kept here; see `tools/dump_forms`.
#[test]
fn forms_of_other_games() {
    if let Ok(path) = std::env::var("RUANTI_FORMS") {
        assert!(try_forms(&std::fs::read_to_string(path).unwrap()) > 0);
    }
}

/// Damaged forms must neither panic nor take forever.
#[test]
fn damaged_forms() {
    let text = include_str!("../../tests/data/devtest_forms.txt");
    let forms: Vec<Vec<char>> = text.split("\n===== ").map(|f| f.chars().take(6000).collect()).collect();
    let mut seed = 1u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let junk = ["-", "99999999999", "nan", "[", "]", ";", ",", "\\", "\u{1b}", "\u{1b}(T@a)", "e38", "", "0", "é", "<", ">", "="];
    let rounds = std::env::var("RUANTI_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(300);
    for round in 0..rounds {
        let mut form = forms[round % forms.len()].clone();
        for _ in 0..1 + random(12) {
            let at = random(form.len());
            let end = (at + random(6)).min(form.len());
            form.splice(at..end, junk[random(junk.len())].chars());
        }
        let form: String = form.into_iter().collect();
        let mut t = T::new(form.split_once('\n').unwrap_or_default().1);
        for _ in 0..4 {
            let p = IVec2::new(random(1920) as i32, random(1080) as i32);
            t.click_at(p);
            t.send(InputEvent::Wheel { pos: p, up: -1.0, shift: false });
            t.press([Key::Tab, Key::Down, Key::End, Key::PageDown, Key::Delete][random(5)]);
            t.send(InputEvent::Text("a".into()));
            t.tick();
        }
        t.draw();
    }
}
