use super::*;
use crate::ctx::{GuiAction, GuiContext, GuiSettings, View};
use crate::event::{InputEvent, Key, KeyEvent, MouseButton};
use crate::paint::TextureSizes;
use crate::widgets::testing::FONTS;
use ruanti_types::{DrawCmd, DrawList, IVec2, Inventory, InventoryLocation, ItemDefs, UVec2};
use std::collections::BTreeSet;

fn rows(buffer: &ChatBuffer) -> Vec<String> {
    (0..buffer.rows())
        .map(|r| {
            let mut s = String::new();
            for f in buffer.line(r).map_or(&[][..], |l| &l.fragments) {
                while s.chars().count() < f.column {
                    s.push(' ');
                }
                s += &f.text.text();
            }
            s
        })
        .collect()
}

fn buffer(cols: usize, rows: usize, messages: &[&str]) -> ChatBuffer {
    let mut chat = Chat::new();
    chat.console.reformat(cols, rows);
    for m in messages {
        chat.add_message(m, None, 0);
    }
    chat.console
}

#[test]
fn wrapping_at_words_with_indentation() {
    // Continuation lines start under the text, after "<bob> ".
    let b = buffer(15, 4, &["<bob> one two three four"]);
    assert_eq!(rows(&b), ["", "<bob> one two ", "      three ", "      four"]);
    // Server messages are not indented; a word longer than a line is cut.
    let b = buffer(8, 3, &["abcdefghij kl\nm"]);
    assert_eq!(rows(&b), ["abcdefgh", "ij kl", "m"]);
}

#[test]
fn links_are_kept_apart() {
    let b = buffer(40, 1, &["see http://a.example/x, then"]);
    let line = b.line(0).unwrap();
    let parts: Vec<_> = line.fragments.iter().map(|f| (f.text.text(), f.link.clone())).collect();
    assert_eq!(
        parts,
        [
            ("see ".into(), None),
            ("http://a.example/x".into(), Some("http://a.example/x".into())),
            (", then".into(), None),
        ]
    );
}

#[test]
fn scrolling_and_scrollback() {
    let mut b = buffer(10, 2, &["1", "2", "3", "4"]);
    assert_eq!(rows(&b), ["3", "4"]);
    b.scroll_by(-10);
    assert_eq!(rows(&b), ["1", "2"]);
    // A new line does not move a view that was scrolled up.
    b.add_line(Default::default(), crate::text::EnrichedString::plain("5"));
    assert_eq!(rows(&b), ["1", "2"]);
    b.scroll_by(100);
    assert_eq!(rows(&b), ["4", "5"]);

    let mut b = ChatBuffer::new(2);
    b.reformat(10, 2);
    for s in ["a", "b", "c"] {
        b.add_line(Default::default(), crate::text::EnrichedString::plain(s));
    }
    assert_eq!((b.len(), rows(&b)), (2, vec!["b".into(), "c".into()]));
}

#[test]
fn recent_lines() {
    let mut chat = Chat::new();
    for i in 0..8 {
        chat.add_message(&format!("m{i}"), None, i * 1000);
    }
    assert_eq!(chat.recent_text().text(), "m2\nm3\nm4\nm5\nm6\nm7");
    chat.expire(65_000);
    assert_eq!(chat.recent_text().text(), "m5\nm6\nm7");
    chat.add_message("<al> x\ny", None, 65_000);
    assert_eq!(chat.recent_text().text(), "m5\nm6\nm7\n<al> x\n<al> y");
    assert_eq!(chat.console.len(), 10);
}

#[test]
fn prompt_editing_and_history() {
    let mut p = Prompt::new("]", 10);
    p.reformat(80);
    p.input("hello big world");
    p.move_cursor(false, Scope::Word);
    assert_eq!(p.cursor(), 10);
    p.select(false, Scope::Word);
    assert_eq!((p.cursor(), p.selection()), (6, "big ".into()));
    p.delete(Delete::Left, Scope::Character);
    assert_eq!(p.line(), "hello world");
    p.delete(Delete::Right, Scope::Line);
    assert_eq!(p.line(), "hello ");

    for line in ["first", "second", "first"] {
        p.add_to_history(line);
    }
    p.replace("draft");
    p.history_previous();
    assert_eq!(p.line(), "first");
    p.history_previous();
    assert_eq!(p.line(), "second");
    p.history_previous();
    assert_eq!(p.line(), "second");
    // Editing an entry and sending it keeps the original.
    p.input("!");
    let sent = p.line();
    p.add_to_history(&sent);
    assert_eq!(p.replace(""), "second!");
    p.history_previous();
    assert_eq!(p.line(), "second!");
    p.history_previous();
    assert_eq!(p.line(), "first");
    p.history_previous();
    assert_eq!(p.line(), "second");
}

#[test]
fn view_follows_the_cursor() {
    let mut p = Prompt::new("]", 10);
    p.reformat(6);
    p.input("abcdefgh");
    assert_eq!((p.visible(), p.visible_cursor()), ("]efgh".into(), 5));
    p.move_cursor(false, Scope::Line);
    assert_eq!((p.visible(), p.visible_cursor()), ("]abcde".into(), 1));
}

#[test]
fn name_completion() {
    let names: BTreeSet<String> = ["Anna", "annabel", "Bob"].iter().map(|s| (*s).into()).collect();
    let mut p = Prompt::new("]", 10);
    p.input("bo");
    assert_eq!(p.complete_name(&names), None);
    assert_eq!(p.line(), "Bob: ");
    p.replace("hi an");
    assert_eq!(p.complete_name(&names), None);
    assert_eq!(p.line(), "hi Anna");
    assert_eq!(p.complete_name(&names).unwrap(), "Player names: Anna, annabel");
    p.replace("/msg b");
    p.complete_name(&names);
    assert_eq!(p.line(), "/msg Bob ");
}

#[test]
fn flood_limit() {
    let mut q = SendQueue::new(0);
    // Five at the start, then one more per 0.8 s of whole seconds.
    for i in 0..5 {
        assert!(q.send(i.to_string(), 0).is_some());
    }
    assert_eq!(q.send("5".into(), 0), None);
    assert_eq!(q.poll(999), None);
    assert_eq!(q.poll(1000).as_deref(), Some("5"));
    assert_eq!(q.poll(1000), None);
    assert_eq!(q.send(String::new(), 90_000), None);
}

struct Ctx(ItemDefs);
impl TextureSizes for Ctx {
    fn texture_size(&self, _: &str) -> Option<UVec2> {
        None
    }
}
impl GuiContext for Ctx {
    fn inventory(&self, _: &InventoryLocation) -> Option<&Inventory> {
        None
    }
    fn items(&self) -> &ItemDefs {
        &self.0
    }
}

#[test]
fn console_opens_takes_input_and_closes() {
    let ctx = Ctx(ItemDefs::default());
    let settings = GuiSettings::default();
    let view =
        |now| View { ctx: &ctx, fonts: &FONTS, settings: &settings, screen: UVec2::new(800, 600), now };
    let none = BTreeSet::new();
    let mut chat = Chat::new();
    let mut console = Console::default();
    let key = |k| InputEvent::Key(KeyEvent::press(k));

    console.open(&view(0), &mut chat, 0.5);
    // Five screens per second: 30 pixels per 10 ms on a screen of 600.
    console.tick(&view(10), &mut chat);
    let mut list = DrawList::new();
    console.draw(&view(10), &chat, &mut list);
    assert!(matches!(&list[0], DrawCmd::Fill { rect, .. } if rect.max.y == 30.0));
    console.tick(&view(1000), &mut chat);
    let cell = FONTS.dimension(FONTS.default_mono(), "M".chars());
    assert_eq!(chat.console.rows(), (300 / cell.y - 1) as usize);

    console.handle(&view(1000), &mut chat, &InputEvent::Text("hi".into()), &none);
    let out = console.handle(&view(1000), &mut chat, &key(Key::Enter), &none);
    assert_eq!(out, [ChatAction::Send("hi".into())]);
    assert!(console.is_open());
    console.handle(&view(1000), &mut chat, &key(Key::Escape), &none);
    assert!(!console.is_visible() && console.open_inhibited());
    console.tick(&view(1001), &mut chat);
    assert!(!console.open_inhibited());

    // The short prompt closes with Enter.
    console.open_prompt(&view(2000), &mut chat, "/");
    assert_eq!(chat.prompt.line(), "/");
    let out = console.handle(&view(2000), &mut chat, &key(Key::Enter), &none);
    assert_eq!(out, [ChatAction::Send("/".into())]);
    assert!(!console.is_open());
}

#[test]
fn composing_text() {
    let ctx = Ctx(ItemDefs::default());
    let settings = GuiSettings::default();
    let view =
        |now| View { ctx: &ctx, fonts: &FONTS, settings: &settings, screen: UVec2::new(800, 600), now };
    let none = BTreeSet::new();
    let mut chat = Chat::new();
    let mut console = Console::default();
    assert_eq!(console.caret(&view(0), &chat), None);
    console.open(&view(0), &mut chat, 0.5);
    console.tick(&view(1000), &mut chat);
    let shown = |console: &Console, chat: &Chat, text: &str| {
        let mut list = DrawList::new();
        console.draw(&view(1000), chat, &mut list);
        list.iter().any(|c| matches!(c, DrawCmd::Text { text: t, .. } if t == text))
    };
    console.handle(&view(1000), &mut chat, &InputEvent::Text("hi ".into()), &none);
    let start = console.caret(&view(1000), &chat).unwrap();
    console.handle(&view(1000), &mut chat, &InputEvent::Compose("にほん".into()), &none);
    assert!(shown(&console, &chat, "]hi にほん"));
    assert_eq!(chat.prompt.line(), "hi ");
    assert_eq!(console.caret(&view(1000), &chat), Some(start.clone()));
    console.handle(&view(1000), &mut chat, &InputEvent::Compose(String::new()), &none);
    console.handle(&view(1000), &mut chat, &InputEvent::Text("日本".into()), &none);
    assert!(shown(&console, &chat, "]hi 日本"));
    assert!(console.caret(&view(1000), &chat).unwrap().min.x > start.min.x);
    // Nothing is left over for the next time.
    console.handle(&view(1000), &mut chat, &InputEvent::Compose("x".into()), &none);
    console.close();
    console.open(&view(2000), &mut chat, 0.5);
    assert!(shown(&console, &chat, "]hi 日本"));
}

#[test]
fn control_click_opens_a_link() {
    let ctx = Ctx(ItemDefs::default());
    let settings = GuiSettings::default();
    let view =
        |now| View { ctx: &ctx, fonts: &FONTS, settings: &settings, screen: UVec2::new(800, 600), now };
    let mut chat = Chat::new();
    let mut console = Console::default();
    console.open(&view(0), &mut chat, 0.5);
    console.tick(&view(1000), &mut chat);
    chat.add_message("https://luanti.org", None, 1000);
    let cell = FONTS.dimension(FONTS.default_mono(), "M".chars());
    let row = chat.console.rows() as i32 - 1;
    let click = InputEvent::MouseDown {
        pos: IVec2::new(cell.x * 3, row * cell.y),
        button: MouseButton::Left,
        shift: false,
        ctrl: true,
    };
    let out = console.handle(&view(2000), &mut chat, &click, &BTreeSet::new());
    assert_eq!(out, [ChatAction::Gui(GuiAction::OpenUrl("https://luanti.org".into()))]);
}
