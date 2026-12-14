package domain

import "time"

const (
	AlertLevelInfo     = "info"
	AlertLevelWarning  = "warning"
	AlertLevelError    = "error"
	AlertLevelCritical = "critical"

	AlertStatusOpen     = "open"
	AlertStatusResolved = "resolved"
)

// SystemAlert 表示站内系统告警（同指纹在 open 状态下去重合并）。
type SystemAlert struct {
	ID          string         `json:"id"`
	Level       string         `json:"level"`
	Status      string         `json:"status"`
	Source      string         `json:"source"`
	Fingerprint string         `json:"fingerprint,omitempty"`
	Title       string         `json:"title"`
	Message     string         `json:"message"`
	Payload     map[string]any `json:"payload,omitempty"`
	ResolvedAt  *time.Time     `json:"resolved_at,omitempty"`
	ResolvedBy  string         `json:"resolved_by,omitempty"`
	CreatedAt   time.Time      `json:"created_at"`
	UpdatedAt   time.Time      `json:"updated_at"`
}
