package hci

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"math/big"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
)

// EC2SignProfile 定义深信服 SCP EC2 AWS4-HMAC-SHA256 签名参数组合（兼容 6.3~6.11 官方文档 p.11/p.6 差异）。
type EC2SignProfile struct {
	Name               string
	Region             string
	Service            string
	SignedHeaders      string
	IncludeQueryString bool
	UseCookie          bool
}

type cachedSCPToken struct {
	TokenID      string
	ExpiresAt    time.Time
	LegacyCookie string
}

var (
	scpCacheMu     sync.RWMutex
	scpEC2Profiles = make(map[string]EC2SignProfile)
	scpTokens      = make(map[string]cachedSCPToken)
)

// ResetSangforSCPCaches 清空进程内 EC2 签名变体与 Token 缓存（供单元测试或凭据轮换使用）。
func ResetSangforSCPCaches() {
	scpCacheMu.Lock()
	defer scpCacheMu.Unlock()
	scpEC2Profiles = make(map[string]EC2SignProfile)
	scpTokens = make(map[string]cachedSCPToken)
}

// RSAPKCS1v15EncryptHex 使用标准 RFC 8017 PKCS#1 v1.5 将明文密码按 SCP 返回的十六进制模数加密为十六进制串。
func RSAPKCS1v15EncryptHex(plaintext, modulusHex string) (string, error) {
	clean := strings.Map(func(r rune) rune {
		if r == ' ' || r == '\t' || r == '\r' || r == '\n' {
			return -1
		}
		return r
	}, modulusHex)
	if clean == "" {
		return "", &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 返回的 RSA 公钥模数为空"}
	}
	n, ok := new(big.Int).SetString(clean, 16)
	if !ok || n.Sign() <= 0 {
		return "", &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 返回的 RSA 公钥模数非法"}
	}
	k := (n.BitLen() + 7) / 8
	msg := []byte(plaintext)
	if len(msg) > k-11 {
		return "", &ProviderError{Kind: ErrKindPermanent, Message: "密码长度超过 RSA 公钥最大加密限制"}
	}
	psLen := k - len(msg) - 3
	ps := make([]byte, 0, psLen)
	buf := make([]byte, psLen+16)
	for len(ps) < psLen {
		if _, err := rand.Read(buf); err != nil {
			return "", err
		}
		for _, b := range buf {
			if b != 0 {
				ps = append(ps, b)
				if len(ps) >= psLen {
					break
				}
			}
		}
	}
	em := make([]byte, 0, k)
	em = append(em, 0x00, 0x02)
	em = append(em, ps...)
	em = append(em, 0x00)
	em = append(em, msg...)

	m := new(big.Int).SetBytes(em)
	e := big.NewInt(0x10001)
	c := new(big.Int).Exp(m, e, n)
	out := c.Bytes()
	if len(out) < k {
		padded := make([]byte, k)
		copy(padded[k-len(out):], out)
		out = padded
	}
	return hex.EncodeToString(out), nil
}

func hmacSHA256(key []byte, msg string) []byte {
	mac := hmac.New(sha256.New, key)
	_, _ = mac.Write([]byte(msg))
	return mac.Sum(nil)
}

func awsPercentEncode(s string) string {
	var b strings.Builder
	for i := 0; i < len(s); i++ {
		c := s[i]
		if (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '_' || c == '.' || c == '~' {
			b.WriteByte(c)
		} else {
			b.WriteString(fmt.Sprintf("%%%02X", c))
		}
	}
	return b.String()
}

func canonicalQueryString(rawQuery string) string {
	if rawQuery == "" {
		return ""
	}
	vals, err := url.ParseQuery(rawQuery)
	if err != nil {
		return ""
	}
	type kv struct{ k, v string }
	pairs := make([]kv, 0)
	for k, list := range vals {
		ek := awsPercentEncode(k)
		for _, v := range list {
			pairs = append(pairs, kv{k: ek, v: awsPercentEncode(v)})
		}
	}
	sort.Slice(pairs, func(i, j int) bool {
		if pairs[i].k != pairs[j].k {
			return pairs[i].k < pairs[j].k
		}
		return pairs[i].v < pairs[j].v
	})
	parts := make([]string, len(pairs))
	for i, p := range pairs {
		parts[i] = p.k + "=" + p.v
	}
	return strings.Join(parts, "&")
}

// BuildEC2AuthHeaders 构造深信服 SCP EC2 AWS4-HMAC-SHA256 认证请求头（严禁将 host 纳入签名头）。
func BuildEC2AuthHeaders(method, rawURL string, body []byte, accessKey, secretKey string, profile EC2SignProfile, cookieValue string, nowUTC time.Time) map[string]string {
	if nowUTC.IsZero() {
		nowUTC = time.Now().UTC()
	}
	amzDate := nowUTC.UTC().Format("20060102T150405Z")
	dateStamp := nowUTC.UTC().Format("20060102")

	parsed, _ := url.Parse(rawURL)
	canonicalURI := "/"
	if parsed != nil && parsed.Path != "" {
		canonicalURI = parsed.Path
	}
	canonicalQS := ""
	if profile.IncludeQueryString && parsed != nil {
		canonicalQS = canonicalQueryString(parsed.RawQuery)
	}

	var payload []byte
	if strings.ToUpper(method) != http.MethodGet {
		payload = body
	}
	sum := sha256.Sum256(payload)
	hashedPayload := hex.EncodeToString(sum[:])

	out := map[string]string{"X-Amz-Date": amzDate}
	hdrMap := map[string]string{"x-amz-date": amzDate}

	if profile.UseCookie || strings.Contains(strings.ToLower(profile.SignedHeaders), "cookie") {
		ck := cookieValue
		if ck == "" {
			ck = "aCMPAuthToken=" + strings.ReplaceAll(uuid.NewString(), "-", "")
		}
		out["Cookie"] = ck
		hdrMap["cookie"] = ck
	}

	rawNames := strings.Split(profile.SignedHeaders, ";")
	sortedNames := make([]string, 0, len(rawNames))
	for _, h := range rawNames {
		if hn := strings.ToLower(strings.TrimSpace(h)); hn != "" {
			sortedNames = append(sortedNames, hn)
		}
	}
	sort.Strings(sortedNames)

	var canonHdrs strings.Builder
	for _, hn := range sortedNames {
		if v, ok := hdrMap[hn]; ok {
			canonHdrs.WriteString(hn)
			canonHdrs.WriteByte(':')
			canonHdrs.WriteString(v)
			canonHdrs.WriteByte('\n')
		}
	}

	canonReq := strings.Join([]string{
		strings.ToUpper(method),
		canonicalURI,
		canonicalQS,
		canonHdrs.String(),
		profile.SignedHeaders,
		hashedPayload,
	}, "\n")
	reqHash := sha256.Sum256([]byte(canonReq))

	credScope := fmt.Sprintf("%s/%s/%s/aws4_request", dateStamp, profile.Region, profile.Service)
	stringToSign := strings.Join([]string{
		"AWS4-HMAC-SHA256",
		amzDate,
		credScope,
		hex.EncodeToString(reqHash[:]),
	}, "\n")

	kDate := hmacSHA256([]byte("AWS4"+secretKey), dateStamp)
	kRegion := hmacSHA256(kDate, profile.Region)
	kService := hmacSHA256(kRegion, profile.Service)
	kSigning := hmacSHA256(kService, "aws4_request")
	signature := hex.EncodeToString(hmacSHA256(kSigning, stringToSign))

	out["Authorization"] = fmt.Sprintf(
		"AWS4-HMAC-SHA256 Credential=%s/%s, SignedHeaders=%s, Signature=%s",
		accessKey, credScope, profile.SignedHeaders, signature,
	)
	return out
}

// SangforSCPProvider 实现深信服 SCP 6.3~6.11 原生直连驱动。
type SangforSCPProvider struct {
	cfg                ClusterConfig
	baseURL            string
	authType           string
	accessKey          string
	secretKey          string
	ec2Region          string
	ec2Service         string
	explicitSignedHdrs string
	explicitIncludeQS  bool
	explicitUseCookie  bool
	groupID            string
	groupName          string
	includeChildGroups bool
	azID               string
	projectID          string
	client             *http.Client
}

func NewSangforSCPProvider(cfg ClusterConfig) (*SangforSCPProvider, error) {
	base := strings.TrimRight(strings.TrimSpace(cfg.Cluster.BaseURL), "/")
	if base == "" {
		return nil, &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 集群地址（base_url）不能为空"}
	}
	authType := strings.ToLower(strings.TrimSpace(cfg.Cluster.AuthType))
	if authType == "" {
		authType = "sangfor_ec2"
	}
	if authType != "sangfor_ec2" && authType != "sangfor_token" {
		return nil, &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 鉴权方式仅支持 sangfor_ec2 或 sangfor_token"}
	}
	opts := cfg.Cluster.ProviderOptions
	region := OptionString(opts, "region")
	if region == "" {
		region = "cn-south-1"
	}
	service := OptionString(opts, "service")
	if service == "" {
		service = "open-api"
	}
	timeout := time.Duration(cfg.Cluster.TimeoutSeconds) * time.Second
	if timeout <= 0 {
		timeout = 30 * time.Second
	}
	return &SangforSCPProvider{
		cfg:                cfg,
		baseURL:            base,
		authType:           authType,
		accessKey:          strings.TrimSpace(cfg.Cluster.AuthUsername),
		secretKey:          cfg.PlainAuthSecret,
		ec2Region:          region,
		ec2Service:         service,
		explicitSignedHdrs: OptionString(opts, "signed_headers"),
		explicitIncludeQS:  OptionBool(opts, "include_query_string", false),
		explicitUseCookie:  OptionBool(opts, "use_cookie", false),
		groupID:            OptionString(opts, "group_id"),
		groupName:          OptionString(opts, "group_name"),
		includeChildGroups: OptionBool(opts, "include_child_groups", true),
		azID:               OptionString(opts, "az_id"),
		projectID:          OptionString(opts, "project_id"),
		client:             BuildHTTPClient(cfg.Cluster.VerifySSL, timeout),
	}, nil
}

func (p *SangforSCPProvider) ec2CacheKey() string {
	return p.baseURL + "|" + p.accessKey + "|" + p.ec2Region + "|" + p.ec2Service
}

func (p *SangforSCPProvider) ec2Profiles() []EC2SignProfile {
	if p.explicitSignedHdrs != "" {
		return []EC2SignProfile{{
			Name:               "explicit",
			Region:             p.ec2Region,
			Service:            p.ec2Service,
			SignedHeaders:      p.explicitSignedHdrs,
			IncludeQueryString: p.explicitIncludeQS,
			UseCookie:          p.explicitUseCookie,
		}}
	}
	altSvc := p.ec2Service
	if altSvc == "open-api" {
		altSvc = "sdk-api"
	}
	candidates := []EC2SignProfile{
		{"p11_path_xamzdate_no_qs", p.ec2Region, p.ec2Service, "path;x-amz-date", false, false},
		{"xamzdate_only_no_qs", p.ec2Region, p.ec2Service, "x-amz-date", false, false},
		{"p6_cookie_xamzdate_no_qs", p.ec2Region, altSvc, "cookie;x-amz-date", false, true},
		{"p11_path_xamzdate_with_cookie", p.ec2Region, p.ec2Service, "path;x-amz-date", false, true},
		{"xamzdate_only_with_qs", p.ec2Region, p.ec2Service, "x-amz-date", true, false},
		{"p11_path_xamzdate_with_qs", p.ec2Region, p.ec2Service, "path;x-amz-date", true, false},
	}
	scpCacheMu.RLock()
	cached, ok := scpEC2Profiles[p.ec2CacheKey()]
	scpCacheMu.RUnlock()
	if !ok {
		return candidates
	}
	out := make([]EC2SignProfile, 0, len(candidates))
	out = append(out, cached)
	for _, c := range candidates {
		if c != cached {
			out = append(out, c)
		}
	}
	return out
}

func (p *SangforSCPProvider) buildURL(path string, params map[string]string) string {
	u := p.baseURL + "/" + strings.TrimLeft(path, "/")
	if len(params) == 0 {
		return u
	}
	q := url.Values{}
	for k, v := range params {
		if strings.TrimSpace(v) != "" {
			q.Set(k, v)
		}
	}
	if encoded := q.Encode(); encoded != "" {
		return u + "?" + encoded
	}
	return u
}

func (p *SangforSCPProvider) rawHTTP(ctx context.Context, method, fullURL string, headers map[string]string, body []byte) (int, []byte, error) {
	var r io.Reader
	if len(body) > 0 {
		r = bytes.NewReader(body)
	}
	req, err := http.NewRequestWithContext(ctx, method, fullURL, r)
	if err != nil {
		return 0, nil, &ProviderError{Kind: ErrKindPermanent, Message: "构造 SCP 请求失败", Err: err}
	}
	for k, v := range p.cfg.ExtraHeaders {
		if strings.TrimSpace(k) != "" {
			req.Header.Set(k, v)
		}
	}
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	resp, err := p.client.Do(req)
	if err != nil {
		return 0, nil, &ProviderError{Kind: ErrKindTransient, Message: fmt.Sprintf("连接深信服 SCP 失败 (%s): %v", method, err), Err: err}
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 16*1024*1024))
	return resp.StatusCode, raw, nil
}

func isSCPRetryableBusy(msg string) bool {
	low := strings.ToLower(msg)
	for _, kw := range []string{"busy", "locked", "task in progress", "正在执行", "繁忙", "操作冲突", "try again"} {
		if strings.Contains(low, kw) {
			return true
		}
	}
	return false
}

func isSCPNotFoundMsg(msg string) bool {
	low := strings.ToLower(msg)
	for _, kw := range []string{"not found", "does not exist", "不存在", "找不到"} {
		if strings.Contains(low, kw) {
			return true
		}
	}
	return false
}

func parseSCPResponse(status int, raw []byte) (any, error) {
	text := strings.TrimSpace(string(raw))
	if status == http.StatusUnauthorized || status == http.StatusForbidden {
		return nil, &ProviderError{Kind: ErrKindAuth, StatusCode: status, Message: fmt.Sprintf("深信服 SCP 鉴权失败 (HTTP %d): %s", status, truncateText(text, 260))}
	}
	if status == http.StatusNotFound {
		return nil, &ProviderError{Kind: ErrKindNotFound, StatusCode: status, Message: fmt.Sprintf("深信服 SCP 资源不存在 (HTTP 404): %s", truncateText(text, 260))}
	}
	if status == http.StatusRequestTimeout || status == http.StatusTooManyRequests || status >= 500 {
		return nil, &ProviderError{Kind: ErrKindTransient, StatusCode: status, Message: fmt.Sprintf("深信服 SCP 暂不可用或流控 (HTTP %d): %s", status, truncateText(text, 260))}
	}
	if status >= 400 {
		kind := ErrKindPermanent
		if status == http.StatusLocked || isSCPRetryableBusy(text) {
			kind = ErrKindTransient
		} else if isSCPNotFoundMsg(text) {
			kind = ErrKindNotFound
		}
		return nil, &ProviderError{Kind: kind, StatusCode: status, Message: fmt.Sprintf("深信服 SCP 拒绝请求 (HTTP %d): %s", status, truncateText(text, 260))}
	}
	if status == http.StatusNoContent || text == "" {
		return map[string]any{}, nil
	}
	var parsed any
	if err := json.Unmarshal(raw, &parsed); err != nil {
		return nil, &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 返回非 JSON 内容: " + truncateText(text, 200)}
	}
	return unwrapSCPEnvelope(parsed)
}

func unwrapSCPEnvelope(parsed any) (any, error) {
	m, ok := parsed.(map[string]any)
	if !ok {
		return parsed, nil
	}
	if ec, has := m["errcode"]; has {
		ecStr := strings.TrimSpace(fmt.Sprint(ec))
		if ec != nil && ecStr != "" && ecStr != "0" {
			msg := fmt.Sprint(m["message"])
			kind := ErrKindPermanent
			if isSCPRetryableBusy(msg) {
				kind = ErrKindTransient
			} else if isSCPNotFoundMsg(msg) {
				kind = ErrKindNotFound
			}
			return nil, &ProviderError{Kind: kind, Code: ecStr, Message: fmt.Sprintf("深信服 SCP 业务错误 (errcode=%s): %s", ecStr, msg)}
		}
		if data, ok := m["data"]; ok {
			return data, nil
		}
		return m, nil
	}
	if code, hasCode := m["code"]; hasCode {
		if data, hasData := m["data"]; hasData {
			codeStr := strings.TrimSpace(fmt.Sprint(code))
			if code != nil && codeStr != "0" && codeStr != "200" && codeStr != "" {
				msg := fmt.Sprint(m["message"])
				kind := ErrKindPermanent
				if isSCPRetryableBusy(msg) {
					kind = ErrKindTransient
				} else if isSCPNotFoundMsg(msg) {
					kind = ErrKindNotFound
				}
				return nil, &ProviderError{Kind: kind, Code: codeStr, Message: fmt.Sprintf("深信服 SCP 业务错误 (code=%s): %s", codeStr, msg)}
			}
			return data, nil
		}
	}
	return m, nil
}

func (p *SangforSCPProvider) acquireToken(ctx context.Context, forceRefresh bool) (cachedSCPToken, error) {
	key := p.baseURL + "|" + p.accessKey
	now := time.Now()
	if !forceRefresh {
		scpCacheMu.RLock()
		cached, ok := scpTokens[key]
		scpCacheMu.RUnlock()
		if ok && cached.ExpiresAt.After(now.Add(5*time.Minute)) {
			return cached, nil
		}
	}

	bootstrapCookie := "aCMPAuthToken=" + strings.ReplaceAll(uuid.NewString(), "-", "")
	type pkAttempt struct {
		path    string
		headers map[string]string
	}
	attempts := []pkAttempt{
		{"/janus/v2/public-key", map[string]string{"Accept": "application/json"}},
		{"/janus/public-key", map[string]string{"Accept": "application/json", "Cookie": bootstrapCookie}},
		{"/janus/v2/public-key", map[string]string{"Accept": "application/json", "Cookie": bootstrapCookie}},
		{"/janus/public-key", map[string]string{"Accept": "application/json"}},
	}

	var modulusHex, legacyCookie, lastErr string
	for _, att := range attempts {
		st, raw, err := p.rawHTTP(ctx, http.MethodGet, p.buildURL(att.path, nil), att.headers, nil)
		if err != nil {
			lastErr = err.Error()
			continue
		}
		if st >= 200 && st < 300 {
			data, pErr := parseSCPResponse(st, raw)
			if pErr != nil {
				lastErr = pErr.Error()
				continue
			}
			if dm, ok := data.(map[string]any); ok {
				if pk := strings.TrimSpace(fmt.Sprint(dm["public_key"])); pk != "" && pk != "<nil>" {
					modulusHex = pk
					if ck, has := att.headers["Cookie"]; has {
						legacyCookie = ck
					}
					break
				}
			}
		} else {
			lastErr = fmt.Sprintf("HTTP %d: %s", st, truncateText(string(raw), 160))
		}
	}
	if modulusHex == "" {
		return cachedSCPToken{}, &ProviderError{Kind: ErrKindAuth, StatusCode: 401, Message: "获取深信服 SCP RSA 公钥失败: " + lastErr}
	}

	encPwd, err := RSAPKCS1v15EncryptHex(p.secretKey, modulusHex)
	if err != nil {
		return cachedSCPToken{}, err
	}
	authBody, _ := json.Marshal(map[string]any{
		"auth": map[string]any{
			"passwordCredentials": map[string]any{
				"username": p.accessKey,
				"password": encPwd,
			},
		},
	})
	authHeaders := map[string]string{"Accept": "application/json", "Content-Type": "application/json"}
	st, raw, err := p.rawHTTP(ctx, http.MethodPost, p.buildURL("/janus/authenticate", nil), authHeaders, authBody)
	if err != nil {
		return cachedSCPToken{}, err
	}
	if st == 400 || st == 401 || st == 403 {
		ck := legacyCookie
		if ck == "" {
			ck = bootstrapCookie
		}
		authHeaders["Cookie"] = ck
		st, raw, err = p.rawHTTP(ctx, http.MethodPost, p.buildURL("/janus/authenticate", nil), authHeaders, authBody)
		if err != nil {
			return cachedSCPToken{}, err
		}
		if st >= 200 && st < 300 {
			legacyCookie = ck
		}
	} else {
		legacyCookie = ""
	}
	data, err := parseSCPResponse(st, raw)
	if err != nil {
		return cachedSCPToken{}, err
	}
	dm, _ := data.(map[string]any)
	access, _ := dm["access"].(map[string]any)
	if access == nil {
		access = dm
	}
	tokenObj, _ := access["token"].(map[string]any)
	tokenID := ""
	if tokenObj != nil {
		tokenID = strings.TrimSpace(fmt.Sprint(tokenObj["id"]))
	}
	if tokenID == "" || tokenID == "<nil>" {
		tokenID = strings.TrimSpace(fmt.Sprint(access["token_id"]))
	}
	if tokenID == "" || tokenID == "<nil>" {
		return cachedSCPToken{}, &ProviderError{Kind: ErrKindAuth, StatusCode: 401, Message: "深信服 SCP 认证响应未包含有效 Token"}
	}
	tok := cachedSCPToken{
		TokenID:      tokenID,
		ExpiresAt:    time.Now().Add(23 * time.Hour),
		LegacyCookie: legacyCookie,
	}
	scpCacheMu.Lock()
	scpTokens[key] = tok
	scpCacheMu.Unlock()
	return tok, nil
}

func (p *SangforSCPProvider) request(ctx context.Context, method, path string, params map[string]string, bodyObj any, requestID string) (any, error) {
	fullURL := p.buildURL(path, params)
	var bodyBytes []byte
	if bodyObj != nil {
		b, err := json.Marshal(bodyObj)
		if err != nil {
			return nil, err
		}
		bodyBytes = b
	}

	if p.authType == "sangfor_token" {
		tok, err := p.acquireToken(ctx, false)
		if err != nil {
			return nil, err
		}
		headers := map[string]string{
			"Accept":        "application/json",
			"Authorization": "Token " + tok.TokenID,
		}
		if tok.LegacyCookie != "" {
			headers["Cookie"] = tok.LegacyCookie
		}
		if bodyObj != nil {
			headers["Content-Type"] = "application/json"
		}
		if requestID != "" {
			headers["X-Client-Token"] = requestID
		}
		st, raw, err := p.rawHTTP(ctx, method, fullURL, headers, bodyBytes)
		if err != nil {
			return nil, err
		}
		if st == http.StatusUnauthorized {
			tok, err = p.acquireToken(ctx, true)
			if err != nil {
				return nil, err
			}
			headers["Authorization"] = "Token " + tok.TokenID
			st, raw, err = p.rawHTTP(ctx, method, fullURL, headers, bodyBytes)
			if err != nil {
				return nil, err
			}
		}
		return parseSCPResponse(st, raw)
	}

	// sangfor_ec2: 按候选签名变体顺序探测并缓存命中的变体
	var lastAuthErr error
	for _, prof := range p.ec2Profiles() {
		headers := map[string]string{"Accept": "application/json"}
		if bodyObj != nil {
			headers["Content-Type"] = "application/json"
		}
		if requestID != "" {
			headers["X-Client-Token"] = requestID
		}
		for k, v := range BuildEC2AuthHeaders(method, fullURL, bodyBytes, p.accessKey, p.secretKey, prof, "", time.Now().UTC()) {
			headers[k] = v
		}
		st, raw, err := p.rawHTTP(ctx, method, fullURL, headers, bodyBytes)
		if err != nil {
			return nil, err
		}
		if st == http.StatusUnauthorized || st == http.StatusForbidden {
			_, pErr := parseSCPResponse(st, raw)
			lastAuthErr = pErr
			continue
		}
		data, pErr := parseSCPResponse(st, raw)
		if pErr == nil {
			scpCacheMu.Lock()
			scpEC2Profiles[p.ec2CacheKey()] = prof
			scpCacheMu.Unlock()
		}
		return data, pErr
	}
	if lastAuthErr != nil {
		return nil, lastAuthErr
	}
	return nil, &ProviderError{Kind: ErrKindAuth, StatusCode: 401, Message: "深信服 SCP EC2 AK/SK 签名鉴权失败"}
}

func extractMapSlice(data any) []map[string]any {
	switch v := data.(type) {
	case []any:
		out := make([]map[string]any, 0, len(v))
		for _, item := range v {
			if m, ok := item.(map[string]any); ok {
				out = append(out, m)
			}
		}
		return out
	case map[string]any:
		for _, key := range []string{"data", "items", "servers", "hosts", "groups", "server_groups", "azs", "clusters", "quotas"} {
			if sub, ok := v[key]; ok {
				if list := extractMapSlice(sub); len(list) > 0 {
					return list
				}
			}
		}
	}
	return nil
}

func (p *SangforSCPProvider) fetchAllPages(ctx context.Context, path string, baseParams map[string]string) ([]map[string]any, error) {
	out := make([]map[string]any, 0)
	for page := 0; page < 50; page++ {
		params := make(map[string]string, len(baseParams)+2)
		for k, v := range baseParams {
			params[k] = v
		}
		params["page_num"] = strconv.Itoa(page)
		params["page_size"] = "100"
		data, err := p.request(ctx, http.MethodGet, path, params, nil, "")
		if err != nil {
			return nil, err
		}
		rows := extractMapSlice(data)
		out = append(out, rows...)
		total := 0
		if dm, ok := data.(map[string]any); ok {
			total = anyToInt(dm["total_size"])
			if total == 0 {
				total = anyToInt(dm["total"])
			}
		}
		if len(rows) < 100 || (total > 0 && len(out) >= total) {
			break
		}
	}
	return out, nil
}

func (p *SangforSCPProvider) Health(ctx context.Context) (ClusterHealth, error) {
	data, err := p.request(ctx, http.MethodGet, "/janus/20180725/system/version", nil, nil, "")
	if err != nil {
		return ClusterHealth{}, err
	}
	ver := ""
	if dm, ok := data.(map[string]any); ok {
		ver = firstNonEmpty(anyToString(dm["version"]), anyToString(dm["scp_version"]))
	}
	// 若配置了分组名称，提前校验分组存在（fail-closed）
	if p.groupID != "" || p.groupName != "" {
		if _, _, err := p.resolveGroupScope(ctx); err != nil {
			return ClusterHealth{}, err
		}
	}
	return ClusterHealth{
		Status:          "ok",
		ClusterName:     p.cfg.Cluster.Name,
		ProviderVersion: ver,
		Message:         "深信服 SCP 开放 API 连通正常",
	}, nil
}

func (p *SangforSCPProvider) ListGroups(ctx context.Context) ([]ServerGroup, error) {
	params := map[string]string{}
	if p.projectID != "" {
		params["project_id"] = p.projectID
	}
	rows, err := p.fetchAllPages(ctx, "/janus/20180725/server-groups", params)
	if err != nil {
		return nil, err
	}
	byID := make(map[string]ServerGroup, len(rows))
	out := make([]ServerGroup, 0, len(rows))
	for _, r := range rows {
		g := ServerGroup{
			ID:       firstNonEmpty(anyToString(r["id"]), anyToString(r["group_id"])),
			Name:     firstNonEmpty(anyToString(r["name"]), anyToString(r["group_name"])),
			ParentID: firstNonEmpty(anyToString(r["parent_id"]), anyToString(r["parent_group_id"])),
			AZID:     anyToString(r["az_id"]),
			VMCount:  anyToInt(r["server_count"]),
		}
		if g.ID != "" {
			byID[g.ID] = g
			out = append(out, g)
		}
	}
	for i := range out {
		parts := []string{out[i].Name}
		cur := out[i].ParentID
		for depth := 0; depth < 8 && cur != ""; depth++ {
			parent, ok := byID[cur]
			if !ok {
				break
			}
			parts = append([]string{parent.Name}, parts...)
			cur = parent.ParentID
		}
		out[i].Path = "/" + strings.Join(parts, "/")
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Path < out[j].Path })
	return out, nil
}

func (p *SangforSCPProvider) resolveGroupScope(ctx context.Context) (map[string]bool, string, error) {
	if p.groupID == "" && p.groupName == "" {
		return nil, p.azID, nil
	}
	groups, err := p.ListGroups(ctx)
	if err != nil {
		return nil, "", err
	}
	var root *ServerGroup
	for i := range groups {
		g := &groups[i]
		if p.groupID != "" && g.ID == p.groupID {
			root = g
			break
		}
		if p.groupName != "" && (strings.EqualFold(g.Name, p.groupName) || strings.EqualFold(g.Path, p.groupName)) {
			root = g
			break
		}
	}
	if root == nil {
		return nil, "", &ProviderError{
			Kind:    ErrKindPermanent,
			Message: fmt.Sprintf("未在深信服 SCP 中找到目标测试分组（group_id=%q, group_name=%q），为防止误触生产机已中止访问", p.groupID, p.groupName),
		}
	}
	allowed := map[string]bool{root.ID: true}
	if p.includeChildGroups {
		changed := true
		for changed {
			changed = false
			for _, g := range groups {
				if !allowed[g.ID] && allowed[g.ParentID] {
					allowed[g.ID] = true
					changed = true
				}
			}
		}
	}
	azID := p.azID
	if azID == "" {
		azID = root.AZID
	}
	return allowed, azID, nil
}

func (p *SangforSCPProvider) resolveAZID(ctx context.Context, hinted string) string {
	if hinted != "" {
		return hinted
	}
	if p.azID != "" {
		return p.azID
	}
	rows, err := p.fetchAllPages(ctx, "/janus/20180725/azs", map[string]string{"type": "hci"})
	if err == nil && len(rows) > 0 {
		return firstNonEmpty(anyToString(rows[0]["id"]), anyToString(rows[0]["az_id"]))
	}
	return ""
}

func (p *SangforSCPProvider) GetCapacity(ctx context.Context) (domain.HCICapacitySnapshot, error) {
	_, hintedAZ, _ := p.resolveGroupScope(ctx)
	azID := p.resolveAZID(ctx, hintedAZ)

	var totalVCPU, totalMemMB, maxHostVCPU, maxHostMemMB int
	var cpuUsage, memUsage *float64

	// 1. 采集宿主机物理上限与实时使用率
	hostParams := map[string]string{}
	if azID != "" {
		hostParams["az_id"] = azID
	}
	var hosts []map[string]any
	for _, ep := range []string{"/janus/20240725/hosts", "/janus/20190725/hosts", "/janus/20180725/hosts"} {
		if rows, err := p.fetchAllPages(ctx, ep, hostParams); err == nil && len(rows) > 0 {
			hosts = rows
			break
		}
	}
	var hostAllocMaxCPU, hostAllocMaxMem int
	var cpuSum, memSum float64
	var cpuN, memN int
	for _, h := range hosts {
		hCPU := firstPositive(anyToInt(h["cpu_cores"]), anyToInt(h["cores"]), anyToInt(h["cpu_total"]))
		hMem := anyToInt(h["memory_mb"])
		if hMem == 0 {
			if rawMem := anyToFloat(h["memory_total"]); rawMem > 0 {
				if rawMem < 4096 {
					hMem = int(rawMem * 1024)
				} else {
					hMem = int(rawMem)
				}
			}
		}
		if hCPU > maxHostVCPU {
			maxHostVCPU = hCPU
		}
		if hMem > maxHostMemMB {
			maxHostMemMB = hMem
		}
		hostAllocMaxCPU += firstPositive(anyToInt(h["cpu_allocation_max"]), anyToInt(h["vcpu_total"]), hCPU)
		hostAllocMaxMem += firstPositive(anyToInt(h["memory_allocation_max"]), hMem)
		if r := anyToFloat(h["cpu_usage_ratio"]); r > 0 {
			if r <= 1 {
				r *= 100
			}
			cpuSum += r
			cpuN++
		}
		if r := anyToFloat(h["memory_usage_ratio"]); r > 0 {
			if r <= 1 {
				r *= 100
			}
			memSum += r
			memN++
		}
	}
	if cpuN > 0 {
		v := math.Round(cpuSum/float64(cpuN)*10) / 10
		cpuUsage = &v
	}
	if memN > 0 {
		v := math.Round(memSum/float64(memN)*10) / 10
		memUsage = &v
	}

	// 2. 优先采用可用区 virtual_resources.limit 作为可分配总 vCPU 分母
	if azID != "" {
		for _, ep := range []string{"/janus/20200725/azs/" + url.PathEscape(azID), "/janus/20180725/azs/" + url.PathEscape(azID)} {
			if data, err := p.request(ctx, http.MethodGet, ep, nil, nil, ""); err == nil {
				if dm, ok := data.(map[string]any); ok {
					if vr, ok := dm["virtual_resources"].(map[string]any); ok {
						if pc, ok := vr["pool_cpu"].(map[string]any); ok {
							totalVCPU = firstPositive(anyToInt(pc["limit"]), anyToInt(pc["total"]), totalVCPU)
						}
						if pm, ok := vr["pool_memory"].(map[string]any); ok {
							totalMemMB = firstPositive(anyToInt(pm["limit"]), anyToInt(pm["total"]), totalMemMB)
						}
					}
				}
				if totalVCPU > 0 {
					break
				}
			}
		}
	}
	if totalVCPU == 0 {
		totalVCPU = hostAllocMaxCPU
	}
	if totalMemMB == 0 {
		totalMemMB = hostAllocMaxMem
	}

	// 3. 实盘汇总当前资源池所有处于开机态（power_state=on）的云主机核数，避免关机 VM 虚占配额
	runParams := map[string]string{"power_state": "on"}
	if azID != "" {
		runParams["az_id"] = azID
	}
	runningRows, err := p.listRawServers(ctx, runParams)
	if err != nil {
		// 退化为当前组内 VM 汇总
		if vms, vErr := p.ListVMs(ctx); vErr == nil {
			var allocCPU, allocMem, runCnt int
			for _, vm := range vms {
				if vm.PowerState == domain.HCIPowerRunning || vm.PowerState == domain.HCIPowerStarting {
					allocCPU += vm.VCPU
					allocMem += vm.MemoryMB
					runCnt++
				}
			}
			now := time.Now().UTC()
			return domain.HCICapacitySnapshot{
				TotalVCPU: totalVCPU, AllocatedVCPU: allocCPU, AvailableVCPU: maxInt(0, totalVCPU-allocCPU),
				TotalMemoryMB: totalMemMB, AllocatedMemoryMB: allocMem, AvailableMemoryMB: maxInt(0, totalMemMB-allocMem),
				CPUUsagePercent: cpuUsage, MemoryUsagePercent: memUsage, RunningVMCount: runCnt,
				MaxHostVCPU: maxHostVCPU, MaxHostMemoryMB: maxHostMemMB, SampledAt: &now,
			}, nil
		}
		return domain.HCICapacitySnapshot{}, err
	}

	var allocVCPU, allocMemMB, runningCount int
	for _, r := range runningRows {
		vm := parseSCPVM(r)
		if vm.PowerState == domain.HCIPowerRunning || vm.PowerState == domain.HCIPowerStarting {
			allocVCPU += vm.VCPU
			allocMemMB += vm.MemoryMB
			runningCount++
		}
	}
	now := time.Now().UTC()
	return domain.HCICapacitySnapshot{
		TotalVCPU:          totalVCPU,
		AllocatedVCPU:      allocVCPU,
		AvailableVCPU:      maxInt(0, totalVCPU-allocVCPU),
		TotalMemoryMB:      totalMemMB,
		AllocatedMemoryMB:  allocMemMB,
		AvailableMemoryMB:  maxInt(0, totalMemMB-allocMemMB),
		CPUUsagePercent:    cpuUsage,
		MemoryUsagePercent: memUsage,
		RunningVMCount:     runningCount,
		MaxHostVCPU:        maxHostVCPU,
		MaxHostMemoryMB:    maxHostMemMB,
		SampledAt:          &now,
	}, nil
}

func (p *SangforSCPProvider) listRawServers(ctx context.Context, params map[string]string) ([]map[string]any, error) {
	rows, err := p.fetchAllPages(ctx, "/janus/20240725/servers", params)
	if err == nil {
		return rows, nil
	}
	return p.fetchAllPages(ctx, "/janus/20180725/servers", params)
}

func (p *SangforSCPProvider) ListVMs(ctx context.Context) ([]VMInfo, error) {
	allowedGroups, _, err := p.resolveGroupScope(ctx)
	if err != nil {
		return nil, err
	}
	params := map[string]string{}
	if p.azID != "" {
		params["az_id"] = p.azID
	}
	if p.projectID != "" {
		params["project_id"] = p.projectID
	}
	rows, err := p.listRawServers(ctx, params)
	if err != nil {
		return nil, err
	}
	out := make([]VMInfo, 0, len(rows))
	for _, r := range rows {
		vm := parseSCPVM(r)
		if vm.VMID == "" {
			continue
		}
		if len(allowedGroups) > 0 && !allowedGroups[vm.GroupID] {
			continue
		}
		out = append(out, vm)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out, nil
}

func (p *SangforSCPProvider) GetVM(ctx context.Context, vmID string) (VMInfo, error) {
	encoded := url.PathEscape(strings.TrimSpace(vmID))
	data, err := p.request(ctx, http.MethodGet, "/janus/20180725/servers/"+encoded, nil, nil, "")
	if err != nil {
		return VMInfo{}, err
	}
	dm, ok := data.(map[string]any)
	if !ok {
		return VMInfo{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: "虚拟机不存在: " + vmID}
	}
	if srv, ok := dm["server"].(map[string]any); ok {
		dm = srv
	}
	vm := parseSCPVM(dm)
	if vm.VMID == "" {
		vm.VMID = vmID
	}
	return vm, nil
}

func (p *SangforSCPProvider) PowerOn(ctx context.Context, vmID, requestID string) (PowerActionResult, error) {
	encoded := url.PathEscape(strings.TrimSpace(vmID))
	data, err := p.request(ctx, http.MethodPost, "/janus/20180725/servers/"+encoded+"/start", nil, map[string]any{}, requestID)
	if err != nil {
		if strings.Contains(strings.ToLower(err.Error()), "already") || strings.Contains(err.Error(), "已开机") {
			return PowerActionResult{Accepted: true, AlreadyInState: true, PowerState: domain.HCIPowerRunning}, nil
		}
		return PowerActionResult{}, err
	}
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerStarting,
		ProviderTaskID: extractSCPTaskID(data),
	}, nil
}

func (p *SangforSCPProvider) stopVM(ctx context.Context, vmID string, force int, requestID string) (PowerActionResult, error) {
	encoded := url.PathEscape(strings.TrimSpace(vmID))
	data, err := p.request(ctx, http.MethodPost, "/janus/20180725/servers/"+encoded+"/stop", nil, map[string]any{"force": force}, requestID)
	if err != nil {
		if strings.Contains(strings.ToLower(err.Error()), "already") || strings.Contains(err.Error(), "已关机") {
			return PowerActionResult{Accepted: true, AlreadyInState: true, PowerState: domain.HCIPowerStopped}, nil
		}
		return PowerActionResult{}, err
	}
	state := domain.HCIPowerStopping
	if force != 0 {
		state = domain.HCIPowerStopped
	}
	return PowerActionResult{
		Accepted:       true,
		PowerState:     state,
		ProviderTaskID: extractSCPTaskID(data),
	}, nil
}

func (p *SangforSCPProvider) Shutdown(ctx context.Context, vmID, requestID, _ string) (PowerActionResult, error) {
	return p.stopVM(ctx, vmID, 0, requestID)
}

func (p *SangforSCPProvider) PowerOff(ctx context.Context, vmID, requestID, _ string) (PowerActionResult, error) {
	return p.stopVM(ctx, vmID, 1, requestID)
}

func (p *SangforSCPProvider) Reboot(ctx context.Context, vmID, requestID string, force bool) (PowerActionResult, error) {
	encoded := url.PathEscape(strings.TrimSpace(vmID))
	forceFlag := 0
	if force {
		forceFlag = 1
	}
	data, err := p.request(ctx, http.MethodPost, "/janus/20180725/servers/"+encoded+"/reboot", nil, map[string]any{"force": forceFlag}, requestID)
	if err != nil {
		return PowerActionResult{}, err
	}
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerStarting,
		ProviderTaskID: extractSCPTaskID(data),
	}, nil
}

func (p *SangforSCPProvider) GetTask(ctx context.Context, providerTaskID string) (*ProviderTaskStatus, error) {
	encoded := url.PathEscape(strings.TrimSpace(providerTaskID))
	data, err := p.request(ctx, http.MethodGet, "/janus/20180725/tasks/"+encoded, nil, nil, "")
	if err != nil {
		if IsNotFound(err) {
			return nil, nil
		}
		return nil, err
	}
	dm, ok := data.(map[string]any)
	if !ok {
		return nil, nil
	}
	rawStatus := strings.ToLower(firstNonEmpty(anyToString(dm["status"]), anyToString(dm["task_status"])))
	norm := "running"
	switch rawStatus {
	case "finish", "finished", "success", "succeeded", "done", "ok":
		norm = "succeeded"
	case "fail", "failed", "error", "timeout":
		norm = "failed"
	case "pending", "waiting", "queued":
		norm = "pending"
	}
	return &ProviderTaskStatus{
		TaskID:  providerTaskID,
		Status:  norm,
		Message: firstNonEmpty(anyToString(dm["description"]), anyToString(dm["message"])),
	}, nil
}

func (p *SangforSCPProvider) GetConsole(ctx context.Context, vmID string) (ConsoleSession, error) {
	encoded := url.PathEscape(strings.TrimSpace(vmID))
	var lastErr error
	data, err := p.request(ctx, http.MethodPost, "/janus/20180725/servers/"+encoded+"/remote-consoles", nil, map[string]any{
		"remote_console": map[string]any{"protocol": "vnc", "type": "novnc"},
	}, "")
	if err == nil {
		if dm, ok := data.(map[string]any); ok {
			rc, _ := dm["remote_console"].(map[string]any)
			if rc == nil {
				rc = dm
			}
			if u := strings.TrimSpace(anyToString(rc["url"])); u != "" {
				return ConsoleSession{
					URL:         u,
					Protocol:    firstNonEmpty(anyToString(rc["protocol"]), "vnc"),
					ConsoleType: firstNonEmpty(anyToString(rc["type"]), "novnc"),
					ExpiresIn:   3600,
				}, nil
			}
		}
	} else {
		lastErr = err
	}

	if p.authType == "sangfor_token" {
		if tok, tErr := p.acquireToken(ctx, false); tErr == nil {
			osBody, _ := json.Marshal(map[string]any{"os-getVNCConsole": map[string]any{"type": "novnc"}})
			headers := map[string]string{
				"Accept":        "application/json",
				"Content-Type":  "application/json",
				"X-Auth-Token":  tok.TokenID,
			}
			st, raw, rErr := p.rawHTTP(ctx, http.MethodPost, p.buildURL("/openstack/compute/v2/servers/"+encoded+"/action", nil), headers, osBody)
			if rErr == nil {
				if osData, pErr := parseSCPResponse(st, raw); pErr == nil {
					if dm, ok := osData.(map[string]any); ok {
						co, _ := dm["console"].(map[string]any)
						if co == nil {
							co = dm
						}
						if u := strings.TrimSpace(anyToString(co["url"])); u != "" {
							return ConsoleSession{
								URL:         u,
								Protocol:    "vnc",
								ConsoleType: firstNonEmpty(anyToString(co["type"]), "novnc"),
								ExpiresIn:   3600,
							}, nil
						}
					}
				} else {
					lastErr = pErr
				}
			}
		}
	}
	if lastErr != nil {
		return ConsoleSession{}, &ProviderError{
			Kind:    ErrKindPermanent,
			Message: fmt.Sprintf("获取深信服 SCP 远程控制台失败（请确认虚拟机处于开机状态且角色已开放控制台权限）: %v", lastErr),
			Err:     lastErr,
		}
	}
	return ConsoleSession{}, &ProviderError{Kind: ErrKindPermanent, Message: "深信服 SCP 控制台接口未返回有效 URL"}
}

func parseSCPVM(raw map[string]any) VMInfo {
	ips, macs := extractSCPIPsAndMACs(raw)
	vm := VMInfo{
		VMID:         firstNonEmpty(anyToString(raw["id"]), anyToString(raw["vm_id"]), anyToString(raw["server_id"])),
		Name:         firstNonEmpty(anyToString(raw["name"]), anyToString(raw["vm_name"])),
		PowerState:   NormalizePowerState(firstNonEmpty(anyToString(raw["power_state"]), anyToString(raw["status"]))),
		VCPU:         firstPositive(anyToInt(raw["cores"]), anyToInt(raw["vcpu"]), anyToInt(raw["cpu"])),
		MemoryMB:     firstPositive(anyToInt(raw["memory_mb"]), anyToInt(raw["mem_mb"])),
		IPAddresses:  ips,
		MACAddresses: macs,
		Hostname:     firstNonEmpty(anyToString(raw["hostname"]), anyToString(raw["host_name"]), anyToString(raw["name"])),
		OSFamily:     firstNonEmpty(anyToString(raw["os_name"]), anyToString(raw["os_type"]), anyToString(raw["os_family"])),
		HostName:     firstNonEmpty(anyToString(raw["host_name"]), anyToString(raw["phy_host_name"])),
		GroupID:      firstNonEmpty(anyToString(raw["group_id"]), anyToString(raw["server_group_id"])),
		GroupName:    firstNonEmpty(anyToString(raw["group_name"]), anyToString(raw["server_group_name"])),
	}
	if vm.MemoryMB == 0 {
		if m := anyToFloat(raw["memory"]); m > 0 {
			if m < 512 {
				vm.MemoryMB = int(m * 1024)
			} else {
				vm.MemoryMB = int(m)
			}
		}
	}
	if grp, ok := raw["group"].(map[string]any); ok {
		vm.GroupID = firstNonEmpty(vm.GroupID, anyToString(grp["id"]))
		vm.GroupName = firstNonEmpty(vm.GroupName, anyToString(grp["name"]))
	}
	return vm
}

func extractSCPIPsAndMACs(raw map[string]any) ([]string, []string) {
	ipSeen := map[string]struct{}{}
	macSeen := map[string]struct{}{}
	var ips, macs []string
	addIP := func(s string) {
		s = strings.TrimSpace(s)
		if s == "" || s == "<nil>" {
			return
		}
		if _, ok := ipSeen[s]; !ok {
			ipSeen[s] = struct{}{}
			ips = append(ips, s)
		}
	}
	addMAC := func(s string) {
		norm := domain.NormalizeMACAddress(s)
		if norm == "" {
			return
		}
		if _, ok := macSeen[norm]; !ok {
			macSeen[norm] = struct{}{}
			macs = append(macs, norm)
		}
	}

	var walkNet func(v any)
	walkNet = func(v any) {
		switch x := v.(type) {
		case string:
			if domain.NormalizeMACAddress(x) != "" {
				addMAC(x)
			} else if strings.Contains(x, ".") {
				addIP(x)
			}
		case []any:
			for _, item := range x {
				walkNet(item)
			}
		case map[string]any:
			for _, k := range []string{"ip_address", "real_ip", "ip", "address", "ipv4"} {
				if val, ok := x[k].(string); ok {
					addIP(val)
				}
			}
			for _, k := range []string{"mac_address", "mac", "mac_addr", "hwaddr"} {
				if val, ok := x[k].(string); ok {
					addMAC(val)
				}
			}
			for _, k := range []string{"ips", "real_ips", "networks", "nics", "vif", "interfaces"} {
				if sub, ok := x[k]; ok {
					walkNet(sub)
				}
			}
		}
	}

	for _, k := range []string{"ips", "real_ips", "networks", "nics", "interfaces", "mac_address", "mac_addresses", "mac"} {
		if sub, ok := raw[k]; ok {
			walkNet(sub)
		}
	}
	return ips, macs
}

func extractSCPTaskID(data any) string {
	if dm, ok := data.(map[string]any); ok {
		return firstNonEmpty(anyToString(dm["task_id"]), anyToString(dm["provider_task_id"]), anyToString(dm["id"]))
	}
	return ""
}

func anyToString(v any) string {
	if v == nil {
		return ""
	}
	s := strings.TrimSpace(fmt.Sprint(v))
	if s == "<nil>" {
		return ""
	}
	return s
}

func anyToFloat(v any) float64 {
	switch x := v.(type) {
	case float64:
		return x
	case int:
		return float64(x)
	case int64:
		return float64(x)
	case json.Number:
		f, _ := x.Float64()
		return f
	case string:
		f, _ := strconv.ParseFloat(strings.TrimSpace(x), 64)
		return f
	default:
		return 0
	}
}

func anyToInt(v any) int {
	return int(math.Round(anyToFloat(v)))
}

func firstNonEmpty(vals ...string) string {
	for _, v := range vals {
		if s := strings.TrimSpace(v); s != "" {
			return s
		}
	}
	return ""
}

func firstPositive(vals ...int) int {
	for _, v := range vals {
		if v > 0 {
			return v
		}
	}
	return 0
}

func maxInt(a, b int) int {
	if a > b {
		return a
	}
	return b
}
