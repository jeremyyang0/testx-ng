package service

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

var (
	ErrTokenInvalid = errors.New("run_token 无效或已过期")
	ErrTokenRevoked = errors.New("run_token 已被吊销")
)

// TokenService 负责签发、哈希校验与即时吊销单次任务角色 run_token。
type TokenService struct {
	repo store.Store
}

func NewTokenService(repo store.Store) *TokenService {
	return &TokenService{repo: repo}
}

// Issue 为指定 (taskID, allocationID, role) 签发高熵随机 Bearer Token，仅将 SHA-256 哈希落库。
func (s *TokenService) Issue(
	ctx context.Context,
	taskID, allocationID, machineCode, role string,
	ttl time.Duration,
) (rawToken string, meta domain.RunToken, err error) {
	buf := make([]byte, 32)
	if _, err = rand.Read(buf); err != nil {
		return "", domain.RunToken{}, err
	}
	rawToken = "txr_" + hex.EncodeToString(buf)
	now := time.Now().UTC()
	if ttl < 2*time.Hour {
		ttl = 2 * time.Hour
	}

	meta = domain.RunToken{
		ID:           uuid.NewString(),
		TokenHash:    HashToken(rawToken),
		TaskID:       taskID,
		AllocationID: allocationID,
		MachineCode:  machineCode,
		Role:         role,
		ExpiresAt:    now.Add(ttl),
		CreatedAt:    now,
	}
	if err = s.repo.CreateRunToken(ctx, meta); err != nil {
		return "", domain.RunToken{}, err
	}
	return rawToken, meta, nil
}

// Verify 校验 Authorization Bearer 令牌是否匹配目标 taskID 且未过期/未吊销。
func (s *TokenService) Verify(ctx context.Context, authHeader, expectedTaskID string) (domain.RunToken, error) {
	raw := extractBearerToken(authHeader)
	if raw == "" {
		return domain.RunToken{}, ErrTokenInvalid
	}
	tok, err := s.repo.GetRunTokenByHash(ctx, HashToken(raw))
	if err != nil {
		return domain.RunToken{}, ErrTokenInvalid
	}
	if tok.TaskID != expectedTaskID {
		return domain.RunToken{}, ErrTokenInvalid
	}
	if tok.RevokedAt != nil {
		return domain.RunToken{}, ErrTokenRevoked
	}
	if time.Now().UTC().After(tok.ExpiresAt) {
		return domain.RunToken{}, ErrTokenInvalid
	}
	return tok, nil
}

func (s *TokenService) RevokeTask(ctx context.Context, taskID, reason string) error {
	return s.repo.RevokeRunTokensByTask(ctx, taskID, reason)
}

func (s *TokenService) RevokeAllocation(ctx context.Context, allocationID, reason string) error {
	return s.repo.RevokeRunTokensByAllocation(ctx, allocationID, reason)
}

func HashToken(raw string) string {
	sum := sha256.Sum256([]byte(raw))
	return hex.EncodeToString(sum[:])
}

func extractBearerToken(header string) string {
	parts := strings.SplitN(strings.TrimSpace(header), " ", 2)
	if len(parts) != 2 || !strings.EqualFold(parts[0], "Bearer") {
		return ""
	}
	return strings.TrimSpace(parts[1])
}
