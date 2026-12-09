package service

import (
	"context"
	"crypto/subtle"
	"errors"
	"strings"
	"time"

	"github.com/golang-jwt/jwt/v5"

	"testx/internal/domain"
)

var (
	ErrUnauthorized = errors.New("未认证或登录态已过期")
)

// AuthClaims 使用标准 golang-jwt/v5 声明携带用户身份与超级管理员标识。
type AuthClaims struct {
	UserID      string `json:"uid,omitempty"`
	Username    string `json:"sub"`
	Role        string `json:"role"`
	IsSuperuser bool   `json:"is_superuser"`
	Exp         int64  `json:"exp"`
	Iat         int64  `json:"iat"`
}

type jwtClaims struct {
	UserID      string `json:"uid,omitempty"`
	Role        string `json:"role,omitempty"`
	IsSuperuser bool   `json:"is_superuser,omitempty"`
	jwt.RegisteredClaims
}

// AuthService 基于 golang-jwt/v5 提供 HS256 JWT 签发与校验，并对接 RBACService 实现多用户鉴权。
type AuthService struct {
	enabled          bool
	guestReadEnabled bool
	adminUsername    string
	adminPassword    string
	secret           []byte
	tokenTTL         time.Duration
	rbac             *RBACService
}

func NewAuthService(enabled bool, adminUser, adminPass, jwtSecret string) *AuthService {
	if strings.TrimSpace(adminUser) == "" {
		adminUser = "admin"
	}
	if strings.TrimSpace(adminPass) == "" {
		adminPass = "admin123"
	}
	return &AuthService{
		enabled:          enabled,
		guestReadEnabled: false,
		adminUsername:    adminUser,
		adminPassword:    adminPass,
		secret:           []byte(jwtSecret),
		tokenTTL:         24 * time.Hour,
	}
}

func (a *AuthService) SetRBAC(rbac *RBACService) {
	a.rbac = rbac
}

func (a *AuthService) RBAC() *RBACService {
	return a.rbac
}

func (a *AuthService) SetGuestReadEnabled(enabled bool) {
	a.guestReadEnabled = enabled
}

func (a *AuthService) GuestReadEnabled() bool {
	return a.guestReadEnabled
}

func (a *AuthService) Enabled() bool {
	return a.enabled
}

func (a *AuthService) AdminUsername() string {
	return a.adminUsername
}

func (a *AuthService) AdminPassword() string {
	return a.adminPassword
}

func (a *AuthService) Login(ctx context.Context, username, password string) (string, AuthClaims, *domain.User, error) {
	now := time.Now().UTC()

	// 若已挂载 RBACService，则走数据库多用户 bcrypt 认证
	if a.rbac != nil {
		u, err := a.rbac.Authenticate(ctx, username, password)
		if err != nil {
			return "", AuthClaims{}, nil, err
		}
		roleLabel := "user"
		if u.IsSuperuser {
			roleLabel = "admin"
		} else if len(u.Roles) > 0 {
			roleLabel = u.Roles[0].Code
		}
		claims := AuthClaims{
			UserID:      u.ID,
			Username:    u.Username,
			Role:        roleLabel,
			IsSuperuser: u.IsSuperuser,
			Iat:         now.Unix(),
			Exp:         now.Add(a.tokenTTL).Unix(),
		}
		token, err := a.sign(claims)
		if err != nil {
			return "", AuthClaims{}, nil, err
		}
		return token, claims, &u, nil
	}

	// 未挂载 RBACService 时的最小单管理员回退模式（保持轻量单测兼容）
	userOK := subtle.ConstantTimeCompare([]byte(strings.TrimSpace(username)), []byte(a.adminUsername)) == 1
	passOK := subtle.ConstantTimeCompare([]byte(password), []byte(a.adminPassword)) == 1
	if !userOK || !passOK {
		return "", AuthClaims{}, nil, ErrUnauthorized
	}
	claims := AuthClaims{
		Username:    a.adminUsername,
		Role:        "admin",
		IsSuperuser: true,
		Iat:         now.Unix(),
		Exp:         now.Add(a.tokenTTL).Unix(),
	}
	token, err := a.sign(claims)
	if err != nil {
		return "", AuthClaims{}, nil, err
	}
	return token, claims, nil, nil
}

func (a *AuthService) Verify(rawToken string) (AuthClaims, error) {
	rawToken = strings.TrimSpace(rawToken)
	if rawToken == "" {
		return AuthClaims{}, ErrUnauthorized
	}
	parsed, err := jwt.ParseWithClaims(rawToken, &jwtClaims{}, func(t *jwt.Token) (any, error) {
		if _, ok := t.Method.(*jwt.SigningMethodHMAC); !ok {
			return nil, ErrUnauthorized
		}
		return a.secret, nil
	}, jwt.WithValidMethods([]string{jwt.SigningMethodHS256.Alg()}))
	if err != nil || !parsed.Valid {
		return AuthClaims{}, ErrUnauthorized
	}
	c, ok := parsed.Claims.(*jwtClaims)
	if !ok || c.Subject == "" || c.ExpiresAt == nil || c.IssuedAt == nil {
		return AuthClaims{}, ErrUnauthorized
	}
	return AuthClaims{
		UserID:      c.UserID,
		Username:    c.Subject,
		Role:        c.Role,
		IsSuperuser: c.IsSuperuser,
		Iat:         c.IssuedAt.Time.Unix(),
		Exp:         c.ExpiresAt.Time.Unix(),
	}, nil
}

func (a *AuthService) sign(claims AuthClaims) (string, error) {
	jc := jwtClaims{
		UserID:      claims.UserID,
		Role:        claims.Role,
		IsSuperuser: claims.IsSuperuser,
		RegisteredClaims: jwt.RegisteredClaims{
			Subject:   claims.Username,
			Issuer:    "testx-ng",
			IssuedAt:  jwt.NewNumericDate(time.Unix(claims.Iat, 0).UTC()),
			ExpiresAt: jwt.NewNumericDate(time.Unix(claims.Exp, 0).UTC()),
		},
	}
	tok := jwt.NewWithClaims(jwt.SigningMethodHS256, jc)
	return tok.SignedString(a.secret)
}
