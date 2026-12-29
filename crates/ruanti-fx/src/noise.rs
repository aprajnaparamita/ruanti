/// Pseudo-random value of a grid point, -1 to 1.
fn noise2d(x: i32, y: i32, seed: i32) -> f32 {
    let n = (x.wrapping_mul(1619).wrapping_add(y.wrapping_mul(31337)) as u32)
        .wrapping_add((seed as u32).wrapping_mul(1013))
        & 0x7fff_ffff;
    let n = (n >> 13) ^ n;
    let n = n
        .wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19_990_303))
        .wrapping_add(1_376_312_589)
        & 0x7fff_ffff;
    1.0 - (n as i32) as f32 / 1_073_741_824.0
}

/// Rounds down, except that negative whole numbers go one further. Kept because it moves
/// where negative cells are sampled.
fn floor(x: f32) -> i32 {
    if x < 0.0 { (x as i32).wrapping_sub(1) } else { x as i32 }
}

fn value_eased(x: f32, y: f32, seed: i32) -> f32 {
    let (x0, y0) = (floor(x), floor(y));
    let (x1, y1) = (x0.wrapping_add(1), y0.wrapping_add(1));
    let tx = crate::math::ease_curve(x - x0 as f32);
    let ty = crate::math::ease_curve(y - y0 as f32);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let u = lerp(noise2d(x0, y0, seed), noise2d(x1, y0, seed), tx);
    let v = lerp(noise2d(x0, y1, seed), noise2d(x1, y1, seed), tx);
    lerp(u, v, ty)
}

/// `noise2d_fractal` of the reference with easing on.
pub(crate) fn fractal(x: f32, y: f32, seed: i32, octaves: i32, persistence: f32) -> f32 {
    let (mut a, mut f, mut g) = (0.0f32, 1.0f32, 1.0f32);
    for i in 0..octaves {
        a += g * value_eased(x * f, y * f, seed.wrapping_add(i));
        f *= 2.0;
        g *= persistence;
    }
    a
}
