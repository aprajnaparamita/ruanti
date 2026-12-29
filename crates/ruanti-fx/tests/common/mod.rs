//! Reads what the harnesses in tests/reference wrote: little endian 32-bit words.
#![allow(dead_code)]

pub mod world;

use glam::{Mat4, Vec2, Vec3};
use ruanti_fx::FxVertex;
use ruanti_types::Color;

pub struct Words {
    data: Vec<u8>,
    at: usize,
}

impl Words {
    pub fn open(name: &str) -> Self {
        let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
        Words { data: std::fs::read(path).unwrap(), at: 0 }
    }
    pub fn u(&mut self) -> u32 {
        let w = self.data[self.at..self.at + 4].try_into().unwrap();
        self.at += 4;
        u32::from_le_bytes(w)
    }
    pub fn i(&mut self) -> i32 {
        self.u() as i32
    }
    pub fn b(&mut self) -> bool {
        self.u() != 0
    }
    pub fn f(&mut self) -> f32 {
        f32::from_bits(self.u())
    }
    pub fn c(&mut self) -> Color {
        Color(self.u())
    }
    pub fn v2(&mut self) -> Vec2 {
        Vec2::new(self.f(), self.f())
    }
    pub fn v3(&mut self) -> Vec3 {
        Vec3::new(self.f(), self.f(), self.f())
    }
    pub fn m(&mut self) -> Mat4 {
        Mat4::from_cols_array(&std::array::from_fn(|_| self.f()))
    }
    pub fn vert(&mut self) -> FxVertex {
        FxVertex::new(self.v3(), [self.f(), self.f()], self.c())
    }
    pub fn s(&mut self) -> String {
        let n = self.u() as usize;
        let s = String::from_utf8(self.data[self.at..self.at + n].to_vec()).unwrap();
        self.at += n.div_ceil(4) * 4;
        s
    }
    pub fn is_done(&self) -> bool {
        self.at == self.data.len()
    }
}

#[track_caller]
pub fn near(a: f32, b: f32, tolerance: f32, what: &str) {
    assert!((a - b).abs() <= tolerance || a == b, "{what}: {a} instead of {b}");
}

#[track_caller]
pub fn near3(a: Vec3, b: Vec3, tolerance: f32, what: &str) {
    assert!((a - b).abs().max_element() <= tolerance, "{what}: {a} instead of {b}");
}

#[track_caller]
pub fn same_vertex(a: &FxVertex, b: &FxVertex, tolerance: f32, what: &str) {
    near3(a.position(), b.position(), tolerance, what);
    near(a.uv[0], b.uv[0], 1e-5, what);
    near(a.uv[1], b.uv[1], 1e-5, what);
    assert_eq!(a.color, b.color, "{what}");
}
