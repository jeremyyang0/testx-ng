package hci_test

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/hci"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func TestHCIAutoBindMACGuardExternalDeleteAndElasticOrchestration(t *testing.T) {
	hci.ResetMockClusters()
	ctx := context.Background()
	repo := memory.New()
	alerts := service.NewAlertService(repo)
	hciSvc := service.NewHCIService(repo, "test-secret", alerts, 10*time.Second, nil)

	// 创建 Mock 集群：总核数 12，预留 0，恰好只够同时跑 3 台 4c VM（验证紧张时安全置换）
	minReserve := 0
	idleMin := 5
	holdMin := 1
	cluster, err := hciSvc.CreateCluster(ctx, service.HCIClusterUpsertInput{
		Name:                           "mock-elastic",
		ProviderType:                   domain.HCIProviderMock,
		BaseURL:                        "mock://elastic-test",
		ProviderOptions:                map[string]any{"mock_total_vcpu": 12, "mock_total_memory_mb": 32768},
		MinFreeVCPUReserve:             &minReserve,
		MinFreeMemoryMBReserve:         &minReserve,
		IdleShutdownMinutes:            &idleMin,
		MinBootHoldMinutes:             &holdMin,
		GracefulShutdownTimeoutSeconds: ptrInt(15),
	})
	if err != nil {
		t.Fatalf("CreateCluster: %v", err)
	}

	// 只保留 3 台测试机对应 Mock VM：win10-01(空闲很久)、win10-02(处于维护模式保护锁)、kylin-01(已关机)
	for _, id := range []string{"vm-win10-03", "vm-win10-04", "vm-kylin-02", "vm-kylin-03", "vm-kylin-04"} {
		hci.DeleteMockVM("mock://elastic-test", id)
	}
	// 设置 mock 总核数仅 8c（只够跑 2 台 4c VM：win10-01 + win10-02）
	cluster.ProviderOptions["mock_total_vcpu"] = 8
	cluster, _ = repo.UpdateHCICluster(ctx, cluster)

	oldIdle := time.Now().UTC().Add(-20 * time.Minute)
	_, _ = repo.UpsertMachine(ctx, domain.Machine{
		MachineCode: "m-win-idle", Hostname: "win10-pool-01", OSType: "Win10", AdvertiseHost: "10.10.1.11", APIPort: 19700,
		MACAddress: "52:54:00:10:01:01", MACAddresses: []string{"52:54:00:10:01:01"},
		AgentStatus: "online", ExecutionStatus: "idle", LastHeartbeatAt: time.Now().UTC(), HCIIdleSince: &oldIdle,
	})
	_, _ = repo.UpsertMachine(ctx, domain.Machine{
		MachineCode: "m-win-maint", Hostname: "win10-pool-02", OSType: "Win10", AdvertiseHost: "10.10.1.12", APIPort: 19700,
		MACAddress: "52:54:00:10:01:02", MACAddresses: []string{"52:54:00:10:01:02"},
		AgentStatus: "online", ExecutionStatus: "maintenance", LastHeartbeatAt: time.Now().UTC(), HCIIdleSince: &oldIdle,
	})
	_, _ = repo.UpsertMachine(ctx, domain.Machine{
		MachineCode: "m-kylin-off", Hostname: "kylin-x86-pool-01", OSType: "麒麟(x86)", AdvertiseHost: "10.10.2.11", APIPort: 19700,
		MACAddress: "52:54:00:20:02:01", MACAddresses: []string{"52:54:00:20:02:01"},
		AgentStatus: "offline", ExecutionStatus: "unknown", LastHeartbeatAt: oldIdle,
	})
	// 故意放一台 IP 相同但 MAC 不同的机器：因为集群提供 MAC，绝不能误按 IP 自动绑定
	_, _ = repo.UpsertMachine(ctx, domain.Machine{
		MachineCode: "m-no-mac-match", Hostname: "kylin-x86-pool-01", OSType: "麒麟(x86)", AdvertiseHost: "10.10.2.11", APIPort: 19700,
		MACAddress: "52:54:00:99:99:99", MACAddresses: []string{"52:54:00:99:99:99"},
		AgentStatus: "offline", ExecutionStatus: "unknown", LastHeartbeatAt: oldIdle,
	})

	// 1. 同步并自动绑定
	syncRes, err := hciSvc.SyncCluster(ctx, cluster.ID, true)
	if err != nil {
		t.Fatalf("SyncCluster: %v", err)
	}
	if len(syncRes.AutoBound) != 3 {
		t.Fatalf("expected 3 MAC-bound machines, got %d (%+v)", len(syncRes.AutoBound), syncRes.AutoBound)
	}
	unbound, _ := repo.GetMachine(ctx, "m-no-mac-match")
	if unbound.IsHCIManaged() {
		t.Fatalf("machine with non-matching MAC must never be bound by IP/hostname")
	}

	// 2. 创建一条 麒麟(x86) 任务：总核数 8c 已被两台 Win10 占满；
	// 演练预览应计划驱逐空闲的 m-win-idle，绝对不会触碰处于维护模式的 m-win-maint！
	_, _ = repo.CreateFramework(ctx, domain.Framework{Name: "pytest", DisplayName: "Pytest", IsActive: true})
	proj, _ := repo.CreateProject(ctx, domain.Project{ID: "p-1", Name: "KylinProj", FrameworkName: "pytest"})
	_, _ = repo.CreateTask(ctx, domain.Task{
		ID: "t-kylin-1", Name: "麒麟回归", ProjectID: proj.ID, FrameworkName: "pytest",
		Status: "queued", Parallelism: 1, TargetOSTypes: []string{"麒麟(x86)"}, Priority: 5,
	})

	// 保持 m-win-idle 拥有 20 分钟空闲时间
	mIdle, _ := repo.GetMachine(ctx, "m-win-idle")
	mIdle.HCIIdleSince = &oldIdle
	_, _ = repo.UpsertMachine(ctx, mIdle)

	preview, err := hciSvc.PreviewReconcile(ctx, cluster.ID)
	if err != nil {
		t.Fatalf("PreviewReconcile: %v", err)
	}
	if len(preview.PlannedEvictions) != 1 || preview.PlannedEvictions[0].MachineCode != "m-win-idle" {
		t.Fatalf("expected evicting m-win-idle only, got %+v", preview.PlannedEvictions)
	}
	for _, off := range append(preview.PlannedEvictions, preview.PlannedIdleOff...) {
		if off.MachineCode == "m-win-maint" {
			t.Fatalf("maintenance machine must NEVER be auto-evicted or idle-shutdown!")
		}
	}

	// 3. 真正执行第一轮编排 -> 关掉 m-win-idle；第二轮编排 -> 拉起 m-kylin-off！
	if _, err := hciSvc.ReconcileCluster(ctx, cluster.ID); err != nil {
		t.Fatalf("ReconcileCluster round 1: %v", err)
	}
	mIdleAfter, _ := repo.GetMachine(ctx, "m-win-idle")
	if mIdleAfter.HCIPowerState != domain.HCIPowerStopped {
		t.Fatalf("expected m-win-idle stopped after eviction, got %s", mIdleAfter.HCIPowerState)
	}
	if _, err := hciSvc.ReconcileCluster(ctx, cluster.ID); err != nil {
		t.Fatalf("ReconcileCluster round 2: %v", err)
	}
	mKylinAfter, _ := repo.GetMachine(ctx, "m-kylin-off")
	if mKylinAfter.HCIPowerState != domain.HCIPowerRunning {
		t.Fatalf("expected m-kylin-off booted after eviction freed capacity, got %s", mKylinAfter.HCIPowerState)
	}

	// 4. 测试 MAC 冲突告警 + 外部删机告警
	mMaint, _ := repo.GetMachine(ctx, "m-win-maint")
	mMaint.MACAddresses = []string{"52:54:00:ff:ff:ff"}
	_, _ = repo.UpsertMachine(ctx, mMaint)
	hci.DeleteMockVM("mock://elastic-test", "vm-win10-01")

	syncRes2, err := hciSvc.SyncCluster(ctx, cluster.ID, false)
	if err != nil {
		t.Fatalf("SyncCluster 2: %v", err)
	}
	if len(syncRes2.MACMismatches) != 1 || syncRes2.MACMismatches[0] != "m-win-maint" {
		t.Fatalf("expected MAC mismatch alert for m-win-maint, got %+v", syncRes2.MACMismatches)
	}
	if len(syncRes2.UnboundDeleted) != 1 || syncRes2.UnboundDeleted[0] != "m-win-idle" {
		t.Fatalf("expected external delete unbind for m-win-idle, got %+v", syncRes2.UnboundDeleted)
	}
	openCount, _ := alerts.CountOpen(ctx)
	if openCount != 2 {
		t.Fatalf("expected 2 open system alerts (mac_mismatch + vm_deleted), got %d", openCount)
	}
}

func TestConsoleProxyHTMLRewriteAndReadOnlyGuard(t *testing.T) {
	hci.ResetMockClusters()
	ctx := context.Background()
	repo := memory.New()
	alerts := service.NewAlertService(repo)
	hciSvc := service.NewHCIService(repo, "test-secret", alerts, 10*time.Second, nil)

	cluster, _ := hciSvc.CreateCluster(ctx, service.HCIClusterUpsertInput{
		Name: "mock-console", ProviderType: domain.HCIProviderMock, BaseURL: "mock://console-test",
	})
	_, _ = repo.UpsertMachine(ctx, domain.Machine{
		MachineCode: "m-run", Hostname: "win10-pool-01", OSType: "Win10",
		AgentStatus: "online", ExecutionStatus: "running", CurrentTaskID: "task-1",
		HCIClusterID: cluster.ID, HCIVMID: "vm-win10-01", HCIPowerPolicy: domain.HCIPolicyElastic, HCIPowerState: domain.HCIPowerRunning,
	})

	// 任务运行中打开控制台 -> 默认自动进入观摩只读模式，并写入 120s 活跃保护锁
	res, err := hciSvc.OpenMachineConsole(ctx, "m-run", "user-1", true, nil)
	if err != nil {
		t.Fatalf("OpenMachineConsole: %v", err)
	}
	if res.Status != "ready" || !res.ReadOnly || !res.AutoReadOnly || !res.IsMock {
		t.Fatalf("unexpected console result: %+v", res)
	}
	m, _ := repo.GetMachine(ctx, "m-run")
	if m.HCIConsoleActiveUntil == nil || !m.HCIConsoleActiveUntil.After(time.Now().UTC()) {
		t.Fatalf("expected console active protection lease to be set")
	}

	// 请求同源代理页面，确认注入了观摩只读拦截脚本
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, res.ProxyURL, nil)
	hciSvc.ConsoleProxy().ServeProxy(rec, req, res.SessionID, "entry")
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "testx_console_read_only") {
		t.Fatalf("unexpected mock console response: code=%d body=%s", rec.Code, rec.Body.String())
	}

	// 验证真实 HTML 重写与 <base>/WS 垫片注入
	rewritten := hci.RewriteHTMLForProxy(`<html><head><script src="/app.js"></script></head><body>ok</body></html>`, "/api/v1/machines/console-proxy/sid1", "https://10.0.0.1", "/vnc/index.html", true)
	if !strings.Contains(rewritten, `<base href="/api/v1/machines/console-proxy/sid1/vnc/">`) ||
		!strings.Contains(rewritten, `src="/api/v1/machines/console-proxy/sid1/app.js"`) ||
		!strings.Contains(rewritten, "var RO=true;") {
		t.Fatalf("unexpected rewritten html: %s", rewritten)
	}
}

func ptrInt(v int) *int { return &v }
