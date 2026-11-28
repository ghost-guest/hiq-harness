//! 凭证、加入码、核对码的生成与比较。

use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// 32 字节随机数的十六进制串。加入码、轮询口令、设备凭证都用它。
pub fn create_secret() -> String {
    let mut buffer = [0u8; 32];
    rand::rng().fill_bytes(&mut buffer);
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 只存哈希：中转泄漏时拿不到可用凭证。
pub fn hash_secret(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

/// 主人在桌面上和手机屏幕对一眼的四位核对码。
/// 去掉容易看错的 0/O/1/I。
pub fn create_verify_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut buffer = [0u8; 4];
    rand::rng().fill_bytes(&mut buffer);
    buffer
        .iter()
        .map(|byte| ALPHABET[*byte as usize % ALPHABET.len()] as char)
        .collect()
}

pub fn constant_time_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_unique_and_hashes_are_stable() {
        let a = create_secret();
        let b = create_secret();
        assert_ne!(a, b);
        assert_eq!(hash_secret(&a), hash_secret(&a));
        assert_ne!(hash_secret(&a), a);
    }

    #[test]
    fn verify_code_avoids_ambiguous_characters() {
        for _ in 0..64 {
            let code = create_verify_code();
            assert_eq!(code.len(), 4);
            assert!(
                !code.contains('0')
                    && !code.contains('O')
                    && !code.contains('1')
                    && !code.contains('I')
            );
        }
    }
}
