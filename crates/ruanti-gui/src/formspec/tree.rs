//! The elements of a form after parsing.
use super::slots::SlotGrid;
use crate::geom::{IRect, pxf};
use crate::paint::Painter;
use crate::widgets::*;
use ruanti_types::{Color, DrawCmd, I16Vec3, IVec2, InventoryLocation, ItemStack, Vec2};
use std::collections::{HashMap, HashSet};

/// The form itself is the first node.
pub(super) const ROOT: usize = 0;

pub(super) struct Node {
    pub parent: usize,
    /// In drawing order.
    pub children: Vec<usize>,
    /// Relative to the parent.
    pub rel: IRect,
    pub abs: IRect,
    /// The visible part.
    pub clip: IRect,
    pub noclip: bool,
    /// The pointer passes through.
    pub ghost: bool,
    /// Index into the fields.
    pub field: Option<usize>,
    pub kind: Kind,
}

impl Node {
    pub fn place(&self) -> Place {
        Place { rect: self.abs, clip: self.clip }
    }
}

pub(super) enum Kind {
    Group,
    Scroll(Scroll),
    Slots(SlotGrid),
    Label(Label),
    Check(CheckBox),
    Button(Box<Button>),
    KeyButton(Box<KeyButton>),
    Edit(Box<EditBox>),
    Combo(ComboBox),
    Bar(ScrollBar),
    Table(Box<Table>),
    Tabs(Tabs),
    Hyper(Box<HyperText>),
    Picture(Picture),
    Backdrop(Backdrop),
    Box(ColorBox),
    Item(ItemStack),
    Model(Scene),
}

impl Kind {
    pub fn widget(&self) -> Option<&dyn Widget> {
        Some(match self {
            Kind::Label(w) => w,
            Kind::Check(w) => w,
            Kind::Button(w) => &**w,
            Kind::KeyButton(w) => &**w,
            Kind::Edit(w) => &**w,
            Kind::Combo(w) => w,
            Kind::Bar(w) => w,
            Kind::Table(w) => &**w,
            Kind::Tabs(w) => w,
            Kind::Hyper(w) => &**w,
            _ => return None,
        })
    }

    pub fn widget_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(match self {
            Kind::Label(w) => w,
            Kind::Check(w) => w,
            Kind::Button(w) => &mut **w,
            Kind::KeyButton(w) => &mut **w,
            Kind::Edit(w) => &mut **w,
            Kind::Combo(w) => w,
            Kind::Bar(w) => w,
            Kind::Table(w) => &mut **w,
            Kind::Tabs(w) => w,
            Kind::Hyper(w) => &mut **w,
            _ => return None,
        })
    }

    /// Whether the tab key stops here.
    pub fn is_tab_stop(&self) -> bool {
        match self {
            Kind::Check(_) | Kind::Button(_) | Kind::KeyButton(_) | Kind::Combo(_) | Kind::Table(_) => true,
            Kind::Edit(e) => e.writable,
            _ => false,
        }
    }
}

/// The moving part of a `scroll_container[]`. Its parent does the clipping.
pub(super) struct Scroll {
    pub scrollbar: String,
    /// `None` for an invalid orientation, which does not scroll.
    pub vertical: Option<bool>,
    /// Pixels per step of the scroll bar.
    pub factor: f32,
    /// If set, the range of the scroll bar follows from the contents, with this much
    /// space after them.
    pub padding: Option<i32>,
    pub bar: Option<usize>,
}

/// `image[]` and `animated_image[]`.
#[derive(Default)]
pub(super) struct Picture {
    pub texture: String,
    pub middle: IRect,
    pub frames: i32,
    pub frame: i32,
    pub frame_ms: u64,
    pub elapsed: u64,
    pub last: Option<u64>,
}

impl Picture {
    /// Go on with the animation. `height` is that of the texture, if known.
    pub fn tick(&mut self, now: u64, height: Option<u32>) {
        let Some(height) = height else { return };
        self.frames = self.frames.min(i32::try_from(height).unwrap_or(i32::MAX)).max(1);
        self.frame = self.frame.min(self.frames - 1);
        if self.frames > 1 && self.frame_ms > 0 {
            self.elapsed += self.last.map_or(0, |l| now.saturating_sub(l));
            self.last = Some(now);
            let steps = (self.elapsed / self.frame_ms) % self.frames as u64;
            self.frame = (self.frame + steps as i32) % self.frames;
            self.elapsed %= self.frame_ms;
        }
    }

    pub fn draw(&self, p: &mut Painter, at: Place) {
        let src = if self.frames > 1 {
            // The frames are on top of each other in one texture.
            let Some(size) = p.env.textures.texture_size(&self.texture) else { return };
            let size = IVec2::new(size.x as i32, size.y as i32 / self.frames);
            Some(IRect::from_size(IVec2::new(0, size.y * self.frame), size))
        } else {
            None
        };
        p.nine_slice(&self.texture, at.rect, src, self.middle, Color::WHITE, Some(at.clip));
    }
}

/// `background[]` and `background9[]`.
pub(super) struct Backdrop {
    pub texture: String,
    pub middle: IRect,
    /// Fill the form, reaching this far over its edges.
    pub auto: Option<IVec2>,
}

/// `box[]`. Colours and widths are listed clockwise, from the top-left corner and the
/// top edge on.
pub(super) struct ColorBox {
    pub colors: [Color; 4],
    pub border_colors: [Color; 4],
    pub border_widths: [i32; 4],
}

impl ColorBox {
    pub fn draw(&self, p: &mut Painter, at: Place, border_clip: Option<IRect>) {
        // Positive borders go around the box, negative ones take space from it.
        let w = self.border_widths.map(|w| w.clamp(-(1 << 20), 1 << 20));
        let [top, right, bottom, left] = w;
        let r = at.rect;
        let outer = IRect::new(
            r.min.x - left.max(0),
            r.min.y - top.max(0),
            r.max.x + right.max(0),
            r.max.y + bottom.max(0),
        );
        let inner = IRect::new(
            r.min.x - left.min(0),
            r.min.y - top.min(0),
            r.max.x + right.min(0),
            r.max.y + bottom.min(0),
        );
        let [a, b, c, d] = self.colors;
        p.gradient(inner, [a, b, d, c], Some(at.clip));
        let clip = border_clip.map_or(outer, |c| outer.clip(c));
        let edges = [
            IRect::new(outer.min.x, outer.min.y, outer.max.x, inner.min.y),
            IRect::new(inner.max.x, inner.min.y, outer.max.x, inner.max.y),
            IRect::new(outer.min.x, inner.max.y, outer.max.x, outer.max.y),
            IRect::new(outer.min.x, inner.min.y, inner.min.x, inner.max.y),
        ];
        for (edge, color) in edges.into_iter().zip(self.border_colors) {
            p.fill(edge, color, Some(clip));
        }
    }
}

/// `model[]`
pub(super) struct Scene {
    pub mesh: String,
    pub textures: Vec<String>,
    pub background: Option<Color>,
    /// Pitch and yaw of the camera's way around the model, in degrees.
    pub rotation: Vec2,
    pub turning: bool,
    pub mouse_control: bool,
    pub frames: (f32, f32),
    pub frame: f32,
    pub fps: f32,
    pub last: Option<u64>,
    pub drag: IVec2,
}

impl Scene {
    pub fn rotate(&mut self, by: Vec2) {
        // Luanti keeps the pitch between -60 and 60 in its own way: from 90 degrees on it counts
        // as looking from the other side.
        let limit = |pitch: f32| match pitch {
            p if p < 90.0 => p.min(60.0),
            p => p.max(300.0),
        };
        // It does so when the camera is turned, and again with the angle that comes out.
        let pitch = limit(limit(self.rotation.x.rem_euclid(360.0) + by.x).rem_euclid(360.0));
        let pitch = if pitch > 180.0 { pitch - 360.0 } else { pitch };
        self.rotation = Vec2::new(pitch, (self.rotation.y + by.y).rem_euclid(360.0));
    }

    pub fn tick(&mut self, now: u64) {
        let ms = self.last.map_or(0, |l| now.saturating_sub(l)) as f32;
        self.last = Some(now);
        if self.turning {
            self.rotate(Vec2::new(0.0, -0.03 * ms));
        }
        let (min, max) = self.frames;
        self.frame += self.fps * ms / 1000.0;
        if !(min..=max).contains(&self.frame) {
            let length = max - min;
            self.frame = if length > 0.0 { min + (self.frame - min).rem_euclid(length) } else { min };
        }
    }

    pub fn draw(&self, p: &mut Painter, at: Place) {
        if let Some(c) = self.background {
            p.fill(at.clip, c, None);
        }
        let model = DrawCmd::Model {
            mesh: self.mesh.clone(),
            textures: self.textures.clone(),
            // The reference squeezes the whole view into the visible part.
            rect: at.clip.into(),
            rotation: self.rotation,
            frame: self.frame,
        };
        p.command(model, at.clip, None);
    }
}

/// How the value of a field is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    Button,
    Table,
    Tabs,
    Check,
    Combo,
    Bar,
    Animation,
    Hyper,
    /// The text of the element.
    Other,
}

/// What the reference knows of each element besides the element itself.
pub(super) struct Field {
    pub name: String,
    pub kind: FieldKind,
    /// The value sent when a button is pressed.
    pub label: String,
    /// Sent with every submission.
    pub send: bool,
    pub exit: bool,
    pub url: String,
    pub sound: String,
    /// Drawing order in formspec versions before 3.
    pub priority: i32,
    /// What the entries of a drop-down menu send.
    pub values: Vec<String>,
    /// The position a scroll bar was given.
    pub position: i32,
    pub node: Option<usize>,
}

impl Field {
    pub fn new(name: &str) -> Self {
        Field {
            name: name.to_owned(),
            kind: FieldKind::Other,
            label: String::new(),
            send: false,
            exit: false,
            url: String::new(),
            sound: String::new(),
            priority: 0,
            values: vec![],
            position: 0,
            node: None,
        }
    }
}

/// Text and colours of a tooltip.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tip {
    pub text: String,
    pub color: Color,
    pub background: Color,
}

pub(super) struct HyperTip {
    pub text: Box<HyperText>,
    /// Shown while the pointer is in here, unless it belongs to an element.
    pub area: Option<IRect>,
    /// `None` to follow the pointer.
    pub fixed: Option<IVec2>,
    pub width: i32,
    pub parent: usize,
}

/// A parsed form.
pub(super) struct Form {
    pub nodes: Vec<Node>,
    pub fields: Vec<Field>,
    /// Inventory list elements.
    pub lists: Vec<usize>,
    /// Moving parts of scroll containers.
    pub containers: Vec<usize>,
    pub rings: Vec<(InventoryLocation, String)>,
    pub tips: HashMap<String, Tip>,
    pub tip_areas: Vec<(usize, Tip)>,
    pub hypertips: Vec<HyperTip>,
    /// Hypertips by the name of the element they belong to.
    pub hypertip_of: HashMap<String, usize>,
    pub close_on_enter: HashMap<String, bool>,
    /// Drop-down menus that send an index instead of a text.
    pub index_events: HashSet<String>,
    pub allow_close: bool,
    pub background: Option<Color>,
    pub fullscreen_background: Option<Color>,
    pub tip_color: Color,
    pub tip_background: Color,
    pub button_height: i32,
    pub proceed: Option<usize>,
    /// What is wrong with the formspec string.
    pub problems: Vec<String>,
}

impl Form {
    /// Nothing but the form itself, without any size.
    pub fn empty() -> Self {
        let mut f = Form {
            nodes: vec![],
            fields: vec![],
            lists: vec![],
            containers: vec![],
            rings: vec![],
            tips: HashMap::new(),
            tip_areas: vec![],
            hypertips: vec![],
            hypertip_of: HashMap::new(),
            close_on_enter: HashMap::new(),
            index_events: HashSet::new(),
            allow_close: true,
            background: None,
            fullscreen_background: None,
            tip_color: Color::WHITE,
            tip_background: Color::argb(255, 110, 130, 60),
            button_height: 0,
            proceed: None,
            problems: vec![],
        };
        f.add(ROOT, IRect::default(), Kind::Group);
        f
    }

    pub fn add(&mut self, parent: usize, rel: IRect, kind: Kind) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            parent,
            children: vec![],
            rel,
            abs: IRect::default(),
            clip: IRect::default(),
            noclip: false,
            ghost: false,
            field: None,
            kind,
        });
        if id != parent {
            self.nodes[parent].children.push(id);
        }
        id
    }

    /// Work out where everything is on the screen.
    pub fn place_all(&mut self, screen: IRect) {
        for i in 0..self.nodes.len() {
            self.place(i, screen);
        }
    }

    /// Parents come before their children, so one pass in order places all nodes.
    pub fn place(&mut self, i: usize, screen: IRect) {
        let n = &self.nodes[i];
        let (origin, outer) = match i {
            ROOT => (IVec2::ZERO, screen),
            _ => {
                let p = &self.nodes[n.parent];
                (p.abs.min, if n.noclip { screen } else { p.clip })
            }
        };
        let mut rel = n.rel;
        if let Kind::Scroll(Scroll { vertical: Some(vertical), factor, bar: Some(bar), .. }) = n.kind
            && let Kind::Bar(bar) = &self.nodes[bar].kind
        {
            let offset = pxf(bar.pos() as f32 * factor);
            if vertical { rel.min.y = offset } else { rel.min.x = offset }
        }
        let n = &mut self.nodes[i];
        n.abs = rel.offset(origin);
        n.clip = n.abs.clip(outer);
    }

    pub fn is_inside(&self, mut node: usize, ancestor: usize) -> bool {
        while node != ROOT {
            node = self.nodes[node].parent;
            if node == ancestor {
                return true;
            }
        }
        false
    }

    /// Children are cut off unless they say otherwise; those out of sight are skipped
    /// together with everything in them.
    pub fn shows(&self, child: usize) -> bool {
        let n = &self.nodes[child];
        n.noclip || self.nodes[n.parent].clip.overlaps(n.abs)
    }

    /// Order of the root's children in formspec versions before 3.
    pub fn sort_legacy(&mut self, from: usize) {
        let mut children = std::mem::take(&mut self.nodes[ROOT].children);
        if let Some(part) = children.get_mut(from..) {
            part.sort_by_key(|c| {
                self.nodes[*c].field.map_or((true, 0), |f| (false, self.fields[f].priority))
            });
        }
        self.nodes[ROOT].children = children;
    }
}

/// What has to outlive the parsing of the same form.
#[derive(Default)]
pub(super) struct Keep {
    pub tables: HashMap<String, TableState>,
    /// Name of the element to focus.
    pub focus: Option<String>,
    /// Whether `set_focus[]` works without force.
    pub new_form: bool,
    /// Whether it works at all, which it does not when only the screen changed.
    pub new_text: bool,
}

/// Where the strings come from.
#[derive(Clone, Debug, Default)]
pub(super) struct Origin {
    pub location: InventoryLocation,
    /// The node whose metadata `${name}` refers to.
    pub node: Option<I16Vec3>,
}
