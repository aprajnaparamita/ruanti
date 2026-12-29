//! Items as inventories show them: the picture with its wear bar and count.
use crate::geom::IRect;
use crate::paint::Painter;
use crate::text::{EnrichedString, atoi, strip_escapes};
use ruanti_proto::{normalize_stack, parse_item_string};
use ruanti_sim::inventory::{meta_text, wear_bar};
use ruanti_types::{Color, IVec2, ItemDefs, ItemRotation, ItemStack};

/// The stack an item string such as `default:stone 5` stands for. A broken one gives
/// an empty stack.
pub fn parse(s: &str, items: &ItemDefs) -> ItemStack {
    let mut stack = parse_item_string(s.as_bytes()).unwrap_or_else(|e| {
        log::warn!("item string {s:?}: {e}");
        ItemStack::default()
    });
    normalize_stack(&mut stack, items);
    stack
}

/// Draw a stack with everything that goes with it.
pub fn draw(p: &mut Painter, stack: &ItemStack, r: IRect, rotation: ItemRotation, clip: Option<IRect>) {
    if stack.is_empty() {
        return;
    }
    p.item(stack, r, rotation, clip);

    if let Some((left, color)) = wear_bar(stack, p.env.items) {
        let (pad_x, pad_y) = (r.width() as f32 / 16.0, r.height() as f32 / 16.0);
        let bar = IRect::new(
            (r.min.x as f32 + pad_x) as i32,
            (r.max.y as f32 - pad_y - pad_y) as i32,
            (r.max.x as f32 - pad_x) as i32,
            (r.max.y as f32 - pad_y) as i32,
        );
        let mid = ((1.0 - left) * bar.min.x as f32 + left * bar.max.x as f32) as i32;
        p.fill(bar.with(|b| b.max.x = mid), color, clip);
        p.fill(bar.with(|b| b.min.x = mid), Color::BLACK, clip);
    }

    let count = meta_text(&stack.meta, "count_meta");
    let count = match &*count {
        "" if stack.count < 2 => return,
        "" => stack.count.to_string(),
        s => s.to_owned(),
    };
    let font = p.env.fonts.default_font();
    let size = p.env.fonts.dimension(font, strip_escapes(&count).chars());
    let align = atoi(&meta_text(&stack.meta, "count_alignment"));
    let place = |bits: i32, min: i32, max: i32, size: i32| match bits & 3 {
        1 => min,
        2 => (min + max - size) / 2,
        _ => max - size,
    };
    let pos = IVec2::new(
        place(align, r.min.x, r.max.x, size.x),
        place(align >> 2, r.min.y, r.max.y, size.y),
    );
    let clip = clip.map_or(r, |c| r.clip(c));
    p.text(font, &EnrichedString::with_color(&count, Color::WHITE, None), pos, Some(clip));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::env;
    use ruanti_types::{DrawCmd, ItemDef, ItemType};

    fn tool(wear: u16) -> ItemStack {
        ItemStack { name: "t".into(), count: 1, wear, ..Default::default() }
    }

    #[test]
    fn bar_and_count() {
        let mut items = ItemDefs::default();
        items.items.insert("t".into(), ItemDef { kind: ItemType::Tool, ..Default::default() });
        let env = crate::paint::Env { items: &items, ..env(0) };
        let mut out = vec![];
        let mut p = Painter::new(env, &mut out);
        draw(&mut p, &tool(32768), IRect::new(0, 0, 64, 64), Default::default(), None);
        assert!(matches!(&out[..], [DrawCmd::Item { .. }, DrawCmd::Fill { rect: a, .. }, DrawCmd::Fill { rect: b, .. }]
            if *a == IRect::new(4, 56, 31, 60).into() && *b == IRect::new(31, 56, 60, 60).into()));
        out.clear();
        let mut p = Painter::new(env, &mut out);
        let stack = ItemStack { name: "x".into(), count: 42, ..Default::default() };
        draw(&mut p, &stack, IRect::new(0, 0, 64, 64), Default::default(), None);
        let size = env.fonts.dimension(env.fonts.default_font(), "42".chars());
        assert!(out.iter().any(|c| matches!(c, DrawCmd::Text { text, pos, .. }
            if text == "42" && *pos == (IVec2::splat(64) - size).as_vec2())));
    }
}
