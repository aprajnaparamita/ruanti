//! `tileanimation.cpp`.

use crate::text::escape_modifier;
use glam::{UVec2, Vec2};
use ruanti_types::TileAnimation;

/// How an animation divides a texture of a given size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationFrames {
    pub count: u32,
    /// Milliseconds per frame, truncated.
    pub length_ms: i32,
    pub size: UVec2,
}

pub trait TileAnimationExt {
    /// `None` for no animation, and where the parameters give no whole frame.
    fn frames(&self, texture_size: UVec2) -> Option<AnimationFrames>;
    /// The modifier (starting with `^`) that cuts out one frame.
    fn texture_modifier(&self, texture_size: UVec2, frame: u32) -> Option<String>;
    /// The UV of a frame's top left corner.
    fn texture_coords(&self, texture_size: UVec2, frame: u32) -> Vec2;
    /// Rewrites a texture string to show only the first frame, without knowing its size.
    fn extract_first_frame(&self, name: &str) -> String;
}

fn frame_height(width: u32, aspect_w: u16, aspect_h: u16) -> u32 {
    (width as f32 / f32::from(aspect_w) * f32::from(aspect_h)) as i32 as u32
}

impl TileAnimationExt for TileAnimation {
    fn frames(&self, texture: UVec2) -> Option<AnimationFrames> {
        match *self {
            TileAnimation::None => None,
            TileAnimation::VerticalFrames { aspect_w, aspect_h, length } => {
                if aspect_w == 0 || aspect_h == 0 {
                    return None;
                }
                let height = frame_height(texture.x, aspect_w, aspect_h);
                let count = texture.y.checked_div(height).filter(|&c| c > 0)?;
                Some(AnimationFrames {
                    count,
                    length_ms: (1000.0 * length / count as f32) as i32,
                    size: UVec2::new(texture.x, height),
                })
            }
            TileAnimation::Sheet2d { frames_w, frames_h, frame_length } => {
                let (w, h) = (u32::from(frames_w), u32::from(frames_h));
                if w == 0 || h == 0 {
                    return None;
                }
                Some(AnimationFrames {
                    count: w * h,
                    length_ms: (1000.0 * frame_length) as i32,
                    size: UVec2::new(texture.x / w, texture.y / h),
                })
            }
        }
    }

    fn texture_modifier(&self, texture: UVec2, frame: u32) -> Option<String> {
        let frames = self.frames(texture)?;
        Some(match *self {
            TileAnimation::Sheet2d { frames_w, frames_h, .. } => {
                let w = u32::from(frames_w);
                format!("^[sheet:{frames_w}x{frames_h}:{},{}", frame % w, frame / w)
            }
            _ => format!("^[verticalframe:{}:{frame}", frames.count),
        })
    }

    fn texture_coords(&self, texture: UVec2, frame: u32) -> Vec2 {
        let corner = match *self {
            TileAnimation::None => UVec2::ZERO,
            TileAnimation::VerticalFrames { aspect_w, aspect_h, .. } if aspect_w != 0 => {
                let h = frame_height(texture.x, aspect_w, aspect_h);
                UVec2::new(0, h.saturating_mul(frame))
            }
            TileAnimation::VerticalFrames { .. } => UVec2::ZERO,
            TileAnimation::Sheet2d { frames_w, .. } => match self.frames(texture) {
                Some(f) => {
                    let w = u32::from(frames_w);
                    UVec2::new(frame % w, frame / w).saturating_mul(f.size)
                }
                None => UVec2::ZERO,
            },
        };
        corner.as_vec2() / texture.max(UVec2::ONE).as_vec2()
    }

    fn extract_first_frame(&self, name: &str) -> String {
        match *self {
            _ if name.is_empty() => String::new(),
            TileAnimation::None => name.to_owned(),
            TileAnimation::VerticalFrames { aspect_w, aspect_h, .. } => {
                format!("[combine:{aspect_w}x{aspect_h}:0,0={}", escape_modifier(name))
            }
            TileAnimation::Sheet2d { frames_w, frames_h, .. } => {
                format!("{name}^[sheet:{frames_w}x{frames_h}:0,0")
            }
        }
    }
}
