//! Password authentication: SRP-6a the way Luanti does it.
//!
//! SHA-256 and the 2048 bit group of RFC 5054, but not the message layout of that RFC: numbers
//! are hashed without leading zero bytes except where `k` and `u` are computed, the salted hash
//! uses the player name in lower case, and the proof uses it as typed. Standard SRP libraries
//! differ in at least one of these.

use base64::Engine as _;
use crypto_bigint::modular::ConstMontyForm;
use crypto_bigint::{U256, U512, U2048, const_monty_params};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

const_monty_params!(
    Group,
    U2048,
    "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050\
     A37329CBB4A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50\
     E8083969EDB767B0CF6095179A163AB3661A05FBD5FAAAE82918A9962F0B93B8\
     55F97993EC975EEAA80D740ADBF4FF747359D041D5C33EA71D281E446B14773B\
     CA97B43A23FB801676BD207A436C6481F1D2B9078717461A5B9D32E688F87748\
     544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6\
     AF874E7303CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DBFBB6\
     94B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F9E4AFF73"
);

/// A number modulo the group's prime.
type Element = ConstMontyForm<Group, { U2048::LIMBS }>;

const GENERATOR: u8 = 2;
const ELEMENT_SIZE: usize = 256;

fn generator_pow<const LIMBS: usize>(exponent: &crypto_bigint::Uint<LIMBS>) -> Element {
    Element::new(&U2048::from_u8(GENERATOR)).pow(exponent)
}

/// Big-endian with leading zero bytes, as wide as the prime.
fn padded(number: &U2048) -> Zeroizing<[u8; ELEMENT_SIZE]> {
    let mut encoded = number.to_be_bytes();
    let mut out = Zeroizing::new([0; ELEMENT_SIZE]);
    out.copy_from_slice(encoded.as_ref());
    encoded.zeroize();
    out
}

/// Without leading zero bytes, which is how numbers travel and how most hashes see them.
fn stripped(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    &bytes[zeros..]
}

/// Hashes the concatenation of `parts`.
fn hash(parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    Zeroizing::new(hasher.finalize().into())
}

fn hash_to_number(parts: &[&[u8]]) -> Zeroizing<U256> {
    Zeroizing::new(U256::from_be_slice(&*hash(parts)))
}

/// The secret exponent derived from name, password and salt.
fn password_exponent(name: &str, password: &[u8], salt: &[u8]) -> Zeroizing<U256> {
    let inner = hash(&[name.to_ascii_lowercase().as_bytes(), b":", password]);
    hash_to_number(&[salt, &*inner])
}

/// The value a server stores instead of the password.
pub fn verifier(name: &str, password: &[u8], salt: &[u8]) -> Vec<u8> {
    let x = password_exponent(name, password, salt);
    let v = generator_pow(&*x).retrieve();
    stripped(&*padded(&v)).to_vec()
}

/// What servers from before SRP stored as the password. Such accounts log in with this in place
/// of the password. The name is hashed as typed.
pub fn legacy_password_hash(name: &str, password: &str) -> String {
    if password.is_empty() {
        return String::new();
    }
    let digest = sha1::Sha1::new()
        .chain_update(name)
        .chain_update(password)
        .finalize();
    base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
}

/// The server's challenge was not acceptable. Either it is broken or it is trying to cheat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("SRP-6a safety check violation")]
pub struct BadChallenge;

/// One login attempt.
pub struct SrpClient {
    name: String,
    password: Zeroizing<Vec<u8>>,
    secret: Zeroizing<U256>,
    public: U2048,
}

impl SrpClient {
    /// `secret` must come from a cryptographic random source and never be used twice.
    pub fn new(name: &str, password: &[u8], secret: &[u8; 32]) -> Self {
        let secret = Zeroizing::new(U256::from_be_slice(secret));
        Self {
            name: name.to_owned(),
            password: Zeroizing::new(password.to_vec()),
            public: generator_pow(&*secret).retrieve(),
            secret,
        }
    }

    /// `A`, the opening message.
    pub fn public_value(&self) -> Vec<u8> {
        stripped(&*padded(&self.public)).to_vec()
    }

    /// Answers the server's salt and `B` with `M`, the proof of knowing the password.
    pub fn prove(&self, salt: &[u8], server_public: &[u8]) -> Result<[u8; 32], BadChallenge> {
        let server_public = stripped(server_public);
        let offset = ELEMENT_SIZE
            .checked_sub(server_public.len())
            .ok_or(BadChallenge)?;
        let mut server_padded = [0; ELEMENT_SIZE];
        server_padded[offset..].copy_from_slice(server_public);

        let modulus = Element::MODULUS;
        let b = U2048::from_be_slice(&server_padded).rem_vartime(modulus.as_nz_ref());
        let a_padded = padded(&self.public);
        let u = hash_to_number(&[&*a_padded, &server_padded]);
        // The reference lets a multiple of the prime other than zero through.
        if b.is_zero_vartime() || u.is_zero_vartime() {
            return Err(BadChallenge);
        }

        let n_padded = padded(&modulus);
        let mut g_padded = [0; ELEMENT_SIZE];
        g_padded[ELEMENT_SIZE - 1] = GENERATOR;
        let k = hash_to_number(&[&*n_padded, &g_padded]);

        // S = (B - k * g^x) ^ (a + u * x). The exponent stays below 2^512.
        let x = password_exponent(&self.name, &self.password, salt);
        let base =
            Zeroizing::new(Element::new(&b) - Element::new(&k.resize()) * generator_pow(&*x));
        let ux: Zeroizing<U512> = Zeroizing::new(u.concatenating_mul(&*x));
        let exponent = Zeroizing::new(ux.wrapping_add(&self.secret.resize()));
        let shared = Zeroizing::new(base.pow(&*exponent).retrieve());
        let key = hash(&[stripped(&*padded(&shared))]);

        let mut group = hash(&[&*n_padded]);
        let generator = hash(&[&[GENERATOR]]);
        for (byte, other) in group.iter_mut().zip(generator.iter()) {
            *byte ^= other;
        }
        let proof = hash(&[
            &*group,
            &*hash(&[self.name.as_bytes()]),
            salt,
            stripped(&*a_padded),
            server_public,
            &*key,
        ]);
        Ok(*proof)
    }
}
