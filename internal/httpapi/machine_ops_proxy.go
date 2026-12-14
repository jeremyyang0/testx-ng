package httpapi

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"

	"testx/internal/service"
)

// registerMachineOpsProxyRoutes 将平台管理面的测试机运维操作透传至对应机器的 Rust PZAgent 控制面。
func registerMachineOpsProxyRoutes(r *chi.Mux, bridge *service.BridgeService) {
	shortClient := &http.Client{Timeout: 30 * time.Second}
	streamClient := &http.Client{Timeout: 0} // 远程调试流式 NDJSON 与大文件下载不设总超时

	resolveAgentBase := func(w http.ResponseWriter, req *http.Request) (string, string, bool) {
		code := chi.URLParam(req, "machine_code")
		m, err := bridge.GetMachine(req.Context(), code)
		if err != nil {
			http.Error(w, fmt.Sprintf(`{"detail":"机器不存在: %s"}`, code), http.StatusNotFound)
			return "", "", false
		}
		if strings.TrimSpace(m.AdvertiseHost) == "" || m.APIPort <= 0 {
			http.Error(w, `{"detail":"机器未上报有效控制面地址"}`, http.StatusBadGateway)
			return "", "", false
		}
		return fmt.Sprintf("http://%s:%d", m.AdvertiseHost, m.APIPort), code, true
	}

	proxyJSONOrStream := func(client *http.Client, targetPath string, flushStream bool) http.HandlerFunc {
		return func(w http.ResponseWriter, req *http.Request) {
			agentBase, _, ok := resolveAgentBase(w, req)
			if !ok {
				return
			}
			targetURL := agentBase + targetPath
			if req.URL.RawQuery != "" {
				targetURL += "?" + req.URL.RawQuery
			}
			outReq, err := http.NewRequestWithContext(req.Context(), req.Method, targetURL, req.Body)
			if err != nil {
				http.Error(w, err.Error(), http.StatusBadGateway)
				return
			}
			if ct := req.Header.Get("Content-Type"); ct != "" {
				outReq.Header.Set("Content-Type", ct)
			}
			resp, err := client.Do(outReq)
			if err != nil {
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(http.StatusBadGateway)
				_ = json.NewEncoder(w).Encode(map[string]any{"ok": false, "detail": "连接 PZAgent 失败: " + err.Error()})
				return
			}
			defer resp.Body.Close()

			for _, h := range []string{"Content-Type", "Content-Disposition", "Content-Length"} {
				if v := resp.Header.Get(h); v != "" {
					w.Header().Set(h, v)
				}
			}
			w.WriteHeader(resp.StatusCode)

			if flushStream {
				flusher, canFlush := w.(http.Flusher)
				buf := make([]byte, 4096)
				for {
					n, readErr := resp.Body.Read(buf)
					if n > 0 {
						_, _ = w.Write(buf[:n])
						if canFlush {
							flusher.Flush()
						}
					}
					if readErr != nil {
						break
					}
				}
				return
			}
			_, _ = io.Copy(w, resp.Body)
		}
	}

	// 1. 维护模式开关（透传 PZAgent 后立即同步更新平台机器状态）
	r.Post("/api/v1/machines/{machine_code}/maintenance", func(w http.ResponseWriter, req *http.Request) {
		agentBase, code, ok := resolveAgentBase(w, req)
		if !ok {
			return
		}
		rawBody, _ := io.ReadAll(io.LimitReader(req.Body, 64*1024))
		outReq, err := http.NewRequestWithContext(
			req.Context(),
			http.MethodPost,
			agentBase+"/api/v1/agent/maintenance",
			bytes.NewReader(rawBody),
		)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		outReq.Header.Set("Content-Type", "application/json")
		resp, err := shortClient.Do(outReq)
		if err != nil {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusBadGateway)
			_ = json.NewEncoder(w).Encode(map[string]any{"ok": false, "detail": "连接 PZAgent 失败: " + err.Error()})
			return
		}
		defer resp.Body.Close()
		respBody, _ := io.ReadAll(resp.Body)

		if resp.StatusCode >= 200 && resp.StatusCode < 300 {
			var parsed struct {
				Maintenance bool `json:"maintenance"`
			}
			if json.Unmarshal(respBody, &parsed) == nil {
				if parsed.Maintenance {
					_ = bridge.UpdateMachineStatus(req.Context(), code, "maintenance")
				} else {
					_ = bridge.UpdateMachineStatus(req.Context(), code, "idle")
				}
			}
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(resp.StatusCode)
		_, _ = w.Write(respBody)
	})

	// 2. 远程命令调试（实时 NDJSON 流式透传）与取消
	r.Post("/api/v1/machines/{machine_code}/debug/commands", proxyJSONOrStream(streamClient, "/api/v1/agent/debug/commands", true))
	r.Post("/api/v1/machines/{machine_code}/debug/commands/{execution_id}/cancel", func(w http.ResponseWriter, req *http.Request) {
		execID := chi.URLParam(req, "execution_id")
		proxyJSONOrStream(shortClient, "/api/v1/agent/debug/commands/"+execID+"/cancel", false)(w, req)
	})

	// 3. 受控流式文件服务（读/写权限分离）
	r.Get("/api/v1/machines/{machine_code}/files/roots", proxyJSONOrStream(shortClient, "/api/v1/agent/files/roots", false))
	r.Get("/api/v1/machines/{machine_code}/files/list", proxyJSONOrStream(shortClient, "/api/v1/agent/files/list", false))
	r.Get("/api/v1/machines/{machine_code}/files/download", proxyJSONOrStream(streamClient, "/api/v1/agent/files/download", false))
	r.Post("/api/v1/machines/{machine_code}/files/upload", proxyJSONOrStream(streamClient, "/api/v1/agent/files/upload", false))
	r.Post("/api/v1/machines/{machine_code}/files/mkdir", proxyJSONOrStream(shortClient, "/api/v1/agent/files/mkdir", false))
	r.Post("/api/v1/machines/{machine_code}/files/rename", proxyJSONOrStream(shortClient, "/api/v1/agent/files/rename", false))
	r.Delete("/api/v1/machines/{machine_code}/files", proxyJSONOrStream(shortClient, "/api/v1/agent/files", false))

	// 4. 单二进制原子自升级
	r.Post("/api/v1/machines/{machine_code}/self-update", proxyJSONOrStream(streamClient, "/api/v1/agent/self-update", false))
}
