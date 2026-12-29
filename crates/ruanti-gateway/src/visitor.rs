//! Gives every visitor an address of their own on this machine.
//!
//! A game server bans by address. One that runs on this machine would see all web players as
//! 127.0.0.1, and one ban would lock out all of them. So the gateway talks to it from an address
//! in 127.0.0.0/8 that depends on the visitor's real one. Linux lets every program use them.

use crate::limit;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

/// Other systems only have 127.0.0.1.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

const KEY_FILE: &str = "visitor-key";
const KEY_LEN: usize = 32;

#[derive(Debug)]
pub struct Addresses {
    /// Without it, the game server's log would tell the real address: there are few enough of them
    /// to try them all.
    key: hmac::Key,
}

impl Addresses {
    /// Reads the key from `dir`, or makes one if there is none yet. With another key, bans would
    /// hit the wrong visitors, so a key that cannot be used is an error.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join(KEY_FILE);
        let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
        let key = match fs::read(&path) {
            Ok(key) => key,
            Err(e) if e.kind() == io::ErrorKind::NotFound => create(&path).map_err(named)?,
            Err(e) => return Err(named(e)),
        };
        if key.len() != KEY_LEN {
            return Err(named(io::Error::other("this is not a key")));
        }
        Ok(Self::new(&key))
    }

    fn new(key: &[u8]) -> Self {
        Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, key),
        }
    }

    /// The address for a visitor. A home has many IPv6 addresses and changes them all the time, so
    /// only the part that stays counts.
    pub fn of(&self, visitor: IpAddr) -> Ipv4Addr {
        let hash = match limit::key(visitor) {
            IpAddr::V4(ip) => hmac::sign(&self.key, &ip.octets()),
            IpAddr::V6(ip) => hmac::sign(&self.key, &ip.octets()),
        };
        let mut number = [0; 8];
        number.copy_from_slice(&hash.as_ref()[..8]);
        let number = u64::from_be_bytes(number);
        // Programs of the system use 127.0.x.x, and some take .0 and .255 for whole networks.
        let last = 1 + number % 254;
        let third = number / 254 % 256;
        let second = 1 + number / 254 / 256 % 255;
        Ipv4Addr::new(127, second as u8, third as u8, last as u8)
    }
}

fn create(path: &Path) -> io::Result<Vec<u8>> {
    let mut key = vec![0; KEY_LEN];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| io::Error::other("no random numbers"))?;
    // It gets its name when it is complete, so that a crash cannot leave half a key.
    let unfinished = path.with_extension("new");
    match fs::remove_file(&unfinished) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&unfinished)?;
    file.write_all(&key)?;
    file.sync_all()?;
    fs::rename(&unfinished, path)?;
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// If this fails, an update would turn all bans of web players into bans of others.
    #[test]
    fn addresses_never_change() {
        let addresses = Addresses::new(&[7; KEY_LEN]);
        let got = ["8.8.8.8", "2001:4860:4860::8888"].map(|a| addresses.of(ip(a)).to_string());
        assert_eq!(got, ["127.217.73.177", "127.246.75.98"]);
    }

    #[test]
    fn a_visitor_is_recognised() {
        let addresses = Addresses::new(&[7; KEY_LEN]);
        let same = |a, b| addresses.of(ip(a)) == addresses.of(ip(b));
        assert!(same("8.8.8.8", "::ffff:8.8.8.8"));
        assert!(same("2a01:4f8:1:2::1", "2a01:4f8:1:2:ffff::9"));
        assert!(same("2a01:4f8:1:2::1", "2a01:4f8:1:ff::1"));
        assert!(!same("2a01:4f8:1:2::1", "2a01:4f8:1:100::1"));
        assert!(!same("8.8.8.8", "8.8.8.9"));
        let other_key = Addresses::new(&[8; KEY_LEN]);
        assert_ne!(addresses.of(ip("8.8.8.8")), other_key.of(ip("8.8.8.8")));
    }

    #[test]
    fn stays_clear_of_addresses_in_use() {
        let addresses = Addresses::new(&[7; KEY_LEN]);
        let mut seen = HashSet::new();
        for i in 0..200_000 {
            let address = addresses.of(Ipv4Addr::from_bits(i << 8).into());
            let [first, second, _, last] = address.octets();
            assert!(first == 127 && second != 0 && last != 0 && last != 255);
            seen.insert(address);
        }
        // 200000 visitors in 16.6 million addresses meet about 1200 times.
        assert!((198_500..199_100).contains(&seen.len()), "{}", seen.len());
    }

    #[test]
    fn the_key_is_kept_or_refused() {
        let dir = std::env::temp_dir().join(format!("ruanti-key-{}", std::process::id()));
        let path = dir.join(KEY_FILE);
        assert!(Addresses::load(&dir).is_err(), "there is no folder yet");
        fs::create_dir_all(&dir).unwrap();
        // Left behind by a crash.
        fs::write(path.with_extension("new"), "half").unwrap();
        let first = Addresses::load(&dir).unwrap().of(ip("8.8.8.8"));
        let key = fs::read(&path).unwrap();
        assert_eq!(key.len(), KEY_LEN);
        assert_eq!(Addresses::load(&dir).unwrap().of(ip("8.8.8.8")), first);

        fs::write(&path, "short").unwrap();
        assert!(Addresses::load(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"short");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::remove_file(&path).unwrap();
            Addresses::load(&dir).unwrap();
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            fs::remove_file(&path).unwrap();
            // Something that is there, but cannot be read as a file.
            fs::create_dir(&path).unwrap();
            assert!(Addresses::load(&dir).is_err());
            assert!(path.is_dir());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
