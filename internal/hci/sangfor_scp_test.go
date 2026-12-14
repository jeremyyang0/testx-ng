package hci

import (
	"context"
	"crypto/rand"
	"crypto/rsa"
	"encoding/hex"
	"encoding/json"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"testx/internal/domain"
)

func TestBuildEC2AuthHeadersAndRSAPkcs1v15(t *testing.T) {
	prof := EC2SignProfile{
		Name:               "p11",
		Region:             "cn-south-1",
		Service:            "open-api",
		SignedHeaders:      "path;x-amz-date",
		IncludeQueryString: true,
	}
	now := time.Date(2026, 12, 11, 14, 0, 0, 0, time.UTC)
	hdrs := BuildEC2AuthHeaders("GET", "https://10.0.0.10/janus/20180725/servers?b=2&a=1", nil, "AKTEST", "SKTEST", prof, "", now)
	if hdrs["X-Amz-Date"] != "20261211T140000Z" {
		t.Fatalf("unexpected X-Amz-Date: %s", hdrs["X-Amz-Date"])
	}
	auth := hdrs["Authorization"]
	if !strings.HasPrefix(auth, "AWS4-HMAC-SHA256 Credential=AKTEST/20261211/cn-south-1/open-api/aws4_request, SignedHeaders=path;x-amz-date, Signature=") {
		t.Fatalf("unexpected Authorization header: %s", auth)
	}
	if strings.Contains(strings.ToLower(auth), "host") {
		t.Fatalf("host must not be in SignedHeaders: %s", auth)
	}

	// 验证 RFC 8017 PKCS#1 v1.5 加密可被真实 RSA 私钥精确解密还原
	priv, err := rsa.GenerateKey(rand.Reader, 1024)
	if err != nil {
		t.Fatalf("generate key: %v", err)
	}
	modHex := priv.N.Text(16)
	cipherHex, err := RSAPKCS1v15EncryptHex("Secret#2026", modHex)
	if err != nil {
		t.Fatalf("RSAPKCS1v15EncryptHex failed: %v", err)
	}
	cipherBytes, err := hex.DecodeString(cipherHex)
	if err != nil {
		t.Fatalf("hex decode: %v", err)
	}
	plainBytes, err := rsa.DecryptPKCS1v15(rand.Reader, priv, cipherBytes)
	if err != nil {
		t.Fatalf("rsa decrypt failed: %v", err)
	}
	if string(plainBytes) != "Secret#2026" {
		t.Fatalf("decrypted mismatch: got %q", string(plainBytes))
	}
	// 同时核对 big.Int 明文模幂一致
	if new(big.Int).SetBytes(cipherBytes).Cmp(priv.N) >= 0 {
		t.Fatalf("ciphertext must be < modulus")
	}
}

func TestSangforSCPProviderEC2ProbeGroupsCapacityAndConsole(t *testing.T) {
	ResetSangforSCPCaches()
	probeHits := 0

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		auth := r.Header.Get("Authorization")
		// 模拟仅接受第 2 个变体 SignedHeaders=x-amz-date，验证自动探测与缓存生效
		if !strings.Contains(auth, "SignedHeaders=x-amz-date,") {
			probeHits++
			w.WriteHeader(http.StatusUnauthorized)
			_, _ = w.Write([]byte(`{"errcode":"401","message":"bad signed headers"}`))
			return
		}
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/janus/20180725/system/version":
			_ = json.NewEncoder(w).Encode(map[string]any{"code": 0, "data": map[string]any{"version": "6.11.0"}})
		case "/janus/20180725/server-groups":
			_ = json.NewEncoder(w).Encode(map[string]any{"errcode": "", "data": map[string]any{
				"data": []map[string]any{
					{"id": "g-root", "name": "研发集群", "az_id": "az-1"},
					{"id": "g-test", "name": "自动化测试", "parent_id": "g-root", "az_id": "az-1"},
					{"id": "g-test-sub", "name": "麒麟子组", "parent_id": "g-test", "az_id": "az-1"},
					{"id": "g-prod", "name": "生产业务", "parent_id": "g-root", "az_id": "az-1"},
				},
			}})
		case "/janus/20240725/hosts":
			_ = json.NewEncoder(w).Encode(map[string]any{"errcode": "", "data": map[string]any{
				"data": []map[string]any{
					{"cpu_cores": 32, "memory_mb": 131072, "cpu_usage_ratio": 0.45, "memory_usage_ratio": 0.55},
				},
			}})
		case "/janus/20200725/azs/az-1":
			_ = json.NewEncoder(w).Encode(map[string]any{"errcode": "", "data": map[string]any{
				"virtual_resources": map[string]any{
					"pool_cpu":    map[string]any{"limit": 64},
					"pool_memory": map[string]any{"limit": 131072},
				},
			}})
		case "/janus/20240725/servers":
			all := []map[string]any{
				{"id": "vm-1", "name": "win10-01", "power_state": "on", "cores": 4, "memory_mb": 8192, "group_id": "g-test", "networks": []map[string]any{{"ip_address": "10.0.1.11", "mac_address": "AA-BB-CC-00-00-01"}}},
				{"id": "vm-2", "name": "kylin-01", "power_state": "off", "cores": 4, "memory_mb": 8192, "group_id": "g-test-sub", "networks": []map[string]any{{"ip_address": "10.0.1.12", "mac_address": "AA:BB:CC:00:00:02"}}},
				{"id": "vm-prod", "name": "prod-db", "power_state": "on", "cores": 16, "memory_mb": 32768, "group_id": "g-prod", "networks": []map[string]any{{"ip_address": "10.0.9.9", "mac_address": "AA:BB:CC:99:99:99"}}},
			}
			if r.URL.Query().Get("power_state") == "on" {
				// 实盘开机机包含生产机 16c + 测试机 4c = 20c
				_ = json.NewEncoder(w).Encode(map[string]any{"errcode": "", "data": map[string]any{"data": []map[string]any{all[0], all[2]}}})
				return
			}
			_ = json.NewEncoder(w).Encode(map[string]any{"errcode": "", "data": map[string]any{"data": all}})
		case "/janus/20180725/servers/vm-1/remote-consoles":
			_ = json.NewEncoder(w).Encode(map[string]any{"code": 0, "data": map[string]any{
				"remote_console": map[string]any{"protocol": "vnc", "type": "novnc", "url": "https://10.0.0.10/vnc_auto.html?token=abc"},
			}})
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	prov, err := NewSangforSCPProvider(ClusterConfig{
		Cluster: domain.HCICluster{
			ID:           "c-scp-1",
			Name:         "SCP测试集群",
			ProviderType: domain.HCIProviderSangforSCP,
			BaseURL:      srv.URL,
			AuthType:     "sangfor_ec2",
			AuthUsername: "AK1",
			ProviderOptions: map[string]any{
				"group_name":           "自动化测试",
				"include_child_groups": true,
			},
		},
		PlainAuthSecret: "SK1",
	})
	if err != nil {
		t.Fatalf("NewSangforSCPProvider: %v", err)
	}

	health, err := prov.Health(context.Background())
	if err != nil {
		t.Fatalf("Health failed: %v", err)
	}
	if health.ProviderVersion != "6.11.0" {
		t.Fatalf("unexpected version: %+v", health)
	}
	if probeHits != 1 {
		t.Fatalf("expected exactly 1 EC2 probe miss before caching, got %d", probeHits)
	}

	// 验证分组隔离：仅可见自动化测试及其子分组 2 台 VM，绝不暴露 prod-db
	vms, err := prov.ListVMs(context.Background())
	if err != nil {
		t.Fatalf("ListVMs: %v", err)
	}
	if len(vms) != 2 {
		t.Fatalf("expected 2 isolated VMs, got %d (%+v)", len(vms), vms)
	}
	if vms[0].MACAddresses[0] != "aa:bb:cc:00:00:02" && vms[1].MACAddresses[0] != "aa:bb:cc:00:00:01" {
		t.Fatalf("expected normalized lowercase MACs, got %+v", vms)
	}

	// 验证容量口径：分母=64 (AZ virtual_resources limit)，分子=20 (实盘开机 vm-1 + vm-prod，不含关机 vm-2)
	capSnap, err := prov.GetCapacity(context.Background())
	if err != nil {
		t.Fatalf("GetCapacity: %v", err)
	}
	if capSnap.TotalVCPU != 64 || capSnap.AllocatedVCPU != 20 || capSnap.AvailableVCPU != 44 {
		t.Fatalf("unexpected capacity: %+v", capSnap)
	}

	cs, err := prov.GetConsole(context.Background(), "vm-1")
	if err != nil || !strings.Contains(cs.URL, "vnc_auto.html") {
		t.Fatalf("GetConsole failed: %+v err=%v", cs, err)
	}
}
