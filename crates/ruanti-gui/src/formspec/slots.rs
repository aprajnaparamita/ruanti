//! Inventory lists and moving items around in them.
use super::tree::{Form, Kind, Node, ROOT};
use crate::ctx::{GuiAction, View};
use crate::geom::{IRect, pxf};
use crate::item;
use crate::paint::Painter;
use crate::widgets::Place;
use ruanti_proto::InventoryAction;
use ruanti_sim::inventory::{add_to_stack, stack_max, take_from_stack};
use ruanti_types::{Color, IVec2, InventoryList, InventoryLocation, ItemRotation, ItemStack, Vec2};

/// One slot of an inventory.
#[derive(Clone, Debug)]
pub(super) struct Slot {
    pub at: InventoryLocation,
    pub list: String,
    pub index: usize,
    /// How big it is drawn.
    size: IVec2,
}

impl PartialEq for Slot {
    fn eq(&self, o: &Slot) -> bool {
        self.index == o.index && self.list == o.list && self.at == o.at
    }
}

/// `listcolors[]`, which goes for all lists of a form.
#[derive(Clone, Copy, Debug)]
pub(super) struct SlotColors {
    pub normal: Color,
    pub hovered: Color,
    pub border: Option<Color>,
}

impl Default for SlotColors {
    fn default() -> Self {
        SlotColors { normal: Color(0xFF80_8080), hovered: Color(0xFFC0_C0C0), border: None }
    }
}

/// `list[]`
#[derive(Clone, Debug)]
pub(super) struct SlotGrid {
    pub at: InventoryLocation,
    pub list: String,
    /// Columns and rows.
    pub count: IVec2,
    /// The first slot shown.
    pub start: usize,
    pub size: IVec2,
    /// From one slot to the next.
    pub spacing: Vec2,
    pub hovered: Option<usize>,
}

fn find<'a>(v: &View<'a>, at: &InventoryLocation, list: &str) -> Option<&'a InventoryList> {
    v.ctx.inventory(at)?.list(list)
}

impl SlotGrid {
    fn rect(&self, place: Place, i: i32) -> IRect {
        let (x, y) = ((i % self.count.x) as f32, (i / self.count.x) as f32);
        let offset = IVec2::new(pxf(x * self.spacing.x), pxf(y * self.spacing.y));
        IRect::from_size(place.rect.min + offset, self.size)
    }

    /// The slot at a position on the screen.
    pub fn index_at(&self, v: &View, place: Place, p: IVec2) -> Option<usize> {
        if !place.contains(p) || self.count.x <= 0 || self.spacing.min_element() <= 0.0 {
            return None;
        }
        let list = find(v, &self.at, &self.list)?;
        let cell = (p - place.rect.min).as_vec2() / self.spacing;
        let i = pxf(cell.x).checked_add(pxf(cell.y).checked_mul(self.count.x)?)?;
        let index = self.start.checked_add(usize::try_from(i).ok()?)?;
        let visible = self.rect(place, i).clip(place.clip);
        (visible.contains(p) && index < list.items.len()).then_some(index)
    }

    pub fn draw(&self, p: &mut Painter, place: Place, v: &View, hand: &Hand, colors: &SlotColors) {
        let Some(list) = find(v, &self.at, &self.list) else { return };
        let shown = i64::from(self.count.x) * i64::from(self.count.y);
        let mut stacks = vec![];
        for (i, index) in (0..shown.min(1 << 20) as i32).zip(self.start..list.items.len()) {
            let rect = self.rect(place, i);
            let visible = rect.clip(place.clip);
            if visible.is_empty() {
                continue;
            }
            let hovered = self.hovered == Some(index);
            // The reference draws one more row at the top.
            let fill = visible.with(|r| r.min.y -= 1);
            p.fill(fill, if hovered { colors.hovered } else { colors.normal }, None);
            if let Some(c) = colors.border {
                let around = rect.with(|r| r.min -= IVec2::ONE).clip(place.clip);
                p.outline(around.with(|r| {
                    r.min.y -= 1;
                    r.max += IVec2::ONE;
                }), 1, c);
            }
            let slot = Slot { at: self.at.clone(), list: self.list.clone(), index, size: self.size };
            let mut stack = hand.stack(v, &slot);
            let selected = hand.selected.as_ref() == Some(&slot);
            if selected {
                take_from_stack(&mut stack, hand.amount.into());
            }
            stacks.push((stack, rect, selected, hovered));
        }
        for (stack, rect, selected, hovered) in stacks {
            let rotation = match (selected, hovered) {
                (true, _) => ItemRotation::Selected,
                (_, true) => ItemRotation::Hovered,
                _ => ItemRotation::None,
            };
            item::draw(p, &stack, rect, rotation, Some(place.clip));
        }
    }
}

/// Mouse buttons as far as inventories care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Press {
    Left,
    Right,
    Middle,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotEvent {
    Down(Press),
    Up(Press),
    /// The pointer moved while a button is held.
    Move,
    DoubleClick,
}

/// Spreading a stack evenly by dragging with the left button.
#[derive(Clone, Debug)]
struct Spread {
    /// The stack before anything was taken from it.
    stack: ItemStack,
    amount: u16,
    /// Slots dragged over and what was in them.
    slots: Vec<(Slot, ItemStack)>,
}

/// The items the player is holding with the pointer.
#[derive(Clone, Debug, Default)]
pub(super) struct Hand {
    /// Where the items still are as far as the server knows.
    pub selected: Option<Slot>,
    pub amount: u16,
    /// The button that picked the items up is still held.
    dragging: bool,
    /// Expected contents of the selected slot after a swap.
    swap: ItemStack,
    /// Send the next craft result on to the inventory.
    shift_craft: bool,
    pub held: Option<Press>,
    spread: Option<Spread>,
    /// How slots look while spreading, before anything is sent.
    preview: Vec<(Slot, ItemStack)>,
    /// Slot index at the last event.
    last_index: Option<usize>,
}

fn stacks_with(a: &ItemStack, b: &ItemStack) -> bool {
    a.name == b.name && a.wear == b.wear && a.meta == b.meta
}

fn move_action(count: u16, from: &Slot, to: &Slot) -> GuiAction {
    GuiAction::Inventory(InventoryAction::Move {
        count,
        from: from.at.clone(),
        from_list: from.list.clone(),
        from_index: from.index as i16,
        to: to.at.clone(),
        to_list: to.list.clone(),
        to_index: Some(to.index as i16),
    })
}

fn move_somewhere(count: u16, from: &Slot, to: &(InventoryLocation, String)) -> GuiAction {
    GuiAction::Inventory(InventoryAction::Move {
        count,
        from: from.at.clone(),
        from_list: from.list.clone(),
        from_index: from.index as i16,
        to: to.0.clone(),
        to_list: to.1.clone(),
        to_index: None,
    })
}

/// The slot at a position.
pub(super) fn slot_at(form: &Form, v: &View, p: IVec2) -> Option<Slot> {
    form.lists.iter().find_map(|&i| {
        let Node { kind: Kind::Slots(g), .. } = &form.nodes[i] else { return None };
        let index = g.index_at(v, form.nodes[i].place(), p)?;
        // Slot numbers are 16-bit on the wire.
        i16::try_from(index).ok()?;
        Some(Slot { at: g.at.clone(), list: g.list.clone(), index, size: g.size })
    })
}

/// The list that shift-clicking moves items to, if it exists.
fn next_in_ring<'a>(form: &'a Form, v: &View, at: &InventoryLocation, list: &str) -> Option<&'a (InventoryLocation, String)> {
    let rings = &form.rings;
    if rings.len() < 2 {
        return None;
    }
    let i = rings.iter().position(|r| r.0 == *at && r.1 == list)?;
    let next = &rings[(i + 1) % rings.len()];
    find(v, &next.0, &next.1).map(|_| next)
}

impl Hand {
    /// What a slot holds, or shows while items are being spread.
    fn stack(&self, v: &View, s: &Slot) -> ItemStack {
        match self.preview.iter().find(|p| p.0 == *s) {
            Some((_, stack)) => stack.clone(),
            None => find(v, &s.at, &s.list).and_then(|l| l.items.get(s.index)).cloned().unwrap_or_default(),
        }
    }

    /// Whether the inventory has to be kept from going back to what the server sent.
    pub fn spreading(&self) -> bool {
        self.spread.is_some()
    }

    fn deselect(&mut self) {
        self.selected = None;
        self.amount = 0;
        self.dragging = false;
    }

    /// Adjust the selection to what the inventory has now. Returns the selected stack.
    fn verify(&mut self, v: &View) -> ItemStack {
        let Some(slot) = &self.selected else { return ItemStack::default() };
        let stack = self.stack(v, slot);
        if !self.swap.is_empty() {
            if self.swap.name == stack.name && self.swap.count == stack.count {
                self.swap = ItemStack::default();
                self.amount = stack.count;
            }
        } else {
            self.amount = self.amount.min(stack.count);
        }
        if stack.is_empty() {
            self.deselect();
        }
        stack
    }

    /// Keep up with changes of the inventory. Called before every frame and event.
    pub fn update(&mut self, form: &Form, v: &View, out: &mut Vec<GuiAction>) {
        if self.selected.is_some() && (self.dragging || self.spread.is_some()) {
            return;
        }
        self.verify(v);
        // The server puts crafted items into a hidden list; take them from there.
        if self.selected.is_none() || self.shift_craft {
            let result = form.lists.iter().find_map(|&i| {
                let Kind::Slots(g) = &form.nodes[i].kind else { return None };
                if g.list != "craftpreview" {
                    return None;
                }
                let item = find(v, &g.at, "craftresult")?.items.first().filter(|s| !s.is_empty())?;
                Some((Slot { at: g.at.clone(), list: "craftresult".into(), index: 0, size: g.size }, item.count))
            });
            if let Some((slot, count)) = result {
                if self.shift_craft {
                    if let Some(to) = next_in_ring(form, v, &slot.at, "craft") {
                        out.push(move_somewhere(count, &slot, to));
                    }
                    self.shift_craft = false;
                } else {
                    self.selected = Some(slot);
                    self.amount = count;
                    self.dragging = false;
                }
            }
        }
        if self.selected.as_ref().is_some_and(|s| s.list == "craftresult") {
            self.amount = self.verify(v).count;
        }
    }

    /// Returns whether the event must not go on to anything else.
    pub fn event(
        &mut self,
        form: &Form,
        v: &View,
        ev: SlotEvent,
        pointer: IVec2,
        shift: bool,
        out: &mut Vec<GuiAction>,
    ) -> bool {
        let over = slot_at(form, v, pointer);
        let index = over.as_ref().map(|s| s.index);
        if ev == SlotEvent::Move && index == self.last_index {
            return false;
        }
        self.update(form, v, out);

        let defs = v.ctx.items();
        let inside = form.nodes[ROOT].clip.contains(pointer);
        let in_hand = self.selected.as_ref().map(|s| self.stack(v, s)).unwrap_or_default();
        let here = over.as_ref().map(|s| self.stack(v, s)).unwrap_or_default();
        let identical = over.is_some() && self.selected == over;
        let empty = over.is_some() && here.is_empty();
        let matching = self.selected.is_some() && over.is_some() && stacks_with(&in_hand, &here);

        // From the selected slot to the one under the pointer.
        let mut move_amount = 0;
        // From the slot under the pointer to the next list.
        let mut shift_amount = 0;
        // From the slot under the pointer to the selected one.
        let mut pickup_amount = 0;
        let mut drop_amount = 0;
        let mut craft_amount = 0;

        match (ev, &over) {
            (SlotEvent::Down(_), _) if self.held.is_some() => {}
            (SlotEvent::Down(b), None) => {
                self.hold(b);
                if self.selected.is_some() && !inside {
                    drop_amount = match b {
                        Press::Right | Press::WheelUp => 1,
                        Press::Middle => self.amount.min(10),
                        Press::Left => self.amount,
                        Press::WheelDown => 0,
                    };
                }
            }
            (SlotEvent::Down(b), Some(s)) if s.list == "craftpreview" => {
                self.hold(b);
                craft_amount = match b {
                    Press::Middle => 10,
                    Press::Left if shift => stack_max(&here, defs),
                    _ => 1,
                };
                self.shift_craft = shift;
            }
            (SlotEvent::Down(b), Some(s)) if self.selected.is_none() => {
                self.hold(b);
                if b != Press::WheelUp && !empty {
                    let count = match b {
                        Press::Right => here.count.div_ceil(2),
                        Press::Middle => here.count.min(10),
                        Press::WheelDown => 1,
                        _ => here.count,
                    };
                    if shift {
                        shift_amount = if b == Press::Right { 1 } else { count };
                    } else {
                        self.selected = Some(s.clone());
                        self.amount = count;
                        self.dragging = b != Press::WheelDown;
                    }
                }
            }
            (SlotEvent::Down(b), Some(s)) => {
                self.hold(b);
                if shift && !identical && matching {
                    self.move_all_like(form, v, s, &in_hand, out);
                } else if b == Press::Left && (empty || matching) {
                    // This may become a simple move, a spread or a double click.
                    self.spread = Some(Spread {
                        stack: in_hand.clone(),
                        amount: self.amount,
                        slots: vec![(s.clone(), here.clone())],
                    });
                } else {
                    match b {
                        Press::Right | Press::WheelUp => move_amount = 1,
                        Press::WheelDown => pickup_amount = here.count.min(1),
                        Press::Middle => move_amount = self.amount.min(10),
                        Press::Left => move_amount = self.amount,
                    }
                    if identical {
                        // Change how much is in the hand instead.
                        self.amount = match b {
                            Press::WheelDown if self.amount < here.count => self.amount + 1,
                            Press::WheelDown => self.amount,
                            _ => self.amount.saturating_sub(move_amount),
                        };
                        move_amount = 0;
                        pickup_amount = 0;
                    }
                }
            }
            (SlotEvent::Up(b), _) if self.held.is_some_and(|h| h != b) => {}
            (SlotEvent::Up(b), _) => {
                self.held = None;
                if self.dragging && self.selected.is_some() {
                    if over.is_some() && !identical && (empty || matching) {
                        move_amount = self.amount;
                    } else if !inside {
                        drop_amount = self.amount;
                    }
                }
                self.dragging = false;
                if b == Press::Left
                    && let Some(spread) = self.spread.take()
                {
                    let preview = std::mem::take(&mut self.preview);
                    if spread.slots.len() > 1 {
                        for (slot, before) in &spread.slots {
                            let after = preview.iter().find(|p| p.0 == *slot).map_or(0, |p| p.1.count);
                            if let Some(from) = self.selected.as_ref().filter(|s| *s != slot)
                                && after > before.count
                            {
                                out.push(move_action(after - before.count, from, slot));
                            }
                        }
                    } else if identical {
                        // Back to where it came from.
                        self.amount = 0;
                    } else if over.is_some() {
                        move_amount = self.amount;
                    }
                }
            }
            (SlotEvent::Move, Some(s)) if s.list != "craftpreview" => {
                if self.selected.is_none() && shift {
                    shift_amount = match self.held {
                        Some(Press::Right) => 1,
                        Some(Press::Middle) => here.count.min(10),
                        Some(Press::Left) => here.count,
                        _ => 0,
                    };
                } else if self.selected.is_some() {
                    if self.held != Some(Press::Left) {
                        if !self.dragging && (empty || matching) {
                            move_amount = match self.held {
                                Some(Press::Right) => 1,
                                Some(Press::Middle) => self.amount.min(10),
                                _ => 0,
                            };
                        }
                    } else if let Some(spread) = self
                        .spread
                        .as_mut()
                        .filter(|s| (empty || matching) && usize::from(s.amount) > s.slots.len())
                    {
                        if spread.slots.iter().all(|x| x.0 != *s) {
                            spread.slots.push((s.clone(), here.clone()));
                        }
                    } else if self.dragging && matching && !identical {
                        pickup_amount = here.count;
                    }
                } else if self.held == Some(Press::Left) {
                    self.selected = Some(s.clone());
                    self.amount = here.count;
                    self.dragging = true;
                }
            }
            // The first tap has taken the items up. They go on from where they still are.
            (SlotEvent::DoubleClick, Some(_)) if v.settings.touch && identical && self.spread.is_some() => {
                self.spread = None;
                self.preview.clear();
                self.swap = ItemStack::default();
                self.deselect();
                shift_amount = here.count;
            }
            // Fingers are quick, and this would surprise them.
            (SlotEvent::DoubleClick, _) if v.settings.touch => {}
            // Only when putting something down, which starts as a spread.
            (SlotEvent::DoubleClick, Some(s)) if self.spread.is_some() => {
                let stack = match (&self.selected, identical || empty) {
                    (None, _) => here.clone(),
                    (Some(_), true) => in_hand.clone(),
                    _ => ItemStack::default(),
                };
                self.collect(v, s, stack, out);
            }
            _ => {}
        }

        self.preview_spread(v);

        let mut absorbed = false;
        if let (true, Some(from), Some(to)) = (move_amount > 0, self.selected.clone(), &over) {
            let mut moving = in_hand.clone();
            moving.count = moving.count.min(move_amount);
            move_amount = moving.count;
            let mut target = here.clone();
            let (count, name) = (moving.count, moving.name.clone());
            let rest = add_to_stack(&mut target, moving, defs);
            if rest.count == count && rest.name == name {
                // Nothing fits, so the server is going to swap the two.
                if self.swap.is_empty() {
                    self.dragging = false;
                    self.swap = target;
                } else {
                    move_amount = 0;
                }
            } else {
                move_amount -= rest.count;
                self.amount = self.amount.saturating_sub(move_amount);
            }
            if move_amount > 0 {
                out.push(move_action(move_amount, &from, to));
            }
        } else if let (true, true, Some(to), Some(from)) = (pickup_amount > 0, matching, &self.selected, &over) {
            let mut moving = here.clone();
            moving.count = moving.count.min(pickup_amount);
            pickup_amount = moving.count;
            pickup_amount -= add_to_stack(&mut in_hand.clone(), moving, defs).count;
            if pickup_amount > 0 {
                self.amount = self.amount.saturating_add(pickup_amount);
                out.push(move_action(pickup_amount, from, to));
            }
        } else if let (true, Some(from)) = (shift_amount > 0, &over) {
            let count = shift_amount.min(here.count);
            if let Some(to) = next_in_ring(form, v, &from.at, &from.list).filter(|_| count > 0) {
                out.push(move_somewhere(count, from, to));
            }
        } else if let (true, Some(from)) = (drop_amount > 0, &self.selected) {
            let count = drop_amount.min(in_hand.count);
            if count > 0 {
                out.push(GuiAction::Inventory(InventoryAction::Drop {
                    count,
                    from: from.at.clone(),
                    from_list: from.list.clone(),
                    from_index: from.index as i16,
                }));
                self.amount = self.amount.saturating_sub(count);
                // A click outside closes the form, but not this one.
                absorbed = true;
            }
        } else if let (true, Some(at)) = (craft_amount > 0, &over)
            && self.selected.as_ref().is_none_or(|s| s.list == "craftresult")
        {
            out.push(GuiAction::Inventory(InventoryAction::Craft {
                count: craft_amount,
                inventory: at.at.clone(),
            }));
        }

        if self.amount == 0 && self.spread.is_none() {
            self.swap = ItemStack::default();
            self.deselect();
        }
        self.last_index = index;
        absorbed
    }

    fn hold(&mut self, b: Press) {
        if matches!(b, Press::Left | Press::Right | Press::Middle) {
            self.held = Some(b);
        }
    }

    /// Send everything like the selected items from one list to the next.
    fn move_all_like(&self, form: &Form, v: &View, s: &Slot, like: &ItemStack, out: &mut Vec<GuiAction>) {
        let (Some(to), Some(list)) = (next_in_ring(form, v, &s.at, &s.list), find(v, &s.at, &s.list)) else {
            return;
        };
        let selected = self.selected.as_ref().map(|s| s.index);
        for (index, item) in list.items.iter().enumerate().take(i16::MAX as usize) {
            // The reference skips this number even in another list.
            if selected != Some(index) && stacks_with(like, item) {
                out.push(move_somewhere(item.count, &Slot { index, ..s.clone() }, to));
            }
        }
    }

    /// Fill up a stack from the rest of its list.
    fn collect(&mut self, v: &View, s: &Slot, mut stack: ItemStack, out: &mut Vec<GuiAction>) {
        let Some(list) = find(v, &s.at, &s.list).filter(|_| !stack.is_empty()) else { return };
        for (index, item) in list.items.iter().enumerate().take(i16::MAX as usize) {
            if index == s.index || !stacks_with(&stack, item) {
                continue;
            }
            let rest = add_to_stack(&mut stack, item.clone(), v.ctx.items());
            let amount = item.count - rest.count;
            if amount > 0 {
                self.spread = None;
                self.preview.clear();
                out.push(move_action(amount, &Slot { index, ..s.clone() }, s));
                if self.selected.is_some() {
                    self.amount = self.amount.saturating_add(amount);
                }
            }
            if !rest.is_empty() {
                break;
            }
        }
    }

    /// Divide the stack among the slots dragged over so far.
    fn preview_spread(&mut self, v: &View) {
        let (Some(spread), Some(selected)) = (&self.spread, &self.selected) else { return };
        if spread.slots.len() < 2 {
            return;
        }
        let n = spread.slots.len() as u16;
        let (split, remaining) = (spread.amount / n, spread.amount % n);
        let mut from = spread.stack.clone();
        let mut amount = spread.amount;
        let mut preview = vec![];
        for (slot, before) in &spread.slots {
            if slot == selected {
                amount = amount.saturating_sub(split + remaining);
                continue;
            }
            let mut stack = before.clone();
            let add = ItemStack { count: split, ..spread.stack.clone() };
            let moved = split - add_to_stack(&mut stack, add, v.ctx.items()).count;
            amount = amount.saturating_sub(moved);
            take_from_stack(&mut from, moved.into());
            preview.push((slot.clone(), stack));
        }
        preview.push((selected.clone(), from));
        self.amount = amount;
        self.preview = preview;
    }

    /// The items at the pointer.
    pub fn draw(&self, p: &mut Painter, v: &View, pointer: IVec2) {
        let Some(slot) = &self.selected else { return };
        let mut stack = self.stack(v, slot);
        // While spreading the slot may already look empty.
        if stack.is_empty()
            && let Some(s) = &self.spread
        {
            stack = s.stack.clone();
        }
        stack.count = self.amount;
        if self.amount == 0 {
            return;
        }
        let screen = v.screen.as_ivec2();
        let min = (pointer - slot.size / 2).min(screen - slot.size).max(IVec2::ZERO);
        item::draw(p, &stack, IRect::from_size(min, slot.size), ItemRotation::Dragged, None);
    }
}
