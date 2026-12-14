use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};

/// 可复用的 AES-256-GCM 加解密工具，供 Git 凭据与超融合集群密钥共同使用。
///
/// 密文格式与存量数据完全字节级兼容：
/// - 密钥：`SHA-256(secret_key)` 得到的 32 字节
/// - Nonce：12 字节随机值，Standard Base64 编码
/// - Ciphertext：AES-256-GCM 输出（密文 + 16 字节 Tag），Standard Base64 编码
#[derive(Clone)]
pub struct Cipher {
    key: [u8; 32],
}

impl Cipher {
    pub fn new(secret_key: &str) -> Self {
        let digest = Sha256::digest(secret_key.as_bytes());
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        Self { key }
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<(String, String)> {
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| anyhow!("init aes-256-gcm cipher: {e}"))?;
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let sealed = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow!("aes-256-gcm encrypt failed: {e}"))?;
        Ok((STANDARD.encode(sealed), STANDARD.encode(nonce_bytes)))
    }

    pub fn decrypt(&self, ciphertext_b64: &str, nonce_b64: &str) -> Result<String> {
        let ciphertext = STANDARD
            .decode(ciphertext_b64)
            .map_err(|e| anyhow!("decode ciphertext base64: {e}"))?;
        let nonce_bytes = STANDARD
            .decode(nonce_b64)
            .map_err(|e| anyhow!("decode nonce base64: {e}"))?;
        if nonce_bytes.len() != 12 {
            return Err(anyhow!("invalid gcm nonce length: {}", nonce_bytes.len()));
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| anyhow!("init aes-256-gcm cipher: {e}"))?;
        let plain = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
            .map_err(|e| anyhow!("aes-256-gcm decrypt failed: {e}"))?;
        String::from_utf8(plain).map_err(|e| anyhow!("plaintext utf8: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_wrong_key() {
        let c = Cipher::new("testx-ng-default-aes-key-change-me-in-production");
        let (ct, nonce) = c.encrypt("ghp_secret_token_123").expect("encrypt");
        let plain = c.decrypt(&ct, &nonce).expect("decrypt");
        assert_eq!(plain, "ghp_secret_token_123");

        let other = Cipher::new("wrong-key");
        assert!(other.decrypt(&ct, &nonce).is_err());
    }

    #[test]
    fn deterministic_go_compatible_vector() {
        // 由 Go 1.27 `crypto/aes` + `cipher.NewGCM` 使用 secretKey="test-key"、
        // nonce=[1..=12] 对 "glpat-go-compat-2026" 真实加密生成的向量，验证字节级兼容
        let c = Cipher::new("test-key");
        let plain = c
            .decrypt(
                "NVF5/s8WGof5QMfA8ylrU3ta57melsEAtE7vbij1w9G7R9G5",
                "AQIDBAUGBwgJCgsM",
            )
            .expect("must decrypt real Go AES-256-GCM vector");
        assert_eq!(plain, "glpat-go-compat-2026");
    }
}
