use super::{Event, Place, ScrollBar, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::font::Font;
use crate::geom::{IRect, pxf};
use crate::paint::{Align, Env, Painter};
use crate::skin;
use crate::text::{EnrichedString, atof, atoi, is_yes, parse_color};
use ruanti_types::{Color, IVec2};
use std::collections::{BTreeMap, BTreeSet};

/// A `name=value` setting of a table or a column.
pub type TableOption = (String, String);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableColumn {
    pub kind: String,
    pub options: Vec<TableOption>,
}

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Text(EnrichedString),
    /// A texture and its size on the screen.
    Image(String, IVec2),
    /// The mark in front of a row that can be opened, and whether it is open.
    Tree { open: bool },
    Nothing,
}

#[derive(Clone, Debug)]
struct Cell {
    min: i32,
    max: i32,
    pos: i32,
    content: Content,
    tooltip: String,
    color: Option<Color>,
    /// Column number for the server.
    column: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Visibility {
    /// At this place among the visible rows.
    At(usize),
    #[default]
    HiddenByAncestor,
    HiddenByParent,
}

#[derive(Clone, Debug, Default)]
struct Row {
    cells: Vec<Cell>,
    indent: i32,
    visible: Visibility,
}

/// What a table keeps when its form is shown again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableState {
    /// Selected row counted from one, or zero.
    pub selected: usize,
    pub scroll: i32,
    pub opened: BTreeSet<usize>,
    typed: Vec<char>,
    typed_at: Option<u64>,
}

/// `table[]` and `textlist[]`: rows of cells, optionally as a tree.
#[derive(Clone, Debug)]
pub struct Table {
    rows: Vec<Row>,
    visible: Vec<usize>,
    /// Index into the visible rows.
    selected: Option<usize>,
    /// What the last event was about.
    column: usize,
    double_click: bool,
    is_textlist: bool,
    has_tree: bool,
    color: Color,
    background: Color,
    highlight: Color,
    highlight_text: Color,
    border: bool,
    font: Font,
    row_height: i32,
    height: i32,
    bar: ScrollBar,
    typed: Vec<char>,
    typed_at: Option<u64>,
    /// Of the cell under the pointer.
    tooltip: String,
}

fn round(v: f64) -> i32 {
    crate::geom::px((v + 0.5).floor())
}

impl Table {
    fn empty(env: &Env, font: Option<Font>, height: i32) -> Self {
        let font = font.unwrap_or_else(|| env.fonts.default_font());
        Table {
            rows: vec![],
            visible: vec![],
            selected: None,
            column: 0,
            double_click: false,
            is_textlist: false,
            has_tree: false,
            color: skin::BUTTON_TEXT,
            background: skin::HIGH_LIGHT_3D,
            highlight: skin::HIGH_LIGHT,
            highlight_text: skin::HIGH_LIGHT_TEXT,
            border: true,
            font,
            row_height: env.fonts.line_height(font) + 4,
            height,
            bar: ScrollBar::new(false),
            typed: vec![],
            typed_at: None,
            tooltip: String::new(),
        }
    }

    /// `height` is that of the widget; it limits the scrolling.
    pub fn text_list(env: &Env, font: Option<Font>, height: i32, items: &[String], transparent: bool) -> Self {
        let mut t = Table::empty(env, font, height);
        t.is_textlist = true;
        if transparent {
            t.background = Color::TRANSPARENT;
            t.border = false;
        }
        t.rows = items
            .iter()
            .map(|s| {
                // `#RRGGBB` in front colours the item, `##` means no colour follows.
                let color = s.get(..7).filter(|c| c.starts_with('#')).and_then(parse_color);
                let (text, color) = match s.strip_prefix("##") {
                    Some(rest) => (rest, None),
                    None if color.is_some() => (&s[7..], color),
                    None => (s.as_str(), None),
                };
                let cell = Cell {
                    min: 0,
                    max: 0x7fff,
                    pos: 6,
                    content: Content::Text(EnrichedString::new(text, None)),
                    tooltip: String::new(),
                    color,
                    column: 1,
                };
                Row { cells: vec![cell], ..Default::default() }
            })
            .collect();
        t.set_opened(&BTreeSet::new());
        t
    }

    /// `content` holds the cells row by row.
    pub fn new(
        env: &Env,
        font: Option<Font>,
        height: i32,
        options: &[TableOption],
        columns: &[TableColumn],
        content: &[String],
    ) -> Self {
        let mut t = Table::empty(env, font, height);
        let text_column = [TableColumn { kind: "text".into(), options: vec![] }];
        let columns = if columns.is_empty() { &text_column } else { columns };
        let mut open_depth = 0;
        for (name, value) in options {
            let color = |c: &mut Color| *c = parse_color(value).unwrap_or(*c);
            match name.as_str() {
                "color" => color(&mut t.color),
                "background" => color(&mut t.background),
                "border" => t.border = is_yes(value),
                "highlight" => color(&mut t.highlight),
                "highlight_text" => color(&mut t.highlight_text),
                "opendepth" => open_depth = atoi(value),
                _ => log::warn!("invalid table option {name:?}={value:?}"),
            }
        }

        struct Temp {
            x: i32,
            row: Row,
            /// Colours and the last column each applies to.
            colors: Vec<(Color, usize)>,
        }
        let mut rows: Vec<Temp> = (0..content.len().div_ceil(columns.len()))
            .map(|_| Temp { x: 0, row: Row::default(), colors: vec![] })
            .collect();
        let cell_text = |i: usize, j: usize| content.get(i * columns.len() + j).map_or("", String::as_str);
        // Images grow with the font but never beyond the row.
        let image_scale = (t.font.px as f32 / 16.0).max(1.0);
        let em = env.fonts.width(t.font, ['M']);
        for (j, column) in columns.iter().enumerate() {
            let kind = column.kind.as_str();
            let indented = matches!(kind, "indent" | "tree");
            let mut padding = if kind == "indent" { 0 } else { round(0.5 * f64::from(em)) };
            let mut width = if indented { round(f64::from(em) * 1.5) } else { 0 };
            let (mut tooltip, mut align) = ("", "left");
            let mut span = columns.len();
            let mut images: BTreeMap<i32, &str> = BTreeMap::new();
            let ems = |v: &str| pxf((atof(v) * em as f32 + 0.5).floor());
            for (name, value) in &column.options {
                match name.as_str() {
                    "padding" => padding = ems(value),
                    "tooltip" => tooltip = value,
                    "align" if matches!(value.as_str(), "left" | "center" | "right" | "inline") => {
                        align = value;
                    }
                    "width" => width = ems(value),
                    "span" if kind == "color" => span = atoi(value).max(0) as usize,
                    n if kind == "image" && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                        images.entry(atoi(n)).or_insert(value);
                    }
                    _ => log::warn!("invalid table column option {name:?}={value:?}"),
                }
            }
            let new_cell = Cell {
                min: 0,
                max: 0,
                pos: 0,
                content: Content::Nothing,
                tooltip: tooltip.to_owned(),
                color: None,
                column: j + 1,
            };
            match kind {
                "color" => {
                    for (i, row) in rows.iter_mut().enumerate() {
                        if let Some(c) = parse_color(cell_text(i, j)) {
                            row.colors.push((c, j.saturating_add(span)));
                        }
                    }
                }
                "indent" | "tree" => {
                    let is_tree = kind == "tree";
                    t.has_tree |= is_tree;
                    let mark = if is_tree { env.fonts.width(t.font, ['+']) } else { 0 };
                    for (i, row) in rows.iter_mut().enumerate() {
                        let indent = atoi(cell_text(i, j)).max(0);
                        if is_tree {
                            row.row.indent = indent;
                        }
                        let min = row.x.saturating_add(padding);
                        let pos = min.saturating_add(indent.saturating_mul(width)).min(1 << 24);
                        let max = pos + mark;
                        let content = if is_tree { Content::Tree { open: true } } else { Content::Nothing };
                        let color = row.colors.last().map(|c| c.0);
                        row.row.cells.push(Cell { min, max, pos, content, color, ..new_cell.clone() });
                        row.x = max;
                    }
                }
                _ => {
                    let is_image = kind == "image";
                    if !is_image && kind != "text" {
                        log::warn!("invalid table column type {kind:?}");
                    }
                    let mut xmax = 0;
                    let mut sized = Vec::with_capacity(rows.len());
                    for (i, row) in rows.iter_mut().enumerate() {
                        let (content, w) = if is_image {
                            let name = images.get(&atoi(cell_text(i, j))).copied();
                            image_cell(env, name, image_scale, t.row_height)
                        } else {
                            while row.colors.last().is_some_and(|c| c.1 < j) {
                                row.colors.pop();
                            }
                            let text = EnrichedString::new(cell_text(i, j), None);
                            let w = env.fonts.width(t.font, text.chars().iter().copied());
                            (Content::Text(text), w)
                        };
                        let w = w.max(width);
                        xmax = xmax.max(row.x.saturating_add(padding).saturating_add(w));
                        sized.push((content, w));
                    }
                    for (row, (content, w)) in rows.iter_mut().zip(sized) {
                        let min = row.x.saturating_add(padding);
                        let (pos, max) = match align {
                            "center" => (min.saturating_add(xmax).saturating_sub(w) / 2, xmax),
                            "right" => (xmax.saturating_sub(w), xmax),
                            // Every row has its own right edge.
                            "inline" => (min, min.saturating_add(w)),
                            _ => (min, xmax),
                        };
                        let color = row.colors.last().map(|c| c.0).filter(|_| !is_image);
                        row.row.cells.push(Cell { min, max, pos, content, color, ..new_cell.clone() });
                        row.x = max.min(1 << 24);
                    }
                }
            }
        }
        t.rows = rows.into_iter().map(|r| r.row).collect();
        let opened: BTreeSet<usize> = if t.has_tree {
            for i in 0..t.rows.len() {
                if !t.has_children(i) {
                    for c in &mut t.rows[i].cells {
                        if matches!(c.content, Content::Tree { .. }) {
                            c.content = Content::Nothing;
                        }
                    }
                }
            }
            (0..t.rows.len()).filter(|i| t.rows[*i].indent < open_depth).collect()
        } else {
            BTreeSet::new()
        };
        t.set_opened(&opened);
        t
    }

    fn has_children(&self, i: usize) -> bool {
        self.rows.get(i + 1).is_some_and(|next| self.rows[i].indent < next.indent)
    }

    /// The event in the form the server gets it.
    pub fn event_text(&self) -> String {
        let row = self.selected();
        if row == 0 {
            return "INV".into();
        }
        let kind = if self.double_click { "DCL" } else { "CHG" };
        if self.is_textlist { format!("{kind}:{row}") } else { format!("{kind}:{row}:{}", self.column) }
    }

    /// Selected row counted from one, or zero.
    pub fn selected(&self) -> usize {
        self.selected.and_then(|i| self.visible.get(i)).map_or(0, |i| i + 1)
    }

    /// Select a row by its number; opens the branches it is in.
    pub fn select(&mut self, number: usize) {
        let old = self.selected.take();
        self.column = 0;
        self.double_click = false;
        let Some(index) = number.checked_sub(1).filter(|_| !self.rows.is_empty()) else { return };
        let index = index.min(self.rows.len() - 1);
        let hidden = !matches!(self.rows[index].visible, Visibility::At(_));
        if hidden {
            let mut opened = self.opened();
            let mut indent = self.rows[index].indent;
            for i in (0..index).rev() {
                if self.rows[i].indent < indent {
                    opened.insert(i);
                    indent = self.rows[i].indent;
                }
            }
            self.set_opened(&opened);
        }
        self.selected = self.place_of(index);
        if self.selected != old || hidden {
            self.show_selected();
        }
    }

    fn place_of(&self, row: usize) -> Option<usize> {
        match self.rows[row].visible {
            Visibility::At(i) => Some(i),
            _ => None,
        }
    }

    pub fn state(&self) -> TableState {
        TableState {
            selected: self.selected(),
            scroll: self.bar.pos(),
            opened: if self.has_tree { self.opened() } else { BTreeSet::new() },
            typed: self.typed.clone(),
            typed_at: self.typed_at,
        }
    }

    pub fn set_state(&mut self, s: &TableState) {
        if self.has_tree {
            self.set_opened(&s.opened);
        }
        self.typed.clone_from(&s.typed);
        self.typed_at = s.typed_at;
        self.select(s.selected);
        self.bar.set_pos(s.scroll);
    }

    /// Tooltip of the cell the pointer was last seen over.
    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }

    fn opened(&self) -> BTreeSet<usize> {
        (0..self.rows.len())
            .filter(|i| self.has_children(*i) && self.rows[i + 1].visible != Visibility::HiddenByParent)
            .collect()
    }

    fn set_opened(&mut self, opened: &BTreeSet<usize>) {
        let selected = self.selected.and_then(|i| self.visible.get(i)).copied();
        let mut parents: Vec<usize> = vec![];
        let mut closed: Vec<usize> = vec![];
        self.visible.clear();
        for i in 0..self.rows.len() {
            let indent = self.rows[i].indent;
            while parents.last().is_some_and(|p| self.rows[*p].indent >= indent) {
                parents.pop();
            }
            while closed.last().is_some_and(|p| self.rows[*p].indent >= indent) {
                closed.pop();
            }
            self.rows[i].visible = if closed.is_empty() {
                self.visible.push(i);
                Visibility::At(self.visible.len() - 1)
            } else if parents.last() == closed.last() {
                Visibility::HiddenByParent
            } else {
                Visibility::HiddenByAncestor
            };
            if self.has_children(i) {
                parents.push(i);
                let is_open = opened.contains(&i);
                if !is_open {
                    closed.push(i);
                }
                for c in &mut self.rows[i].cells {
                    if let Content::Tree { open } = &mut c.content {
                        *open = is_open;
                    }
                }
            }
        }
        self.update_bar();
        if let Some(row) = selected {
            self.selected = self.place_of(row);
        }
    }

    fn update_bar(&mut self) {
        let total = self.row_height.saturating_mul(self.visible.len().min(1 << 20) as i32);
        self.bar.set_max((total - self.height).max(0));
        self.bar.set_steps(self.row_height, 2 * self.row_height);
        self.bar.page_size = Some(total);
    }

    fn show_selected(&mut self) {
        if let Some(i) = self.selected {
            let max = (i as i32).saturating_mul(self.row_height);
            let min = max - (self.height - self.row_height);
            if self.bar.pos() > max {
                self.bar.set_pos(max);
            } else if self.bar.pos() < min {
                self.bar.set_pos(min);
            }
        }
    }

    fn bar_place(&self, env: &Env, at: Place) -> Option<Place> {
        (self.bar.max() > 0)
            .then(|| at.part(at.rect.with(|r| r.min.x = r.max.x - env.skin.scrollbar_size)))
    }

    /// The nearest row, and whether the pointer is really over it.
    fn row_at(&self, r: IRect, y: i32) -> Option<(usize, bool)> {
        let last = self.visible.len().checked_sub(1)?;
        let i = (y - r.min.y - 1 + self.bar.pos()) / self.row_height;
        match usize::try_from(i) {
            Err(_) => Some((0, false)),
            Ok(i) if i <= last => Some((i, true)),
            Ok(_) => Some((last, false)),
        }
    }

    fn cell_at(&self, r: IRect, x: i32, row: usize) -> Option<&Cell> {
        let x = x - r.min.x - 1;
        self.rows[self.visible[row]].cells.iter().find(|c| x >= c.min && x <= c.max)
    }

    fn row_starts_with(&self, i: usize) -> bool {
        self.rows[self.visible[i]].cells.iter().any(|c| {
            let Content::Text(t) = &c.content else { return false };
            t.len() >= self.typed.len()
                && t.chars().iter().zip(&self.typed).all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
    }

    fn send(&mut self, column: usize, double_click: bool, out: &mut Vec<Event>) {
        self.column = column;
        self.double_click = double_click;
        out.push(Event::Table(self.event_text()));
    }

    /// Open or close the branch at a visible row; `None` does what it is not.
    /// With `follow` the selection moves to the child or parent if nothing changed.
    fn toggle(&mut self, at: usize, open: Option<bool>, follow: bool, out: &mut Vec<Event>) {
        let Some(&row) = self.visible.get(at) else { return };
        let was_open = self.rows[row].cells.iter().find_map(|c| match c.content {
            Content::Tree { open } => Some(open),
            _ => None,
        });
        let was_open = was_open.unwrap_or(false);
        let do_open = open.unwrap_or(!was_open);
        if was_open != do_open {
            let mut opened = self.opened();
            if do_open { opened.insert(row) } else { opened.remove(&row) };
            self.set_opened(&opened);
        }
        if !follow {
            return;
        }
        let indent = |i: usize| self.visible.get(i).map(|r| self.rows[*r].indent);
        let here = self.rows[row].indent;
        let mut to = at;
        if was_open && do_open {
            if indent(at + 1).is_some_and(|i| i > here) {
                to = at + 1;
            }
        } else if !was_open && !do_open {
            to = (0..at).rev().find(|i| indent(*i).is_some_and(|i| i < here)).unwrap_or(at);
        }
        if self.selected != Some(to) {
            self.selected = Some(to);
            self.show_selected();
            self.send(0, false, out);
        }
    }
}

fn image_cell(env: &Env, name: Option<&str>, scale: f32, row_height: i32) -> (Content, i32) {
    let sized = name.and_then(|n| Some((n, env.textures.texture_size(n)?.as_vec2())));
    let Some((name, size)) = sized.filter(|(_, s)| s.min_element() > 0.0) else {
        return (Content::Nothing, 0);
    };
    let mut scale = scale.min(row_height as f32 / size.y);
    if scale > 1.0 {
        // Uneven factors look bad.
        scale = scale.floor();
    }
    let size = IVec2::new(pxf(size.x * scale), pxf(size.y * scale));
    (Content::Image(name.to_owned(), size), size.x)
}

impl Widget for Table {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        if let Mouse::Wheel { up, .. } = ev {
            let step = if up < 0.0 { -3 } else { 3 } * -self.row_height / 2;
            self.bar.scroll_to(env, self.bar.target() + step, &mut vec![]);
            return true;
        }
        if let Some(place) = self.bar_place(env, at)
            && (self.bar.dragging() || place.contains(ev.pos()))
        {
            self.tooltip.clear();
            self.bar.mouse(env, place, ev, &mut vec![]);
            return true;
        }
        let p = ev.pos();
        let hit = self.row_at(at.rect, p.y);
        let cell = hit.filter(|h| h.1 && at.contains(p)).and_then(|(row, _)| self.cell_at(at.rect, p.x, row));
        let (column, is_tree) =
            cell.map_or((0, false), |c| (c.column, matches!(c.content, Content::Tree { .. })));
        self.tooltip = cell.map(|c| c.tooltip.clone()).unwrap_or_default();
        let clicks = match ev {
            Mouse::Down { button: MouseButton::Left, clicks, .. } if at.contains(p) => clicks,
            Mouse::Move { left: true, .. } => 0,
            _ => return true,
        };
        if is_tree && clicks > 0 {
            if let Some((row, _)) = hit {
                self.toggle(row, None, false, out);
            }
            return true;
        }
        let old = self.selected;
        self.selected = hit.map(|h| h.0);
        self.show_selected();
        let column = if clicks > 0 { column } else { 0 };
        if self.selected != old || column > 0 || clicks == 2 {
            self.send(column, false, out);
        }
        if clicks == 2 {
            self.send(column, true, out);
            if let Some(row) = self.selected.filter(|_| self.has_tree) {
                self.toggle(row, None, false, out);
            }
        }
        true
    }

    fn key(&mut self, env: &Env, at: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        if !ev.pressed {
            if ev.activates() {
                self.send(0, true, out);
            }
            return ev.activates();
        }
        let last = self.visible.len() as i64 - 1;
        let page = i64::from(at.rect.height() / self.row_height);
        let old = self.selected;
        let offset = match ev.key {
            Key::Down => 1,
            Key::Up => -1,
            Key::Home => -last - 1,
            Key::End => last + 1,
            Key::PageDown => page,
            Key::PageUp => -page,
            Key::Left | Key::Right => {
                if let Some(row) = self.selected {
                    self.toggle(row, Some(ev.key == Key::Right), true, out);
                }
                return true;
            }
            Key::Escape | Key::Space | Key::Tab => return false,
            _ => {
                let Some(ch) = ev.ch else { return false };
                if self.typed_at.replace(env.now).is_none_or(|t| env.now.saturating_sub(t) >= 500) {
                    self.typed.clear();
                }
                if self.typed != [ch] {
                    self.typed.push(ch);
                }
                let (n, start) = (self.visible.len(), self.selected.unwrap_or(0));
                let found = (1..n).map(|k| (start + k) % n).find(|i| self.row_starts_with(*i));
                if found.is_some() {
                    self.selected = found;
                }
                self.show_selected();
                if self.selected != old {
                    self.send(0, false, out);
                }
                return true;
            }
        };
        if last >= 0 {
            let old = old.map_or(-1, |i| i as i64);
            self.selected = Some((old + offset).clamp(0, last) as usize);
            self.show_selected();
        }
        if self.selected != old {
            self.send(0, false, out);
        }
        true
    }

    fn blur(&mut self) {
        self.bar.blur();
    }

    fn tick(&mut self, env: &Env, at: Place, _: &mut Vec<Event>) {
        if let Some(place) = self.bar_place(env, at) {
            self.bar.tick(env, place, &mut vec![]);
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let clip = Some(at.clip);
        let background = Some(self.background).filter(|c| c.a() > 0);
        if self.border {
            skin::sunken_pane(p, at.rect, background, true, clip);
        } else if let Some(c) = background {
            p.fill(at.rect, c, clip);
        }
        let bar = self.bar_place(&p.env, at);
        let mut inner = at.rect.shrink(1);
        let mut right = at.rect.max.x;
        if let Some(b) = bar {
            inner.max.x = b.rect.min.x;
            right = b.rect.min.x;
        }
        let clip = Some(at.clip.clip(inner));
        let scroll = self.bar.pos();
        let first = (scroll / self.row_height).max(0) as usize;
        let count = (at.rect.height().max(0) / self.row_height) as usize + 2;
        for (i, row) in self.visible.iter().enumerate().skip(first).take(count) {
            let y = at.rect.min.y + i as i32 * self.row_height - scroll;
            let r = IRect::new(at.rect.min.x, y, right, y + self.row_height);
            let mut color = self.color;
            if self.selected == Some(i) {
                p.fill(r, self.highlight, clip);
                color = self.highlight_text;
            }
            for c in &self.rows[*row].cells {
                let cell = IRect::new(r.min.x + c.pos, r.min.y, r.min.x + c.max, r.max.y);
                let color = c.color.unwrap_or(color);
                let mark;
                let text = match &c.content {
                    Content::Text(t) => t,
                    Content::Tree { open } => {
                        mark = EnrichedString::plain(if *open { "-" } else { "+" });
                        &mark
                    }
                    Content::Image(name, size) => {
                        let dy = ((self.row_height - size.y) / 2).max(0);
                        let r = IRect::from_size(cell.min + IVec2::new(0, dy), *size);
                        p.image(name, r, None, Color::WHITE, clip);
                        continue;
                    }
                    Content::Nothing => continue,
                };
                let mut text = text.clone();
                text.set_default_color(color);
                p.text_in(self.font, &text, cell, (Align::Start, Align::Center), clip);
            }
        }
        if let Some(bar) = bar {
            self.bar.draw(p, bar, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    const AT: IRect = IRect::new(0, 0, 200, 100);

    fn strings(s: &str) -> Vec<String> {
        s.split(',').map(str::to_owned).collect()
    }

    fn columns(s: &str) -> Vec<TableColumn> {
        let option = |o: &str| o.split_once('=').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap();
        s.split(';')
            .map(|c| {
                let mut parts = c.split(',');
                TableColumn { kind: parts.next().unwrap().into(), options: parts.map(option).collect() }
            })
            .collect()
    }

    fn table(options: &[(&str, &str)], cols: &str, cells: &str) -> Table {
        let options: Vec<_> = options.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect();
        Table::new(&env(0), Some(FONTS.default_mono()), 100, &options, &columns(cols), &strings(cells))
    }

    fn texts(out: &[Event]) -> Vec<String> {
        out.iter()
            .map(|e| match e {
                Event::Table(s) => s.clone(),
                e => panic!("{e:?}"),
            })
            .collect()
    }

    fn press(t: &mut Table, key: Key) -> Vec<String> {
        let mut out = vec![];
        t.key(&env(0), Place::free(AT), &KeyEvent::press(key), &mut out);
        texts(&out)
    }

    fn click(t: &mut Table, x: i32, row: i32, clicks: u8) -> Vec<String> {
        let mut out = vec![];
        let pos = IVec2::new(x, 2 + row * t.row_height);
        t.mouse(&env(0), Place::free(AT), Mouse::Down { pos, button: MouseButton::Left, clicks }, &mut out);
        texts(&out)
    }

    #[test]
    fn cells() {
        let em = FONTS.char_width(FONTS.default_mono(), 'M');
        let pad = (0.5 * f64::from(em) + 0.5) as i32;
        let t = table(&[], "text;text,align=right,padding=1", "a,bcd,abcd,e,ab");
        assert_eq!(t.rows.len(), 3);
        let c = &t.rows[1].cells;
        assert_eq!((c[0].min, c[0].max), (pad, pad + 4 * em));
        // Right aligned to the widest cell, three characters after a padding of one em.
        let right = c[0].max + 4 * em;
        assert_eq!((c[1].pos, c[1].max), (right - em, right));
        // The missing cell of the last row is empty.
        assert!(matches!(&t.rows[2].cells[1].content, Content::Text(t) if t.is_empty()));
        // Colours apply to as many further columns as the span says.
        let t = table(&[], "color,span=1;text;text", "#ff0000,a,b");
        let colors: Vec<_> = t.rows[0].cells.iter().map(|c| c.color).collect();
        assert_eq!(colors, [Some(Color(0xFFFF_0000)), None]);
    }

    #[test]
    fn events() {
        let mut t = table(&[], "text;text", "a,b,c,d,e,f");
        assert_eq!(t.event_text(), "INV");
        assert_eq!(press(&mut t, Key::Down), ["CHG:1:0"]);
        assert_eq!(press(&mut t, Key::End), ["CHG:3:0"]);
        assert!(press(&mut t, Key::Down).is_empty());
        let x = t.rows[0].cells[1].pos + 2;
        assert_eq!(click(&mut t, x, 1, 1), ["CHG:2:2"]);
        assert_eq!(click(&mut t, x, 1, 2), ["CHG:2:2", "DCL:2:2"]);
        let mut out = vec![];
        t.key(&env(0), Place::free(AT), &KeyEvent::release(Key::Enter), &mut out);
        assert_eq!((out.len(), t.event_text()), (1, "DCL:2:0".into()));
        t.key(&env(0), Place::free(AT), &KeyEvent::typed('E'), &mut out);
        assert_eq!(t.event_text(), "CHG:3:0");
    }

    #[test]
    fn text_list() {
        let items = strings("one,##two,#ff0000three,#zz");
        let mut t = Table::text_list(&env(0), None, 100, &items, false);
        let text = |t: &Table, i: usize| match &t.rows[i].cells[0].content {
            Content::Text(s) => s.text(),
            _ => unreachable!(),
        };
        assert_eq!([0, 1, 2, 3].map(|i| text(&t, i)), ["one", "two", "three", "#zz"]);
        assert_eq!(t.rows[2].cells[0].color, Some(Color(0xFFFF_0000)));
        assert_eq!(click(&mut t, 50, 2, 1), ["CHG:3"]);
        // Below the last row the last one is chosen, but no column hit.
        assert_eq!(click(&mut t, 50, 4, 1), ["CHG:4"]);
    }

    #[test]
    fn trees() {
        let cells = "0,a,1,b,2,c,1,d,0,e";
        let mut t = table(&[("opendepth", "1")], "tree;text", cells);
        // Row b is closed, so c is hidden.
        assert_eq!(t.visible, [0, 1, 3, 4]);
        assert_eq!(t.opened(), BTreeSet::from([0]));
        // Left closes the parent only after moving to it.
        t.select(4);
        assert_eq!(press(&mut t, Key::Left), ["CHG:1:0"]);
        assert!(press(&mut t, Key::Left).is_empty());
        assert_eq!(t.visible, [0, 4]);
        // Selecting a hidden row opens what is above it.
        t.select(3);
        assert_eq!((t.selected(), t.visible.len()), (3, 5));
        let state = t.state();
        let mut new = table(&[], "tree;text", cells);
        assert_eq!(new.visible, [0, 4]);
        new.set_state(&state);
        assert_eq!((new.selected(), new.visible.len()), (3, 5));
        // The mark itself opens and closes without selecting.
        let x = new.rows[0].cells[0].pos + 2;
        assert!(click(&mut new, x, 0, 1).is_empty());
        assert_eq!(new.visible, [0, 4]);
    }

    #[test]
    fn scrolling() {
        let mut t = table(&[], "text", &["x"; 50].join(","));
        press(&mut t, Key::End);
        assert_eq!(t.bar.pos(), 50 * t.row_height - 100);
        press(&mut t, Key::Home);
        assert_eq!(t.bar.pos(), 0);
    }
}
