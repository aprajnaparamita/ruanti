//! Timings over a real game, if one is at `$RUANTI_GAME` or `~/dev/mineclonia` (read only).
//!
//! `cargo test --release -p ruanti-tex --test bench -- --nocapture`

use ruanti_tex::{Limits, MediaStore, TextureSource, decode};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            walk(&entry.path(), out);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
}

/// String literals that are complete texture strings. Pieces that Lua concatenates are skipped.
fn texture_strings(lua: &str, out: &mut Vec<String>) {
    for line in lua.lines() {
        for quote in ['"', '\''] {
            for literal in line.split(quote).skip(1).step_by(2) {
                let start = literal.starts_with('[') || literal.contains(".png^");
                let complete = !literal.ends_with(['^', ':', '=', '{', ',', '(', '\\'])
                    && literal.matches('(').count() == literal.matches(')').count();
                // Log messages also start with `[`, but their tag closes it.
                let tag = literal.starts_with('[')
                    && literal.split_once(']').is_some_and(|(t, _)| !t.contains([':', '{']));
                if start && complete && !tag && (literal.contains(".png") || literal.contains(':')) {
                    // Lua's `\\` is one backslash.
                    out.push(literal.replace("\\\\", "\\"));
                }
            }
        }
    }
}

#[test]
fn game_textures() {
    let root = std::env::var_os("RUANTI_GAME").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("dev/mineclonia"))
    });
    let Some(root) = root.filter(|r| r.is_dir()) else {
        println!("no game folder, skipped");
        return;
    };
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    paths.sort();

    let mut images = Vec::new();
    let mut strings = Vec::new();
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match path.extension().and_then(|e| e.to_str()) {
            Some("png" | "jpg" | "tga") => images.push((name, std::fs::read(path).unwrap())),
            Some("lua") => {
                texture_strings(&String::from_utf8_lossy(&std::fs::read(path).unwrap()), &mut strings)
            }
            _ => {}
        }
    }
    strings.sort();
    strings.dedup();

    let limits = Limits::default();
    let (mut bytes, mut pixels, mut failed) = (0, 0, Vec::new());
    let start = Instant::now();
    for (name, data) in &images {
        bytes += data.len();
        match decode(data, &limits) {
            Ok(image) => pixels += image.pixels(),
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    let took = start.elapsed();
    println!(
        "decoded {} files ({bytes} bytes, {pixels} pixels) in {took:?}; {} failed",
        images.len(),
        failed.len()
    );
    for f in &failed {
        println!("  {f}");
    }

    let mut media = MediaStore::new();
    for (name, data) in images {
        media.insert(&name, data);
    }
    let mut source = TextureSource::new(media);
    let mut none = Vec::new();
    let mut slowest = (std::time::Duration::ZERO, "");
    let start = Instant::now();
    for s in &strings {
        let one = Instant::now();
        if source.get(s).is_none() {
            none.push(s);
        }
        slowest = slowest.max((one.elapsed(), s));
    }
    let first = start.elapsed();
    let start = Instant::now();
    for s in &strings {
        source.get(s);
    }
    println!(
        "{} texture strings: {first:?} cold, {:?} cached; {} gave no image",
        strings.len(),
        start.elapsed(),
        none.len()
    );
    println!("slowest: {:?} {}", slowest.0, slowest.1);
    for s in none.iter().take(20) {
        println!("  no image: {s}");
    }
}
