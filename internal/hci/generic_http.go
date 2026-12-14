package hci

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"

	"testx/internal/domain"
)

// GenericHTTPProvider 对接符合 TestX 标准南向 REST 契约的超融合适配网关。
type GenericHTTPProvider struct {
	cfg     ClusterConfig
	baseURL string
	client  *http.Client
}

func NewGenericHTTPProvider(cfg ClusterConfig) (*GenericHTTPProvider, error) {
	base := strings.TrimRight(strings.TrimSpace(cfg.Cluster.BaseURL), "/")
	if base == "" {
		return nil, &ProviderError{Kind: ErrKindPermanent, Message: "generic_http 集群 base_url 不能为空"}
	}
	timeout := time.Duration(cfg.Cluster.TimeoutSeconds) * time.Second
	if timeout <= 0 {
		timeout = 30 * time.Second
	}
	return &GenericHTTPProvider{
		cfg:     cfg,
		baseURL: base,
		client:  BuildHTTPClient(cfg.Cluster.VerifySSL, timeout),
	}, nil
}

func (p *GenericHTTPProvider) applyAuthHeaders(req *http.Request) {
	req.Header.Set("Accept", "application/json")
	for k, v := range p.cfg.ExtraHeaders {
		if strings.TrimSpace(k) != "" {
			req.Header.Set(k, v)
		}
	}
	switch strings.ToLower(strings.TrimSpace(p.cfg.Cluster.AuthType)) {
	case "bearer_token":
		if p.cfg.PlainAuthSecret != "" {
			req.Header.Set("Authorization", "Bearer "+p.cfg.PlainAuthSecret)
		}
	case "api_key":
		hdr := strings.TrimSpace(p.cfg.Cluster.AuthHeaderName)
		if hdr == "" {
			hdr = "X-API-Key"
		}
		if p.cfg.PlainAuthSecret != "" {
			req.Header.Set(hdr, p.cfg.PlainAuthSecret)
		}
	case "basic":
		token := base64.StdEncoding.EncodeToString([]byte(p.cfg.Cluster.AuthUsername + ":" + p.cfg.PlainAuthSecret))
		req.Header.Set("Authorization", "Basic "+token)
	}
}

func (p *GenericHTTPProvider) doJSON(ctx context.Context, method, relPath string, body any, requestID string) (json.RawMessage, error) {
	var reader io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			return nil, &ProviderError{Kind: ErrKindPermanent, Message: "序列化请求体失败", Err: err}
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequestWithContext(ctx, method, p.baseURL+"/"+strings.TrimLeft(relPath, "/"), reader)
	if err != nil {
		return nil, &ProviderError{Kind: ErrKindPermanent, Message: "构造 HTTP 请求失败", Err: err}
	}
	p.applyAuthHeaders(req)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if requestID != "" {
		req.Header.Set("Idempotency-Key", requestID)
	}
	resp, err := p.client.Do(req)
	if err != nil {
		return nil, &ProviderError{Kind: ErrKindTransient, Message: fmt.Sprintf("连接超融合适配器失败 (%s %s): %v", method, relPath, err), Err: err}
	}
	defer resp.Body.Close()
	rawBody, _ := io.ReadAll(io.LimitReader(resp.Body, 8*1024*1024))
	if resp.StatusCode == http.StatusUnauthorized || resp.StatusCode == http.StatusForbidden {
		return nil, &ProviderError{Kind: ErrKindAuth, StatusCode: resp.StatusCode, Message: fmt.Sprintf("超融合适配器认证失败 (HTTP %d): %s", resp.StatusCode, truncateText(string(rawBody), 240))}
	}
	if resp.StatusCode == http.StatusNotFound {
		return nil, &ProviderError{Kind: ErrKindNotFound, StatusCode: resp.StatusCode, Message: fmt.Sprintf("超融合资源不存在 (HTTP 404): %s", truncateText(string(rawBody), 240))}
	}
	if resp.StatusCode == http.StatusRequestTimeout || resp.StatusCode == http.StatusTooManyRequests || resp.StatusCode >= 500 {
		return nil, &ProviderError{Kind: ErrKindTransient, StatusCode: resp.StatusCode, Message: fmt.Sprintf("超融合适配器暂不可用 (HTTP %d): %s", resp.StatusCode, truncateText(string(rawBody), 240))}
	}
	if resp.StatusCode >= 400 {
		return nil, &ProviderError{Kind: ErrKindPermanent, StatusCode: resp.StatusCode, Message: fmt.Sprintf("超融合适配器拒绝请求 (HTTP %d): %s", resp.StatusCode, truncateText(string(rawBody), 240))}
	}
	if len(bytes.TrimSpace(rawBody)) == 0 {
		return json.RawMessage(`{}`), nil
	}
	return unwrapGenericEnvelope(rawBody)
}

func unwrapGenericEnvelope(raw []byte) (json.RawMessage, error) {
	var envelope map[string]json.RawMessage
	if err := json.Unmarshal(raw, &envelope); err != nil {
		return raw, nil
	}
	if dataField, hasData := envelope["data"]; hasData {
		if codeField, hasCode := envelope["code"]; hasCode {
			var code int
			if json.Unmarshal(codeField, &code) == nil && code != 0 && code != 200 {
				var msg string
				if msgField, ok := envelope["message"]; ok {
					_ = json.Unmarshal(msgField, &msg)
				}
				return nil, &ProviderError{Kind: ErrKindPermanent, Code: fmt.Sprint(code), Message: fmt.Sprintf("超融合业务错误 (code=%d): %s", code, msg)}
			}
			return dataField, nil
		}
	}
	return raw, nil
}

func (p *GenericHTTPProvider) Health(ctx context.Context) (ClusterHealth, error) {
	raw, err := p.doJSON(ctx, http.MethodGet, "/health", nil, "")
	if err != nil {
		return ClusterHealth{}, err
	}
	var out ClusterHealth
	_ = json.Unmarshal(raw, &out)
	if out.Status == "" {
		out.Status = "ok"
	}
	return out, nil
}

func (p *GenericHTTPProvider) GetCapacity(ctx context.Context) (domain.HCICapacitySnapshot, error) {
	raw, err := p.doJSON(ctx, http.MethodGet, "/capacity", nil, "")
	if err != nil {
		return domain.HCICapacitySnapshot{}, err
	}
	var capSnap domain.HCICapacitySnapshot
	if err := json.Unmarshal(raw, &capSnap); err != nil {
		return domain.HCICapacitySnapshot{}, &ProviderError{Kind: ErrKindPermanent, Message: "解析集群容量失败", Err: err}
	}
	if capSnap.SampledAt == nil {
		now := time.Now().UTC()
		capSnap.SampledAt = &now
	}
	return capSnap, nil
}

func (p *GenericHTTPProvider) ListGroups(_ context.Context) ([]ServerGroup, error) {
	return []ServerGroup{}, nil
}

func (p *GenericHTTPProvider) ListVMs(ctx context.Context) ([]VMInfo, error) {
	raw, err := p.doJSON(ctx, http.MethodGet, "/vms", nil, "")
	if err != nil {
		return nil, err
	}
	var items []VMInfo
	if err := json.Unmarshal(raw, &items); err != nil {
		var wrapped struct {
			Items []VMInfo `json:"items"`
		}
		if err2 := json.Unmarshal(raw, &wrapped); err2 != nil {
			return nil, &ProviderError{Kind: ErrKindPermanent, Message: "解析虚拟机清单失败", Err: err2}
		}
		items = wrapped.Items
	}
	for i := range items {
		items[i].PowerState = NormalizePowerState(items[i].PowerState)
		_, items[i].MACAddresses = domain.NormalizeMACList("", items[i].MACAddresses)
	}
	return items, nil
}

func (p *GenericHTTPProvider) GetVM(ctx context.Context, vmID string) (VMInfo, error) {
	raw, err := p.doJSON(ctx, http.MethodGet, "/vms/"+url.PathEscape(vmID), nil, "")
	if err != nil {
		return VMInfo{}, err
	}
	var vm VMInfo
	if err := json.Unmarshal(raw, &vm); err != nil {
		return VMInfo{}, &ProviderError{Kind: ErrKindPermanent, Message: "解析虚拟机详情失败", Err: err}
	}
	vm.PowerState = NormalizePowerState(vm.PowerState)
	_, vm.MACAddresses = domain.NormalizeMACList("", vm.MACAddresses)
	return vm, nil
}

func (p *GenericHTTPProvider) PowerOn(ctx context.Context, vmID, requestID string) (PowerActionResult, error) {
	raw, err := p.doJSON(ctx, http.MethodPost, "/vms/"+url.PathEscape(vmID)+"/power-on", map[string]any{"request_id": requestID}, requestID)
	if err != nil {
		return PowerActionResult{}, err
	}
	return parsePowerActionResult(raw, domain.HCIPowerStarting), nil
}

func (p *GenericHTTPProvider) Shutdown(ctx context.Context, vmID, requestID, reason string) (PowerActionResult, error) {
	raw, err := p.doJSON(ctx, http.MethodPost, "/vms/"+url.PathEscape(vmID)+"/shutdown", map[string]any{"request_id": requestID, "reason": reason}, requestID)
	if err != nil {
		return PowerActionResult{}, err
	}
	return parsePowerActionResult(raw, domain.HCIPowerStopping), nil
}

func (p *GenericHTTPProvider) PowerOff(ctx context.Context, vmID, requestID, reason string) (PowerActionResult, error) {
	raw, err := p.doJSON(ctx, http.MethodPost, "/vms/"+url.PathEscape(vmID)+"/power-off", map[string]any{"request_id": requestID, "force": true, "reason": reason}, requestID)
	if err != nil {
		return PowerActionResult{}, err
	}
	return parsePowerActionResult(raw, domain.HCIPowerStopped), nil
}

func (p *GenericHTTPProvider) Reboot(ctx context.Context, vmID, requestID string, force bool) (PowerActionResult, error) {
	raw, err := p.doJSON(ctx, http.MethodPost, "/vms/"+url.PathEscape(vmID)+"/reboot", map[string]any{"request_id": requestID, "force": force}, requestID)
	if err != nil {
		return PowerActionResult{}, err
	}
	return parsePowerActionResult(raw, domain.HCIPowerStarting), nil
}

func (p *GenericHTTPProvider) GetTask(ctx context.Context, providerTaskID string) (*ProviderTaskStatus, error) {
	raw, err := p.doJSON(ctx, http.MethodGet, "/tasks/"+url.PathEscape(providerTaskID), nil, "")
	if err != nil {
		if IsNotFound(err) {
			return nil, nil
		}
		return nil, err
	}
	var st ProviderTaskStatus
	if err := json.Unmarshal(raw, &st); err != nil {
		return nil, nil
	}
	return &st, nil
}

func (p *GenericHTTPProvider) GetConsole(ctx context.Context, vmID string) (ConsoleSession, error) {
	raw, err := p.doJSON(ctx, http.MethodPost, "/vms/"+url.PathEscape(vmID)+"/console", map[string]any{"protocol": "vnc", "type": "novnc"}, "")
	if err != nil {
		return ConsoleSession{}, err
	}
	var cs ConsoleSession
	if err := json.Unmarshal(raw, &cs); err != nil || strings.TrimSpace(cs.URL) == "" {
		return ConsoleSession{}, &ProviderError{Kind: ErrKindPermanent, Message: "超融合适配器未返回有效的控制台 URL"}
	}
	if cs.Protocol == "" {
		cs.Protocol = "vnc"
	}
	if cs.ConsoleType == "" {
		cs.ConsoleType = "novnc"
	}
	return cs, nil
}

func parsePowerActionResult(raw json.RawMessage, fallbackState string) PowerActionResult {
	var res PowerActionResult
	_ = json.Unmarshal(raw, &res)
	if !res.Accepted && !res.AlreadyInState {
		res.Accepted = true
	}
	if res.PowerState == "" {
		res.PowerState = fallbackState
	} else {
		res.PowerState = NormalizePowerState(res.PowerState)
	}
	return res
}

func truncateText(s string, max int) string {
	s = strings.TrimSpace(s)
	if len(s) <= max {
		return s
	}
	return s[:max] + "..."
}
