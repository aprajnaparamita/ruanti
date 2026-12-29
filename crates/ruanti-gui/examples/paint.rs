//! Paints forms to PNG files without a graphics card, to look at the results.
//!
//! `paint FORMS ITEMS OUT TEXTURES...`: the first two files are made by
//! `tools/dump_forms`, OUT is a folder, and the others are searched for images.
//! Environment: `ONLY` picks forms by number, `SCREEN` is a size such as `1920x1080`,
//! `SCALING` and `DENSITY` are numbers, `CLICK` and `HOVER` are positions such as `100,200`.
use ruanti_gui::ctx::{GuiContext, GuiSettings, View};
use ruanti_gui::event::{InputEvent, MouseButton};
use ruanti_gui::font::{Font, FontSettings, Fonts};
use ruanti_gui::formspec::{FormMenu, FormSource};
use ruanti_gui::paint::TextureSizes;
use ruanti_tex::{Image, MediaStore, TextureSource};
use ruanti_types::{
    Color, DrawCmd, DrawList, FontStyle, IVec2, Inventory, InventoryList, InventoryLocation, ItemDef, ItemDefs,
    ItemStack, Rect, UVec2, Vec2,
};
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct Ctx {
    pub textures: Mutex<TextureSource>,
    pub items: ItemDefs,
    pub inventory: Inventory,
}

impl Ctx {
    fn image(&self, name: &str) -> Option<Arc<Image>> {
        self.textures.lock().unwrap().get(name)
    }
}

impl TextureSizes for Ctx {
    fn texture_size(&self, texture: &str) -> Option<UVec2> {
        self.image(texture).map(|i| UVec2::new(i.width, i.height))
    }
    fn is_known(&self, file: &str) -> bool {
        self.textures.lock().unwrap().is_known_source_image(file)
    }
}

impl GuiContext for Ctx {
    fn inventory(&self, _: &InventoryLocation) -> Option<&Inventory> {
        Some(&self.inventory)
    }
    fn items(&self) -> &ItemDefs {
        &self.items
    }
    fn mesh_frames(&self, _: &str) -> Option<f32> {
        Some(0.0)
    }
}

pub struct Canvas {
    size: IVec2,
    rgb: Vec<u8>,
    clip: Option<Rect>,
}

impl Canvas {
    pub fn new(size: UVec2) -> Self {
        // Something like a landscape, so that transparency shows.
        let rows = (0..size.y).flat_map(|y| {
            let c = if y < size.y / 2 { [120, 170, 230] } else { [90, 130, 60] };
            std::iter::repeat_n(c, size.x as usize).flatten()
        });
        Canvas { size: size.as_ivec2(), rgb: rows.collect(), clip: None }
    }

    fn blend(&mut self, p: IVec2, c: [f32; 4]) {
        if p.cmplt(IVec2::ZERO).any() || p.cmpge(self.size).any() {
            return;
        }
        let i = (p.y * self.size.x + p.x) as usize * 3;
        for (to, from) in self.rgb[i..i + 3].iter_mut().zip(c) {
            *to = (f32::from(*to) * (1.0 - c[3]) + from * 255.0 * c[3]).round() as u8;
        }
    }

    /// Call `color` with the relative position of each visible pixel of a rectangle.
    fn each(&mut self, rect: Rect, color: impl Fn(Vec2) -> [f32; 4]) {
        let mut seen = rect.intersect(Rect::new(Vec2::ZERO, self.size.as_vec2()));
        if let Some(c) = self.clip {
            seen = seen.intersect(c);
        }
        let (min, max) = (seen.min.round().as_ivec2(), seen.max.round().as_ivec2());
        for y in min.y..max.y {
            for x in min.x..max.x {
                let p = IVec2::new(x, y);
                self.blend(p, color((p.as_vec2() + 0.5 - rect.min) / rect.size()));
            }
        }
    }

    fn image(&mut self, image: &Image, rect: Rect, src: Rect, tint: Color) {
        let tint = rgba(tint);
        self.each(rect, |at| {
            let p = (src.min + at * src.size()).floor().max(Vec2::ZERO).as_uvec2();
            let i = (p.y.min(image.height - 1) * image.width + p.x.min(image.width - 1)) as usize * 4;
            std::array::from_fn(|k| f32::from(image.rgba[i + k]) / 255.0 * tint[k])
        });
    }

    fn text(&mut self, fonts: &Fonts, text: &str, pos: Vec2, font: Font, color: Color) {
        for g in fonts.layout(font, text) {
            let Some(b) = fonts.rasterize(g.key) else { continue };
            let at = pos.round().as_ivec2() + g.pen + b.offset();
            for (i, a) in b.alpha.iter().enumerate() {
                let p = at + IVec2::new(i as i32 % b.size.x as i32, i as i32 / b.size.x as i32);
                if self.clip.is_none_or(|c| c.contains(p.as_vec2())) {
                    let mut c = rgba(color);
                    c[3] *= f32::from(*a) / 255.0;
                    self.blend(p, c);
                }
            }
        }
    }

    pub fn paint(&mut self, ctx: &Ctx, fonts: &Fonts, list: &DrawList) {
        let whole = |i: &Image| Rect::new(Vec2::ZERO, Vec2::new(i.width as f32, i.height as f32));
        for cmd in list {
            match cmd {
                DrawCmd::Clip(c) => self.clip = *c,
                DrawCmd::Fill { rect, colors } => {
                    let [a, b, c, d] = colors.map(rgba);
                    self.each(*rect, |p| {
                        std::array::from_fn(|i| {
                            let (top, bottom) = (a[i] + (b[i] - a[i]) * p.x, c[i] + (d[i] - c[i]) * p.x);
                            top + (bottom - top) * p.y
                        })
                    });
                }
                DrawCmd::Image { texture, rect, src, tint, .. } => {
                    if let Some(i) = ctx.image(texture) {
                        self.image(&i, *rect, src.unwrap_or(whole(&i)), *tint);
                    }
                }
                DrawCmd::NineSlice { texture, rect, src, middle, tint } => {
                    let Some(i) = ctx.image(texture) else { continue };
                    let src = src.unwrap_or(whole(&i));
                    // Edges keep their size in pixels.
                    let (left, right) = (middle.min, src.size() - middle.max);
                    let from = [src.min, src.min + left, src.max - right, src.max];
                    let to = [rect.min, rect.min + left, rect.max - right, rect.max];
                    for x in 0..3 {
                        for y in 0..3 {
                            let part = |v: &[Vec2; 4]| {
                                Rect::new(Vec2::new(v[x].x, v[y].y), Vec2::new(v[x + 1].x, v[y + 1].y))
                            };
                            self.image(&i, part(&to), part(&from), *tint);
                        }
                    }
                }
                DrawCmd::Text { text, pos, size, font, color } => {
                    self.text(fonts, text, *pos, Font::from_draw(*size, *font), *color);
                }
                DrawCmd::Item { stack, rect, .. } => {
                    let name = ctx.items.items.get(stack.name.as_str()).map(|d| d.inventory_image.name.clone());
                    if let Some(i) = name.filter(|n| !n.is_empty()).and_then(|n| ctx.image(&n)) {
                        let mut src = whole(&i);
                        src.max.y = src.max.y.min(src.max.x);
                        self.image(&i, *rect, src, Color::WHITE);
                    }
                }
                DrawCmd::Model { mesh, rect, .. } => {
                    self.each(*rect, |p| [p.x, p.y, 1.0, 0.5]);
                    self.text(fonts, mesh, rect.min, fonts.default_font(), Color::WHITE);
                }
                DrawCmd::Minimap { rect } => self.each(*rect, |p| [p.x, p.y, 0.0, 1.0]),
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut png = png::Encoder::new(file, self.size.x as u32, self.size.y as u32);
        png.set_color(png::ColorType::Rgb);
        png.write_header()?.write_image_data(&self.rgb)?;
        Ok(())
    }
}

fn rgba(c: Color) -> [f32; 4] {
    [c.r(), c.g(), c.b(), c.a()].map(|v| f32::from(v) / 255.0)
}

pub fn add_images(media: &mut MediaStore, dir: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        if path.is_dir() {
            add_images(media, &path)?;
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && [".png", ".jpg", ".tga"].iter().any(|e| name.ends_with(e))
        {
            media.insert(name, std::fs::read(&path)?);
        }
    }
    Ok(())
}

pub fn fonts() -> Result<Fonts, Box<dyn Error>> {
    let mut fonts = Fonts::new(FontSettings::default());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    for (mono, family) in [(false, "Arimo"), (true, "Cousine")] {
        for (bold, italic, style) in
            [(false, false, "Regular"), (true, false, "Bold"), (false, true, "Italic"), (true, true, "BoldItalic")]
        {
            let data = std::fs::read(dir.join(format!("{family}-{style}.ttf")))?;
            fonts.set_font(FontStyle { mono, bold, italic }, data)?;
        }
    }
    fonts.set_fallback(std::fs::read(dir.join("DroidSansFallbackFull.ttf"))?)?;
    Ok(fonts)
}

fn number(name: &str) -> Option<f32> {
    std::env::var(name).ok()?.parse().ok()
}

fn point(name: &str, separator: char) -> Option<IVec2> {
    let s = std::env::var(name).ok()?;
    let (x, y) = s.split_once(separator)?;
    Some(IVec2::new(x.parse().ok()?, y.parse().ok()?))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [forms, items, out, textures @ ..] = &args[..] else {
        return Err("usage: paint FORMS ITEMS OUT TEXTURES...".into());
    };
    let mut media = MediaStore::new();
    for t in textures {
        add_images(&mut media, Path::new(t))?;
    }
    let mut defs = ItemDefs::default();
    let mut lists: HashMap<&str, InventoryList> = HashMap::new();
    let items = std::fs::read_to_string(items)?;
    let mut lines: Vec<&str> = items.lines().collect();
    lines.sort_unstable();
    for line in &lines {
        let mut f = line.split('\t');
        let (Some(name), Some(image)) = (f.next(), f.next()) else { continue };
        let mut def = ItemDef { name: name.into(), ..Default::default() };
        def.inventory_image.name = image.into();
        def.stack_max = f.next().and_then(|n| n.parse().ok()).unwrap_or(99);
        def.description = f.next().unwrap_or(name).into();
        if def.stack_max == 1 {
            def.kind = ruanti_types::ItemType::Tool;
        }
        defs.items.insert(name.into(), def);
    }
    let mut names = lines.iter().step_by(17).filter_map(|l| l.split('\t').next());
    let sizes = [("main", 36), ("craft", 4), ("craftpreview", 1), ("armor", 5), ("offhand", 1), ("src", 1), ("fuel", 1)];
    for (list, n) in sizes {
        let stacks = names.by_ref().take(n).enumerate().map(|(i, name)| {
            let max = defs.items.get(name).map_or(1, |d| d.stack_max);
            let wear = if max == 1 { (i as u16).wrapping_mul(7919) } else { 0 };
            ItemStack { name: name.into(), count: (i as u16 * 7 + 1).min(max), wear, ..Default::default() }
        });
        lists.insert(list, InventoryList { name: list.into(), width: 0, items: stacks.collect() });
    }
    let inventory = Inventory { lists: lists.into_values().collect() };
    let ctx = Ctx { textures: Mutex::new(TextureSource::new(media)), items: defs, inventory };
    let fonts = fonts()?;
    let settings = GuiSettings {
        scaling: number("SCALING").unwrap_or(1.0),
        density: number("DENSITY").unwrap_or(1.0),
        ..Default::default()
    };
    let screen = point("SCREEN", 'x').map_or(UVec2::new(1920, 1080), |s| s.as_uvec2());
    let only: Option<Vec<usize>> =
        std::env::var("ONLY").ok().map(|s| s.split(',').filter_map(|n| n.parse().ok()).collect());

    let text = std::fs::read_to_string(forms)?;
    let forms: Vec<(&str, &str)> =
        text.trim_start_matches("===== ").split("\n===== ").filter_map(|f| f.split_once('\n')).collect();
    let prepend = forms.iter().find(|f| f.0 == "PREPEND").map_or("", |f| f.1);
    for (i, (name, form)) in forms.iter().enumerate() {
        if only.as_ref().is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        let source = FormSource {
            name: (*name).into(),
            formspec: (*form).into(),
            prepend: prepend.into(),
            location: Some(InventoryLocation::CurrentPlayer),
        };
        let mut menu = FormMenu::new(source);
        let view = |now| View { ctx: &ctx, fonts: &fonts, settings: &settings, screen, now };
        menu.tick(&view(0));
        if let Some(pos) = point("CLICK", ',') {
            let (button, shift, ctrl) = (MouseButton::Left, false, false);
            menu.handle(&view(10), &InputEvent::MouseMove { pos, shift });
            menu.handle(&view(10), &InputEvent::MouseDown { pos, button, shift, ctrl });
            let done = menu.handle(&view(20), &InputEvent::MouseUp { pos, button, shift, ctrl });
            println!("{i}: {done:?}");
        }
        if let Some(pos) = point("HOVER", ',') {
            menu.handle(&view(30), &InputEvent::MouseMove { pos, shift: false });
        }
        menu.tick(&view(40));
        menu.tick(&view(2000));
        let mut list = vec![];
        menu.draw(&view(2000), &mut list);
        let mut canvas = Canvas::new(screen);
        canvas.paint(&ctx, &fonts, &list);
        let path = Path::new(out).join(format!("{i:03}.png"));
        canvas.save(&path)?;
        println!("{i} {name:?} {} commands, {:?}", list.len(), menu.problems());
    }
    Ok(())
}
