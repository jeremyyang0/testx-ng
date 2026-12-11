package domain

import "time"

// GitCredential 保存加密后的 Git 凭据（密文与 Nonce 落盘，接口永远不回传明文 Secret）。
type GitCredential struct {
	ID               string    `json:"id"`
	Name             string    `json:"name"`
	HostPattern      string    `json:"host_pattern,omitempty"` // 如 git.internal 或 github.com
	AuthType         string    `json:"auth_type"`              // token / basic
	Username         string    `json:"username,omitempty"`
	SecretCiphertext string    `json:"-"`
	SecretNonce      string    `json:"-"`
	HasSecret        bool      `json:"has_secret"`
	CreatedAt        time.Time `json:"created_at"`
	UpdatedAt        time.Time `json:"updated_at"`
}

// NotificationWebhook 定义任务终态异步通知通道（Webhook / 飞书 / 钉钉 / 企业微信）。
type NotificationWebhook struct {
	ID        string    `json:"id"`
	Name      string    `json:"name"`
	Channel   string    `json:"channel"` // webhook / feishu / dingtalk / wecom
	URL       string    `json:"url"`
	Secret    string    `json:"secret,omitempty"`
	Events    []string  `json:"events"` // completed / failed / error / cancelled / timeout
	ProjectID string    `json:"project_id,omitempty"`
	IsActive  bool      `json:"is_active"`
	CreatedAt time.Time `json:"created_at"`
	UpdatedAt time.Time `json:"updated_at"`
}

// TaskTemplate 定义可复用的测试执行模板与 5 段 Cron 定时触发配置。
type TaskTemplate struct {
	ID              string         `json:"id"`
	Name            string         `json:"name"`
	Description     string         `json:"description,omitempty"`
	ProjectID       string         `json:"project_id"`
	Branch          string         `json:"branch,omitempty"`
	Parallelism     int            `json:"parallelism"`
	TargetOSTypes   []string       `json:"target_os_types,omitempty"`
	TimeoutSeconds  int            `json:"timeout_seconds"`
	Params          map[string]any    `json:"params,omitempty"`
	SetupScript     string            `json:"setup_script,omitempty"`
	SetupEnv        map[string]string `json:"setup_env,omitempty"`
	TeardownScript  string            `json:"teardown_script,omitempty"`
	TeardownEnv     map[string]string `json:"teardown_env,omitempty"`
	CronExpr        string            `json:"cron_expr,omitempty"` // 标准 5 段分时日月周，如 "0 2 * * *"
	CronEnabled     bool           `json:"cron_enabled"`
	LastTriggeredAt *time.Time     `json:"last_triggered_at,omitempty"`
	CreatedAt       time.Time      `json:"created_at"`
	UpdatedAt       time.Time      `json:"updated_at"`
}
