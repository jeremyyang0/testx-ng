package crypto

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"io"
)

// Cipher 提供可复用的 AES-256-GCM 加密/解密工具，供 Git 凭据与超融合集群密钥共同使用。
type Cipher struct {
	key [32]byte
}

func NewCipher(secretKey string) *Cipher {
	return &Cipher{key: sha256.Sum256([]byte(secretKey))}
}

func (c *Cipher) Encrypt(plaintext string) (string, string, error) {
	if c == nil {
		return "", "", errors.New("cipher not initialized")
	}
	block, err := aes.NewCipher(c.key[:])
	if err != nil {
		return "", "", err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return "", "", err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := io.ReadFull(rand.Reader, nonce); err != nil {
		return "", "", err
	}
	sealed := gcm.Seal(nil, nonce, []byte(plaintext), nil)
	return base64.StdEncoding.EncodeToString(sealed), base64.StdEncoding.EncodeToString(nonce), nil
}

func (c *Cipher) Decrypt(ciphertextB64, nonceB64 string) (string, error) {
	if c == nil {
		return "", errors.New("cipher not initialized")
	}
	ciphertext, err := base64.StdEncoding.DecodeString(ciphertextB64)
	if err != nil {
		return "", err
	}
	nonce, err := base64.StdEncoding.DecodeString(nonceB64)
	if err != nil {
		return "", err
	}
	block, err := aes.NewCipher(c.key[:])
	if err != nil {
		return "", err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return "", err
	}
	plain, err := gcm.Open(nil, nonce, ciphertext, nil)
	if err != nil {
		return "", err
	}
	return string(plain), nil
}
