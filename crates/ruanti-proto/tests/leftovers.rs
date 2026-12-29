//! Every packet a real server sent must parse with no bytes left over and nothing skipped.
mod common;
use common::{Recording, logged, parse_deep};
use std::path::PathBuf;

/// The recordings in the repository, and those in the folder `RUANTI_RECORDINGS`, if set.
fn recordings() -> Vec<PathBuf> {
    let mut folders = vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"))];
    folders.extend(std::env::var_os("RUANTI_RECORDINGS").map(PathBuf::from));
    let files = folders.iter().flat_map(|f| std::fs::read_dir(f).unwrap());
    files.map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "bin")).collect()
}

#[test]
fn nothing_left_over() {
    let files = recordings();
    assert!(!files.is_empty());
    let mut problems = 0;
    for file in files {
        let r = Recording::load(&file);
        let mut seen = std::collections::BTreeMap::new();
        for (command, payload) in &r.packets {
            let mut result = Ok(());
            let log = logged(|| result = parse_deep(*command, payload, r.protocol, r.ser_version));
            if result.is_err() || !log.is_empty() {
                problems += 1;
                println!("{command:#04x} ({} bytes): {result:?} {log:?}", payload.len());
            }
            *seen.entry(*command).or_insert(0) += 1;
        }
        println!(
            "{}: protocol {}, {} packets of {} kinds: {seen:x?}",
            file.display(),
            r.protocol,
            r.packets.len(),
            seen.len()
        );
    }
    assert_eq!(problems, 0);
}
