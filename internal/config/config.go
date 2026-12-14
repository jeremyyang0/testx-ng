package config

import (
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

// Config 保存平台执行内核的环境变量配置。
type Config struct {
	ServerAddr       string
	DatabaseURL      string
	OpenAPIBaseURL   string
	PublicBaseURL    string
	WebDistDir       string
	ShardDir         string
	ReportDir        string
	ArtifactTTLDays  int
	HeartbeatTimeout time.Duration
	SecretKey        string
	AuthEnabled      bool
	GuestReadEnabled bool
	AdminUsername    string
	AdminPassword           string
	JWTSecret               string
	HCIEnabled              bool
	HCIOrchestratorInterval time.Duration
}

// LoadFromEnv 从环境变量加载运行配置并提供本地开发默认值。
func LoadFromEnv() Config {
	addr := strings.TrimSpace(os.Getenv("TESTX_SERVER_ADDR"))
	if addr == "" {
		addr = ":8080"
	}

	hostPort := addr
	if strings.HasPrefix(hostPort, ":") {
		hostPort = "127.0.0.1" + hostPort
	}
	defaultPublic := "http://" + hostPort

	openBase := strings.TrimSpace(os.Getenv("TESTX_OPEN_API_BASE_URL"))
	if openBase == "" {
		openBase = defaultPublic + "/api/v1/open"
	}
	publicBase := strings.TrimSpace(os.Getenv("TESTX_PUBLIC_BASE_URL"))
	if publicBase == "" {
		publicBase = strings.TrimSuffix(strings.TrimRight(openBase, "/"), "/api/v1/open")
	}

	hbTimeoutSecs := 30
	if raw := strings.TrimSpace(os.Getenv("TESTX_HEARTBEAT_TIMEOUT_SECS")); raw != "" {
		if parsed, err := strconv.Atoi(raw); err == nil && parsed >= 3 {
			hbTimeoutSecs = parsed
		}
	}

	ttlDays := 30
	if raw := strings.TrimSpace(os.Getenv("TESTX_ARTIFACT_TTL_DAYS")); raw != "" {
		if parsed, err := strconv.Atoi(raw); err == nil && parsed >= 1 {
			ttlDays = parsed
		}
	}

	webDist := strings.TrimSpace(os.Getenv("TESTX_WEB_DIST_DIR"))
	if webDist == "" {
		if info, err := os.Stat(filepath.Join("web", "dist", "index.html")); err == nil && !info.IsDir() {
			webDist = filepath.Join("web", "dist")
		}
	}

	shardDir := strings.TrimSpace(os.Getenv("TESTX_SHARD_STORAGE_DIR"))
	if shardDir == "" {
		shardDir = filepath.Join(".", "data", "shards")
	}
	reportDir := strings.TrimSpace(os.Getenv("TESTX_REPORT_STORAGE_DIR"))
	if reportDir == "" {
		reportDir = filepath.Join(".", "data", "reports")
	}

	secretKey := strings.TrimSpace(os.Getenv("TESTX_SECRET_KEY"))
	if secretKey == "" {
		secretKey = "testx-ng-default-aes-key-change-me-in-production"
	}
	jwtSecret := strings.TrimSpace(os.Getenv("TESTX_JWT_SECRET"))
	if jwtSecret == "" {
		jwtSecret = secretKey
	}

	adminUser := strings.TrimSpace(os.Getenv("TESTX_ADMIN_USERNAME"))
	if adminUser == "" {
		adminUser = "admin"
	}
	adminPass := strings.TrimSpace(os.Getenv("TESTX_ADMIN_PASSWORD"))
	if adminPass == "" {
		adminPass = "admin123"
	}
	authEnabled := strings.EqualFold(strings.TrimSpace(os.Getenv("TESTX_AUTH_ENABLED")), "true") ||
		strings.TrimSpace(os.Getenv("TESTX_AUTH_ENABLED")) == "1"
	guestReadEnabled := true
	if raw := strings.TrimSpace(os.Getenv("TESTX_GUEST_READ_ENABLED")); raw != "" {
		guestReadEnabled = strings.EqualFold(raw, "true") || raw == "1"
	}
	hciEnabled := true
	if raw := strings.TrimSpace(os.Getenv("TESTX_HCI_ENABLED")); raw != "" {
		hciEnabled = strings.EqualFold(raw, "true") || raw == "1"
	}
	hciIntervalSecs := 10
	if raw := strings.TrimSpace(os.Getenv("TESTX_HCI_ORCHESTRATOR_INTERVAL_SECS")); raw != "" {
		if parsed, err := strconv.Atoi(raw); err == nil && parsed >= 2 {
			hciIntervalSecs = parsed
		}
	}

	return Config{
		ServerAddr:              addr,
		DatabaseURL:             strings.TrimSpace(os.Getenv("TESTX_DATABASE_URL")),
		OpenAPIBaseURL:          strings.TrimRight(openBase, "/"),
		PublicBaseURL:           strings.TrimRight(publicBase, "/"),
		WebDistDir:              webDist,
		ShardDir:                shardDir,
		ReportDir:               reportDir,
		ArtifactTTLDays:         ttlDays,
		HeartbeatTimeout:        time.Duration(hbTimeoutSecs) * time.Second,
		SecretKey:               secretKey,
		AuthEnabled:             authEnabled,
		GuestReadEnabled:        guestReadEnabled,
		AdminUsername:           adminUser,
		AdminPassword:           adminPass,
		JWTSecret:               jwtSecret,
		HCIEnabled:              hciEnabled,
		HCIOrchestratorInterval: time.Duration(hciIntervalSecs) * time.Second,
	}
}
