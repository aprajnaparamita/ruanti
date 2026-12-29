//! Paints the HUD a server set up to PNG files.
//!
//! `hud RECORDING OUT TEXTURES...`: the recording is made by `ruanti-proto`'s `capture`
//! example, OUT is a folder, and the others are searched for images.
use ruanti_gui::chat::{Chat, Console};
use ruanti_gui::ctx::{GuiSettings, View};
use ruanti_gui::hud::{Hud, HudState};
use ruanti_proto::ToClient;
use ruanti_tex::{MediaStore, TextureSource};
use ruanti_types::{DrawList, Inventory, ItemDefs, UVec2};
use std::error::Error;
use std::path::Path;
use std::sync::Mutex;

#[allow(dead_code)]
#[path = "paint.rs"]
mod paint;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [recording, out, textures @ ..] = &args[..] else {
        return Err("usage: hud RECORDING OUT TEXTURES...".into());
    };
    let mut media = MediaStore::new();
    for t in textures {
        paint::add_images(&mut media, Path::new(t))?;
    }

    let data = std::fs::read(recording)?;
    let protocol = u16::from_be_bytes(data.get(..2).ok_or("short file")?.try_into()?);
    let mut rest = data.get(3..).ok_or("short file")?;
    let mut hud = Hud::default();
    let mut chat = Chat::new();
    let mut inventory = Inventory::default();
    let mut items = ItemDefs::default();
    let mut counts = [0; 5];
    while let [a, b, c, d, e, f, after @ ..] = rest {
        let command = u16::from_be_bytes([*a, *b]);
        let length = u32::from_be_bytes([*c, *d, *e, *f]) as usize;
        let (payload, after) = after.split_at_checked(length).ok_or("cut off")?;
        rest = after;
        let Ok(packet) = ToClient::parse(command, payload, protocol) else { continue };
        match packet {
            ToClient::HudAdd { id, element } => {
                counts[0] += 1;
                hud.add(id, *element);
            }
            ToClient::HudChange { id, change } => {
                counts[1] += 1;
                hud.change(id, change);
            }
            ToClient::HudRemove { id } => {
                counts[2] += 1;
                hud.remove(id);
            }
            ToClient::HudSetFlags { flags, mask } => {
                counts[3] += 1;
                hud.set_flags(flags, mask);
            }
            ToClient::HudSetParam(param) => {
                counts[4] += 1;
                hud.set_param(param);
            }
            ToClient::ItemDefs(defs) => items = *defs,
            ToClient::Inventory { update, .. } => update.apply(&mut inventory, Some(&items)),
            ToClient::Chat(m) => {
                let text =
                    if m.sender.is_empty() { m.message } else { format!("<{}> {}", m.sender, m.message) };
                chat.add_message(&text, None, 0);
            }
            _ => {}
        }
    }
    println!("protocol {protocol}: add, change, remove, flags, param = {counts:?}");
    for e in hud.elements() {
        println!(
            "{:?} z={} pos={:?} off={:?} size={:?} scale={:?} n={} i={} {:?} {:?}",
            e.kind,
            e.z_index,
            e.pos.to_array(),
            e.offset.to_array(),
            e.size.to_array(),
            e.scale.to_array(),
            e.number,
            e.item,
            e.text,
            e.text2
        );
    }

    let ctx = paint::Ctx { textures: Mutex::new(TextureSource::new(media)), items, inventory };
    let fonts = paint::fonts()?;
    let recent = chat.recent_text();
    for (width, height) in [(1280, 720), (1920, 1080)] {
        for scaling in [1.0, 2.0] {
            let settings = GuiSettings { scaling, ..Default::default() };
            let mut fonts_settings = fonts.settings().clone();
            fonts_settings.scale = scaling;
            let mut fonts = paint::fonts()?;
            fonts.set_settings(fonts_settings);
            hud.settings.scaling = scaling;
            let screen = UVec2::new(width, height);
            let view = View { ctx: &ctx, fonts: &fonts, settings: &settings, screen, now: 0 };
            let state = HudState { protocol, recent_chat: Some(&recent), ..Default::default() };
            let mut list = DrawList::new();
            hud.draw(&view, &state, &mut list);
            let mut canvas = paint::Canvas::new(screen);
            canvas.paint(&ctx, &fonts, &list);
            canvas.save(&Path::new(out).join(format!("{width}x{height}-x{scaling}.png")))?;
        }
    }

    // The console, half open over the HUD.
    let settings = GuiSettings::default();
    let screen = UVec2::new(1280, 720);
    let view = |now| View { ctx: &ctx, fonts: &fonts, settings: &settings, screen, now };
    let mut console = Console::default();
    console.open(&view(0), &mut chat, 0.5);
    console.tick(&view(1000), &mut chat);
    chat.prompt.input("/help all");
    hud.settings.scaling = 1.0;
    let mut list = DrawList::new();
    hud.draw(&view(1000), &HudState { protocol, console_open: true, ..Default::default() }, &mut list);
    console.draw(&view(1000), &chat, &mut list);
    let mut canvas = paint::Canvas::new(screen);
    canvas.paint(&ctx, &fonts, &list);
    canvas.save(&Path::new(out).join("console.png"))?;
    Ok(())
}
