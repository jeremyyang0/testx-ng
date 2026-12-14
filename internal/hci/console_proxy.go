package hci

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"html"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"

	"testx/internal/domain"
	"testx/internal/store"
)

const ConsoleProxyPrefix = "/api/v1/machines/console-proxy"

// ConsoleProxySession 保存单次短期免认证同源控制台代理会话。
type ConsoleProxySession struct {
	SessionID       string            `json:"session_id"`
	MachineCode     string            `json:"machine_code"`
	MachineName     string            `json:"machine_name"`
	UserID          string            `json:"user_id"`
	UpstreamOrigin  string            `json:"upstream_origin"`
	EntryPathQuery  string            `json:"entry_path_query"`
	DirectURL       string            `json:"direct_url"`
	Protocol        string            `json:"protocol"`
	ConsoleType     string            `json:"console_type"`
	VerifySSL       bool              `json:"verify_ssl"`
	UpstreamHeaders map[string]string `json:"-"`
	Cookies         map[string]string `json:"-"`
	IsMock          bool              `json:"is_mock"`
	ReadOnly        bool              `json:"read_only"`
	ExpiresAt       time.Time         `json:"expires_at"`
}

func (s *ConsoleProxySession) ProxyPrefix() string {
	return ConsoleProxyPrefix + "/" + s.SessionID
}

func (s *ConsoleProxySession) EntryProxyURL() string {
	return s.ProxyPrefix() + "/entry"
}

// ConsoleProxyManager 管理内存级短期同源控制台会话、HTTP/WebSocket 反向代理及机器活跃防关机租约。
type ConsoleProxyManager struct {
	repo     store.Store
	logger   *slog.Logger
	mu       sync.RWMutex
	sessions map[string]*ConsoleProxySession
}

func NewConsoleProxyManager(repo store.Store, logger *slog.Logger) *ConsoleProxyManager {
	if logger == nil {
		logger = slog.Default()
	}
	return &ConsoleProxyManager{
		repo:     repo,
		logger:   logger,
		sessions: make(map[string]*ConsoleProxySession),
	}
}

func generateSessionID() string {
	buf := make([]byte, 24)
	_, _ = rand.Read(buf)
	return base64.RawURLEncoding.EncodeToString(buf)
}

func (m *ConsoleProxyManager) cleanupLocked(now time.Time) {
	for id, s := range m.sessions {
		if !s.ExpiresAt.After(now) {
			delete(m.sessions, id)
		}
	}
}

func (m *ConsoleProxyManager) CreateSession(
	ctx context.Context,
	machine domain.Machine,
	cluster domain.HCICluster,
	cs ConsoleSession,
	userID string,
	readOnly bool,
) (*ConsoleProxySession, error) {
	now := time.Now().UTC()
	rawURL := strings.TrimSpace(cs.URL)
	isMock := strings.HasPrefix(rawURL, "mock-console://")
	var upstreamOrigin, entryPathQuery string
	if isMock {
		entryPathQuery = "/"
	} else {
		parsed, err := url.Parse(rawURL)
		if err != nil || parsed.Scheme == "" || parsed.Host == "" {
			base, bErr := url.Parse(strings.TrimRight(cluster.BaseURL, "/") + "/")
			if bErr == nil && parsed != nil {
				joined := base.ResolveReference(parsed)
				parsed = joined
				rawURL = joined.String()
			}
		}
		if parsed == nil || parsed.Scheme == "" || parsed.Host == "" {
			return nil, fmt.Errorf("上游控制台 URL 非法: %s", cs.URL)
		}
		upstreamOrigin = parsed.Scheme + "://" + parsed.Host
		entryPathQuery = parsed.Path
		if entryPathQuery == "" {
			entryPathQuery = "/"
		}
		if parsed.RawQuery != "" {
			entryPathQuery += "?" + parsed.RawQuery
		}
	}

	ttl := cs.ExpiresIn
	if ttl < 300 {
		ttl = 3600
	} else if ttl > 7200 {
		ttl = 7200
	}
	headers := make(map[string]string, len(cs.Headers))
	for k, v := range cs.Headers {
		headers[k] = v
	}
	sess := &ConsoleProxySession{
		SessionID:       generateSessionID(),
		MachineCode:     machine.MachineCode,
		MachineName:     machine.DisplayName(),
		UserID:          userID,
		UpstreamOrigin:  upstreamOrigin,
		EntryPathQuery:  entryPathQuery,
		DirectURL:       rawURL,
		Protocol:        firstNonEmpty(cs.Protocol, "vnc"),
		ConsoleType:     firstNonEmpty(cs.ConsoleType, "novnc"),
		VerifySSL:       cluster.VerifySSL,
		UpstreamHeaders: headers,
		Cookies:         make(map[string]string),
		IsMock:          isMock,
		ReadOnly:        readOnly,
		ExpiresAt:       now.Add(time.Duration(ttl) * time.Second),
	}

	m.mu.Lock()
	m.cleanupLocked(now)
	m.sessions[sess.SessionID] = sess
	m.mu.Unlock()

	m.TouchMachineActivity(ctx, machine.MachineCode, 120*time.Second)
	return sess, nil
}

func (m *ConsoleProxyManager) GetSession(sessionID string) *ConsoleProxySession {
	m.mu.RLock()
	defer m.mu.RUnlock()
	sess, ok := m.sessions[sessionID]
	if !ok || !sess.ExpiresAt.After(time.Now().UTC()) {
		return nil
	}
	return sess
}

func (m *ConsoleProxyManager) HeartbeatSession(ctx context.Context, sessionID string, readOnly *bool) *ConsoleProxySession {
	m.mu.Lock()
	sess, ok := m.sessions[sessionID]
	if !ok || !sess.ExpiresAt.After(time.Now().UTC()) {
		m.mu.Unlock()
		return nil
	}
	if readOnly != nil {
		sess.ReadOnly = *readOnly
	}
	machineCode := sess.MachineCode
	m.mu.Unlock()

	m.TouchMachineActivity(ctx, machineCode, 120*time.Second)
	return sess
}

func (m *ConsoleProxyManager) CloseSession(ctx context.Context, sessionID string) {
	m.mu.Lock()
	sess, ok := m.sessions[sessionID]
	delete(m.sessions, sessionID)
	stillActive := false
	if ok {
		now := time.Now().UTC()
		for _, other := range m.sessions {
			if other.MachineCode == sess.MachineCode && other.ExpiresAt.After(now) {
				stillActive = true
				break
			}
		}
	}
	m.mu.Unlock()

	if ok && !stillActive {
		m.ReleaseMachineActivity(ctx, sess.MachineCode)
	}
}

func (m *ConsoleProxyManager) TouchMachineActivity(ctx context.Context, machineCode string, ttl time.Duration) {
	if m.repo == nil || strings.TrimSpace(machineCode) == "" {
		return
	}
	if ttl < 30*time.Second {
		ttl = 120 * time.Second
	}
	mach, err := m.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return
	}
	until := time.Now().UTC().Add(ttl)
	mach.HCIConsoleActiveUntil = &until
	_, _ = m.repo.UpsertMachine(ctx, mach)
}

func (m *ConsoleProxyManager) ReleaseMachineActivity(ctx context.Context, machineCode string) {
	if m.repo == nil || strings.TrimSpace(machineCode) == "" {
		return
	}
	mach, err := m.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return
	}
	mach.HCIConsoleActiveUntil = nil
	_, _ = m.repo.UpsertMachine(ctx, mach)
}

var (
	hopByHopHeaders = map[string]bool{
		"connection": true, "keep-alive": true, "proxy-authenticate": true,
		"proxy-authorization": true, "te": true, "trailers": true,
		"transfer-encoding": true, "upgrade": true, "content-encoding": true,
		"content-length": true, "x-frame-options": true,
		"content-security-policy": true, "content-security-policy-report-only": true,
		"set-cookie": true,
	}
	htmlRootAttrRe = regexp.MustCompile(`(?i)(\b(?:src|href|action)\s*=\s*["'])(/[^"']*)`)
	headTagRe      = regexp.MustCompile(`(?i)<head\b[^>]*>`)
)

func buildReadOnlyGuardScript(readOnly bool) string {
	initial := "false"
	if readOnly {
		initial = "true"
	}
	return `<script>(function(){` +
		`var RO=` + initial + `;` +
		`var EV=['keydown','keyup','keypress','mousedown','mouseup','mousemove','click','dblclick','contextmenu','wheel',` +
		`'pointerdown','pointerup','pointermove','touchstart','touchmove','touchend','paste','cut','drop','beforeinput','input'];` +
		`function guard(e){if(!RO)return;e.preventDefault();e.stopImmediatePropagation();return false;}` +
		`for(var i=0;i<EV.length;i++){window.addEventListener(EV[i],guard,{capture:true,passive:false});}` +
		`function syncBadge(){try{if(window.self!==window.top)return;var b=document.getElementById('__testx_ro_badge');` +
		`if(!RO){if(b)b.remove();return;}` +
		`if(!b&&document.body){b=document.createElement('div');b.id='__testx_ro_badge';b.textContent='观摩只读模式（已拦截鼠标键盘输入）';` +
		`b.style.cssText='position:fixed;top:10px;right:12px;z-index:2147483647;pointer-events:none;background:rgba(180,83,9,0.92);color:#fff;font:12px/1.4 system-ui,sans-serif;padding:4px 10px;border-radius:999px;box-shadow:0 2px 8px rgba(0,0,0,0.35);';` +
		`document.body.appendChild(b);}}catch(e){}}` +
		`function setRO(v){RO=Boolean(v);if(RO){try{if(document.activeElement&&document.activeElement.blur)document.activeElement.blur();}catch(e){}}syncBadge();}` +
		`window.addEventListener('message',function(ev){if(ev.origin===window.location.origin&&ev.data&&ev.data.type==='testx_console_read_only'){setRO(ev.data.readOnly);}});` +
		`if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',syncBadge);}else{syncBadge();}` +
		`})();</script>`
}

func buildWSFetchShim(proxyPrefix, upstreamOrigin string, readOnly bool) string {
	pj, _ := json.Marshal(proxyPrefix)
	uj, _ := json.Marshal(upstreamOrigin)
	return `<script>(function(){` +
		`var P=` + string(pj) + `,U=` + string(uj) + `;` +
		`function rw(raw,isWs){try{var s=String(raw||'');if(!s||s.indexOf(P)===0||s.indexOf('data:')===0||s.indexOf('blob:')===0)return s;` +
		`var u=new URL(s,window.location.href);var p=u.pathname||'';if(p.indexOf(P)===0)return s;` +
		`var up=U?new URL(U):null;if(u.host===window.location.host||(up&&u.host===up.host)){` +
		`var scheme=isWs?(window.location.protocol==='https:'?'wss:':'ws:'):window.location.protocol;` +
		`return scheme+'//'+window.location.host+P+(p.charAt(0)==='/'?p:'/'+p)+(u.search||'');}}catch(e){}return raw;}` +
		`var OrigWS=window.WebSocket;if(OrigWS){window.WebSocket=function(u,p){var t=rw(u,true);return p!==undefined?new OrigWS(t,p):new OrigWS(t);};` +
		`window.WebSocket.prototype=OrigWS.prototype;window.WebSocket.CONNECTING=OrigWS.CONNECTING;window.WebSocket.OPEN=OrigWS.OPEN;` +
		`window.WebSocket.CLOSING=OrigWS.CLOSING;window.WebSocket.CLOSED=OrigWS.CLOSED;}` +
		`var origFetch=window.fetch;if(origFetch){window.fetch=function(inpt,init){if(typeof inpt==='string')return origFetch.call(this,rw(inpt,false),init);return origFetch.call(this,inpt,init);};}` +
		`})();</script>` + buildReadOnlyGuardScript(readOnly)
}

func RewriteHTMLForProxy(htmlText, proxyPrefix, upstreamOrigin, finalPath string, readOnly bool) string {
	escapedPrefix := strings.TrimRight(proxyPrefix, "/")
	rewritten := htmlRootAttrRe.ReplaceAllStringFunc(htmlText, func(match string) string {
		subs := htmlRootAttrRe.FindStringSubmatch(match)
		if len(subs) != 3 {
			return match
		}
		prefixAttr, rawPath := subs[1], subs[2]
		if strings.HasPrefix(rawPath, "//") || strings.HasPrefix(rawPath, ConsoleProxyPrefix+"/") {
			return match
		}
		return prefixAttr + escapedPrefix + rawPath
	})
	if upstreamOrigin != "" {
		rewritten = strings.ReplaceAll(rewritten, upstreamOrigin+"/", escapedPrefix+"/")
	}
	dirPath := ""
	if idx := strings.LastIndex(finalPath, "/"); idx > 0 {
		dirPath = finalPath[:idx]
	}
	baseHref := escapedPrefix + dirPath + "/"
	inject := `<base href="` + html.EscapeString(baseHref) + `">` + buildWSFetchShim(escapedPrefix, upstreamOrigin, readOnly)
	if loc := headTagRe.FindStringIndex(rewritten); loc != nil {
		return rewritten[:loc[1]] + inject + rewritten[loc[1]:]
	}
	return inject + rewritten
}

func renderMockConsoleHTML(sess *ConsoleProxySession) string {
	name := html.EscapeString(sess.MachineName)
	code := html.EscapeString(sess.MachineCode)
	modeText := "当前处于交互控制模式（允许鼠标与键盘输入）。"
	if sess.ReadOnly {
		modeText = "当前处于观摩只读模式（鼠标与键盘输入已拦截）。"
	}
	return `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><title>Mock 远程控制台 - ` + name + `</title>` +
		buildReadOnlyGuardScript(sess.ReadOnly) +
		`<style>body{margin:0;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;background:#0f172a;color:#e2e8f0;display:flex;align-items:center;justify-content:center;min-height:100vh}` +
		`.box{border:1px solid #334155;background:#1e293b;border-radius:12px;padding:24px 28px;max-width:560px}` +
		`h1{margin:0 0 8px;font-size:16px;color:#38bdf8}p{margin:6px 0;font-size:13px;color:#cbd5e1;line-height:1.6}` +
		`.badge{display:inline-block;background:#065f46;color:#a7f3d0;padding:2px 8px;border-radius:999px;font-size:12px;margin-bottom:10px}</style></head>` +
		`<body><div class="box"><span class="badge">Mock noVNC 演练控制台已连接</span><h1>` + name + ` (` + code + `)</h1>` +
		`<p>当前集群为内置 Mock 演练驱动，生产接入深信服 SCP 后此处直接展示虚拟机 noVNC 远程桌面。</p>` +
		`<p id="mode-note">` + modeText + `</p>` +
		`<p>控制台活跃保护锁已生效：关闭本窗口前，弹性编排器不会自动关机或驱逐该虚拟机。</p></div></body></html>`
}

// ServeProxy 处理同源控制台 HTTP 页面、静态资源与 WebSocket 双向升级代理。
func (m *ConsoleProxyManager) ServeProxy(w http.ResponseWriter, req *http.Request, sessionID, subpath string) {
	if strings.EqualFold(req.Header.Get("Upgrade"), "websocket") {
		m.serveWebSocket(w, req, sessionID, subpath)
		return
	}
	m.serveHTTP(w, req, sessionID, subpath)
}

func (m *ConsoleProxyManager) serveHTTP(w http.ResponseWriter, req *http.Request, sessionID, subpath string) {
	sess := m.GetSession(sessionID)
	if sess == nil {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.WriteHeader(http.StatusNotFound)
		_, _ = io.WriteString(w, "<h3>控制台会话已过期，请关闭后重新打开远程控制台。</h3>")
		return
	}

	m.TouchMachineActivity(req.Context(), sess.MachineCode, 120*time.Second)
	if sess.IsMock {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, renderMockConsoleHTML(sess))
		return
	}

	isEntry := subpath == "" || subpath == "entry"
	var targetURL string
	if isEntry {
		targetURL = sess.UpstreamOrigin + sess.EntryPathQuery
	} else {
		rel := "/" + strings.TrimLeft(subpath, "/")
		if req.URL.RawQuery != "" {
			rel += "?" + req.URL.RawQuery
		}
		targetURL = sess.UpstreamOrigin + rel
	}

	client := BuildHTTPClient(sess.VerifySSL, 30*time.Second)
	if !isEntry {
		client.CheckRedirect = func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		}
	}

	var bodyReader io.Reader
	if req.Method == http.MethodPost || req.Method == http.MethodPut || req.Method == http.MethodPatch {
		bodyReader = req.Body
	}
	upReq, err := http.NewRequestWithContext(req.Context(), req.Method, targetURL, bodyReader)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadGateway)
		return
	}
	if accept := req.Header.Get("Accept"); accept != "" {
		upReq.Header.Set("Accept", accept)
	}
	if ct := req.Header.Get("Content-Type"); ct != "" {
		upReq.Header.Set("Content-Type", ct)
	}
	upReq.Header.Set("User-Agent", firstNonEmpty(req.Header.Get("User-Agent"), "TestX-Console-Proxy/1.0"))
	for k, v := range sess.UpstreamHeaders {
		upReq.Header.Set(k, v)
	}
	m.mu.RLock()
	if len(sess.Cookies) > 0 {
		parts := make([]string, 0, len(sess.Cookies))
		for k, v := range sess.Cookies {
			parts = append(parts, k+"="+v)
		}
		upReq.Header.Set("Cookie", strings.Join(parts, "; "))
	}
	m.mu.RUnlock()

	resp, err := client.Do(upReq)
	if err != nil {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.WriteHeader(http.StatusBadGateway)
		_, _ = io.WriteString(w, "<h3>无法连接超融合控制台上游</h3><p>"+html.EscapeString(err.Error())+"</p>")
		return
	}
	defer resp.Body.Close()

	if cks := resp.Cookies(); len(cks) > 0 {
		m.mu.Lock()
		for _, ck := range cks {
			if ck.Value != "" {
				sess.Cookies[ck.Name] = ck.Value
			}
		}
		m.mu.Unlock()
	}

	rawBytes, _ := io.ReadAll(io.LimitReader(resp.Body, 16*1024*1024))
	for k, vals := range resp.Header {
		kl := strings.ToLower(k)
		if hopByHopHeaders[kl] {
			continue
		}
		if kl == "location" && len(vals) > 0 {
			if locU, lErr := url.Parse(vals[0]); lErr == nil {
				if locU.Host == "" || (locU.Scheme+"://"+locU.Host) == sess.UpstreamOrigin {
					p := locU.Path
					if p == "" {
						p = "/"
					}
					if locU.RawQuery != "" {
						p += "?" + locU.RawQuery
					}
					w.Header().Set("Location", sess.ProxyPrefix()+p)
					continue
				}
			}
		}
		for _, v := range vals {
			w.Header().Add(k, v)
		}
	}

	ct := resp.Header.Get("Content-Type")
	if strings.Contains(strings.ToLower(ct), "text/html") {
		finalPath := "/"
		if resp.Request != nil && resp.Request.URL != nil && resp.Request.URL.Path != "" {
			finalPath = resp.Request.URL.Path
		}
		m.mu.RLock()
		ro := sess.ReadOnly
		m.mu.RUnlock()
		rewritten := RewriteHTMLForProxy(string(rawBytes), sess.ProxyPrefix(), sess.UpstreamOrigin, finalPath, ro)
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.WriteHeader(resp.StatusCode)
		_, _ = io.WriteString(w, rewritten)
		return
	}

	w.WriteHeader(resp.StatusCode)
	_, _ = w.Write(rawBytes)
}

func (m *ConsoleProxyManager) serveWebSocket(w http.ResponseWriter, req *http.Request, sessionID, subpath string) {
	sess := m.GetSession(sessionID)
	if sess == nil || sess.IsMock {
		http.Error(w, "console session not available", http.StatusNotFound)
		return
	}

	wsOrigin := strings.Replace(strings.Replace(sess.UpstreamOrigin, "https://", "wss://", 1), "http://", "ws://", 1)
	rel := "/" + strings.TrimLeft(subpath, "/")
	if req.URL.RawQuery != "" {
		rel += "?" + req.URL.RawQuery
	}
	upstreamWSURL := wsOrigin + rel

	var subprotocols []string
	for _, p := range strings.Split(req.Header.Get("Sec-WebSocket-Protocol"), ",") {
		if trimmed := strings.TrimSpace(p); trimmed != "" {
			subprotocols = append(subprotocols, trimmed)
		}
	}

	wsHeaders := http.Header{}
	wsHeaders.Set("Origin", sess.UpstreamOrigin)
	for k, v := range sess.UpstreamHeaders {
		wsHeaders.Set(k, v)
	}
	m.mu.RLock()
	if len(sess.Cookies) > 0 {
		parts := make([]string, 0, len(sess.Cookies))
		for k, v := range sess.Cookies {
			parts = append(parts, k+"="+v)
		}
		wsHeaders.Set("Cookie", strings.Join(parts, "; "))
	}
	m.mu.RUnlock()

	dialClient := BuildHTTPClient(sess.VerifySSL, 0)
	upConn, _, err := websocket.Dial(req.Context(), upstreamWSURL, &websocket.DialOptions{
		HTTPClient:   dialClient,
		HTTPHeader:   wsHeaders,
		Subprotocols: subprotocols,
	})
	if err != nil {
		m.logger.Warn("控制台 WebSocket 连接上游失败", "url", upstreamWSURL, "error", err)
		http.Error(w, "upstream websocket dial failed: "+err.Error(), http.StatusBadGateway)
		return
	}
	defer upConn.CloseNow()
	upConn.SetReadLimit(16 * 1024 * 1024)

	var acceptProtos []string
	if negotiated := upConn.Subprotocol(); negotiated != "" {
		acceptProtos = []string{negotiated}
	}
	clientConn, err := websocket.Accept(w, req, &websocket.AcceptOptions{
		Subprotocols:       acceptProtos,
		InsecureSkipVerify: true,
	})
	if err != nil {
		return
	}
	defer clientConn.CloseNow()
	clientConn.SetReadLimit(16 * 1024 * 1024)

	m.TouchMachineActivity(req.Context(), sess.MachineCode, 120*time.Second)

	relayCtx, cancel := context.WithCancel(req.Context())
	defer cancel()

	go func() {
		ticker := time.NewTicker(30 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-relayCtx.Done():
				return
			case <-ticker.C:
				m.TouchMachineActivity(context.Background(), sess.MachineCode, 120*time.Second)
			}
		}
	}()

	errCh := make(chan error, 2)
	go func() {
		for {
			typ, data, rErr := clientConn.Read(relayCtx)
			if rErr != nil {
				errCh <- rErr
				return
			}
			if wErr := upConn.Write(relayCtx, typ, data); wErr != nil {
				errCh <- wErr
				return
			}
		}
	}()
	go func() {
		for {
			typ, data, rErr := upConn.Read(relayCtx)
			if rErr != nil {
				errCh <- rErr
				return
			}
			if wErr := clientConn.Write(relayCtx, typ, data); wErr != nil {
				errCh <- wErr
				return
			}
		}
	}()

	<-errCh
	cancel()
	_ = clientConn.Close(websocket.StatusNormalClosure, "")
	_ = upConn.Close(websocket.StatusNormalClosure, "")
}
