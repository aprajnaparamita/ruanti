//! Drawing a form.
use super::FormMenu;
use super::tree::{HyperTip, Kind, ROOT, Tip};
use crate::ctx::View;
use crate::geom::IRect;
use crate::item;
use crate::paint::{Align, Painter};
use crate::text::EnrichedString;
use crate::widgets::{Label, Place, Widget};
use ruanti_sim::inventory::description;
use ruanti_types::{Color, DrawList, IVec2, ItemRotation, ItemStack};

/// Of the skin; only table cells use it.
const CELL_TIP: (Color, Color) = (Color(0xC800_0000), Color(0xC8FF_FFE1));

impl FormMenu {
    /// Draw the form as it was after the last call of `tick` or `handle`.
    pub fn draw(&self, v: &View, out: &mut DrawList) {
        if self.closed || self.parsed_for.is_none() {
            return;
        }
        let mut p = Painter::new(v.env(), out);
        let p = &mut p;
        let screen = Self::screen(v);
        let root = &self.form.nodes[ROOT];
        if let Some(c) = self.form.fullscreen_background {
            p.fill(screen, c, None);
        }
        if let Some(c) = self.form.background {
            p.fill(root.abs, c, Some(root.clip));
        }
        self.draw_children(p, v, ROOT);
        for n in &self.form.nodes {
            if let Kind::Combo(c) = &n.kind {
                c.draw_list(p);
            }
        }
        let field = self.tip.filter(|t| t.ready).map(|t| self.form.fields[t.on].name.as_str());
        let field_tip = field.and_then(|f| self.form.tips.get(f)).filter(|t| !t.text.is_empty());
        self.draw_hypertip(p, v, field.filter(|_| field_tip.is_none()));

        let focused = &self.form.nodes[self.focus];
        if self.show_focus && focused.kind.is_tab_stop() {
            p.outline(focused.clip, 2, Color::WHITE);
        }
        if let Some(tip) = field_tip {
            self.draw_tip(p, v, tip);
        } else if let Some(tip) = self.item_tip(v).or_else(|| self.area_tip()) {
            self.draw_tip(p, v, &tip);
        }
        self.draw_cell_tip(p, screen);
        if let Some(pointer) = self.pointer {
            self.hand.draw(p, v, pointer);
        }
        p.finish();
    }

    fn draw_children(&self, p: &mut Painter, v: &View, node: usize) {
        for &i in self.form.nodes[node].children.iter().filter(|i| self.form.shows(**i)) {
            let n = &self.form.nodes[i];
            let at = n.place();
            match &n.kind {
                Kind::Slots(g) => g.draw(p, at, v, &self.hand, &self.colors),
                Kind::Picture(x) => x.draw(p, at),
                Kind::Backdrop(b) => {
                    let rect = match b.auto {
                        Some(by) => {
                            let r = self.form.nodes[n.parent].clip;
                            IRect { min: r.min - by, max: r.max + by }
                        }
                        None => at.rect,
                    };
                    p.nine_slice(&b.texture, rect, None, b.middle, Color::WHITE, None);
                }
                Kind::Box(b) => {
                    b.draw(p, at, (!n.noclip).then(|| self.form.nodes[n.parent].clip));
                }
                Kind::Item(stack) => item::draw(p, stack, at.rect, ItemRotation::None, Some(at.clip)),
                Kind::Model(m) => m.draw(p, at),
                k => {
                    if let Some(w) = k.widget() {
                        w.draw(p, at, self.focus == i);
                    }
                }
            }
            self.draw_children(p, v, i);
        }
    }

    // ---- tooltips ----

    /// The tooltip of the item under the pointer.
    fn item_tip(&self, v: &View) -> Option<Tip> {
        let tip = |stack: &ItemStack| {
            let mut text = description(stack, v.ctx.items()).into_owned();
            if v.settings.tooltip_append_itemname {
                text = format!("{text}\n[{}]", stack.name);
            }
            Tip { text, color: self.form.tip_color, background: self.form.tip_background }
        };
        if let Some(held) = &self.hand.selected {
            let stack = v.ctx.inventory(&held.at)?.list(&held.list)?.items.get(held.index)?;
            return (v.settings.touch && !stack.is_empty()).then(|| tip(stack));
        }
        self.form.lists.iter().rev().find_map(|&i| {
            let Kind::Slots(g) = &self.form.nodes[i].kind else { return None };
            let stack = v.ctx.inventory(&g.at)?.list(&g.list)?.items.get(g.hovered?)?;
            (!stack.is_empty()).then(|| tip(stack))
        })
    }

    /// `tooltip[]` with a rectangle.
    fn area_tip(&self) -> Option<Tip> {
        let p = self.pointer?;
        let mut areas = self.form.tip_areas.iter();
        areas.find(|(i, t)| self.form.nodes[*i].clip.contains(p) && !t.text.is_empty()).map(|a| a.1.clone())
    }

    fn draw_tip(&self, p: &mut Painter, v: &View, tip: &Tip) {
        let Some(pointer) = self.pointer else { return };
        let mut text = EnrichedString::new(&tip.text, v.ctx.translations());
        text.set_default_color(tip.color);
        let fonts = p.env.fonts;
        let size = fonts.dimension(fonts.default_font(), text.chars().iter().copied());
        let gap = self.form.button_height;
        let size = size + IVec2::new(gap, 5);
        let screen = v.screen.as_ivec2();
        let mut pos = pointer + gap;
        // Where it goes if there is not enough space.
        let edge = screen - size - gap;
        let (x, y) = (edge.x < pos.x, edge.y < pos.y);
        if x {
            pos.x = edge.x;
        }
        if y {
            // In the corner it must not cover the pointer.
            pos.y = if x { screen.y - 2 * size.y - gap } else { edge.y };
        }
        if v.settings.touch {
            // Above the finger, or below it if there is no room.
            let away = gap * 3 / 2;
            pos = IVec2::new(pointer.x - size.x / 2, pointer.y - away - size.y);
            if pos.y < 0 {
                pos.y = pointer.y + away;
            }
            pos = pos.min(screen - size).max(IVec2::ZERO);
        }
        let mut label = Label::new(text);
        label.background = label.background.or(Some(tip.background));
        label.border = true;
        label.align = (Align::Center, Align::Center);
        let at = Place::free(IRect::from_size(pos, size));
        label.draw(p, at, false);
    }

    /// Tooltips of table cells come from the skin and look different.
    fn draw_cell_tip(&self, p: &mut Painter, screen: IRect) {
        let Some(rest) = self.cell_tip.filter(|t| t.ready) else { return };
        let (Some(node), Some(pointer)) = (self.form.nodes.get(rest.on), self.pointer) else { return };
        let Kind::Table(t) = &node.kind else { return };
        if t.tooltip().is_empty() {
            return;
        }
        let mut text = EnrichedString::plain(t.tooltip());
        text.set_default_color(CELL_TIP.0);
        let fonts = p.env.fonts;
        let size = fonts.dimension(fonts.default_font(), text.chars().iter().copied()) + IVec2::new(4, 0);
        let min = (pointer - IVec2::new(0, size.y + 1)).min(screen.max - size).max(IVec2::ZERO);
        let label = Label { background: Some(CELL_TIP.1), border: true, ..Label::new(text) };
        label.draw(p, Place::free(IRect::from_size(min, size)), false);
    }

    /// Show the formatted tooltip of a rectangle or of the element rested on.
    fn draw_hypertip(&self, p: &mut Painter, v: &View, field: Option<&str>) {
        let Some(pointer) = self.pointer else { return };
        let of_area = |t: &&HyperTip| t.area.is_some_and(|a| a.contains(pointer));
        let tip = field
            .and_then(|f| self.form.hypertip_of.get(f))
            .map(|i| &self.form.hypertips[*i])
            .or_else(|| self.form.hypertips.iter().find(of_area));
        let Some(tip) = tip else { return };
        let mut text = tip.text.clone();
        let size = IVec2::new(tip.width, text.height_for(tip.width));
        let screen = v.screen.as_ivec2();
        let pos = match tip.fixed {
            None => (pointer + self.form.button_height).min(screen - size),
            Some(pos) => pos.min(screen - size) + self.form.nodes[tip.parent].abs.min,
        };
        let rect = IRect::from_size(pos, size);
        let clip = rect.clip(Self::screen(v));
        text.tick(&p.env, Place { rect, clip }, &mut vec![]);
        text.draw(p, Place { rect, clip }, false);
    }
}
