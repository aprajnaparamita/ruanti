//! Compares with the output of the reference's own code; see `data/srp_vectors.cpp`.

use std::collections::HashMap;

use ruanti_net::srp::{BadChallenge, SrpClient, legacy_password_hash, verifier};

fn sections(kind: &str) -> Vec<HashMap<&'static str, &'static str>> {
    let mut found = Vec::new();
    let mut current = None;
    for line in include_str!("data/srp_vectors.txt").lines() {
        if let Some(name) = line.strip_prefix('[') {
            found.extend(current.take());
            if name.strip_suffix(']') == Some(kind) {
                current = Some(HashMap::new());
            }
        } else if let (Some(section), Some((key, value))) = (&mut current, line.split_once('=')) {
            section.insert(key, value);
        }
    }
    found.extend(current);
    found
}

fn hex(text: &str) -> Vec<u8> {
    let digits = |i| u8::from_str_radix(&text[i..i + 2], 16).unwrap();
    (0..text.len()).step_by(2).map(digits).collect()
}

#[test]
fn srp_matches_the_reference() {
    let vectors = sections("srp");
    assert_eq!(vectors.len(), 10);
    let mut short = [false; 3];
    for v in &vectors {
        let (name, password, salt) = (v["name"], hex(v["password"]), hex(v["salt"]));
        assert_eq!(
            verifier(name, &password, &salt),
            hex(v["verifier"]),
            "{name}"
        );
        let client = SrpClient::new(name, &password, &hex(v["a"]).try_into().unwrap());
        assert_eq!(client.public_value(), hex(v["A"]), "{name}");
        let proof = client.prove(&salt, &hex(v["B"])).unwrap();
        assert_eq!(proof.to_vec(), hex(v["M"]), "{name}");
        for (seen, key) in short.iter_mut().zip(["verifier", "A", "B"]) {
            *seen |= v[key].len() < 512;
        }
    }
    assert_eq!(short, [true; 3], "leading zeros must be covered");
}

#[test]
fn legacy_hash_matches_the_reference() {
    let vectors = sections("legacy");
    assert_eq!(vectors.len(), 4);
    for v in vectors {
        let password = String::from_utf8(hex(v["password"])).unwrap();
        assert_eq!(legacy_password_hash(v["name"], &password), v["hash"]);
    }
}

#[test]
fn unsafe_challenges_are_refused() {
    let client = SrpClient::new("alice", b"secret", &[7; 32]);
    assert_eq!(client.prove(b"salt", &[]), Err(BadChallenge));
    assert_eq!(client.prove(b"salt", &[0; 256]), Err(BadChallenge));
    assert_eq!(client.prove(b"salt", &[1; 257]), Err(BadChallenge));
    assert!(client.prove(b"salt", &[1; 256]).is_ok());
}
