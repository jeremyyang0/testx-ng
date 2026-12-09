package service

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// NotifierService 在任务进入终态时异步发送多通道通知（Webhook / 飞书 / 钉钉 / 企微）。
type NotifierService struct {
	repo       store.Store
	httpClient *http.Client
	publicBase string
	logger     *slog.Logger
}

func NewNotifierService(repo store.Store, publicBase string, logger *slog.Logger) *NotifierService {
	if logger == nil {
		logger = slog.Default()
	}
	return &NotifierService{
		repo:       repo,
		httpClient: &http.Client{Timeout: 10 * time.Second},
		publicBase: strings.TrimRight(publicBase, "/"),
		logger:     logger,
	}
}

func (n *NotifierService) Create(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	hook.Name = strings.TrimSpace(hook.Name)
	hook.URL = strings.TrimSpace(hook.URL)
	hook.Channel = strings.ToLower(strings.TrimSpace(hook.Channel))
	if hook.Name == "" || hook.URL == "" {
		return domain.NotificationWebhook{}, errors.New("通知名称和回调地址不能为空")
	}
	if hook.Channel == "" {
		hook.Channel = "webhook"
	}
	if len(hook.Events) == 0 {
		hook.Events = []string{"failed", "error", "completed"}
	}
	hook.ID = uuid.NewString()
	return n.repo.CreateWebhook(ctx, hook)
}

func (n *NotifierService) Update(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	hook.Name = strings.TrimSpace(hook.Name)
	hook.URL = strings.TrimSpace(hook.URL)
	if hook.Name == "" || hook.URL == "" {
		return domain.NotificationWebhook{}, errors.New("通知名称和回调地址不能为空")
	}
	return n.repo.UpdateWebhook(ctx, hook)
}

func (n *NotifierService) List(ctx context.Context) ([]domain.NotificationWebhook, error) {
	return n.repo.ListWebhooks(ctx)
}

func (n *NotifierService) Delete(ctx context.Context, id string) error {
	return n.repo.DeleteWebhook(ctx, id)
}

// SendTest 向指定 Webhook 立即发送一条测试消息并同步返回结果。
func (n *NotifierService) SendTest(ctx context.Context, id string) error {
	hook, err := n.repo.GetWebhook(ctx, id)
	if err != nil {
		return err
	}
	sample := domain.Task{
		ID:            "test-ping",
		Name:          "TestX NG 通知连通性测试",
		FrameworkName: "system",
		Status:        "completed",
		Result:        "passed",
		Summary:       "这是一条来自 TestX NG 的测试通知消息。",
	}
	return n.deliver(ctx, hook, sample)
}

// NotifyTaskTerminal 异步匹配并推送所有订阅该任务终态的活跃 Webhook。
func (n *NotifierService) NotifyTaskTerminal(ctx context.Context, task domain.Task) {
	if !domain.IsTerminalTaskStatus(task.Status) {
		return
	}
	hooks, err := n.repo.ListWebhooks(ctx)
	if err != nil || len(hooks) == 0 {
		return
	}
	for _, h := range hooks {
		if !h.IsActive {
			continue
		}
		if strings.TrimSpace(h.ProjectID) != "" && h.ProjectID != task.ProjectID {
			continue
		}
		if !matchesWebhookEvent(h.Events, task) {
			continue
		}
		hook := h
		go func() {
			sendCtx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
			defer cancel()
			if err := n.deliver(sendCtx, hook, task); err != nil {
				n.logger.Warn("发送任务终态通知失败", "webhook_id", hook.ID, "channel", hook.Channel, "task_id", task.ID, "error", err)
			}
		}()
	}
}

func matchesWebhookEvent(events []string, task domain.Task) bool {
	if len(events) == 0 {
		return true
	}
	for _, ev := range events {
		e := strings.ToLower(strings.TrimSpace(ev))
		if e == "*" || e == task.Status || (task.Result != "" && e == task.Result) {
			return true
		}
	}
	return false
}

func (n *NotifierService) deliver(ctx context.Context, hook domain.NotificationWebhook, task domain.Task) error {
	detailURL := ""
	if n.publicBase != "" {
		detailURL = fmt.Sprintf("%s/test/execution/%s", n.publicBase, task.ID)
	}
	title := fmt.Sprintf("[TestX NG] %s (%s/%s)", task.Name, task.Status, task.Result)
	lines := []string{
		title,
		fmt.Sprintf("框架: %s | 进度: %d%% | 用例: %d 通过 / %d 失败 / %d 错误 / %d 跳过 (共 %d)",
			task.FrameworkName, task.Progress, task.PassedCases, task.FailedCases, task.ErrorCases, task.SkippedCases, task.TotalCases),
	}
	if task.Summary != "" {
		lines = append(lines, "摘要: "+task.Summary)
	}
	if task.ErrorMessage != "" {
		lines = append(lines, "错误: "+task.ErrorMessage)
	}
	if task.ResultURL != "" {
		lines = append(lines, "报告: "+task.ResultURL)
	}
	if detailURL != "" {
		lines = append(lines, "详情: "+detailURL)
	}
	textBody := strings.Join(lines, "\n")

	var payload any
	switch strings.ToLower(hook.Channel) {
	case "feishu":
		payload = map[string]any{
			"msg_type": "text",
			"content":  map[string]string{"text": textBody},
		}
	case "dingtalk":
		payload = map[string]any{
			"msgtype": "text",
			"text":    map[string]string{"content": textBody},
		}
	case "wecom":
		payload = map[string]any{
			"msgtype":  "markdown",
			"markdown": map[string]string{"content": textBody},
		}
	default:
		payload = map[string]any{
			"event":      "task.terminal",
			"task_id":    task.ID,
			"name":       task.Name,
			"project_id": task.ProjectID,
			"framework":  task.FrameworkName,
			"status":     task.Status,
			"result":     task.Result,
			"summary":    task.Summary,
			"error":      task.ErrorMessage,
			"result_url": task.ResultURL,
			"detail_url": detailURL,
			"counts": map[string]int{
				"total":   task.TotalCases,
				"passed":  task.PassedCases,
				"failed":  task.FailedCases,
				"error":   task.ErrorCases,
				"skipped": task.SkippedCases,
			},
			"timestamp": time.Now().UTC().Format(time.RFC3339),
		}
	}

	raw, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, hook.URL, bytes.NewReader(raw))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	if strings.TrimSpace(hook.Secret) != "" {
		mac := hmac.New(sha256.New, []byte(hook.Secret))
		mac.Write(raw)
		req.Header.Set("X-TestX-Signature", "sha256="+hex.EncodeToString(mac.Sum(nil)))
	}
	resp, err := n.httpClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		msg, _ := io.ReadAll(io.LimitReader(resp.Body, 512))
		return fmt.Errorf("HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(msg)))
	}
	return nil
}
