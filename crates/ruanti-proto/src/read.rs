use crate::{Error, Result};
use glam::{I16Vec2, I16Vec3, IVec2, Vec2, Vec3};
use ruanti_types::{Aabb, Color, Range, SoundSpec, Tween, TweenStyle};

/// Longest string with a 32-bit length the reference accepts.
pub const LONG_STRING_MAX_LEN: usize = 64 * 1024 * 1024;

/// Cursor over a received byte buffer. All numbers are big endian.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf }
    }
    pub fn remaining(&self) -> usize {
        self.buf.len()
    }
    /// The test the protocol uses for fields that older servers leave out.
    pub fn has_more(&self) -> bool {
        !self.buf.is_empty()
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.buf.split_at_checked(n).ok_or(Error::Truncated)?;
        self.buf = tail;
        Ok(head)
    }
    pub fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.buf)
    }
    pub(crate) fn peek_rest(&self) -> &'a [u8] {
        self.buf
    }
    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, tail) = self.buf.split_first_chunk().ok_or(Error::Truncated)?;
        self.buf = tail;
        Ok(*head)
    }
    pub fn get<T: Get>(&mut self) -> Result<T> {
        T::get(self)
    }
    /// Checks a claimed element count against the bytes that are really there, so
    /// that a tiny packet cannot make us reserve memory for millions of elements.
    pub(crate) fn count(&self, count: usize, min_size: usize) -> Result<usize> {
        match count.checked_mul(min_size) {
            Some(n) if n <= self.buf.len() => Ok(count),
            _ => Err(Error::Truncated),
        }
    }
    pub fn bytes16(&mut self) -> Result<&'a [u8]> {
        let n = self.get::<u16>()?;
        self.take(n.into())
    }
    pub fn bytes32(&mut self) -> Result<&'a [u8]> {
        let n = self.get::<u32>()? as usize;
        if n > LONG_STRING_MAX_LEN {
            return Err(Error::TooLarge("long string"));
        }
        self.take(n)
    }
    /// A string with a 32-bit length. The 16-bit kind is `get::<String>()`.
    pub fn string32(&mut self) -> Result<String> {
        Ok(lossy(self.bytes32()?))
    }
    /// UTF-16 with a 16-bit length counted in code units.
    pub fn wide_string(&mut self) -> Result<String> {
        let n = self.get::<u16>()? as usize;
        let mut units =
            self.take(n * 2)?.as_chunks().0.iter().map(|c| u32::from(u16::from_be_bytes(*c)));
        let mut out = String::with_capacity(n);
        while let Some(mut c) = units.next() {
            if (0xD800..0xDC00).contains(&c)
                && let Some(low) = units.next()
            {
                c = 0x10000 + ((c & 0x3FF) << 10 | low & 0x3FF);
            }
            out.push(char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        Ok(out)
    }
    /// One line without its newline. At the end of the data the last line may lack one.
    pub(crate) fn line(&mut self) -> &'a [u8] {
        self.until(b'\n')
    }
    /// Everything up to `delim`, which is consumed too, or the whole rest.
    pub(crate) fn until(&mut self, delim: u8) -> &'a [u8] {
        match self.buf.iter().position(|&b| b == delim) {
            Some(i) => {
                let head = &self.buf[..i];
                self.buf = &self.buf[i + 1..];
                head
            }
            None => self.rest(),
        }
    }
    /// Notes bytes nobody read. That is normal with servers newer than us, and a sign of
    /// a parsing mistake with any other.
    pub(crate) fn finish(&self, what: &str) {
        if self.has_more() {
            log::trace!("{what}: {} unread bytes", self.remaining());
        }
    }
}

pub(crate) fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A value with one fixed encoding in the protocol.
pub trait Get: Sized {
    fn get(r: &mut Reader) -> Result<Self>;
}

macro_rules! get_num {
    ($($t:ty),*) => {$(
        impl Get for $t {
            fn get(r: &mut Reader) -> Result<Self> {
                Ok(<$t>::from_be_bytes(r.array()?))
            }
        }
    )*};
}
// Floats are plain IEEE 754 bits since protocol 37. The fixed-point "F1000" encoding that
// comments in networkprotocol.h still mention is no longer sent in any packet.
get_num!(u8, i8, u16, i16, u32, i32, u64, f32);

macro_rules! get_fields {
    ($($t:ty { $($f:ident),* })*) => {$(
        impl Get for $t {
            fn get(r: &mut Reader) -> Result<Self> {
                Ok(Self { $($f: r.get()?),* })
            }
        }
    )*};
}
get_fields! {
    Vec2 { x, y }
    Aabb { min, max }
}

impl Get for Vec3 {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(Vec3::new(r.get()?, r.get()?, r.get()?))
    }
}
impl Get for I16Vec2 {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(I16Vec2::new(r.get()?, r.get()?))
    }
}
impl Get for I16Vec3 {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(I16Vec3::new(r.get()?, r.get()?, r.get()?))
    }
}
impl Get for IVec2 {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(IVec2::new(r.get()?, r.get()?))
    }
}
impl Get for bool {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(r.get::<u8>()? != 0)
    }
}
impl Get for Color {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(Color(r.get()?))
    }
}
impl Get for String {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(lossy(r.bytes16()?))
    }
}
impl<T: Get> Get for Range<T> {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(Range { min: r.get()?, max: r.get()?, bias: r.get()? })
    }
}
impl<T: Get> Get for Tween<T> {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(Tween {
            style: TweenStyle::from_u8(r.get()?).unwrap_or(TweenStyle::Fwd),
            reps: r.get()?,
            beginning: r.get()?,
            start: r.get()?,
            end: r.get()?,
        })
    }
}
/// The short form used inside node and item definitions.
impl Get for SoundSpec {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(SoundSpec {
            name: r.get()?,
            gain: r.get()?,
            pitch: r.get()?,
            fade: r.get()?,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        // 1945329.25 = 0x49ED778A is from the reference's test_serialization.cpp.
        let data =
            [0x49, 0xED, 0x77, 0x8A, 0xFF, 0xFE, 0x80, 0x00, 0x00, 0x00, 0x02, 0xBF, 0x80, 0, 0];
        let mut r = Reader::new(&data);
        assert_eq!(f64::from(r.get::<f32>().unwrap()), 1945329.25);
        assert_eq!(r.get::<i16>().unwrap(), -2);
        assert_eq!(r.get::<i32>().unwrap(), i32::MIN);
        assert!(r.get::<bool>().unwrap());
        assert_eq!(r.get::<f32>().unwrap(), -1.0);
        assert_eq!(r.get::<u8>(), Err(Error::Truncated));
    }

    #[test]
    fn wide() {
        let s = |b: &[u8]| Reader::new(b).wide_string();
        // "a", U+1F600 as a surrogate pair, "é"
        assert_eq!(s(b"\0\x04\0a\xD8\x3D\xDE\0\0\xE9").unwrap(), "a\u{1F600}\u{e9}");
        // A pair cut off by the end of the string stays a lone unit.
        assert_eq!(s(b"\0\x01\xD8\x3D").unwrap(), "\u{FFFD}");
        assert_eq!(s(b"\0\x02\0a"), Err(Error::Truncated));
    }

    #[test]
    fn long_strings_are_bounded() {
        assert_eq!(Reader::new(b"\xFF\0\0\0x").bytes32(), Err(Error::TooLarge("long string")));
        assert_eq!(Reader::new(b"\0\0\0\x05 abc").bytes32(), Err(Error::Truncated));
    }
}
