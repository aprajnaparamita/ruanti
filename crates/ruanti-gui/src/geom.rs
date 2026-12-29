//! Integer rectangles, the unit all layout is done in.
use ruanti_types::{IVec2, Rect};

/// Positions beyond this many pixels are cut off, so that sums of a few coordinates
/// from an untrusted form cannot overflow.
const LIMIT: f64 = (1 << 20) as f64;

/// Convert to whole pixels the way C++ does, by dropping the fraction.
pub fn px(v: f64) -> i32 {
    v.clamp(-LIMIT, LIMIT) as i32
}

pub fn pxf(v: f32) -> i32 {
    px(v.into())
}

/// A rectangle in pixels; `min` is inside, `max` outside. It may be inverted, which
/// means that it is empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IRect {
    pub min: IVec2,
    pub max: IVec2,
}

impl IRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        IRect { min: IVec2::new(x0, y0), max: IVec2::new(x1, y1) }
    }
    pub fn from_size(min: IVec2, size: IVec2) -> Self {
        IRect { min, max: min.saturating_add(size) }
    }
    pub fn size(self) -> IVec2 {
        self.max.saturating_sub(self.min)
    }
    pub fn width(self) -> i32 {
        self.size().x
    }
    pub fn height(self) -> i32 {
        self.size().y
    }
    /// Width times height. Positive for a rectangle inverted on both axes.
    pub fn area(self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }
    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }
    pub fn center(self) -> IVec2 {
        IVec2::new(self.min.x.midpoint(self.max.x), self.min.y.midpoint(self.max.y))
    }
    pub fn contains(self, p: IVec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }
    pub fn offset(self, by: IVec2) -> Self {
        IRect { min: self.min.saturating_add(by), max: self.max.saturating_add(by) }
    }
    /// The common part; empty (but not inverted) when there is none.
    pub fn clip(self, o: IRect) -> Self {
        let min = self.min.max(o.min).min(o.max);
        IRect { min, max: self.max.min(o.max).max(min) }
    }
    pub fn overlaps(self, o: IRect) -> bool {
        self.max.cmpgt(o.min).all() && self.min.cmplt(o.max).all()
    }
    pub fn shrink(self, by: i32) -> Self {
        IRect { min: self.min.saturating_add(IVec2::splat(by)), max: self.max.saturating_sub(IVec2::splat(by)) }
    }
    pub fn with(self, f: impl FnOnce(&mut IRect)) -> Self {
        let mut r = self;
        f(&mut r);
        r
    }
}

impl From<IRect> for Rect {
    fn from(r: IRect) -> Rect {
        Rect::new(r.min.as_vec2(), r.max.max(r.min).as_vec2())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects() {
        let a = IRect::new(0, 0, 10, 20);
        assert_eq!(a.clip(IRect::new(5, 5, 50, 50)), IRect::new(5, 5, 10, 20));
        assert!(a.clip(IRect::new(30, 30, 40, 40)).is_empty());
        assert!(!a.overlaps(IRect::new(10, 0, 20, 20)));
        assert_eq!(IRect::new(4, 4, -4, -4).area(), 64);
        assert_eq!((px(1.9), px(-1.9), px(f64::NAN), px(1e300)), (1, -1, 0, 1 << 20));
    }
}
