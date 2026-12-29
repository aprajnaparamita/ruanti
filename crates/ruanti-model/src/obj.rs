//! Wavefront models.
//!
//! Luanti reads no material library. Buffers come from `g` lines alone or together with
//! `usemtl`; `usemtl` without any group changes nothing.
use crate::builder::{Builder, Vertex};
use crate::model::{Buffer, Format, Model};
use crate::num::{is_space, strtof, strtoul};
use glam::{Vec2, Vec3};
use ruanti_types::Color;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

/// Longest word Luanti looks at on a line, longest number.
const MAX_WORD: usize = 511;
const MAX_NUMBER: usize = 255;
const MAX_INDEX_DIGITS: usize = 16;

/// Orders by the numbers, so that `-0` equals `0`.
#[derive(Clone, Copy)]
struct VertexKey([f32; 8]);

impl Ord for VertexKey {
    fn cmp(&self, other: &Self) -> Ordering {
        for (a, b) in self.0.iter().zip(&other.0) {
            match a.partial_cmp(b) {
                Some(Ordering::Equal) => {}
                Some(order) => return order,
                // Neither is less, which is all a C++ map asks.
                None => return Ordering::Equal,
            }
        }
        Ordering::Equal
    }
}
impl PartialOrd for VertexKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for VertexKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for VertexKey {}

#[derive(Default)]
struct Group {
    buffer: Buffer,
    known: BTreeMap<VertexKey, usize>,
    lacks_normals: bool,
}

/// A place in the file. Words are looked for up to the next `\n`: a lone `\r` ends a line, but
/// a line that lacks a word takes it from after the `\r`, as in Luanti.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn skip(&mut self, pred: impl Fn(u8) -> bool) {
        self.pos += self.data[self.pos..]
            .iter()
            .take_while(|&&c| pred(c))
            .count();
    }

    /// Leaves the current word and returns the next one, cut to `max` bytes.
    fn word(&mut self, max: usize) -> &'a [u8] {
        self.skip(|c| !is_space(c));
        self.skip(|c| is_space(c) && c != b'\n');
        let rest = &self.data[self.pos..];
        let len = rest.iter().take(max).position(|&c| c == 0 || is_space(c));
        &rest[..len.unwrap_or(rest.len().min(max))]
    }

    fn number(&mut self) -> f32 {
        strtof(self.word(MAX_NUMBER))
    }

    fn line(&self) -> &'a [u8] {
        let rest = &self.data[self.pos..];
        &rest[..rest
            .iter()
            .position(|&c| ends_line(c))
            .unwrap_or(rest.len())]
    }

    fn next_line(&mut self) {
        self.skip(|c| !ends_line(c));
        self.skip(is_space);
    }
}

fn ends_line(c: u8) -> bool {
    matches!(c, b'\n' | b'\r')
}

/// The corners of a face line.
fn corner_words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|&c| is_space(c))
        .filter(|w| !w.is_empty())
        .skip(1)
        .map(|w| w.split(|&c| c == 0).next().unwrap_or_default())
        .take_while(|w| !w.is_empty())
        .map(|w| &w[..w.len().min(MAX_WORD)])
}

/// All buffers in the making, and the first one of each group name.
struct Groups<'a> {
    list: Vec<Group>,
    by_name: HashMap<&'a [u8], usize>,
    current: usize,
}

impl<'a> Groups<'a> {
    /// Picks the buffer for a face after `g` or `usemtl`. Without a library no material is ever
    /// known, so with a group each `usemtl` starts a new buffer, and without one it is ignored.
    fn select(&mut self, material: &[u8], group: &'a [u8]) -> Result<(), String> {
        if material.is_empty()
            && let Some(&known) = self.by_name.get(group)
        {
            self.current = known;
        } else if !group.is_empty() {
            if self.list.len() > usize::from(u16::MAX) {
                return Err("too many groups".into());
            }
            self.current = self.list.len();
            self.by_name.entry(group).or_insert(self.current);
            self.list.push(Group::default());
        }
        Ok(())
    }
}

/// Position, texture and normal index of one face corner, counted from 0. Out of range or
/// negative means absent.
fn corner_indices(word: &[u8], counts: [usize; 3]) -> [i32; 3] {
    let mut out = [-1i32; 3];
    let mut kind = 0;
    let mut digits = Vec::with_capacity(MAX_INDEX_DIGITS);
    for &c in word.iter().chain(b"\0") {
        if digits.len() >= MAX_INDEX_DIGITS {
            break;
        }
        match c {
            b'0'..=b'9' | b'-' => digits.push(c),
            b'/' | 0 => {
                let index = strtoul(&digits).0 as i32;
                out[kind] = if index < 0 {
                    index.wrapping_add(counts[kind] as i32)
                } else {
                    index - 1
                };
                digits.clear();
                if c == 0 {
                    out[kind + 1..].fill(-1);
                    break;
                }
                kind = (kind + 1) % 3;
            }
            _ => {}
        }
    }
    out
}

pub fn load(data: &[u8]) -> Result<Model, String> {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut normals: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<Vec2> = Vec::new();
    let mut groups = Groups {
        list: vec![Group::default()],
        by_name: HashMap::from([(&b""[..], 0)]),
        current: 0,
    };
    let (mut material, mut group): (&[u8], &[u8]) = (b"", b"");
    let mut changed = false;

    let mut r = Reader { data, pos: 0 };
    while r.pos < data.len() {
        let line = r.line();
        match line {
            [b'v', b' ', ..] => {
                positions.push(Vec3::new(-r.number(), r.number(), r.number()));
            }
            [b'v', b'n', ..] => normals.push(Vec3::new(-r.number(), r.number(), r.number())),
            [b'v', b't', ..] => uvs.push(Vec2::new(r.number(), 1.0 - r.number())),
            [b'g', ..] => {
                group = match r.word(MAX_WORD) {
                    b"" => b"default",
                    name => name,
                };
                changed = true;
            }
            [b'u', ..] => {
                material = r.word(MAX_WORD);
                changed = true;
            }
            [b's', ..] => _ = r.word(MAX_WORD),
            [b'f', ..] => {
                if std::mem::take(&mut changed) {
                    groups.select(material, group)?;
                }
                let g = &mut groups.list[groups.current];
                let mut corners = Vec::new();
                for word in corner_words(line) {
                    let counts = [positions.len(), uvs.len(), normals.len()];
                    let [p, t, n] = corner_indices(word, counts).map(|i| i as usize);
                    let Some(&position) = positions.get(p) else {
                        return Err(format!("invalid vertex in face {:?}", lossy(line)));
                    };
                    let normal = normals.get(n).copied();
                    g.lacks_normals |= normal.is_none();
                    let v = Vertex {
                        position,
                        normal: normal.unwrap_or_default(),
                        uv: uvs.get(t).copied().unwrap_or_default(),
                        color: Color(0xFFCC_CCCC),
                    };
                    let (a, b, c) = (v.position, v.normal, v.uv);
                    let key = VertexKey([a.x, a.y, a.z, b.x, b.y, b.z, c.x, c.y]);
                    let index = *g.known.entry(key).or_insert_with(|| {
                        g.buffer.push(v);
                        g.buffer.positions.len() - 1
                    });
                    corners.push(index);
                }
                let [first, rest @ ..] = &corners[..] else {
                    return Err("face without vertices".into());
                };
                if rest.len() < 2 {
                    return Err(format!("too few vertices in face {:?}", lossy(line)));
                }
                for pair in rest.windows(2) {
                    let (a, b, c) = (pair[1], pair[0], *first);
                    if a != b && a != c && b != c {
                        // Wraps in buffers with more than 65536 vertices, as in Luanti.
                        g.buffer.indices.extend([a as u16, b as u16, c as u16]);
                    }
                }
            }
            _ => {}
        }
        r.next_line();
    }

    let mut out = Builder::new(Format::Obj);
    for g in groups.list {
        if g.buffer.indices.is_empty() {
            continue;
        }
        let i = out.add_buffer()?;
        out.buffers[i] = Buffer {
            texture_slot: i as u32,
            ..g.buffer
        };
        if g.lacks_normals {
            out.buffers[i].recalculate_normals(false);
        }
    }
    if out.buffers.is_empty() {
        return Err("no faces".into());
    }
    out.finish()
}

fn lossy(line: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(&line[..line.len().min(100)])
}
