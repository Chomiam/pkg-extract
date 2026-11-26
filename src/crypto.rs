//! Primitives cryptographiques des PKG PS4 (fake PKG).

use std::sync::LazyLock;

use aes::Aes128;
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use hmac::{Hmac, Mac};
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPrivateKey};
use sha2::{Digest, Sha256};

use crate::keys::*;

fn build_key(n: &[u8], d: &[u8], p: &[u8], q: &[u8]) -> RsaPrivateKey {
    RsaPrivateKey::from_components(
        BigUint::from_bytes_be(n),
        BigUint::from(65537u32),
        BigUint::from_bytes_be(d),
        vec![BigUint::from_bytes_be(p), BigUint::from_bytes_be(q)],
    )
    .expect("clé RSA embarquée invalide")
}

static FAKE_KEY: LazyLock<RsaPrivateKey> = LazyLock::new(|| build_key(&FAKE_N, &FAKE_D, &FAKE_P, &FAKE_Q));
static DK3_KEY: LazyLock<RsaPrivateKey> = LazyLock::new(|| {
    build_key(&PKG_DERIVED_KEY3_N, &PKG_DERIVED_KEY3_D, &PKG_DERIVED_KEY3_P, &PKG_DERIVED_KEY3_Q)
});

fn rsa_decrypt32(key: &RsaPrivateKey, ct: &[u8]) -> Option<[u8; 32]> {
    let pt = key.decrypt(Pkcs1v15Encrypt, ct).ok()?;
    pt.get(..32)?.try_into().ok()
}

/// Clé dérivée n°3 (sert à déchiffrer les entrées et l'image key).
pub fn decrypt_dk3(ct: &[u8]) -> Option<[u8; 32]> {
    rsa_decrypt32(&DK3_KEY, ct)
}

/// EKPFS : clé maîtresse de l'image PFS.
pub fn decrypt_ekpfs(ct: &[u8]) -> Option<[u8; 32]> {
    rsa_decrypt32(&FAKE_KEY, ct)
}

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepte toute clé");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// AES-128-CBC avec `ivkey = IV (16) || clé (16)`. Les octets au-delà du dernier bloc complet restent tels quels.
pub fn aes_cbc_decrypt_ivkey(ivkey: &[u8; 32], data: &mut [u8]) {
    let n = data.len() / 16 * 16;
    if n == 0 {
        return;
    }
    let dec = cbc::Decryptor::<Aes128>::new_from_slices(&ivkey[16..32], &ivkey[0..16]).expect("tailles fixes");
    dec.decrypt_padded_mut::<NoPadding>(&mut data[..n]).expect("taille alignée sur 16");
}

/// Clé IV pour une entrée de la table : SHA-256(méta-entrée brute (32 o) || dk).
pub fn entry_ivkey(meta_raw: &[u8; 32], dk: &[u8; 32]) -> [u8; 32] {
    sha256(&[meta_raw, dk])
}

/// Dérive la paire (tweak, data) AES-XTS de l'image PFS.
pub fn pfs_xts_keys(ekpfs: &[u8; 32], seed: &[u8; 16], new_crypt: bool) -> ([u8; 16], [u8; 16]) {
    let key = if new_crypt { hmac_sha256(ekpfs, &[seed]) } else { *ekpfs };
    let d = hmac_sha256(&key, &[&1u32.to_le_bytes(), seed]);
    let mut tweak = [0u8; 16];
    let mut data = [0u8; 16];
    tweak.copy_from_slice(&d[..16]);
    data.copy_from_slice(&d[16..]);
    (tweak, data)
}

/// Les digests de la table ENTRY_KEYS valent SHA-256(clé) XOR clé.
pub fn key_digest_matches(key: &[u8; 32], digest: &[u8]) -> bool {
    let h = sha256(&[key]);
    digest.len() == 32 && h.iter().zip(key).map(|(a, b)| a ^ b).eq(digest.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::traits::PublicKeyParts;

    #[test]
    fn embedded_keys_are_valid() {
        assert_eq!(FAKE_KEY.size(), 256);
        assert_eq!(DK3_KEY.size(), 256);
    }

    #[test]
    fn digest_check() {
        let k = [3u8; 32];
        let h = sha256(&[&k]);
        let d: Vec<u8> = h.iter().zip(&k).map(|(a, b)| a ^ b).collect();
        assert!(key_digest_matches(&k, &d));
        assert!(!key_digest_matches(&[4u8; 32], &d));
    }
}
