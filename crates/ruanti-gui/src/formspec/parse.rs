//! Turns a formspec string into elements with their places.
use super::layout::{Header, Units};
use super::slots::{SlotColors, SlotGrid};
use super::style::{self, Prop, Style, Styles, Theme, parse_middle_rect};
use super::tree::*;
use crate::ctx::View;
use crate::font::Font;
use crate::geom::{IRect, px, pxf};
use crate::inventory::parse_location;
use crate::item;
use crate::paint::{Align, Env};
use crate::text::{
    EnrichedString, atof, atoi, is_yes, parse_color, parse_color_alpha, split_escaped, strip_escapes,
    translate_string, unescape,
};
use crate::widgets::*;
use ruanti_sim::inventory::definition;
use ruanti_types::{Color, IVec2, InventoryLocation, Vec2};

/// The newest version this follows. Elements of later ones may have more arguments.
pub const FORMSPEC_VERSION: u16 = 11;

/// They can be inside each other, and looking through elements goes in just as deep.
const MAX_SCROLL_CONTAINERS: usize = 250;

type Parsed = Result<(), String>;

struct BarOptions {
    min: i32,
    max: i32,
    small_step: i32,
    large_step: i32,
    thumb_size: i32,
    arrows: Arrows,
}

struct Builder<'a> {
    v: &'a View<'a>,
    env: Env<'a>,
    form: Form,
    theme: Theme,
    version: u16,
    header: Header,
    units: Units,
    real: bool,
    /// New elements go into this node.
    parent: usize,
    backdrops: usize,
    offset: Vec2,
    /// Offsets outside of the open containers.
    offsets: Vec<Vec2>,
    /// Number of `field[]` elements without a position.
    simple_fields: i32,
    table_options: Vec<TableOption>,
    table_columns: Vec<TableColumn>,
    bar_options: BarOptions,
    colors: SlotColors,
    keep: &'a mut Keep,
    origin: &'a Origin,
    focus: Option<usize>,
}

/// The result of parsing.
pub(super) struct Built {
    pub form: Form,
    pub units: Units,
    pub colors: SlotColors,
    /// The element that asked for the keyboard.
    pub focus: Option<usize>,
}

fn pair(s: &str) -> Result<Vec2, String> {
    match split_escaped(s, ',').as_slice() {
        [x, y] => Ok(Vec2::new(atof(x), atof(y))),
        _ => Err(format!("invalid position or size {s:?}")),
    }
}

/// Name and contents of a header element that must have only one `[`.
fn header_element(e: &str) -> Option<(String, String)> {
    match split_escaped(e, '[').as_slice() {
        [name, desc] => Some((name.trim().to_owned(), desc.trim().to_owned())),
        _ => None,
    }
}

fn version_of(e: &str) -> Option<u16> {
    let parts = split_escaped(e, '[');
    let number = parts.get(1).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?;
    (parts[0].trim() == "formspec_version").then(|| atoi(number) as u16)
}

pub(super) fn build(v: &View, spec: &str, prepend: &str, allow_close: bool, origin: &Origin, keep: &mut Keep) -> Built {
    let mut b = Builder {
        v,
        env: v.env(),
        form: Form { allow_close, ..Form::empty() },
        theme: Theme::default(),
        version: 1,
        header: Header::default(),
        units: Units::default(),
        real: false,
        parent: ROOT,
        backdrops: ROOT,
        offset: Vec2::ZERO,
        offsets: vec![],
        simple_fields: 0,
        table_options: vec![],
        table_columns: vec![],
        bar_options: BarOptions {
            min: 0,
            max: 1000,
            small_step: 10,
            large_step: 100,
            thumb_size: 1,
            arrows: Arrows::Auto,
        },
        colors: SlotColors::default(),
        keep,
        origin,
        focus: None,
    };
    b.run(spec, prepend);
    Built { form: b.form, units: b.units, colors: b.colors, focus: b.focus }
}

impl Builder<'_> {
    fn run(&mut self, spec: &str, prepend: &str) {
        let elements = split_escaped(spec, ']');
        let mut rest = &elements[..];
        let mut background = Background {
            normal: Color::argb(140, 0, 0, 0),
            fullscreen: self.v.settings.fullscreen_background,
            show_normal: true,
            show_fullscreen: false,
        };
        let use_prepend = self.header(&mut rest);

        let s = self.v.settings;
        let line_height = self.env.fonts.line_height(self.env.fonts.default_font());
        self.units = Units::new(&self.header, self.v.screen, s.scaling, s.density, line_height);
        self.form.button_height = self.units.button_height;
        let screen = IRect::from_size(IVec2::ZERO, self.v.screen.as_ivec2());
        self.form.nodes[ROOT].rel = self.units.rect;
        // Backgrounds are behind everything else, whenever they come.
        self.backdrops = self.form.add(ROOT, IRect::new(0, 0, 100_000, 100_000), Kind::Group);
        self.form.place_all(screen);

        let mut sort_from = 1;
        if use_prepend {
            let (real, version) = (self.real, self.version);
            self.real = false;
            for e in split_escaped(prepend, ']') {
                self.element(&e, &mut background);
            }
            if self.version >= 3 {
                sort_from = self.form.nodes[ROOT].children.len();
            } else if version >= 3 {
                self.form.sort_legacy(sort_from);
            }
            (self.real, self.version) = (real, version);
        }
        for e in rest {
            self.element(e, &mut background);
        }
        if self.parent != ROOT {
            self.problem("scroll_container was never closed".into());
        } else if !self.offsets.is_empty() {
            self.problem("container was never closed".into());
        }
        self.form.background = background.show_normal.then_some(background.normal);
        self.form.fullscreen_background = background.show_fullscreen.then_some(background.fullscreen);

        self.form.place_all(screen);
        self.connect_scrollbars();
        if self.simple_fields > 0 && self.header.size.is_none() {
            self.units.fit_fields(self.v.screen, self.simple_fields);
            self.form.nodes[ROOT].rel = self.units.rect;
            let min = IVec2::new(self.units.rect.width() / 2 - 70, (self.simple_fields + 2) * 60);
            let size = IVec2::new(140, self.units.button_height * 2);
            let button = Button::new(&self.env, EnrichedString::plain("Proceed"), Styles::default());
            let kind = Kind::Button(Box::new(button));
            self.form.proceed = Some(self.form.add(ROOT, IRect::from_size(min, size), kind));
        }
        if self.version < 3 {
            self.form.sort_legacy(sort_from);
        }
        self.form.place_all(screen);
    }

    /// Read the elements that must come first. Returns whether the prepend is wanted.
    fn header(&mut self, rest: &mut &[String]) -> bool {
        if let Some(v) = rest.first().and_then(|e| version_of(e)) {
            self.version = v;
            *rest = &rest[1..];
        }
        // The elements have to be in this order, but each may be missing or repeated.
        while let Some(e) = rest.first() {
            let parts = split_escaped(e, '[');
            let (Some(name), Some(desc)) = (parts.first(), parts.get(1)) else { break };
            if !matches!(name.trim(), "size" | "invsize") {
                break;
            }
            let desc = split_escaped(desc.trim(), ',');
            match desc.as_slice() {
                [w, h, more @ ..] if more.len() <= 1 || self.version > FORMSPEC_VERSION => {
                    let h = split_escaped(h, ';');
                    self.header.size = Some(Vec2::new(atof(w).max(0.0), atof(&h[0]).max(0.0)));
                    self.header.fixed = matches!(more, [l] if l == "true");
                }
                _ => self.problem(format!("invalid size element {e:?}")),
            }
            *rest = &rest[1..];
        }
        for wanted in ["position", "anchor", "padding"] {
            while let Some((name, desc)) = rest.first().and_then(|e| header_element(e)) {
                if name != wanted {
                    break;
                }
                let parts = split_escaped(&desc, ';');
                match pair(&parts[0]) {
                    Ok(v) if parts.len() == 1 || self.version > FORMSPEC_VERSION => match wanted {
                        "position" => self.header.position = v,
                        "anchor" => self.header.anchor = v,
                        _ => self.header.padding = v,
                    },
                    _ => self.problem(format!("invalid {wanted} element {desc:?}")),
                }
                *rest = &rest[1..];
            }
        }
        let mut use_prepend = true;
        while rest.first().is_some_and(|e| split_escaped(e, '[')[0].trim() == "no_prepend") {
            use_prepend = false;
            *rest = &rest[1..];
        }
        self.real = self.version >= 2;
        while let Some((_, value)) =
            rest.first().and_then(|e| header_element(e)).filter(|e| e.0 == "real_coordinates")
        {
            self.real = is_yes(&value);
            *rest = &rest[1..];
        }
        self.header.real_coordinates = self.real;
        use_prepend
    }

    fn problem(&mut self, p: String) {
        log::warn!("formspec: {p}");
        self.form.problems.push(p);
    }

    fn element(&mut self, e: &str, background: &mut Background) {
        if e.is_empty() {
            return;
        }
        if let Some(v) = version_of(e) {
            self.version = v;
            return;
        }
        let Some((kind, desc)) = e.split_once('[') else { return };
        let kind = kind.trim();
        let result = match kind {
            "container" => self.container(desc),
            "container_end" => self.container_end(),
            "list" => self.list(desc),
            "listring" => self.listring(desc),
            "checkbox" => self.checkbox(desc),
            "image" => self.image(desc),
            "animated_image" => self.animated_image(desc),
            "item_image" => self.item_image(desc),
            "button" | "button_exit" | "button_url" | "button_url_exit" | "button_key" => self.button(kind, desc),
            "background" | "background9" => self.background(desc),
            "tableoptions" => {
                self.table_options = split_escaped(desc, ';').iter().map(|o| table_option(o)).collect();
                Ok(())
            }
            "tablecolumns" => {
                self.table_columns = split_escaped(desc, ';')
                    .iter()
                    .map(|c| {
                        let parts = split_escaped(c, ',');
                        TableColumn {
                            kind: parts[0].clone(),
                            options: parts[1..].iter().map(|o| table_option(o)).collect(),
                        }
                    })
                    .collect();
                Ok(())
            }
            "table" => self.table(desc, false),
            "textlist" => self.table(desc, true),
            "dropdown" => self.dropdown(desc),
            // Only matters for on-screen input dialogs of phones.
            "field_enter_after_edit" => self.check(desc, 2, 2).map(|_| ()),
            "field_close_on_enter" => self.check(desc, 2, 2).map(|p| {
                self.form.close_on_enter.insert(p[0].clone(), is_yes(&p[1]));
            }),
            "pwdfield" => self.password(desc),
            "field" | "textarea" => self.field(kind, desc),
            "hypertext" => self.hypertext(desc),
            "label" => self.label(desc),
            "vertlabel" => self.vertlabel(desc),
            "item_image_button" => self.item_image_button(desc),
            "image_button" | "image_button_exit" => self.image_button(kind, desc),
            "tabheader" => self.tabheader(desc),
            "box" => self.color_box(desc),
            "bgcolor" => self.bgcolor(desc, background),
            "listcolors" => self.listcolors(desc),
            "tooltip" => self.tooltip(desc),
            "hypertip" => self.hypertip(desc),
            "scrollbar" => self.scrollbar(desc),
            "real_coordinates" => {
                self.real = is_yes(desc);
                Ok(())
            }
            "style" | "style_type" => {
                self.theme.add(desc, kind == "style_type");
                Ok(())
            }
            "scrollbaroptions" => {
                self.scrollbar_options(desc);
                Ok(())
            }
            "scroll_container" => self.scroll_container(desc),
            "scroll_container_end" => self.scroll_container_end(),
            "set_focus" => self.check(desc, 1, 2).map(|p| {
                let force = p.get(1).is_some_and(|f| is_yes(f));
                if self.keep.new_text && (force || self.keep.new_form) {
                    self.keep.focus = Some(p[0].clone());
                }
            }),
            "model" => self.model(desc),
            "allow_close" => {
                self.form.allow_close = is_yes(desc);
                Ok(())
            }
            _ => Err("unknown element".into()),
        };
        if let Err(p) = result {
            let shown: String = desc.chars().take(200).collect();
            self.problem(format!("{kind}[{shown}]: {p}"));
        }
    }

    /// Split the arguments and check their number.
    fn check(&self, desc: &str, min: usize, max: usize) -> Result<Vec<String>, String> {
        let parts = split_escaped(desc, ';');
        let n = parts.len();
        if n >= min && (n <= max || self.version > FORMSPEC_VERSION) {
            Ok(parts)
        } else {
            Err(format!("{n} arguments"))
        }
    }

    // ---- coordinates ----

    fn pos(&self, p: Vec2) -> IVec2 {
        let u = &self.units;
        let v = if self.real {
            (p + self.offset) * u.image.as_vec2()
        } else {
            u.padding.as_vec2() + self.offset * u.spacing + p * u.spacing
        };
        IVec2::new(pxf(v.x), pxf(v.y))
    }

    fn scaled(&self, size: Vec2, legacy_unit: Vec2) -> IVec2 {
        let v = size * if self.real { self.units.image.as_vec2() } else { legacy_unit };
        IVec2::new(pxf(v.x), pxf(v.y))
    }

    /// Sizes that count in slots.
    fn image_size(&self, size: Vec2) -> IVec2 {
        self.scaled(size, self.units.image.as_vec2())
    }

    /// Sizes that count in slots and the gaps between them, with one gap too many.
    fn spaced_size(&self, size: Vec2) -> IVec2 {
        self.scaled(size, self.units.spacing)
    }

    fn gap(&self) -> Vec2 {
        self.units.spacing - self.units.image.as_vec2()
    }

    fn spaced_rect(&self, pos: &str, size: &str) -> Result<IRect, String> {
        let (pos, size) = (pair(pos)?, pair(size)?);
        Ok(IRect::from_size(self.pos(pos), self.spaced_size(size)))
    }

    fn image_rect(&self, pos: &str, size: &str) -> Result<IRect, String> {
        let (pos, size) = (pair(pos)?, pair(size)?);
        Ok(IRect::from_size(self.pos(pos), self.image_size(size)))
    }

    /// Places of buttons and fields. In legacy coordinates their height is always the
    /// same, and they are centred where a slot of the given height would be.
    fn row_rect(&self, pos: &str, size: &str, padded: bool) -> Result<IRect, String> {
        let (p, s) = (pair(pos)?, pair(size)?);
        if self.real {
            return Ok(IRect::from_size(self.pos(p), self.image_size(s)));
        }
        let u = &self.units;
        let mut pos = self.pos(p);
        if !padded {
            pos -= u.padding;
        }
        let width = pxf(s.x * u.spacing.x - self.gap().x);
        let y = pxf(pos.y as f32 + s.y * u.image.y as f32 / 2.0);
        Ok(IRect::new(pos.x, y - u.button_height, pos.x + width, y + u.button_height))
    }

    // ---- helpers for elements ----

    fn style(&self, kind: &str, name: &str, parent: &str) -> Styles {
        self.theme.lookup(kind, name, parent)
    }

    fn translate(&self, s: &str) -> String {
        translate_string(&unescape(s), self.v.ctx.translations())
    }

    /// Translated and without escapes.
    fn plain(&self, s: &str) -> String {
        strip_escapes(&self.translate(s))
    }

    fn enriched(&self, s: &str) -> EnrichedString {
        EnrichedString::new(s, self.v.ctx.translations())
    }

    fn resolve(&self, s: &str) -> String {
        let resolved = self.origin.node.and_then(|n| self.v.ctx.resolve_text(n, s));
        resolved.unwrap_or_else(|| s.to_owned())
    }

    /// Add an element and its field.
    fn add(&mut self, mut field: Field, rect: IRect, kind: Kind, noclip: bool) -> usize {
        self.add_to(self.parent, &mut field, rect, kind, noclip, true)
    }

    fn add_to(
        &mut self,
        parent: usize,
        field: &mut Field,
        rect: IRect,
        kind: Kind,
        noclip: bool,
        focusable: bool,
    ) -> usize {
        let id = self.form.add(parent, rect, kind);
        let n = &mut self.form.nodes[id];
        n.noclip = noclip;
        n.field = Some(self.form.fields.len());
        field.node = Some(id);
        if focusable && self.keep.focus.as_ref() == Some(&field.name) && takes_focus(&n.kind) {
            self.focus = Some(id);
        }
        self.form.fields.push(std::mem::replace(field, Field::new("")));
        id
    }

    /// Text that is part of an element rather than one of its own.
    fn add_label(&mut self, text: EnrichedString, rect: IRect, style: &Style) -> usize {
        let label = self.styled_label(text, style);
        let id = self.form.add(self.parent, rect, Kind::Label(label));
        self.form.nodes[id].noclip = style.bool(Prop::NoClip, false);
        id
    }

    fn styled_label(&self, text: EnrichedString, style: &Style) -> Label {
        let mut l = Label::new(text);
        l.text.set_default_color(text_color(style));
        l.font = style.font(self.env.fonts);
        l
    }

    // ---- elements ----

    fn container(&mut self, desc: &str) -> Parsed {
        let parts = split_escaped(desc, ',');
        let [x, y, ..] = parts.as_slice() else { return Err("invalid position".into()) };
        self.offsets.push(self.offset);
        self.offset += Vec2::new(atof(x), atof(&split_escaped(y, ';')[0]));
        Ok(())
    }

    fn container_end(&mut self) -> Parsed {
        self.offset = self.offsets.pop().ok_or("no matching container")?;
        Ok(())
    }

    fn scroll_container(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 4, 6)?;
        if self.form.containers.len() >= MAX_SCROLL_CONTAINERS {
            return Err("too many scroll containers".into());
        }
        let argument = |i: usize| p.get(i).filter(|s| !s.is_empty()).map(|s| atof(s));
        // Always in real coordinates.
        let image = self.units.image.as_vec2();
        let vertical = match p[3].as_str() {
            "vertical" => Some(true),
            "horizontal" => Some(false),
            _ => None,
        };
        let real = std::mem::replace(&mut self.real, true);
        let rect = self.image_rect(&p[0], &p[1]);
        self.real = real;
        let rect = rect?;
        let factor = argument(4).unwrap_or(0.1);
        let clipper = self.form.add(self.parent, rect, Kind::Group);
        let mut scroll = Scroll {
            scrollbar: p[2].clone(),
            vertical,
            factor: match vertical {
                Some(true) => factor * -image.y,
                Some(false) => factor * -image.x,
                None => factor,
            },
            padding: argument(5).map(|v| pxf(v * image.x)),
            bar: None,
        };
        if vertical.is_none() {
            scroll.padding = None;
            self.problem(format!("invalid scroll_container orientation {:?}", p[3]));
        }
        let inner = IRect::from_size(IVec2::ZERO, rect.size());
        let mover = self.add_to(clipper, &mut Field::new(""), inner, Kind::Scroll(scroll), false, false);
        self.form.containers.push(mover);
        self.parent = mover;
        self.offsets.push(self.offset);
        self.offset = Vec2::ZERO;
        Ok(())
    }

    fn scroll_container_end(&mut self) -> Parsed {
        if self.parent == ROOT {
            return Err("no matching scroll_container".into());
        }
        if self.offset != Vec2::ZERO {
            return Err("an inner container was left open".into());
        }
        self.offset = self.offsets.pop().ok_or("no matching scroll_container")?;
        self.parent = self.form.nodes[self.form.nodes[self.parent].parent].parent;
        Ok(())
    }

    /// Find the bar of each scroll container and give it its range.
    fn connect_scrollbars(&mut self) {
        for c in self.form.containers.clone() {
            let Kind::Scroll(s) = &self.form.nodes[c].kind else { continue };
            let bar = self.form.fields.iter().find(|f| f.kind == FieldKind::Bar && f.name == s.scrollbar);
            let Some((bar_node, wanted)) = bar.and_then(|f| Some((f.node?, f.position))) else { continue };
            let (vertical, factor, padding) = (s.vertical == Some(true), s.factor, s.padding);
            let node = &self.form.nodes[c];
            let along = |v: IVec2| if vertical { v.y } else { v.x };
            let mut range = None;
            if let Some(padding) = padding.filter(|_| factor != 0.0) {
                let end = node.children.iter().map(|i| along(self.form.nodes[*i].abs.max)).fold(0, i32::max);
                let visible = along(node.clip.size());
                let total = padding.saturating_add(end).saturating_sub(along(node.clip.min));
                let hidden = total.saturating_sub(visible).max(0);
                range = Some((total, visible, px((f64::from(hidden) / f64::from(factor.abs())).ceil())));
            }
            let bar_size = self.form.nodes[bar_node].rel.size();
            if let Kind::Bar(b) = &mut self.form.nodes[bar_node].kind {
                if let Some((total, visible, max)) = range {
                    b.set_min(0);
                    b.set_max(max);
                    let bar_length = if b.horizontal() { bar_size.x } else { bar_size.y };
                    if visible > 0 {
                        let page = i64::from(total) * i64::from(bar_length) / i64::from(visible);
                        b.page_size = Some(page.clamp(0, i32::MAX.into()) as i32);
                    }
                }
                // The value asked for may only fit into the new range.
                b.set_pos(wanted);
            }
            if let Kind::Scroll(s) = &mut self.form.nodes[c].kind {
                s.bar = Some(bar_node);
            }
        }
    }

    fn location(&self, s: &str) -> Result<InventoryLocation, String> {
        match s {
            "context" | "current_name" => Ok(self.origin.location.clone()),
            s => parse_location(s).ok_or_else(|| format!("unknown inventory location {s:?}")),
        }
    }

    fn list(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 4, 5)?;
        let pos = pair(&p[2])?;
        let count = split_escaped(&p[3], ',');
        let [w, h] = count.as_slice() else { return Err("invalid size".into()) };
        let count = IVec2::new(atoi(w), atoi(h));
        let start = p.get(4).map_or(0, |s| atoi(s));
        let start = usize::try_from(start).map_err(|_| "negative start index")?;
        if count.min_element() < 0 {
            return Err("negative size".into());
        }
        let at = self.location(&p[0])?;
        let mut field = Field::new("");
        field.priority = 3;
        let style = self.style("list", "", "");
        let style = style.normal();

        let image = self.units.image.as_vec2();
        let scale = style.vec2(Prop::Size).unwrap_or(Vec2::ZERO);
        let slot = |scale: f32, image: f32| if scale <= 0.0 { image } else { (scale * image).max(1.0) };
        let size = Vec2::new(slot(scale.x, image.x), slot(scale.y, image.y));
        let gap = style.vec2(Prop::Spacing).unwrap_or(Vec2::NEG_ONE);
        let default = if self.real { image * 0.25 } else { self.gap() };
        let spacing = size
            + Vec2::new(
                if gap.x < 0.0 { default.x } else { image.x * gap.x },
                if gap.y < 0.0 { default.y } else { image.y * gap.y },
            );
        let min = self.pos(pos);
        let max = min.as_vec2() + (count - 1).as_vec2() * spacing + size;
        let rect = IRect { min, max: IVec2::new(pxf(max.x), pxf(max.y)) };
        let grid = SlotGrid {
            at,
            list: p[1].clone(),
            count,
            start,
            size: IVec2::new(pxf(size.x), pxf(size.y)),
            spacing,
            hovered: None,
        };
        let id = self.add(field, rect, Kind::Slots(grid), style.bool(Prop::NoClip, false));
        self.form.lists.push(id);
        Ok(())
    }

    fn listring(&mut self, desc: &str) -> Parsed {
        if let [at, list] = split_escaped(desc, ';').as_slice() {
            let at = self.location(at)?;
            self.form.rings.push((at, list.clone()));
            return Ok(());
        }
        // Without arguments: the last two lists.
        match self.form.lists.as_slice() {
            [.., a, b] if desc.is_empty() => {
                for i in [*a, *b] {
                    if let Kind::Slots(g) = &self.form.nodes[i].kind {
                        self.form.rings.push((g.at.clone(), g.list.clone()));
                    }
                }
                Ok(())
            }
            _ => Err("needs two inventory lists".into()),
        }
    }

    fn checkbox(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 3, 4)?;
        let mut pos = self.pos(pair(&p[0])?);
        let label = self.translate(&p[2]);
        let fonts = self.env.fonts;
        let size = fonts.dimension(fonts.default_font(), strip_escapes(&label).chars());
        let check = self.env.skin.check_box_width;
        let half = (size.y.max(check) + 1) / 2;
        if !self.real {
            pos.y += self.units.image.y / 2;
        }
        let rect = IRect::new(pos.x, pos.y - half, pos.x + size.x + check + 7, pos.y + half);
        let style = self.style("checkbox", &p[1], "");
        let mut field = Field::new(&p[1]);
        field.kind = FieldKind::Check;
        field.sound = style.normal().str(Prop::Sound).to_owned();
        let checked = p.get(3).is_some_and(|c| c == "true");
        let w = CheckBox::new(self.enriched(&label), checked);
        self.add(field, rect, Kind::Check(w), style.normal().bool(Prop::NoClip, false));
        Ok(())
    }

    fn scrollbar(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 5)?;
        let rect = self.spaced_rect(&p[0], &p[1])?;
        let horizontal = p[2] != "vertical";
        let mut field = Field::new(&p[3]);
        field.kind = FieldKind::Bar;
        field.send = true;
        let o = &self.bar_options;
        let mut bar = ScrollBar::new(horizontal);
        bar.arrows = o.arrows;
        bar.set_max(o.max);
        bar.set_min(o.min);
        field.position = atoi(&p[4]);
        bar.set_pos(field.position);
        bar.set_steps(o.small_step, o.large_step);
        let length = if horizontal { rect.width() } else { rect.height() };
        let range = i64::from(o.max) - i64::from(o.min) + 1;
        let page = i64::from(length) * range / i64::from(o.thumb_size);
        bar.page_size = Some(page.clamp(i32::MIN.into(), i32::MAX.into()) as i32);
        let style = self.style("scrollbar", &p[3], "");
        self.add(field, rect, Kind::Bar(bar), style.normal().bool(Prop::NoClip, false));
        Ok(())
    }

    fn scrollbar_options(&mut self, desc: &str) {
        for option in split_escaped(desc, ';') {
            let parts = split_escaped(&option, '=');
            let [name, value] = parts.as_slice() else {
                self.problem(format!("invalid scrollbar option {option:?}"));
                continue;
            };
            let number = atoi(value);
            let o = &mut self.bar_options;
            match name.as_str() {
                "max" => o.max = number,
                "min" => o.min = number,
                "smallstep" => o.small_step = if number < 0 { 10 } else { number },
                "largestep" => o.large_step = if number < 0 { 100 } else { number },
                "thumbsize" => o.thumb_size = number.max(1),
                "arrows" => {
                    o.arrows = match value.trim() {
                        "hide" => Arrows::Hide,
                        "show" => Arrows::Show,
                        _ => Arrows::Auto,
                    }
                }
                _ => self.problem(format!("unknown scrollbar option {option:?}")),
            }
        }
    }

    fn image(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 2, 4)?;
        let sized = p.len() >= 3;
        let texture = unescape(&p[if sized { 2 } else { 1 }]);
        let rect = if sized {
            self.image_rect(&p[0], &p[1])?
        } else {
            let size = self.env.textures.texture_size(&texture).unwrap_or_default();
            IRect::from_size(self.pos(pair(&p[0])?), size.as_ivec2())
        };
        let middle = p.get(3).and_then(|m| parse_middle_rect(m)).filter(|m| m.area() > 0);
        let style = self.style("image", &texture, "");
        let noclip = style.normal().bool(Prop::NoClip, self.version < 3);
        let mut field = Field::new(&texture);
        field.priority = 1;
        let picture = Picture { texture, middle: middle.unwrap_or_default(), frames: 1, ..Default::default() };
        let id = self.add(field, rect, Kind::Picture(picture), noclip);
        self.form.nodes[id].ghost = true;
        Ok(())
    }

    fn animated_image(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 6, 8)?;
        let rect = self.image_rect(&p[0], &p[1])?;
        let mut field = Field::new(&p[2]);
        field.kind = FieldKind::Animation;
        field.send = true;
        let picture = Picture {
            texture: unescape(&p[3]),
            middle: p.get(7).and_then(|m| parse_middle_rect(m)).unwrap_or_default(),
            frames: atoi(&p[4]).max(1),
            frame: p.get(6).map_or(0, |f| atoi(f).saturating_sub(1)).max(0),
            frame_ms: atoi(&p[5]).max(0) as u64,
            ..Default::default()
        };
        let style = self.style("animated_image", &p[2], "image");
        let id = self.add(field, rect, Kind::Picture(picture), style.normal().bool(Prop::NoClip, false));
        self.form.nodes[id].ghost = true;
        Ok(())
    }

    fn item_image(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 3, 3)?;
        let rect = self.image_rect(&p[0], &p[1])?;
        let mut field = Field::new("");
        field.priority = 2;
        let style = self.style("item_image", "", "");
        let stack = item::parse(&p[2], self.env.items);
        let id = self.add(field, rect, Kind::Item(stack), style.normal().bool(Prop::NoClip, false));
        self.form.nodes[id].ghost = true;
        Ok(())
    }

    fn button(&mut self, kind: &str, desc: &str) -> Parsed {
        let has_url = kind.starts_with("button_url");
        let n = if has_url { 5 } else { 4 };
        let p = self.check(desc, n, n)?;
        let rect = self.row_rect(&p[0], &p[1], true)?;
        let label = self.translate(&p[3]);
        let styles = self.style(kind, &p[2], if kind == "button" { "" } else { "button" });
        let mut field = Field::new(&p[2]);
        field.sound = styles.normal().str(Prop::Sound).to_owned();
        field.exit = kind.ends_with("_exit");
        if has_url {
            field.url.clone_from(&p[4]);
        }
        let b = Button::new(&self.env, self.enriched(&label), styles);
        let noclip = b.noclip();
        let kind = if kind == "button_key" {
            Kind::KeyButton(Box::new(KeyButton::new(b, label)))
        } else {
            field.kind = FieldKind::Button;
            field.label = label;
            Kind::Button(Box::new(b))
        };
        self.add(field, rect, kind, noclip);
        Ok(())
    }

    fn slot_sized_rect(&self, pos: &str, size: &str) -> Result<IRect, String> {
        let (p, s) = (pair(pos)?, pair(size)?);
        if self.real {
            return Ok(IRect::from_size(self.pos(p), self.image_size(s)));
        }
        let v = s * self.units.spacing - self.gap();
        Ok(IRect::from_size(self.pos(p), IVec2::new(pxf(v.x), pxf(v.y))))
    }

    fn image_button(&mut self, kind: &str, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 8)?;
        if p.len() == 6 {
            return Err("6 arguments".into());
        }
        let rect = self.slot_sized_rect(&p[0], &p[1])?;
        let (image, name, label) = (unescape(&p[2]), &p[3], unescape(&p[4]));
        let mut styles = self.style("image_button", name, "");
        let mut field = Field::new(name);
        field.kind = FieldKind::Button;
        field.exit = kind == "image_button_exit";
        field.sound = styles.normal().str(Prop::Sound).to_owned();
        if !image.is_empty() {
            styles.exact_mut(0).set(Prop::FgImg, &image);
        }
        let pressed = p.get(7).map(|s| unescape(s)).unwrap_or_default();
        if !pressed.is_empty() {
            styles.exact_mut(style::PRESSED).set(Prop::FgImg, &pressed);
        }
        if let [noclip, border, ..] = &p[5..] {
            styles.exact_mut(0).set(Prop::NoClip, noclip);
            styles.exact_mut(0).set(Prop::Border, border);
        }
        let b = Button::new(&self.env, self.enriched(&label), styles);
        field.label = label;
        let noclip = b.noclip();
        self.add(field, rect, Kind::Button(Box::new(b)), noclip);
        Ok(())
    }

    fn item_image_button(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 5)?;
        let rect = self.slot_sized_rect(&p[0], &p[1])?;
        let (item, name, label) = (unescape(&p[2]), &p[3], unescape(&p[4]));
        let stack = item::parse(&item, self.env.items);
        let tip = Tip {
            text: definition(&stack, self.env.items).description.clone(),
            color: self.form.tip_color,
            background: self.form.tip_background,
        };
        self.form.tips.insert(name.clone(), tip);
        let styles = self.style("item_image_button", name, "image_button");
        let mut field = Field::new(name);
        field.kind = FieldKind::Button;
        field.priority = 2;
        field.sound = styles.normal().str(Prop::Sound).to_owned();
        let mut b = Button::new(&self.env, self.enriched(&label), styles);
        b.item = Some(stack);
        field.label = label;
        let noclip = b.noclip();
        self.add(field, rect, Kind::Button(Box::new(b)), noclip);
        Ok(())
    }

    fn background(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 3, 5)?;
        let texture = unescape(&p[2]);
        let (pos, size) = (pair(&p[0])?, pair(&p[1])?);
        let mut min = self.pos(pos);
        if !self.real {
            let v = min.as_vec2() - self.gap() / 2.0;
            min = IVec2::new(pxf(v.x), pxf(v.y));
        }
        let mut rect = IRect::from_size(min, self.spaced_size(size));
        let mut auto = None;
        if p.get(3).is_some_and(|c| is_yes(c)) {
            auto = Some(if self.real { -self.pos(pos) } else { IVec2::new(px(pos.x.into()), px(pos.y.into())) });
            rect = IRect::default();
        }
        let middle = p.get(4).and_then(|m| parse_middle_rect(m)).unwrap_or_default();
        let mut field = Field::new(&texture);
        let kind = Kind::Backdrop(Backdrop { texture, middle, auto });
        self.add_to(self.backdrops, &mut field, rect, kind, true, false);
        Ok(())
    }

    fn table(&mut self, desc: &str, text_list: bool) -> Parsed {
        let p = self.check(desc, 4, if text_list { 6 } else { 5 })?;
        let rect = self.spaced_rect(&p[0], &p[1])?;
        let name = &p[2];
        let cells: Vec<String> = match p[3].as_str() {
            "" => vec![],
            s => split_escaped(s, ',').iter().map(|s| self.plain(s)).collect(),
        };
        let style = self.style(if text_list { "textlist" } else { "table" }, name, "");
        let style = style.normal();
        let font = style.font(self.env.fonts);
        let mut t = if text_list {
            let transparent = p.get(5).is_some_and(|t| is_yes(t));
            Table::text_list(&self.env, font, rect.height(), &cells, transparent)
        } else {
            Table::new(&self.env, font, rect.height(), &self.table_options, &self.table_columns, &cells)
        };
        if let Some(state) = self.keep.tables.get(name) {
            t.set_state(state);
        }
        if let Some(s) = p.get(4).filter(|s| !s.is_empty() && *s != "0") {
            t.select(usize::try_from(atoi(s)).unwrap_or(0));
        }
        let mut field = Field::new(name);
        field.kind = FieldKind::Table;
        self.add(field, rect, Kind::Table(Box::new(t)), style.bool(Prop::NoClip, false));
        Ok(())
    }

    fn dropdown(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 6)?;
        let name = &p[2];
        if p.get(5).is_some_and(|i| is_yes(i)) {
            self.form.index_events.insert(name.clone());
        }
        let pos = self.pos(pair(&p[0])?);
        let size = if self.real {
            let size = split_escaped(&p[1], ',');
            let size = match size.as_slice() {
                [w] => Vec2::new(atof(w), 1.0),
                [w, h] => Vec2::new(atof(w), atof(h)),
                _ => return Err("invalid size".into()),
            };
            self.image_size(size)
        } else {
            // The reference uses the vertical unit for the width.
            IVec2::new(pxf(atof(&p[1]) * self.units.spacing.y), self.units.button_height * 2)
        };
        let items = split_escaped(&p[3], ',');
        let shown = items.iter().map(|i| EnrichedString::plain(&self.plain(i))).collect();
        let selected = usize::try_from(atoi(&p[4])).ok().and_then(|i| i.checked_sub(1));
        let combo = ComboBox::new(shown, selected.filter(|_| !p[4].is_empty()));
        let style = self.style("dropdown", name, "");
        let mut field = Field::new(name);
        field.kind = FieldKind::Combo;
        field.values = items.iter().map(|i| unescape(i)).collect();
        field.send = true;
        field.sound = style.normal().str(Prop::Sound).to_owned();
        let noclip = style.normal().bool(Prop::NoClip, false);
        self.add(field, IRect::from_size(pos, size), Kind::Combo(combo), noclip);
        Ok(())
    }

    /// The label above a field.
    fn add_caption(&mut self, label: &str, rect: IRect, style: &Style) {
        if !label.is_empty() {
            let fonts = self.env.fonts;
            let height = fonts.line_height(fonts.default_font());
            let min = rect.min - IVec2::new(0, height);
            let rect = IRect { min, max: IVec2::new(rect.max.x, min.y + height) };
            let text = self.enriched(label);
            self.add_label(text, rect, style);
        }
    }

    fn password(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 4, 4)?;
        let rect = self.row_rect(&p[0], &p[1], false)?;
        let style = self.style("pwdfield", &p[2], "field");
        let style = style.normal();
        let mut e = EditBox::new("", false, false, false);
        e.password = Some('*');
        e.border = style.bool(Prop::Border, true);
        e.color = Some(text_color(style));
        e.font = style.font(self.env.fonts);
        let mut field = Field::new(&p[2]);
        field.send = true;
        self.add(field, rect, Kind::Edit(Box::new(e)), style.bool(Prop::NoClip, false));
        let label = self.translate(&p[3]);
        self.add_caption(&label, rect, style);
        Ok(())
    }

    fn field(&mut self, kind: &str, desc: &str) -> Parsed {
        let p = self.check(desc, 3, 5)?;
        if let [pos, size, name, label, default, ..] = p.as_slice() {
            let rect = if kind == "textarea" && !self.real {
                self.text_rect(pos, size)?
            } else {
                self.row_rect(pos, size, false)?
            };
            self.text_field(name, label, default, rect, kind == "textarea");
            return Ok(());
        }
        // The oldest forms are nothing but a list of fields.
        let x = self.units.rect.width() / 2 - 150;
        let min = IVec2::new(x, (self.simple_fields + 2) * 60);
        let rect = IRect::from_size(min, IVec2::new(300, self.units.button_height * 2));
        self.text_field(&p[0], &p[1], &p[2], rect, false);
        self.simple_fields = (self.simple_fields + 1).min(255);
        Ok(())
    }

    /// Text areas and formatted text in legacy coordinates.
    fn text_rect(&self, pos: &str, size: &str) -> Result<IRect, String> {
        let (p, s) = (pair(pos)?, pair(size)?);
        let u = &self.units;
        let min = self.pos(p) - u.padding + IVec2::new(0, u.button_height);
        let gap = self.gap();
        let size = IVec2::new(pxf(s.x * u.spacing.x - gap.x), pxf(s.y * u.image.y as f32 - gap.y));
        Ok(IRect::from_size(min, size))
    }

    fn text_field(&mut self, name: &str, label: &str, default: &str, rect: IRect, multi_line: bool) {
        let mut label = self.translate(label);
        let mut default = self.plain(&self.resolve(default));
        let writable = !name.is_empty();
        let mut field = Field::new(name);
        field.send = writable;
        if !writable && !multi_line {
            // Just a label, and not even in the usual place.
            let style = self.style("field", "", "");
            let text = self.enriched(&label);
            self.add_label(text, rect, style.normal());
            self.form.fields.push(field);
            return;
        }
        if !writable && default.is_empty() {
            std::mem::swap(&mut label, &mut default);
        }
        let style = self.style(if multi_line { "textarea" } else { "field" }, name, "");
        let style = style.normal();
        let mut e = EditBox::new(&default, multi_line, multi_line, multi_line);
        e.writable = writable;
        let mut valign = Align::Center;
        if multi_line {
            // Text that needs scrolling starts at the top whatever the style says.
            let fits = e.wrapped_height(&self.env, rect) <= rect.height();
            valign = if fits { style.valign() } else { Align::Start };
        } else {
            e.set_cursor(usize::MAX);
        }
        e.align = (style.halign(), valign);
        e.color = Some(text_color(style));
        e.border = style.bool(Prop::Border, true);
        if !e.border {
            e.background = Some(Color::TRANSPARENT);
        }
        e.font = style.font(self.env.fonts);
        let noclip = style.bool(Prop::NoClip, false);
        self.add_to(self.parent, &mut field, rect, Kind::Edit(Box::new(e)), noclip, writable);
        self.add_caption(&label, rect, style);
    }

    fn hypertext(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 4, 4)?;
        let rect = if self.real { self.image_rect(&p[0], &p[1])? } else { self.text_rect(&p[0], &p[1])? };
        let text = self.translate(&self.resolve(&p[3]));
        let style = self.style("hypertext", &p[2], "");
        let mut field = Field::new(&p[2]);
        field.kind = FieldKind::Hyper;
        field.sound = style.normal().str(Prop::Sound).to_owned();
        // Of the style only the sound counts here.
        let mut plain = Style::default();
        plain.set(Prop::Border, "false");
        let w = HyperText::new(&self.env, &text, &plain, Color::TRANSPARENT, Color::WHITE);
        self.add(field, rect, Kind::Hyper(Box::new(w)), false);
        Ok(())
    }

    fn hypertip(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 6)?;
        let area = p[0].contains(',');
        // The arguments after the position and size, or the name of an element.
        let rest = &p[if area { 2 } else { 1 }..];
        let [fixed, width, name, text, ..] = rest else { return Err(format!("{} arguments", p.len())) };
        let fixed = match fixed.as_str() {
            "" => None,
            s => Some(self.pos(pair(s)?)),
        };
        let em = self.env.fonts.default_font().px as f32;
        let text = self.translate(&self.resolve(text));
        self.form.fields.push(Field::new(name));
        let style = self.style("hypertip", name, "");
        let (background, color) = (self.form.tip_background, self.form.tip_color);
        let rect = if area { Some(self.spaced_rect(&p[0], &p[1])?) } else { None };
        let owner = self.form.fields.iter().find(|f| f.name == p[0] && !area).and_then(|f| f.node);
        let tip = HyperTip {
            text: Box::new(HyperText::new(&self.env, &text, style.normal(), background, color)),
            area: rect.map(|r| {
                let parent = &self.form.nodes[self.parent];
                r.offset(parent.abs.min).clip(parent.clip)
            }),
            fixed,
            width: pxf(atof(width) * em),
            parent: owner.map_or(self.parent, |o| self.form.nodes[o].parent),
        };
        if !area {
            self.form.hypertip_of.insert(p[0].clone(), self.form.hypertips.len());
        }
        self.form.hypertips.push(tip);
        Ok(())
    }

    fn label(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 2, if self.real { 3 } else { 2 })?;
        let position = pair(&p[0])?;
        let styles = self.style("label", "", "");
        let style = styles.normal();
        let size = match p.len() {
            2 => IVec2::ZERO,
            _ => {
                let v = pair(&p[1])? * self.units.image.as_vec2();
                IVec2::new(pxf(v.x), pxf(v.y))
            }
        };
        let mut text = self.enriched(&unescape(&p[if p.len() > 2 { 2 } else { 1 }]));
        // Before the text is broken into lines: those keep the colours that they were made with.
        text.set_default_color(text_color(style));
        if size != IVec2::ZERO {
            let rect = IRect::from_size(self.pos(position), size);
            let font = self.font(style);
            let wrapped = wrap_words(self.env.fonts, font, &text, rect.width());
            self.add_text(wrapped, rect, style, (style.halign(), style.valign()));
            return Ok(());
        }
        let u = self.units;
        for (i, line) in text.lines().into_iter().enumerate() {
            let width = self.env.fonts.width(self.font(style), line.chars().iter().copied());
            let rect = if self.real {
                // Centred at the position, with half a slot between lines.
                let image = u.image.y as f32;
                let mut pos = self.pos(position);
                pos.y = pxf(pos.y as f32 + image / -2.0 + image * i as f32 / 2.0);
                IRect::from_size(pos, IVec2::new(width, u.image.y))
            } else {
                // Two fifths of a slot between lines, whatever the font.
                let origin = self.pos(Vec2::ZERO).as_vec2();
                let x = pxf(origin.x + position.x * u.spacing.x);
                let y = pxf(origin.y + (position.y + 7.0 / 30.0) * u.spacing.y);
                let y = px(f64::from(y) + f64::from(i as f32 * u.spacing.y) * 2.0 / 5.0);
                IRect::new(x, y - u.button_height, x + width, y + u.button_height)
            };
            self.add_text(line, rect, style, (Align::Start, Align::Center));
        }
        Ok(())
    }

    fn font(&self, style: &Style) -> Font {
        style.font(self.env.fonts).unwrap_or_else(|| self.env.fonts.default_font())
    }

    fn add_text(&mut self, text: EnrichedString, rect: IRect, style: &Style, align: (Align, Align)) {
        let mut label = self.styled_label(text, style);
        label.align = align;
        let mut field = Field::new("");
        field.priority = 4;
        let id = self.add(field, rect, Kind::Label(label), style.bool(Prop::NoClip, false));
        self.form.nodes[id].ghost = true;
    }

    fn vertlabel(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 2, 2)?;
        let text = self.enriched(&unescape(&p[1]));
        let mut vertical = EnrichedString::default();
        for i in 0..text.len() {
            vertical.append(&text.substr(i, 1));
            vertical.push_same_color('\n');
        }
        let styles = self.style("vertlabel", "", "label");
        let style = styles.normal();
        let line = self.env.fonts.line_height(self.font(style));
        let n = i32::try_from(text.len()).unwrap_or(i32::MAX);
        let mut pos = self.pos(pair(&p[0])?);
        let image = self.units.image;
        let rect = if self.real {
            pos.x -= image.x / 2;
            IRect::from_size(pos, IVec2::new(image.x, line.saturating_mul(n)))
        } else {
            let y = pos.y + image.y / 2 - self.units.button_height;
            IRect::from_size(IVec2::new(pos.x, y), IVec2::new(15, line.saturating_mul(n.saturating_add(1))))
        };
        let mut label = self.styled_label(vertical, style);
        label.align = (Align::Center, Align::Center);
        let id = self.add(Field::new(""), rect, Kind::Label(label), style.bool(Prop::NoClip, false));
        self.form.nodes[id].ghost = true;
        Ok(())
    }

    fn tabheader(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 4, 7)?;
        let n = p.len();
        if n == 5 || (n == 7 && !self.real) {
            return Err(format!("{n} arguments"));
        }
        let pos = pair(&p[0])?;
        let u = self.units;
        // The seventh argument is a size after the position.
        let (size, rest) = match n {
            7 => (Some(split_escaped(&p[1], ',')), &p[2..]),
            _ => (None, &p[1..]),
        };
        let mut width = u.rect.width();
        let mut height = u.button_height * 2;
        if let Some(size) = &size {
            let image = u.image.as_vec2();
            match size.as_slice() {
                [h] => height = pxf(atof(h) * image.y),
                [w, h] => {
                    width = pxf(atof(w) * image.x);
                    height = pxf(atof(h) * image.y);
                }
                _ => return Err("invalid size".into()),
            }
        }
        // The position is that of the bottom.
        let min = if self.real {
            self.pos(pos) - IVec2::new(0, height)
        } else {
            let v = self.offset * u.spacing + pos * u.spacing;
            IVec2::new(pxf(v.x), pxf(v.y - height as f32))
        };
        let name = &rest[0];
        let style = self.style("tabheader", name, "");
        let style = style.normal();
        let rect = IRect::from_size(min, IVec2::new(width, height));
        let mut tabs = Tabs::new(
            split_escaped(&rest[1], ',').iter().map(|t| EnrichedString::plain(&self.plain(t))).collect(),
        );
        tabs.color = text_color(style);
        // The colour and transparency of the area below the tabs do not matter, since the
        // header takes up the whole height.
        tabs.border = rest.get(4).is_none_or(|b| b != "false");
        if let Some(i) = usize::try_from(atoi(&rest[2])).ok().and_then(|i| i.checked_sub(1)) {
            tabs.activate(&self.env, rect, i);
        }
        let mut field = Field::new(name);
        field.kind = FieldKind::Tabs;
        field.sound = style.str(Prop::Sound).to_owned();
        self.add_to(self.parent, &mut field, rect, Kind::Tabs(tabs), style.bool(Prop::NoClip, true), false);
        Ok(())
    }

    fn color_box(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 3, 3)?;
        let rect = self.spaced_rect(&p[0], &p[1])?;
        let style = self.style("box", "", "");
        let style = style.normal();
        let mut b = ColorBox {
            colors: [Color::TRANSPARENT; 4],
            border_colors: [Color::TRANSPARENT; 4],
            border_widths: [0; 4],
        };
        if let Some(c) = parse_color_alpha(&p[2], 0x8C) {
            b.colors = [c; 4];
        } else {
            b.colors = style.colors(Prop::Colors);
            b.border_colors = style.colors(Prop::BorderColors);
            b.border_widths = style.ints(Prop::BorderWidths);
        }
        let mut field = Field::new("");
        field.priority = -2;
        self.add(field, rect, Kind::Box(b), style.bool(Prop::NoClip, self.version < 3));
        Ok(())
    }

    fn bgcolor(&mut self, desc: &str, b: &mut Background) -> Parsed {
        let p = self.check(desc, 1, 3)?;
        if p.len() > 2 && self.version < 3 {
            return Err(format!("{} arguments", p.len()));
        }
        b.normal = parse_color(&p[0]).unwrap_or(b.normal);
        match p.get(1).map(String::as_str) {
            Some("both") => (b.show_normal, b.show_fullscreen) = (true, true),
            Some("neither") => (b.show_normal, b.show_fullscreen) = (false, false),
            Some(s) if !s.is_empty() || self.version < 3 => {
                b.show_fullscreen = is_yes(s);
                b.show_normal = !b.show_fullscreen;
            }
            _ => {}
        }
        if let Some(c) = p.get(2).and_then(|c| parse_color(c)) {
            b.fullscreen = c;
        }
        Ok(())
    }

    fn listcolors(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 2, 5)?;
        if p.len() == 4 {
            return Err("4 arguments".into());
        }
        let c = &mut self.colors;
        c.normal = parse_color(&p[0]).unwrap_or(c.normal);
        c.hovered = parse_color(&p[1]).unwrap_or(c.hovered);
        c.border = p.get(2).and_then(|s| parse_color(s)).or(c.border);
        if let [background, color, ..] = &p[3.min(p.len())..] {
            self.form.tip_background = parse_color(background).unwrap_or(self.form.tip_background);
            self.form.tip_color = parse_color(color).unwrap_or(self.form.tip_color);
        }
        Ok(())
    }

    fn tooltip(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 2, 5)?;
        let area = p[0].contains(',');
        let rest = &p[if area { 2 } else { 1 }..];
        let (text, colors) = match rest {
            [text] => (text, None),
            [text, background, color] => (text, Some((background, color))),
            _ => return Err(format!("{} arguments", p.len())),
        };
        let mut tip = Tip {
            text: unescape(text),
            color: self.form.tip_color,
            background: self.form.tip_background,
        };
        if let Some((background, color)) = colors {
            tip.background = parse_color(background).ok_or("invalid color")?;
            tip.color = parse_color(color).ok_or("invalid color")?;
        }
        if area {
            let rect = self.spaced_rect(&p[0], &p[1])?;
            let id = self.add(Field::new(""), rect, Kind::Group, false);
            self.form.nodes[id].ghost = true;
            self.form.tip_areas.push((id, tip));
        } else {
            self.form.tips.insert(p[0].clone(), tip);
        }
        Ok(())
    }

    fn model(&mut self, desc: &str) -> Parsed {
        let p = self.check(desc, 5, 10)?;
        let rect = self.image_rect(&p[0], &p[1])?;
        let get = |i: usize| p.get(i).map_or("", String::as_str);
        let mesh = unescape(&p[3]);
        let last = self.v.ctx.mesh_frames(&mesh).ok_or_else(|| format!("no mesh {mesh:?}"))?;
        let fps = atof(&unescape(get(9)));
        let frames = match split_escaped(get(8), ',').as_slice() {
            [a, b] => (atof(a), atof(b)),
            _ => (0.0, last),
        };
        let first = if fps >= 0.0 { frames.0 } else { frames.1 };
        let limit = |f: f32| f.max(0.0).min(last.max(0.0));
        let frames = (limit(frames.0.min(frames.1)), limit(frames.0.max(frames.1)));
        let name = unescape(&p[2]);
        let styles = self.style("model", &name, "");
        let style = styles.normal();
        let mut scene = Scene {
            mesh,
            textures: split_escaped(&p[4], ',').iter().map(|t| unescape(t)).collect(),
            background: style.color(Prop::BgColor),
            rotation: Vec2::ZERO,
            turning: is_yes(get(6)),
            mouse_control: get(7).is_empty() || is_yes(get(7)),
            frames,
            frame: first.clamp(frames.0, frames.1),
            fps,
            last: None,
            drag: IVec2::ZERO,
        };
        if let [x, y, ..] = split_escaped(get(5), ',').as_slice() {
            scene.rotate(Vec2::new(atof(x), atof(y)));
        }
        self.add(Field::new(&name), rect, Kind::Model(scene), style.bool(Prop::NoClip, false));
        Ok(())
    }
}

/// `bgcolor[]`
struct Background {
    normal: Color,
    fullscreen: Color,
    show_normal: bool,
    show_fullscreen: bool,
}

fn text_color(style: &Style) -> Color {
    style.color(Prop::TextColor).unwrap_or(Color::WHITE)
}

fn table_option(s: &str) -> TableOption {
    let s = unescape(s);
    match s.split_once('=') {
        Some((name, value)) => (name.to_owned(), value.to_owned()),
        None => (s, String::new()),
    }
}

/// Elements that look at the name to focus. The others never get it this way.
fn takes_focus(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Check(_)
            | Kind::Button(_)
            | Kind::KeyButton(_)
            | Kind::Edit(_)
            | Kind::Combo(_)
            | Kind::Bar(_)
            | Kind::Table(_)
    )
}
