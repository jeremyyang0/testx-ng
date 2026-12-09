package service

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"net/url"
	"strings"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// CredentialService 管理加密落盘的 Git 凭据（AES-256-GCM），仅在派发阶段按需解密注入。
type CredentialService struct {
	repo   store.Store
	aesKey [32]byte
}

func NewCredentialService(repo store.Store, secretKey string) *CredentialService {
	return &CredentialService{
		repo:   repo,
		aesKey: sha256.Sum256([]byte(secretKey)),
	}
}

func (s *CredentialService) Create(
	ctx context.Context,
	name, hostPattern, authType, username, plainSecret string,
) (domain.GitCredential, error) {
	name = strings.TrimSpace(name)
	if name == "" {
		return domain.GitCredential{}, errors.New("凭据名称不能为空")
	}
	if strings.TrimSpace(plainSecret) == "" {
		return domain.GitCredential{}, errors.New("凭据密钥/Token 不能为空")
	}
	authType = strings.ToLower(strings.TrimSpace(authType))
	if authType == "" {
		authType = "token"
	}
	if authType != "token" && authType != "basic" {
		return domain.GitCredential{}, errors.New("auth_type 仅支持 token 或 basic")
	}
	ciphertext, nonce, err := s.encrypt(plainSecret)
	if err != nil {
		return domain.GitCredential{}, fmt.Errorf("加密 Git 凭据失败: %w", err)
	}
	cred := domain.GitCredential{
		ID:               uuid.NewString(),
		Name:             name,
		HostPattern:      strings.TrimSpace(hostPattern),
		AuthType:         authType,
		Username:         strings.TrimSpace(username),
		SecretCiphertext: ciphertext,
		SecretNonce:      nonce,
		HasSecret:        true,
	}
	return s.repo.CreateGitCredential(ctx, cred)
}

func (s *CredentialService) List(ctx context.Context) ([]domain.GitCredential, error) {
	return s.repo.ListGitCredentials(ctx)
}

func (s *CredentialService) Delete(ctx context.Context, id string) error {
	return s.repo.DeleteGitCredential(ctx, id)
}

// ResolveForProject 按项目绑定 ID 或仓库域名匹配解析解密后的 Git 凭据（仅用于派发，不落日志）。
func (s *CredentialService) ResolveForProject(ctx context.Context, proj domain.Project) (username string, secret string, matched bool) {
	if strings.TrimSpace(proj.GitCredentialID) != "" {
		if cred, err := s.repo.GetGitCredential(ctx, proj.GitCredentialID); err == nil {
			if plain, decErr := s.decrypt(cred.SecretCiphertext, cred.SecretNonce); decErr == nil {
				return cred.Username, plain, true
			}
		}
	}
	if strings.TrimSpace(proj.Repository) == "" {
		return "", "", false
	}
	parsed, err := url.Parse(strings.TrimSpace(proj.Repository))
	if err != nil || parsed.Host == "" {
		return "", "", false
	}
	repoHost := strings.ToLower(parsed.Host)
	creds, err := s.repo.ListGitCredentials(ctx)
	if err != nil {
		return "", "", false
	}
	for _, cred := range creds {
		pattern := strings.ToLower(strings.TrimSpace(cred.HostPattern))
		if pattern != "" && (repoHost == pattern || strings.HasSuffix(repoHost, "."+pattern)) {
			if plain, decErr := s.decrypt(cred.SecretCiphertext, cred.SecretNonce); decErr == nil {
				return cred.Username, plain, true
			}
		}
	}
	return "", "", false
}

// InjectCredentialsIntoRepoURL 仅在 HTTP/HTTPS 仓库未带认证头时生成带认证的拉取地址（调用方严禁打印该值）。
func InjectCredentialsIntoRepoURL(rawRepo, username, secret string) string {
	u, err := url.Parse(strings.TrimSpace(rawRepo))
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.User != nil {
		return rawRepo
	}
	user := strings.TrimSpace(username)
	if user == "" {
		user = "oauth2"
	}
	u.User = url.UserPassword(user, secret)
	return u.String()
}

func (s *CredentialService) encrypt(plaintext string) (string, string, error) {
	block, err := aes.NewCipher(s.aesKey[:])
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

func (s *CredentialService) decrypt(ciphertextB64, nonceB64 string) (string, error) {
	ciphertext, err := base64.StdEncoding.DecodeString(ciphertextB64)
	if err != nil {
		return "", err
	}
	nonce, err := base64.StdEncoding.DecodeString(nonceB64)
	if err != nil {
		return "", err
	}
	block, err := aes.NewCipher(s.aesKey[:])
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
