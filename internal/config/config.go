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
	WebDistDir       string
	ShardDir         string
	HeartbeatTimeout time.Duration
}

// LoadFromEnv 从环境变量加载运行配置并提供本地开发默认值。
func LoadFromEnv() Config {
	addr := strings.TrimSpace(os.Getenv("TESTX_SERVER_ADDR"))
	if addr == "" {
		addr = ":8080"
	}

	openBase := strings.TrimSpace(os.Getenv("TESTX_OPEN_API_BASE_URL"))
	if openBase == "" {
		hostPort := addr
		if strings.HasPrefix(hostPort, ":") {
			hostPort = "127.0.0.1" + hostPort
		}
		openBase = "http://" + hostPort + "/api/v1/open"
	}

	hbTimeoutSecs := 30
	if raw := strings.TrimSpace(os.Getenv("TESTX_HEARTBEAT_TIMEOUT_SECS")); raw != "" {
		if parsed, err := strconv.Atoi(raw); err == nil && parsed >= 3 {
			hbTimeoutSecs = parsed
		}
	}

	webDist := strings.TrimSpace(os.Getenv("TESTX_WEB_DIST_DIR"))
	if webDist == "" {
		if info, err := os.Stat(filepath.Join("web", "dist", "index.html")); err == nil && !info.IsDir() {
			webDist = filepath.Join("web", "dist")
		}
	}

	return Config{
		ServerAddr:       addr,
		DatabaseURL:      strings.TrimSpace(os.Getenv("TESTX_DATABASE_URL")),
		OpenAPIBaseURL:   strings.TrimRight(openBase, "/"),
		WebDistDir:       webDist,
		ShardDir:         strings.TrimSpace(os.Getenv("TESTX_SHARD_STORAGE_DIR")),
		HeartbeatTimeout: time.Duration(hbTimeoutSecs) * time.Second,
	}
}
