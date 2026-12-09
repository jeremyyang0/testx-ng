package service

import (
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
	"time"
)

var (
	ErrUnauthorized = errors.New("未认证或登录态已过期")
)

type AuthClaims struct {
	Username string `json:"sub"`
	Role     string `json:"role"`
	Exp      int64  `json:"exp"`
	Iat      int64  `json:"iat"`
}

// AuthService 提供最小化管理面 HS256 JWT 鉴权（支持 TESTX_AUTH_ENABLED 按需开启）。
type AuthService struct {
	enabled       bool
	adminUsername string
	adminPassword string
	secret        []byte
	tokenTTL      time.Duration
}

func NewAuthService(enabled bool, adminUser, adminPass, jwtSecret string) *AuthService {
	if strings.TrimSpace(adminUser) == "" {
		adminUser = "admin"
	}
	if strings.TrimSpace(adminPass) == "" {
		adminPass = "admin123"
	}
	return &AuthService{
		enabled:       enabled,
		adminUsername: adminUser,
		adminPassword: adminPass,
		secret:        []byte(jwtSecret),
		tokenTTL:      24 * time.Hour,
	}
}

func (a *AuthService) Enabled() bool {
	return a.enabled
}

func (a *AuthService) Login(username, password string) (string, AuthClaims, error) {
	userOK := subtle.ConstantTimeCompare([]byte(strings.TrimSpace(username)), []byte(a.adminUsername)) == 1
	passOK := subtle.ConstantTimeCompare([]byte(password), []byte(a.adminPassword)) == 1
	if !userOK || !passOK {
		return "", AuthClaims{}, ErrUnauthorized
	}
	now := time.Now().UTC()
	claims := AuthClaims{
		Username: a.adminUsername,
		Role:     "admin",
		Iat:      now.Unix(),
		Exp:      now.Add(a.tokenTTL).Unix(),
	}
	token, err := a.sign(claims)
	if err != nil {
		return "", AuthClaims{}, err
	}
	return token, claims, nil
}

func (a *AuthService) Verify(rawToken string) (AuthClaims, error) {
	parts := strings.Split(strings.TrimSpace(rawToken), ".")
	if len(parts) != 3 {
		return AuthClaims{}, ErrUnauthorized
	}
	signingInput := parts[0] + "." + parts[1]
	expectedSig := a.computeHMAC(signingInput)
	actualSig, err := base64.RawURLEncoding.DecodeString(parts[2])
	if err != nil || subtle.ConstantTimeCompare(actualSig, expectedSig) != 1 {
		return AuthClaims{}, ErrUnauthorized
	}
	payloadBytes, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil {
		return AuthClaims{}, ErrUnauthorized
	}
	var claims AuthClaims
	if err := json.Unmarshal(payloadBytes, &claims); err != nil {
		return AuthClaims{}, ErrUnauthorized
	}
	if time.Now().UTC().Unix() >= claims.Exp {
		return AuthClaims{}, ErrUnauthorized
	}
	return claims, nil
}

func (a *AuthService) sign(claims AuthClaims) (string, error) {
	headerB64 := base64.RawURLEncoding.EncodeToString([]byte(`{"alg":"HS256","typ":"JWT"}`))
	payloadBytes, err := json.Marshal(claims)
	if err != nil {
		return "", err
	}
	payloadB64 := base64.RawURLEncoding.EncodeToString(payloadBytes)
	signingInput := headerB64 + "." + payloadB64
	sigB64 := base64.RawURLEncoding.EncodeToString(a.computeHMAC(signingInput))
	return signingInput + "." + sigB64, nil
}

func (a *AuthService) computeHMAC(input string) []byte {
	mac := hmac.New(sha256.New, a.secret)
	mac.Write([]byte(input))
	return mac.Sum(nil)
}
