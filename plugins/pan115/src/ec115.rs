//! Pure-Rust implementation of the 115 Netdisk `ec115` wire cipher.
//!
//! Matches `SheltonZhu/115driver` (`pkg/crypto/ec115/cipher.go`) byte-for-byte:
//! - NIST P-224 ECDH against 115's 56-byte remote public key (`[X(28) || Y(28)]`).
//! - Shared AES-128 key (`secret[0..16]`) and CBC IV (`secret[len-16..]`).
//! - 30-byte compressed public key wire header (`[29, 0x02|0x03, X(28)]`).
//! - 48-byte Base64-encoded `k_ec` token with `r1`/`r2` XOR obfuscation,
//!   little-endian 32-bit timestamp, and IEEE CRC32 checksum salted with `CRC_SALT`.
//! - Request encryption: AES-128-CBC with PKCS#7 padding.
//! - Response decryption: AES-128-CBC raw block decrypt -> 2-byte little-endian
//!   compressed length prefix -> raw LZ4 block decompression.

use aes::Aes128;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::generic_array::GenericArray;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use crc32fast::Hasher as Crc32Hasher;
#[cfg(test)]
use lz4_flex::block::compress as lz4_compress;
use lz4_flex::block::{decompress as lz4_decompress, DecompressError};
use p224::ecdh::diffie_hellman;
use p224::elliptic_curve::sec1::ToEncodedPoint;
use p224::{PublicKey, SecretKey};
use rand_core::{OsRng, RngCore};

/// Authoritative 56-byte P-224 server public key (`X(28) || Y(28)`) from `SheltonZhu/115driver`.
pub const REMOTE_PUB_KEY: [u8; 56] = [
    0x57, 0xA2, 0x92, 0x57, 0xCD, 0x23, 0x20, 0xE5, 0xD6, 0xD1, 0x43, 0x32, 0x2F, 0xA4, 0xBB, 0x8A,
    0x3C, 0xF9, 0xD3, 0xCC, 0x62, 0x3E, 0xF5, 0xED, 0xAC, 0x62, 0xB7, 0x67, 0x8A, 0x89, 0xC9, 0x1A,
    0x83, 0xBA, 0x80, 0x0D, 0x61, 0x29, 0xF5, 0x22, 0xD0, 0x34, 0xC8, 0x95, 0xDD, 0x24, 0x65, 0x24,
    0x3A, 0xDD, 0xC2, 0x50, 0x95, 0x3B, 0xEE, 0xBA,
];

pub const P224_BASE_LEN: usize = 28;
pub const AES_BLOCK_SIZE: usize = 16;
pub const CRC_SALT: &[u8] = b"^j>WD3Kr?J2gLFjD4W2y@";
const INITIAL_LZ4_CAP: usize = 0x2000;
const MAX_LZ4_CAP: usize = 4 * 1024 * 1024;

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128CbcDec = cbc::Decryptor<Aes128>;

/// P-224 ECDH + AES-128-CBC + LZ4 cipher for 115 upload v4.0 endpoints.
#[derive(Debug, Clone)]
pub struct EcdhCipher {
    key: [u8; AES_BLOCK_SIZE],
    iv: [u8; AES_BLOCK_SIZE],
    pub_key: [u8; P224_BASE_LEN + 2],
}

impl EcdhCipher {
    /// Generates a fresh ephemeral P-224 keypair against the real 115 server public key.
    #[allow(dead_code)]
    pub fn new() -> Result<Self, String> {
        Self::with_remote_pubkey(&REMOTE_PUB_KEY)
    }

    /// Generates a fresh ephemeral P-224 keypair against the supplied 56-byte remote public key.
    pub fn with_remote_pubkey(remote_pubkey: &[u8; 56]) -> Result<Self, String> {
        // Retry if the shared X-coordinate has a leading zero byte (1/256 chance) so both
        // fixed-width 28-byte ECDH (OpenSSL) and minimal big-endian byte representations match.
        for _ in 0..16 {
            let secret = SecretKey::random(&mut OsRng);
            let (cipher, leading_zero) =
                Self::from_secret_key_inner(&secret, remote_pubkey)?;
            if !leading_zero {
                return Ok(cipher);
            }
        }
        let secret = SecretKey::random(&mut OsRng);
        Self::from_secret_key_with_remote(&secret, remote_pubkey)
    }

    /// Deterministic constructor using a supplied P-224 [`SecretKey`] and 115's real remote key.
    #[allow(dead_code)]
    pub fn from_secret_key(secret_key: &SecretKey) -> Result<Self, String> {
        Self::from_secret_key_with_remote(secret_key, &REMOTE_PUB_KEY)
    }

    /// Deterministic constructor from raw 28-byte big-endian secret scalar bytes.
    #[allow(dead_code)]
    pub fn from_secret_bytes(secret_bytes: &[u8; P224_BASE_LEN]) -> Result<Self, String> {
        let secret = SecretKey::from_slice(secret_bytes)
            .map_err(|e| format!("ecdh: invalid P-224 secret key bytes: {e}"))?;
        Self::from_secret_key(&secret)
    }

    /// Deterministic constructor with an explicit remote 56-byte public key (used in mock tests).
    pub fn from_secret_key_with_remote(
        secret_key: &SecretKey,
        remote_pubkey: &[u8; 56],
    ) -> Result<Self, String> {
        Self::from_secret_key_inner(secret_key, remote_pubkey).map(|(c, _)| c)
    }

    fn from_secret_key_inner(
        secret_key: &SecretKey,
        remote_pubkey: &[u8; 56],
    ) -> Result<(Self, bool), String> {
        let mut sec1_uncompressed = [0u8; 57];
        sec1_uncompressed[0] = 0x04;
        sec1_uncompressed[1..].copy_from_slice(remote_pubkey);
        let remote_pub = PublicKey::from_sec1_bytes(&sec1_uncompressed)
            .map_err(|e| format!("ecdh: invalid remote P-224 public key: {e}"))?;

        let local_pub = secret_key.public_key();
        let compressed = local_pub.to_encoded_point(true);
        let comp_bytes = compressed.as_bytes();
        if comp_bytes.len() != P224_BASE_LEN + 1 {
            return Err(format!(
                "ecdh: unexpected compressed pubkey length {}",
                comp_bytes.len()
            ));
        }

        let mut pub_key = [0u8; P224_BASE_LEN + 2];
        pub_key[0] = (P224_BASE_LEN + 1) as u8;
        pub_key[1..].copy_from_slice(comp_bytes);

        let shared = diffie_hellman(secret_key.to_nonzero_scalar(), remote_pub.as_affine());
        let raw_secret = shared.raw_secret_bytes();
        let leading_zero = raw_secret[0] == 0;

        // Match Go aead/ecdh `sX.Bytes()`: strip leading zero bytes if any, while keeping
        // full 28 bytes when MSB != 0 (the normal 255/256 case).
        let trimmed = match raw_secret.iter().position(|&b| b != 0) {
            Some(pos) if raw_secret.len() - pos >= AES_BLOCK_SIZE => &raw_secret[pos..],
            _ => raw_secret.as_slice(),
        };

        let mut key = [0u8; AES_BLOCK_SIZE];
        let mut iv = [0u8; AES_BLOCK_SIZE];
        key.copy_from_slice(&trimmed[..AES_BLOCK_SIZE]);
        iv.copy_from_slice(&trimmed[trimmed.len() - AES_BLOCK_SIZE..]);

        Ok((Self { key, iv, pub_key }, leading_zero))
    }

    /// Constructs a cipher directly from raw AES key, IV, and 30-byte encoded public key.
    #[cfg(test)]
    pub fn from_raw_parts(
        key: [u8; AES_BLOCK_SIZE],
        iv: [u8; AES_BLOCK_SIZE],
        pub_key: [u8; P224_BASE_LEN + 2],
    ) -> Self {
        Self { key, iv, pub_key }
    }

    #[allow(dead_code)]
    pub fn key(&self) -> &[u8; AES_BLOCK_SIZE] {
        &self.key
    }

    #[allow(dead_code)]
    pub fn iv(&self) -> &[u8; AES_BLOCK_SIZE] {
        &self.iv
    }

    #[allow(dead_code)]
    pub fn pub_key(&self) -> &[u8; P224_BASE_LEN + 2] {
        &self.pub_key
    }

    /// Generates a 48-byte Base64-encoded `k_ec` token for the given timestamp.
    pub fn encode_token(&self, timestamp: i64) -> String {
        let mut rnd = [0u8; 2];
        OsRng.fill_bytes(&mut rnd);
        self.encode_token_with_rand(timestamp, rnd[0], rnd[1])
    }

    /// Deterministic `k_ec` token encoder with explicit XOR mask bytes `r1` and `r2`.
    pub fn encode_token_with_rand(&self, timestamp: i64, r1: u8, r2: u8) -> String {
        let mut tmp = Vec::with_capacity(48);
        let time_le = (timestamp as u32).to_le_bytes();

        for &b in &self.pub_key[..15] {
            tmp.push(b ^ r1);
        }
        tmp.push(r1);
        tmp.push(0x73 ^ r1);
        tmp.extend_from_slice(&[r1, r1, r1]);
        for &b in &time_le {
            tmp.push(r1 ^ b);
        }

        for &b in &self.pub_key[15..] {
            tmp.push(b ^ r2);
        }
        tmp.push(r2);
        tmp.push(0x01 ^ r2);
        tmp.extend_from_slice(&[r2, r2, r2]);

        let mut hasher = Crc32Hasher::new();
        hasher.update(CRC_SALT);
        hasher.update(&tmp);
        let crc_le = hasher.finalize().to_le_bytes();
        tmp.extend_from_slice(&crc_le);

        debug_assert_eq!(tmp.len(), 48);
        BASE64.encode(&tmp)
    }

    /// Encrypts plaintext using AES-128-CBC with PKCS#7 padding.
    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        Aes128CbcEnc::new(&self.key.into(), &self.iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(plaintext)
    }

    /// Decrypts a 115 `ec115` response: AES-128-CBC decrypt -> 2-byte LE LZ4 length -> LZ4 decompress.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let aligned_len = ciphertext.len() - (ciphertext.len() % AES_BLOCK_SIZE);
        if aligned_len < AES_BLOCK_SIZE {
            return Err("ecdh: ciphertext too short to contain length header".to_string());
        }

        let mut buf = ciphertext[..aligned_len].to_vec();
        let mut dec = Aes128CbcDec::new(&self.key.into(), &self.iv.into());
        for chunk in buf.chunks_exact_mut(AES_BLOCK_SIZE) {
            dec.decrypt_block_mut(GenericArray::from_mut_slice(chunk));
        }

        if buf.len() < 2 {
            return Err("ecdh: ciphertext too short to contain length header".to_string());
        }
        let comp_len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        if comp_len == 0 {
            return Err(
                "ecdh: zero-length lz4 header: response is not an ECDH payload".to_string(),
            );
        }
        if 2 + comp_len > buf.len() {
            return Err(format!(
                "ecdh: invalid length header {comp_len} (ciphertext {} bytes): response is not an ECDH payload",
                buf.len()
            ));
        }

        let compressed = &buf[2..2 + comp_len];
        let mut cap = INITIAL_LZ4_CAP.max(comp_len.saturating_mul(4));
        loop {
            match lz4_decompress(compressed, cap) {
                Ok(out) => return Ok(out),
                Err(DecompressError::OutputTooSmall { .. }) if cap < MAX_LZ4_CAP => {
                    cap = (cap * 2).min(MAX_LZ4_CAP);
                }
                Err(err) => return Err(format!("ecdh: lz4 decompress failed: {err}")),
            }
        }
    }

    /// Packs plaintext into `[2-byte LE LZ4 length][LZ4 block]` and AES-128-CBC encrypts it.
    /// Used by mock servers and round-trip tests to emulate 115's gateway responses.
    #[cfg(test)]
    pub fn compress_and_encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let compressed = lz4_compress(plaintext);
        let comp_len = u16::try_from(compressed.len())
            .map_err(|_| "ecdh: compressed payload exceeds u16 length header".to_string())?;
        let mut payload = Vec::with_capacity(2 + compressed.len());
        payload.extend_from_slice(&comp_len.to_le_bytes());
        payload.extend_from_slice(&compressed);
        Ok(self.encrypt(&payload))
    }

    /// Decrypts a PKCS#7-padded client request body (used by mock servers in tests).
    #[cfg(test)]
    pub fn decrypt_request(&self, ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        Aes128CbcDec::new(&self.key.into(), &self.iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(|e| format!("ecdh: failed to decrypt request: {e}"))
    }
}

/// Decodes a `k_ec` Base64 token, verifies its salted IEEE CRC32 checksum, and recovers the
/// client's 30-byte encoded public key and 32-bit timestamp (used by mock server tests).
#[cfg(test)]
pub fn decode_and_verify_token(token_b64: &str) -> Result<([u8; P224_BASE_LEN + 2], u32), String> {
    let raw = BASE64
        .decode(token_b64)
        .map_err(|e| format!("invalid base64 k_ec token: {e}"))?;
    if raw.len() != 48 {
        return Err(format!("expected 48-byte k_ec token, got {}", raw.len()));
    }

    let mut hasher = Crc32Hasher::new();
    hasher.update(CRC_SALT);
    hasher.update(&raw[..44]);
    let expected_crc = hasher.finalize();
    let actual_crc = u32::from_le_bytes([raw[44], raw[45], raw[46], raw[47]]);
    if expected_crc != actual_crc {
        return Err(format!(
            "k_ec CRC32 mismatch: expected {expected_crc:#010x}, got {actual_crc:#010x}"
        ));
    }

    let r1 = raw[15];
    let r2 = raw[39];
    if raw[16] != (0x73 ^ r1) {
        return Err("k_ec invalid marker byte 16".to_string());
    }
    if raw[40] != (0x01 ^ r2) {
        return Err("k_ec invalid marker byte 40".to_string());
    }

    let mut pub_key = [0u8; P224_BASE_LEN + 2];
    for i in 0..15 {
        pub_key[i] = raw[i] ^ r1;
    }
    for i in 0..15 {
        pub_key[15 + i] = raw[24 + i] ^ r2;
    }

    let ts = u32::from_le_bytes([
        raw[20] ^ r1,
        raw[21] ^ r1,
        raw[22] ^ r1,
        raw[23] ^ r1,
    ]);

    Ok((pub_key, ts))
}

/// Derives the server-side `EcdhCipher` from a server `SecretKey` and a client's 30-byte `pub_key`.
#[cfg(test)]
pub fn derive_server_cipher(
    server_secret: &SecretKey,
    client_pub_key_30: &[u8; P224_BASE_LEN + 2],
) -> Result<EcdhCipher, String> {
    if client_pub_key_30[0] != (P224_BASE_LEN + 1) as u8 {
        return Err("invalid client pubkey length prefix".to_string());
    }
    let client_pub = PublicKey::from_sec1_bytes(&client_pub_key_30[1..])
        .map_err(|e| format!("invalid client compressed pubkey: {e}"))?;
    let shared = diffie_hellman(server_secret.to_nonzero_scalar(), client_pub.as_affine());
    let raw_secret = shared.raw_secret_bytes();
    let trimmed = match raw_secret.iter().position(|&b| b != 0) {
        Some(pos) if raw_secret.len() - pos >= AES_BLOCK_SIZE => &raw_secret[pos..],
        _ => raw_secret.as_slice(),
    };
    let mut key = [0u8; AES_BLOCK_SIZE];
    let mut iv = [0u8; AES_BLOCK_SIZE];
    key.copy_from_slice(&trimmed[..AES_BLOCK_SIZE]);
    iv.copy_from_slice(&trimmed[trimmed.len() - AES_BLOCK_SIZE..]);
    Ok(EcdhCipher::from_raw_parts(key, iv, *client_pub_key_30))
}

/// Converts a P-224 `PublicKey` into the 56-byte uncompressed `[X(28) || Y(28)]` representation.
#[cfg(test)]
pub fn public_key_to_raw56(pub_key: &PublicKey) -> [u8; 56] {
    let encoded = pub_key.to_encoded_point(false);
    let bytes = encoded.as_bytes();
    assert_eq!(bytes.len(), 57);
    assert_eq!(bytes[0], 0x04);
    let mut out = [0u8; 56];
    out.copy_from_slice(&bytes[1..57]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex_lower(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    #[test]
    fn token_framing_and_encrypt_decrypt_roundtrip() {
        // 1. Verify deterministic P-224 ECDH + k_ec token + AES-128-CBC against exact
        //    SheltonZhu/115driver Go reference golden vectors (priv = [1..=28]).
        let mut priv_bytes = [0u8; P224_BASE_LEN];
        for (i, b) in priv_bytes.iter_mut().enumerate() {
            *b = (i + 1) as u8;
        }
        let cipher = EcdhCipher::from_secret_bytes(&priv_bytes).expect("deterministic cipher");

        assert_eq!(to_hex_lower(cipher.key()), "3f7ab721f3b9abc9841da5bebc6d1624");
        assert_eq!(to_hex_lower(cipher.iv()), "bc6d1624bcaab3c16f7ab7d19e758fc8");
        assert_eq!(
            to_hex_lower(cipher.pub_key()),
            "1d03627b7c0b3a2fb7a478ac5670e9973194a5fda0bc0791b07506a73ddd"
        );

        let ts: i64 = 1_735_392_000_123;
        let k_ec = cipher.encode_token_with_rand(ts, 0x42, 0x99);
        assert_eq!(k_ec.len(), 64, "48-byte token must encode to 64 Base64 chars");
        assert_eq!(
            k_ec,
            "X0EgOT5JeG315jruFDKrQjFCQkI5Oi5PDqgNPGQ5JZ4IKeyfPqREmZiZmZmCJgt3"
        );

        // Verify token CRC32 with crc_salt = "^j>WD3Kr?J2gLFjD4W2y@" and field recovery
        let (decoded_pub, decoded_ts) = decode_and_verify_token(&k_ec).expect("valid k_ec");
        assert_eq!(&decoded_pub, cipher.pub_key());
        assert_eq!(decoded_ts, ts as u32);

        // Verify AES-128-CBC + PKCS7 encryption matches Go reference output byte-for-byte
        let ct = cipher.encrypt(b"hello 115 ec115 protocol!");
        assert_eq!(
            to_hex_lower(&ct),
            "67ccc7219508f4b6d4f6f26c6c88dff0c9acffb6acdd5640331eaa6d79e4c3fd"
        );
        assert_eq!(
            cipher.decrypt_request(&ct).unwrap(),
            b"hello 115 ec115 protocol!"
        );

        // 2. Verify random ephemeral cipher token framing and multi-block AES + LZ4 roundtrip
        let rand_cipher = EcdhCipher::new().expect("ephemeral cipher");
        let rand_token = rand_cipher.encode_token(1_735_392_000_999);
        assert_eq!(rand_token.len(), 64);
        let (rand_pub, rand_ts) = decode_and_verify_token(&rand_token).expect("valid rand k_ec");
        assert_eq!(&rand_pub, rand_cipher.pub_key());
        assert_eq!(rand_ts, 1_735_392_000_999_i64 as u32);

        let mut original = br#"{"status":2,"statuscode":0,"pickcode":"pubg115","target":"U_1_0"}"#.to_vec();
        for _ in 0..64 {
            original.extend_from_slice(b"0123456789abcdef");
        }
        let enc = rand_cipher
            .compress_and_encrypt(&original)
            .expect("compress_and_encrypt");
        assert_eq!(enc.len() % AES_BLOCK_SIZE, 0);
        let dec = rand_cipher.decrypt(&enc).expect("decrypt valid payload");
        assert_eq!(dec, original);

        // 3. Verify non-ECDH short / zero-length responses fail cleanly without panicking
        assert!(cipher.decrypt(b"").is_err());
        assert!(cipher.decrypt(b"Internal Server Error").is_err());
        let zero_header_ct = cipher.encrypt(&[0u8; 32]);
        let err = cipher.decrypt(&zero_header_ct).unwrap_err();
        assert!(
            err.contains("zero-length"),
            "expected zero-length header error, got: {err}"
        );
    }
}
