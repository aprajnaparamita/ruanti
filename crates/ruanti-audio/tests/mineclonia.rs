//! Against the sound files of a real game, when it is checked out.

use std::path::{Path, PathBuf};

use ruanti_audio::{Decoder, start_offset};

fn sounds(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sounds(&path, out);
        } else if path.extension().is_some_and(|e| e == "ogg") {
            out.push(path);
        }
    }
}

/// Sample count of the file: the granule position of its last Ogg page.
fn granule(data: &[u8]) -> u64 {
    let at = data.windows(4).rposition(|w| w == b"OggS").unwrap();
    u64::from_le_bytes(data[at + 6..at + 14].try_into().unwrap())
}

#[test]
fn every_file_decodes_to_its_stated_length() {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut files = Vec::new();
    sounds(&Path::new(&home).join("dev/mineclonia"), &mut files);
    if files.is_empty() {
        eprintln!("mineclonia not found, skipped");
        return;
    }
    let mut total = 0;
    for path in &files {
        let data = std::fs::read(path).unwrap();
        let expected = granule(&data);
        let mut decoder = Decoder::new(data).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let decoded = loop {
            match decoder.step(4096) {
                Ok(Some(d)) => break d,
                Ok(None) => {}
                Err(e) => panic!("{path:?}: {e}"),
            }
        };
        let frames = decoded.channels[0].len() as u64;
        // The last packets of a file may hold slightly less than it states.
        assert!(
            frames <= expected && expected - frames < 2048,
            "{path:?}: {frames} of {expected}"
        );
        assert!(decoded.channels.iter().all(|c| c.len() as u64 == frames));
        let peak = decoded.channels[0].iter().fold(0f32, |a, s| a.max(s.abs()));
        assert!(peak.is_finite() && peak < 4.0, "{path:?}: {peak}");
        let length = frames as f32 / decoded.rate as f32;
        assert!(start_offset(0.0, length, false).is_some());
        total += 1;
    }
    eprintln!("decoded {total} files");
}

#[test]
fn garbage_is_an_error() {
    assert!(Decoder::new(b"not an ogg file".to_vec()).is_err());
    assert!(Decoder::new(Vec::new()).is_err());
}
