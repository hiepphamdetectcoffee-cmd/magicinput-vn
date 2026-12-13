//! Mã hoá: ghép nối bằng mã 6 chữ số (SPAKE2) và kênh truyền ChaCha20-Poly1305.
//!
//! - Ghép nối: hai máy chạy SPAKE2 với mã 6 chữ số làm mật khẩu. Kẻ nghe lén không
//!   thể dò mã ngoại tuyến; mỗi mã chỉ dùng được một lần.
//! - Từ khoá SPAKE2 sinh ra một bí mật ghép nối dài hạn (32 byte) lưu trên hai máy.
//! - Mỗi phiên kết nối trộn bí mật đó với hai nonce ngẫu nhiên (HKDF-SHA256) để tạo
//!   hai khoá riêng cho hai chiều. Mỗi khung có bộ đếm nonce tăng dần, nên khung bị
//!   sửa, phát lại hay đảo thứ tự đều bị từ chối.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

pub type Secret = [u8; 32];

const PAIR_IDENTITY: &[u8] = b"magicinput-vn/pair/v1";

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("giải mã thất bại (sai khoá hoặc dữ liệu bị sửa)")]
    Decrypt,
    #[error("ghép nối thất bại: {0}")]
    Pairing(String),
    #[error("bộ đếm nonce đã hết")]
    NonceExhausted,
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::thread_rng().fill_bytes(&mut b);
    b
}

/// Sinh mã ghép nối 6 chữ số.
pub fn generate_pairing_code() -> String {
    let n = u32::from_le_bytes(random_bytes::<4>()) % 1_000_000;
    format!("{n:06}")
}

/// Chuẩn hoá mã người dùng nhập ("123 456", "123-456" → "123456").
pub fn normalize_code(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    let others = input.chars().any(|c| !c.is_ascii_digit() && !c.is_whitespace() && c != '-');
    (digits.len() == 6 && !others).then_some(digits)
}

/// Một nửa của quá trình SPAKE2.
pub struct PairingState(Spake2<Ed25519Group>);

impl PairingState {
    pub fn start(code: &str) -> (PairingState, Vec<u8>) {
        let (s, msg) =
            Spake2::<Ed25519Group>::start_symmetric(&Password::new(code.as_bytes()), &Identity::new(PAIR_IDENTITY));
        (PairingState(s), msg)
    }

    /// Trả về khoá chung (32 byte) — khác nhau nếu hai bên dùng mã khác nhau.
    pub fn finish(self, peer_msg: &[u8]) -> Result<Secret, CryptoError> {
        let key = self.0.finish(peer_msg).map_err(|e| CryptoError::Pairing(format!("{e:?}")))?;
        let mut out = [0u8; 32];
        Hkdf::<Sha256>::new(None, &key).expand(b"magicinput-vn/spake-key", &mut out).expect("độ dài hợp lệ");
        Ok(out)
    }
}

/// Bí mật ghép nối dài hạn suy ra từ khoá SPAKE2.
pub fn derive_pairing_secret(spake_key: &Secret) -> Secret {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(b"magicinput-vn/pairing-secret"), spake_key)
        .expand(b"long-term", &mut out)
        .expect("độ dài hợp lệ");
    out
}

/// Hai khoá cho một phiên: (máy gọi → máy nghe, máy nghe → máy gọi).
pub fn derive_session_keys(secret: &Secret, nonce_client: &[u8; 32], nonce_server: &[u8; 32]) -> (Secret, Secret) {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(nonce_client);
    salt[32..].copy_from_slice(nonce_server);
    let hk = Hkdf::<Sha256>::new(Some(&salt), secret);
    let mut c2s = [0u8; 32];
    let mut s2c = [0u8; 32];
    hk.expand(b"magicinput-vn/c2s", &mut c2s).expect("độ dài hợp lệ");
    hk.expand(b"magicinput-vn/s2c", &mut s2c).expect("độ dài hợp lệ");
    (c2s, s2c)
}

fn nonce_for(counter: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_be_bytes());
    n
}

/// Mã hoá một chiều với bộ đếm nonce.
pub struct Sealer {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl Sealer {
    pub fn new(key: &Secret) -> Self {
        Self { cipher: ChaCha20Poly1305::new(Key::from_slice(key)), counter: 0 }
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if self.counter == u64::MAX {
            return Err(CryptoError::NonceExhausted);
        }
        let n = nonce_for(self.counter);
        self.counter += 1;
        self.cipher.encrypt(Nonce::from_slice(&n), plaintext).map_err(|_| CryptoError::Decrypt)
    }
}

/// Giải mã một chiều; khung phải đến đúng thứ tự.
pub struct Opener {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl Opener {
    pub fn new(key: &Secret) -> Self {
        Self { cipher: ChaCha20Poly1305::new(Key::from_slice(key)), counter: 0 }
    }

    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if self.counter == u64::MAX {
            return Err(CryptoError::NonceExhausted);
        }
        let n = nonce_for(self.counter);
        let pt = self.cipher.decrypt(Nonce::from_slice(&n), ciphertext).map_err(|_| CryptoError::Decrypt)?;
        self.counter += 1;
        Ok(pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_same_code_agrees() {
        let (a, ma) = PairingState::start("482913");
        let (b, mb) = PairingState::start("482913");
        let ka = a.finish(&mb).unwrap();
        let kb = b.finish(&ma).unwrap();
        assert_eq!(ka, kb);
        assert_eq!(derive_pairing_secret(&ka), derive_pairing_secret(&kb));
    }

    #[test]
    fn pairing_wrong_code_disagrees() {
        let (a, ma) = PairingState::start("482913");
        let (b, mb) = PairingState::start("482914");
        let ka = a.finish(&mb).unwrap();
        let kb = b.finish(&ma).unwrap();
        assert_ne!(ka, kb);
    }

    #[test]
    fn code_generation_and_normalization() {
        for _ in 0..100 {
            let c = generate_pairing_code();
            assert_eq!(c.len(), 6);
            assert!(c.chars().all(|ch| ch.is_ascii_digit()));
        }
        assert_eq!(normalize_code(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(normalize_code("123-456").as_deref(), Some("123456"));
        assert_eq!(normalize_code("12345"), None);
        assert_eq!(normalize_code("12a456"), None);
    }

    #[test]
    fn channel_roundtrip_and_tamper() {
        let secret = random_bytes::<32>();
        let nc = random_bytes::<32>();
        let ns = random_bytes::<32>();
        let (c2s, s2c) = derive_session_keys(&secret, &nc, &ns);
        assert_ne!(c2s, s2c);
        let mut tx = Sealer::new(&c2s);
        let mut rx = Opener::new(&c2s);
        let f1 = tx.seal(b"mot").unwrap();
        let f2 = tx.seal(b"hai").unwrap();
        assert_eq!(rx.open(&f1).unwrap(), b"mot");
        assert_eq!(rx.open(&f2).unwrap(), b"hai");

        // Phát lại khung cũ bị từ chối.
        assert!(rx.open(&f1).is_err());

        // Khung bị sửa bị từ chối.
        let mut f3 = tx.seal(b"ba").unwrap();
        f3[0] ^= 1;
        assert!(rx.open(&f3).is_err());

        // Sai khoá bị từ chối.
        let mut wrong = Opener::new(&s2c);
        let f = Sealer::new(&c2s).seal(b"x").unwrap();
        assert!(wrong.open(&f).is_err());
    }

    #[test]
    fn out_of_order_rejected() {
        let k = random_bytes::<32>();
        let mut tx = Sealer::new(&k);
        let mut rx = Opener::new(&k);
        let _f1 = tx.seal(b"1").unwrap();
        let f2 = tx.seal(b"2").unwrap();
        assert!(rx.open(&f2).is_err());
    }
}
