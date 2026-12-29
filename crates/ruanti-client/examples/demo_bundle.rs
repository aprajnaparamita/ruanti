//! Packs recorded packets and the media of the game they came from into the one file that the
//! page's demo fetches.
//!
//!     demo_bundle <recording> <game folder> <output>
//!
//! `ruanti-proto`'s example `capture` makes recordings. The game has to be the one the recorded
//! server ran; its folder is only read. The game's media have licences of their own, so the
//! output does not belong among the files that are shipped.
use ruanti_client::recording::{Bundle, MediaKind, Recording};
use ruanti_tex::sha1;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::path::{Path, PathBuf};

/// Folders of a mod whose files a server offers, whatever their kind.
const MEDIA_FOLDERS: [&str; 6] = ["textures", "sounds", "media", "models", "locale", "fonts"];

/// Finds the files a server with this game would offer, by name. Links are not followed.
fn find_media(
    folder: &Path,
    in_media: bool,
    out: &mut HashMap<String, Vec<PathBuf>>,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(folder)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            // Luanti passes over these too.
            if !name.starts_with('.') && !(in_media && name.starts_with('_')) {
                let in_media = in_media || MEDIA_FOLDERS.contains(&&*name);
                find_media(&entry.path(), in_media, out)?;
            }
        } else if in_media && kind.is_file() {
            out.entry(name).or_default().push(entry.path());
        }
    }
    Ok(())
}

/// Reads the file with the announced hash, or else any of them. Tells whether the hash fits.
fn pick(paths: &[PathBuf], expected: &[u8; 20]) -> std::io::Result<Option<(Vec<u8>, bool)>> {
    let mut other = None;
    for path in paths {
        let data = std::fs::read(path)?;
        if sha1(&data) == *expected {
            return Ok(Some((data, true)));
        }
        other = other.or(Some((data, false)));
    }
    Ok(other)
}

fn view(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<&str, &[u8]> {
    files.iter().map(|(name, data)| (&**name, &**data)).collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [recording, game, output] = &args[..] else {
        return Err("usage: demo_bundle <recording> <game folder> <output>".into());
    };
    let packets = std::fs::read(recording).map_err(|e| format!("{recording}: {e}"))?;
    let announced = Recording::parse(&packets)?.media;

    let mut paths = HashMap::new();
    find_media(Path::new(game), false, &mut paths).map_err(|e| format!("{game}: {e}"))?;
    let mut media = BTreeMap::new();
    let mut bytes: HashMap<MediaKind, usize> = HashMap::new();
    let (mut different, mut missing) = (0, 0);
    for file in &announced {
        let Some(kind) = MediaKind::of(&file.name) else { continue };
        let paths = paths.get(&file.name).map_or(&[][..], |p| p);
        let Some((data, same)) = pick(paths, &file.sha1)? else {
            eprintln!("warning: {} is not in the game", file.name);
            missing += 1;
            continue;
        };
        if !same {
            eprintln!("warning: {} is not the file the server had", file.name);
            different += 1;
        }
        *bytes.entry(kind).or_default() += data.len();
        media.insert(file.name.clone(), data);
    }

    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.ref/luanti/textures/base/pack");
    let mut base = BTreeMap::new();
    for entry in std::fs::read_dir(&pack).map_err(|e| format!("{}: {e}", pack.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if MediaKind::of(&name) == Some(MediaKind::Image) {
            base.insert(name, std::fs::read(entry.path())?);
        }
    }

    let bundle = Bundle { recording: &packets, media: view(&media), base: view(&base) };
    let packed = bundle.to_bytes()?;
    if let Some(folder) = Path::new(output).parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(output, &packed).map_err(|e| format!("{output}: {e}"))?;

    let of = |kind| bytes.get(&kind).copied().unwrap_or(0);
    println!("{output}: {} bytes", packed.len());
    println!("  recording: {} bytes", packets.len());
    println!(
        "  media: {} of {} announced files; images {} bytes, models {} bytes",
        media.len(),
        announced.len(),
        of(MediaKind::Image),
        of(MediaKind::Model),
    );
    println!("  {different} files differ from the server's, {missing} are missing");
    let base_bytes: usize = base.values().map(Vec::len).sum();
    println!("  base textures: {} files, {base_bytes} bytes", base.len());
    Ok(())
}
