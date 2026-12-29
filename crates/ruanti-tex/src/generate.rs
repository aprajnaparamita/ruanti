//! `ImageSource::generateImage`: the texture string grammar.

use crate::color::parse_color_string;
use crate::image::{Image, Limits};
use crate::text::{Strfnd, atoi, atoi_clamped, base64_decode, unescape};
use crate::{cube, decode, filters, ops};
use std::sync::Arc;

/// What `[applyfiltersformesh` does. The reference does nothing unless the user turned on a
/// texture filter, which is off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshFilter {
    /// Set with mip mapping or any filtering.
    pub clean_transparent: bool,
    /// Set with bilinear or trilinear filtering: smaller textures are upscaled to reach this
    /// (the `texture_min_size` setting, at least 192).
    pub min_size: Option<u32>,
}

/// Where the generator gets source images and already built textures.
pub(crate) trait Store {
    fn source_image(&mut self, name: &str) -> Option<Arc<Image>>;
    /// A finished texture for exactly this string, with the source names it used.
    fn built(&mut self, name: &str) -> Option<(Arc<Image>, Arc<[String]>)>;
}

pub(crate) struct Generator<'a, S: Store> {
    pub store: &'a mut S,
    pub limits: Limits,
    pub mesh_filter: MeshFilter,
    /// Names of the files the result depends on, found or not.
    pub sources: Vec<String>,
    allocated: u64,
    work: u64,
}

/// Why a modifier was skipped; the image it applied to stays as it was.
type Part = Result<(), &'static str>;

const NO_BASE: &str = "there is no image to modify";

impl<'a, S: Store> Generator<'a, S> {
    pub fn new(store: &'a mut S, limits: Limits, mesh_filter: MeshFilter) -> Self {
        Generator { store, limits, mesh_filter, sources: Vec::new(), allocated: 0, work: 0 }
    }

    fn used(&mut self, name: &str) {
        if !self.sources.iter().any(|s| s == name) {
            self.sources.push(name.to_owned());
        }
    }

    /// Accounts for a new image before it is made.
    fn reserve(&mut self, width: u32, height: u32) -> Part {
        if width == 0 || height == 0 || !self.limits.allows(width, height) {
            return Err("invalid image size");
        }
        self.allocated += u64::from(width) * u64::from(height);
        if self.allocated > self.limits.max_allocated {
            return Err("texture needs too much memory");
        }
        Ok(())
    }

    fn spend(&mut self, pixels: u64) -> Part {
        self.work = self.work.saturating_add(pixels);
        if self.work > self.limits.max_work { Err("texture is too expensive") } else { Ok(()) }
    }

    fn scaled(&mut self, img: &Image, width: u32, height: u32) -> Result<Image, &'static str> {
        self.reserve(width, height)?;
        Ok(img.scaled(width, height))
    }

    fn copy(&mut self, img: &Image) -> Result<Image, &'static str> {
        self.reserve(img.width, img.height)?;
        Ok(img.clone())
    }

    /// Scales the smaller (by area) of the two up to the other's size.
    fn match_sizes(&mut self, a: &mut Image, b: &mut Image) -> Part {
        if (a.width, a.height) == (b.width, b.height) {
            return Ok(());
        }
        if a.pixels() < b.pixels() {
            *a = self.scaled(a, b.width, b.height)?;
        } else {
            *b = self.scaled(b, a.width, a.height)?;
        }
        Ok(())
    }

    /// `blitBaseImage`: draws `src` over `base`, after matching their sizes.
    fn blit_base(&mut self, src: &Image, base: &mut Image) -> Part {
        self.spend(src.pixels().max(base.pixels()))?;
        let size = (base.width, base.height);
        if (src.width, src.height) == size {
            ops::blit::<false>(src, base, (0, 0), (0, 0), size);
        } else if base.pixels() < src.pixels() {
            *base = self.scaled(base, src.width, src.height)?;
            ops::blit::<false>(src, base, (0, 0), (0, 0), (src.width, src.height));
        } else {
            let src = self.scaled(src, size.0, size.1)?;
            ops::blit::<false>(&src, base, (0, 0), (0, 0), size);
        }
        Ok(())
    }

    pub fn generate(&mut self, name: &str, depth: u32) -> Option<Image> {
        if depth > self.limits.max_depth {
            log::warn!("texture string nested too deeply");
            return None;
        }
        // Split at the top-level `^`, scanning from the end as the reference's recursion does.
        // An unbalanced prefix yields no image, and the later parts apply to nothing.
        let bytes = name.as_bytes();
        let mut parts = Vec::new();
        let mut end = bytes.len();
        let mut base: Option<Image> = None;
        loop {
            // A prefix that is already built needs no rebuilding. Only the outermost few are
            // looked up: hashing every prefix of a very long string would be quadratic.
            if (1..=4).contains(&parts.len())
                && let Some((img, sources)) = self.store.built(&name[..end])
            {
                for s in sources.iter() {
                    self.used(s);
                }
                base = self.copy(&img).ok();
                break;
            }
            let mut balance = 0u8;
            let mut separator = None;
            let mut balanced = true;
            for i in (0..end).rev() {
                if i > 0 && bytes[i - 1] == b'\\' {
                    continue;
                }
                match bytes[i] {
                    b'^' if balance == 0 => {
                        separator = Some(i);
                        break;
                    }
                    b'(' => {
                        if balance == 0 {
                            balanced = false;
                            break;
                        }
                        balance -= 1;
                    }
                    b')' => balance = balance.wrapping_add(1),
                    _ => {}
                }
            }
            if !balanced || (separator.is_none() && balance > 0) {
                log::warn!("unbalanced parentheses in texture string {:?}", &name[..end]);
                break;
            }
            match separator {
                Some(i) => {
                    parts.push(&name[i + 1..end]);
                    end = i;
                }
                None => {
                    parts.push(&name[..end]);
                    break;
                }
            }
        }

        for part in parts.into_iter().rev() {
            if part.is_empty() {
                continue;
            }
            if let Some(inner) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
                let Some(top) = self.generate(inner, depth + 1) else {
                    base = None;
                    continue;
                };
                match &mut base {
                    // Unlike a plain `^`, a group is not scaled to fit.
                    Some(b) => {
                        if self.spend(top.pixels()).is_ok() {
                            ops::blit::<false>(&top, b, (0, 0), (0, 0), (top.width, top.height));
                        }
                    }
                    None => base = Some(top),
                }
            } else if let Err(why) = self.part(part, &mut base, depth) {
                let short: String = part.chars().take(80).collect();
                log::warn!("texture part {short:?} skipped: {why}");
            }
        }
        base
    }

    fn part(&mut self, part: &str, base: &mut Option<Image>, depth: u32) -> Part {
        if !part.starts_with('[') {
            return self.file(part, base);
        }
        if let Some(b) = base {
            self.spend(b.pixels())?;
        }
        let starts = |p: &str| part.starts_with(p);
        let mut sf = Strfnd::new(part);

        if starts("[crack") {
            self.crack(part, base.as_mut().ok_or(NO_BASE)?)
        } else if starts("[combine") {
            self.combine(sf, base, depth)
        } else if starts("[fill") {
            self.fill(sf, base)
        } else if starts("[brighten") {
            ops::brighten(base.as_mut().ok_or(NO_BASE)?);
            Ok(())
        } else if starts("[noalpha") {
            base.as_mut().ok_or(NO_BASE)?.map(|c| c | 0xFF00_0000);
            Ok(())
        } else if let Some(args) = part.strip_prefix("[makealpha:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            let mut sf = Strfnd::new(args);
            let r = atoi(sf.next(b',')) as u32;
            let g = atoi(sf.next(b',')) as u32;
            let b = atoi(sf.rest()) as u32;
            base.map(|c| {
                let found = ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF) == (r, g, b);
                if found { c & 0x00FF_FFFF } else { c }
            });
            Ok(())
        } else if let Some(args) = part.strip_prefix("[transform") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            let t = ops::parse_transform(args);
            self.reserve(base.width, base.height)?;
            *base = ops::transform(base, t);
            Ok(())
        } else if starts("[inventorycube") {
            if base.is_some() {
                return Err("[inventorycube must come first");
            }
            *base = Some(self.inventory_cube(part, depth)?);
            Ok(())
        } else if starts("[lowpart:") {
            sf.next(b':');
            let percent = atoi_clamped(sf.next(b':'), 0, 100) as u32;
            let file = unescape(sf.next_esc(b':'));
            let Some(img) = self.generate(&file, depth + 1) else {
                return Ok(());
            };
            if base.is_none() {
                self.reserve(img.width, img.height)?;
                *base = Some(Image::new(img.width, img.height));
            }
            let base = base.as_mut().ok_or(NO_BASE)?;
            self.spend(img.pixels())?;
            let y = (img.height * (100 - percent) / 100) as i32;
            let size = (img.width, img.height * percent / 100 + 1);
            ops::blit::<false>(&img, base, (0, y), (0, y), size);
            Ok(())
        } else if starts("[verticalframe:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let count = (atoi(sf.next(b':')) as u32).max(1);
            let index = (atoi(sf.next(b':')) as u32).min(count - 1);
            let height = (base.height / count).max(1);
            self.reserve(base.width, height)?;
            let mut img = Image::new(base.width, height);
            let y = index.wrapping_mul(height) as i32;
            let rect = [0, y, base.width as i32, y.wrapping_add(height as i32)];
            img.copy_rect(base, rect, 0, 0);
            *base = img;
            Ok(())
        } else if starts("[mask:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let file = unescape(sf.next_esc(b':'));
            let mut mask = self.generate(&file, depth + 1).ok_or("mask did not load")?;
            self.match_sizes(base, &mut mask)?;
            self.spend(base.pixels())?;
            for (d, m) in base.rgba.iter_mut().zip(&mask.rgba) {
                *d &= m;
            }
            Ok(())
        } else if starts("[multiply:") || starts("[screen:") {
            sf.next(b':');
            let color = sf.next(b':');
            let base = base.as_mut().ok_or(NO_BASE)?;
            let color = parse_color_string(color, 255).ok_or("invalid color")?;
            if starts("[multiply:") {
                ops::multiply(base, color.0);
            } else {
                ops::screen(base, color.0);
            }
            Ok(())
        } else if starts("[colorize:") {
            sf.next(b':');
            let color = sf.next(b':');
            let ratio = sf.next(b':');
            let base = base.as_mut().ok_or(NO_BASE)?;
            let color = parse_color_string(color, 255).ok_or("invalid color")?;
            let number = !ratio.is_empty() && ratio.bytes().all(|c| c.is_ascii_digit());
            let value = number.then(|| atoi_clamped(ratio, 0, 255));
            ops::colorize(base, color.0, value, ratio == "alpha");
            Ok(())
        } else if starts("[applyfiltersformesh") {
            self.apply_mesh_filter(base.as_mut().ok_or(NO_BASE)?)
        } else if starts("[resize") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let width = atoi(sf.next(b'x')) as u32;
            let height = atoi(sf.rest()) as u32;
            *base = self.scaled(base, width, height)?;
            self.spend(base.pixels())
        } else if starts("[opacity:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            ops::opacity(base, atoi_clamped(sf.rest(), 0, 255) as u32);
            Ok(())
        } else if starts("[invert:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let mode = sf.rest();
            let mask = [('a', 0xFF00_0000u32), ('r', 0x00FF_0000), ('g', 0xFF00), ('b', 0xFF)]
                .iter()
                .filter(|(c, _)| mode.contains(*c))
                .fold(0, |m, (_, bits)| m | bits);
            base.map(|c| c ^ mask);
            Ok(())
        } else if starts("[sheet:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let w = atoi(sf.next(b'x')) as u32;
            let h = atoi(sf.next(b':')) as u32;
            let x = atoi(sf.next(b',')) as u32;
            let y = atoi(sf.next(b':')) as u32;
            let side = 1..=self.limits.max_side;
            if !side.contains(&w) || !side.contains(&h) || x >= w || y >= h {
                return Err("invalid sheet size or tile");
            }
            let (tw, th) = ((base.width / w).max(1), (base.height / h).max(1));
            self.reserve(tw, th)?;
            let mut img = Image::new(tw, th);
            let (px, py) = (x.wrapping_mul(tw) as i32, y.wrapping_mul(th) as i32);
            let rect = [px, py, px.wrapping_add(tw as i32), py.wrapping_add(th as i32)];
            img.copy_rect(base, rect, 0, 0);
            *base = img;
            Ok(())
        } else if let Some(data) = part.strip_prefix("[png:") {
            let data = base64_decode(data).ok_or("malformed base64")?;
            // Loaded by content, so a JPEG or TGA works here too.
            let img = decode(&data, &self.limits).map_err(|_| "invalid image data")?;
            self.reserve(img.width, img.height)?;
            match base {
                Some(base) => self.blit_base(&img, base),
                None => {
                    *base = Some(img);
                    Ok(())
                }
            }
        } else if starts("[hsl:") || starts("[colorizehsl:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            let colorize = starts("[colorizehsl:");
            sf.next(b':');
            let hue = atoi_clamped(sf.next(b':'), -180, 360);
            let sat = if sf.at_end() {
                if colorize { 50 } else { 0 }
            } else {
                atoi_clamped(sf.next(b':'), -100, 1000)
            };
            let light =
                if sf.at_end() { 0 } else { atoi_clamped(sf.next(b':'), -100, 100) };
            ops::hue_saturation(base, hue, sat, light, colorize);
            Ok(())
        } else if starts("[overlay:") || starts("[hardlight:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let file = unescape(sf.next_esc(b':'));
            let mut img = self.generate(&file, depth + 1).ok_or("layer did not load")?;
            self.match_sizes(base, &mut img)?;
            self.spend(base.pixels())?;
            ops::overlay(&img, base, starts("[hardlight:"));
            Ok(())
        } else if starts("[contrast:") {
            let base = base.as_mut().ok_or(NO_BASE)?;
            sf.next(b':');
            let contrast = atoi_clamped(sf.next(b':'), -127, 127);
            let brightness =
                if sf.at_end() { 0 } else { atoi_clamped(sf.next(b':'), -127, 127) };
            ops::brightness_contrast(base, brightness, contrast);
            Ok(())
        } else {
            Err("unknown modifier")
        }
    }

    fn file(&mut self, name: &str, base: &mut Option<Image>) -> Part {
        self.used(name);
        let image = match self.store.source_image(name) {
            Some(image) => image,
            None => {
                log::warn!("could not load image {name:?}; using a dummy");
                Arc::new(dummy(name))
            }
        };
        match base {
            Some(base) => self.blit_base(&image, base),
            None => {
                *base = Some(self.copy(&image)?);
                Ok(())
            }
        }
    }

    /// `[crack[o][:<tiles>]:<frame_count>:<frame>`
    fn crack(&mut self, part: &str, base: &mut Image) -> Part {
        let overlay = part.as_bytes().get(6) == Some(&b'o');
        let mut sf = Strfnd::new(part);
        sf.next(b':');
        let mut frame_count = atoi(sf.next(b':'));
        let mut progression = atoi(sf.next(b':'));
        let mut tiles = 1;
        // With three arguments the first is the optional tile count.
        let third = sf.next(b':');
        if !third.is_empty() {
            tiles = frame_count;
            frame_count = progression;
            progression = atoi(third);
        }
        let tiles = u32::from(tiles as u8);
        if progression < 0 {
            return Ok(());
        }
        self.used("crack_anylength.png");
        let Some(strip) = self.store.source_image("crack_anylength.png") else {
            return Ok(());
        };
        let frames = frame_count.min(base.height as i32).max(1) as u32;
        let size = (base.width, base.height / frames);
        if tiles == 0 || size.0 == 0 || size.1 == 0 {
            return Ok(());
        }

        // The strip holds square frames from top to bottom.
        let side = strip.width;
        let index = i64::from(progression).min(i64::from(strip.height / side) - 1);
        let top = (index * i64::from(side)) as i32;
        let rect = [0, top, side as i32, top.saturating_add(side as i32)];
        let tile = (size.0 / tiles, size.1 / tiles);
        let mut crack = Image::new(0, 0);
        if tile.0 > 0 && tile.1 > 0 {
            self.reserve(tile.0, tile.1)?;
            crack = Image::new(tile.0, tile.1);
            if tile == (side, side) {
                crack.copy_rect(&strip, rect, 0, 0);
            } else {
                self.reserve(side, side)?;
                let mut frame = Image::new(side, side);
                frame.copy_rect(&strip, rect, 0, 0);
                crack = frame.scaled(tile.0, tile.1);
            }
        }
        if tiles > 1 {
            self.reserve(size.0, size.1)?;
            let mut all = Image::new(size.0, size.1);
            if crack.width > 0 {
                for i in 0..tiles {
                    for j in 0..tiles {
                        let rect = [0, 0, crack.width as i32, crack.height as i32];
                        all.copy_rect(&crack, rect, i * tile.0, j * tile.1);
                    }
                }
            }
            crack = all;
        }
        for i in 0..frames {
            self.spend(crack.pixels())?;
            let at = (0, (size.1 * i) as i32);
            if overlay {
                ops::blit::<true>(&crack, base, (0, 0), at, size);
            } else {
                ops::blit::<false>(&crack, base, (0, 0), at, size);
            }
        }
        Ok(())
    }

    /// `[combine:WxH:X,Y=name:...`
    fn combine(&mut self, mut sf: Strfnd<'_>, base: &mut Option<Image>, depth: u32) -> Part {
        sf.next(b':');
        let w = atoi(sf.next(b'x')) as u32;
        let h = atoi(sf.next(b':')) as u32;
        if base.is_none() {
            self.reserve(w, h)?;
            *base = Some(Image::new(w, h));
        }
        let base = base.as_mut().ok_or(NO_BASE)?;
        while !sf.at_end() {
            let x = atoi(sf.next(b','));
            let y = atoi(sf.next(b'='));
            let file = unescape(sf.next_esc(b':'));
            self.spend(1)?;
            if x > base.width as i32 || y > base.height as i32 {
                continue;
            }
            let Some(img) = self.generate(&file, depth + 1) else {
                continue;
            };
            self.spend(img.pixels())?;
            ops::blit::<false>(&img, base, (0, 0), (x, y), (img.width, img.height));
        }
        Ok(())
    }

    /// `[fill:WxH:color` or `[fill:WxH:X,Y:color`
    fn fill(&mut self, mut sf: Strfnd<'_>, base: &mut Option<Image>) -> Part {
        let (mut x, mut y) = (0, 0);
        sf.next(b':');
        let width = atoi(sf.next(b'x')) as u32;
        let height = atoi(sf.next(b':')) as u32;
        let first = sf.next(b',');
        let color = match parse_color_string(first, 255) {
            Some(c) => c,
            None => {
                x = atoi(first) as u32;
                y = atoi(sf.next(b':')) as u32;
                parse_color_string(sf.next(b':'), 255).ok_or("invalid color")?
            }
        };
        match base {
            Some(base) => {
                if x >= base.width || y >= base.height {
                    return Err("offset outside the image");
                }
                self.reserve(width, height)?;
                let img = Image::filled(width, height, color.0);
                self.spend(img.pixels())?;
                ops::blit::<false>(&img, base, (0, 0), (x as i32, y as i32), (width, height));
            }
            None => {
                self.reserve(width, height)?;
                *base = Some(Image::filled(width, height, color.0));
            }
        }
        Ok(())
    }

    /// `[inventorycube{top{left{right`, with `&` standing for `^` in the face names.
    fn inventory_cube(&mut self, part: &str, depth: u32) -> Result<Image, &'static str> {
        let part = part.replace('&', "^");
        let mut sf = Strfnd::new(&part);
        sf.next(b'{');
        let names = [sf.next(b'{'), sf.next(b'{'), sf.next(b'{')];
        let mut faces = Vec::with_capacity(3);
        for name in names {
            faces.push(self.generate(name, depth + 1).ok_or("a cube face did not load")?);
        }
        let size = cube::face_size([&faces[0], &faces[1], &faces[2]]);
        for face in &mut faces {
            if (face.width, face.height) != (size, size) {
                *face = self.scaled(face, size, size)?;
            }
        }
        self.reserve(9 * size, 9 * size)?;
        Ok(cube::draw(&faces[0], &faces[1], &faces[2], size))
    }

    fn apply_mesh_filter(&mut self, base: &mut Image) -> Part {
        if self.mesh_filter.clean_transparent {
            self.spend(base.pixels() * 9)?;
            filters::clean_transparent(base, 0);
        }
        let Some(min) = self.mesh_filter.min_size else {
            return Ok(());
        };
        let min = min.clamp(192, 16384);
        let scale = min.div_ceil(base.width).max(min.div_ceil(base.height));
        if scale > 1 {
            let (w, h) = (base.width.saturating_mul(scale), base.height.saturating_mul(scale));
            if self.limits.allows(w, h) {
                *base = self.scaled(base, w, h)?;
            }
        }
        Ok(())
    }
}

/// Stands in for a missing file. The reference picks a random colour; this one is derived from
/// the name, so that rebuilding gives the same pixels.
fn dummy(name: &str) -> Image {
    let h = name.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    Image::filled(1, 1, 0xFF00_0000 | h & 0x00FF_FFFF)
}
