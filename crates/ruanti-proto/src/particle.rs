use crate::read::Get;
use crate::{Error, Reader, Result};
use ruanti_types::*;

fn node(r: &mut Reader) -> Result<Option<(u16, u8, u8)>> {
    let node: (u16, u8, u8) = (r.get()?, r.get()?, r.get()?);
    Ok((node.0 != CONTENT_IGNORE).then_some(node))
}

/// Flags, alpha and scale. Returns whether an animation of its own belongs to the texture.
fn texture_props(r: &mut Reader, t: &mut ParticleTexture) -> Result<bool> {
    let flags = r.get::<u8>()?;
    t.blend = ParticleBlend::from_u8(flags >> 1 & 7).ok_or(Error::Invalid("bad blend mode"))?;
    t.alpha = r.get()?;
    t.scale = r.get()?;
    Ok(flags & 1 != 0)
}

/// A single particle, either a whole packet or one entry of a batch.
pub fn parse_particle(data: &[u8]) -> Result<Particle> {
    let r = &mut Reader::new(data);
    let mut p = Particle {
        pos: r.get()?,
        vel: r.get()?,
        acc: r.get()?,
        expiration_time: r.get()?,
        size: r.get()?,
        ..Default::default()
    };
    let c = &mut p.common;
    c.collision_detection = r.get()?;
    c.texture.name = r.string32()?;
    c.vertical = r.get()?;
    c.collision_removal = r.get()?;
    c.texture.animation = r.get()?;
    c.glow = r.get()?;
    c.object_collision = r.get()?;
    if r.has_more() {
        c.node = node(r)?; // 5.3
    }
    if r.has_more() {
        p.drag = r.get()?; // 5.6
        p.jitter = r.get()?;
        p.bounce = r.get()?;
    }
    if r.has_more() {
        texture_props(r, &mut p.common.texture)?; // 5.9
    }
    r.finish("particle");
    Ok(p)
}

/// Minimum and maximum without bias, from before ranges had one.
fn legacy_range<T: Get + Copy>(r: &mut Reader) -> Result<Tween<Range<T>>> {
    Ok(Tween::constant(Range { min: r.get()?, max: r.get()?, bias: 0.0 }))
}

pub fn parse_particle_spawner(data: &[u8], protocol: u16) -> Result<ParticleSpawner> {
    let r = &mut Reader::new(data);
    let amount = r.get()?;
    let time = r.get::<f32>()?;
    if time < 0.0 {
        return Err(Error::Invalid("particle spawner time < 0"));
    }
    let tweened = protocol >= 42;
    let zero = Tween::constant(Range::default());
    let mut p = ParticleSpawner {
        amount,
        time,
        pos: if tweened { r.get()? } else { legacy_range(r)? },
        vel: if tweened { r.get()? } else { legacy_range(r)? },
        acc: if tweened { r.get()? } else { legacy_range(r)? },
        exptime: if tweened { r.get()? } else { legacy_range(r)? },
        size: if tweened { r.get()? } else { legacy_range(r)? },
        common: ParticleCommon::default(),
        id: 0,
        attached_id: 0,
        drag: zero,
        radius: zero,
        jitter: zero,
        bounce: Tween::constant(Range::default()),
        attractor: AttractorKind::None,
        attract: Tween::constant(Range::default()),
        attractor_origin: Tween::constant(Vec3::ZERO),
        attractor_origin_object: 0,
        attractor_kill: true,
        attractor_direction: Tween::constant(Vec3::ZERO),
        attractor_direction_object: 0,
        texpool: Vec::new(),
    };
    p.common.collision_detection = r.get()?;
    p.common.texture.name = r.string32()?;
    p.id = r.get()?;
    p.common.vertical = r.get()?;
    p.common.collision_removal = r.get()?;
    p.attached_id = r.get()?;
    // Used by every texture that does not bring an animation of its own.
    let animation: TileAnimation = r.get()?;
    p.common.texture.animation = animation;
    p.common.glow = r.get()?;
    p.common.object_collision = r.get()?;
    if r.has_more() {
        p.common.node = node(r)?; // 5.3
        // Protocol 42 always has the rest. Older servers stop here before 5.6.
        if tweened || r.has_more() {
            spawner_tail(r, &mut p, tweened, animation)?;
        }
    }
    r.finish("particle spawner");
    Ok(p)
}

fn spawner_tail(
    r: &mut Reader,
    p: &mut ParticleSpawner,
    tweened: bool,
    animation: TileAnimation,
) -> Result<()> {
    if !tweened {
        // Placed here so that clients from before 5.6 could ignore them.
        p.pos.start.bias = r.get()?;
        p.vel.start.bias = r.get()?;
        p.acc.start.bias = r.get()?;
        p.exptime.start.bias = r.get()?;
        p.size.start.bias = r.get()?;
        p.pos.end = r.get()?;
        p.vel.end = r.get()?;
        p.acc.end = r.get()?;
        p.exptime.end = r.get()?;
        p.size.end = r.get()?;
    }
    if texture_props(r, &mut p.common.texture)? {
        p.common.texture.animation = r.get()?;
    }
    p.drag = r.get()?;
    p.jitter = r.get()?;
    p.bounce = r.get()?;
    let kind = r.get::<u8>()?;
    p.attractor = AttractorKind::from_u8(kind).ok_or(Error::Invalid("bad attractor kind"))?;
    if p.attractor != AttractorKind::None {
        p.attract = r.get()?;
        p.attractor_origin = r.get()?;
        p.attractor_origin_object = r.get()?;
        p.attractor_kill = r.get::<u8>()? & 1 != 0;
        if p.attractor != AttractorKind::Point {
            p.attractor_direction = r.get()?;
            p.attractor_direction_object = r.get()?;
        }
    }
    p.radius = r.get()?;
    for _ in 0..r.get::<u16>()? {
        let mut t = ParticleTexture { animation, ..Default::default() };
        let animated = texture_props(r, &mut t)?;
        t.name = r.string32()?;
        if animated {
            t.animation = r.get()?;
        }
        p.texpool.push(t);
    }
    Ok(())
}
