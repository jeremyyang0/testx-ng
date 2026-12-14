package hci

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// AlertRaiser 解耦编排器与告警服务，便于单元测试注入与替换。
type AlertRaiser interface {
	Raise(ctx context.Context, level, source, fingerprint, title, message string, payload map[string]any) (domain.SystemAlert, error)
	ResolveByFingerprint(ctx context.Context, fingerprint, resolvedBy string) error
}

// ConfigLoader 将持久化集群配置解密为内存可调用的 ClusterConfig。
type ConfigLoader func(cluster domain.HCICluster) (ClusterConfig, error)

// SyncBoundItem 描述自动绑定命中的单条映射结果。
type SyncBoundItem struct {
	MachineCode string `json:"machine_code"`
	VMID        string `json:"vm_id"`
	VMName      string `json:"vm_name"`
	MatchBy     string `json:"match_by"` // mac / ip / hostname
}

// SyncResult 返回集群库存同步与自动绑定的结构化结果。
type SyncResult struct {
	ClusterID       string                      `json:"cluster_id"`
	ClusterName     string                      `json:"cluster_name"`
	SyncedVMs       int                         `json:"synced_vms"`
	UpdatedMachines int                         `json:"updated_machines"`
	AutoBound       []SyncBoundItem             `json:"auto_bound"`
	UnboundDeleted  []string                    `json:"unbound_deleted"`
	MACMismatches   []string                    `json:"mac_mismatches"`
	Capacity        *domain.HCICapacitySnapshot `json:"capacity,omitempty"`
}

// ReconcilePlanItem 表示一次编排（或 Dry-Run 预览）计划执行的单台虚拟机动作。
type ReconcilePlanItem struct {
	MachineCode string `json:"machine_code"`
	MachineName string `json:"machine_name"`
	VMID        string `json:"vm_id"`
	OSType      string `json:"os_type"`
	VCPU        int    `json:"vcpu"`
	MemoryMB    int    `json:"memory_mb"`
	Action      string `json:"action"`         // power_on / power_off
	Trigger     string `json:"trigger_source"` // auto_demand / auto_evict / auto_idle
	TaskID      string `json:"trigger_task_id,omitempty"`
	Reason      string `json:"reason"`
}

// ReconcilePreviewResult 返回编排演练预览或实际执行后的决策摘要。
type ReconcilePreviewResult struct {
	ClusterID           string                      `json:"cluster_id"`
	ClusterName         string                      `json:"cluster_name"`
	DryRun              bool                        `json:"dry_run"`
	AutoScheduleEnabled bool                        `json:"auto_schedule_enabled"`
	Capacity            *domain.HCICapacitySnapshot `json:"capacity,omitempty"`
	EffectiveFreeVCPU   int                         `json:"effective_free_vcpu"`
	EffectiveFreeMemMB  int                         `json:"effective_free_memory_mb"`
	RunningManagedCount int                         `json:"running_managed_count"`
	BootingCount        int                         `json:"booting_count"`
	PlannedBoots        []ReconcilePlanItem         `json:"planned_boots"`
	PlannedEvictions    []ReconcilePlanItem         `json:"planned_evictions"`
	PlannedIdleOff      []ReconcilePlanItem         `json:"planned_idle_shutdowns"`
	BlockedReasons      []string                    `json:"blocked_reasons"`
}

// Orchestrator 负责超融合集群状态巡检、MAC 强一致同步、电源操作状态机推进与弹性算力编排。
type Orchestrator struct {
	repo         store.Store
	loadConfig   ConfigLoader
	alerts       AlertRaiser
	interval     time.Duration
	logger       *slog.Logger
	wakeCh       chan struct{}
	reconcileMu  sync.Mutex
	dispatchWake func()
}

func NewOrchestrator(
	repo store.Store,
	loadConfig ConfigLoader,
	alerts AlertRaiser,
	interval time.Duration,
	logger *slog.Logger,
) *Orchestrator {
	if interval < 2*time.Second {
		interval = 10 * time.Second
	}
	if logger == nil {
		logger = slog.Default()
	}
	return &Orchestrator{
		repo:       repo,
		loadConfig: loadConfig,
		alerts:     alerts,
		interval:   interval,
		logger:     logger,
		wakeCh:     make(chan struct{}, 1),
	}
}

func (o *Orchestrator) SetDispatchWake(fn func()) {
	o.dispatchWake = fn
}

// Notify 非阻塞唤醒编排器立即执行一轮对账与弹性调度。
func (o *Orchestrator) Notify() {
	select {
	case o.wakeCh <- struct{}{}:
	default:
	}
}

// Run 启动超融合后台弹性编排循环，随 ctx 取消优雅退出。
func (o *Orchestrator) Run(ctx context.Context) {
	ticker := time.NewTicker(o.interval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-o.wakeCh:
			o.ReconcileAll(ctx)
		case <-ticker.C:
			o.ReconcileAll(ctx)
		}
	}
}

// ReconcileAll 对全部已启用的超融合集群执行一轮完整同步与弹性编排。
func (o *Orchestrator) ReconcileAll(ctx context.Context) {
	clusters, err := o.repo.ListHCIClusters(ctx)
	if err != nil || len(clusters) == 0 {
		return
	}
	for _, c := range clusters {
		if !c.Enabled {
			continue
		}
		if _, err := o.ReconcileCluster(ctx, c.ID, false); err != nil {
			o.logger.Warn("超融合集群巡检编排失败", "cluster_id", c.ID, "cluster", c.Name, "error", err)
		}
	}
}

func (o *Orchestrator) buildProvider(cluster domain.HCICluster) (Provider, error) {
	cfg, err := o.loadConfig(cluster)
	if err != nil {
		return nil, err
	}
	return BuildProvider(cfg)
}

func (o *Orchestrator) raiseAlert(ctx context.Context, level, fp, title, msg string, payload map[string]any) {
	if o.alerts != nil {
		_, _ = o.alerts.Raise(ctx, level, "hci", fp, title, msg, payload)
	}
}

func (o *Orchestrator) resolveAlert(ctx context.Context, fp string) {
	if o.alerts != nil {
		_ = o.alerts.ResolveByFingerprint(ctx, fp, "system")
	}
}

// SyncCluster 同步指定集群的实时容量、虚拟机清单、已绑定机器电源态，并按需执行 MAC 强一致自动绑定。
func (o *Orchestrator) SyncCluster(ctx context.Context, clusterID string, autoBind bool) (SyncResult, error) {
	o.reconcileMu.Lock()
	defer o.reconcileMu.Unlock()
	return o.syncClusterLocked(ctx, clusterID, autoBind)
}

func (o *Orchestrator) syncClusterLocked(ctx context.Context, clusterID string, autoBind bool) (SyncResult, error) {
	cluster, err := o.repo.GetHCICluster(ctx, clusterID)
	if err != nil {
		return SyncResult{}, err
	}
	prov, err := o.buildProvider(cluster)
	if err != nil {
		return SyncResult{}, err
	}

	now := time.Now().UTC()
	capSnap, capErr := prov.GetCapacity(ctx)
	vms, vmErr := prov.ListVMs(ctx)
	if vmErr != nil {
		cluster.LastError = vmErr.Error()
		_, _ = o.repo.UpdateHCICluster(ctx, cluster)
		return SyncResult{}, vmErr
	}
	if capErr == nil {
		cluster.LastCapacitySnapshot = &capSnap
	}
	cluster.LastSyncedAt = &now
	cluster.LastError = ""
	if capErr != nil {
		cluster.LastError = "采集集群容量告警: " + capErr.Error()
	}
	_, _ = o.repo.UpdateHCICluster(ctx, cluster)

	res := SyncResult{
		ClusterID:      cluster.ID,
		ClusterName:    cluster.Name,
		SyncedVMs:      len(vms),
		AutoBound:      []SyncBoundItem{},
		UnboundDeleted: []string{},
		MACMismatches:  []string{},
	}
	if capErr == nil {
		res.Capacity = &capSnap
	}

	vmByID := make(map[string]VMInfo, len(vms))
	clusterHasMACs := false
	for _, vm := range vms {
		vmByID[vm.VMID] = vm
		if len(vm.MACAddresses) > 0 {
			clusterHasMACs = true
		}
	}

	machines, err := o.repo.ListMachines(ctx)
	if err != nil {
		return res, err
	}

	boundVMIDs := make(map[string]string)
	for _, m := range machines {
		if m.HCIClusterID == cluster.ID && m.HCIVMID != "" {
			boundVMIDs[m.HCIVMID] = m.MachineCode
		}
	}

	// 1. 刷新已绑定机器的电源态、规格、MAC 一致性校验与外部删机感知
	for i := range machines {
		m := machines[i]
		if m.HCIClusterID != cluster.ID || m.HCIVMID == "" {
			continue
		}
		vm, exists := vmByID[m.HCIVMID]
		if !exists {
			// 再次单机探测确认是否为真实 404 删除（避免瞬时 API 失败误解绑）
			if _, gErr := prov.GetVM(ctx, m.HCIVMID); IsNotFound(gErr) {
				oldVMID := m.HCIVMID
				oldVMName := m.HCIVMName
				m.HCIClusterID = ""
				m.HCIVMID = ""
				m.HCIVMName = ""
				m.HCIPowerPolicy = domain.HCIPolicyUnmanaged
				m.HCIPowerState = domain.HCIPowerUnknown
				m.HCILastError = fmt.Sprintf("超融合侧虚拟机 %s 已不存在，已自动解除绑定", oldVMID)
				_, _ = o.repo.UpsertMachine(ctx, m)
				delete(boundVMIDs, oldVMID)
				res.UnboundDeleted = append(res.UnboundDeleted, m.MachineCode)
				o.raiseAlert(ctx, domain.AlertLevelWarning,
					"hci:vm_deleted:"+m.MachineCode,
					fmt.Sprintf("超融合虚拟机已被外部删除（%s）", m.DisplayName()),
					fmt.Sprintf("集群「%s」中的虚拟机 %s (%s) 已不存在，平台已自动清除机器 %s 的超融合绑定，测试机与历史记录已保留。", cluster.Name, oldVMName, oldVMID, m.MachineCode),
					map[string]any{"cluster_id": cluster.ID, "machine_code": m.MachineCode, "vm_id": oldVMID},
				)
			}
			continue
		}

		// MAC 一致性守卫：仅告警绝不静默解绑
		if len(m.MACAddresses) > 0 && len(vm.MACAddresses) > 0 {
			if !hasMACIntersection(m.MACAddresses, vm.MACAddresses) {
				res.MACMismatches = append(res.MACMismatches, m.MachineCode)
				o.raiseAlert(ctx, domain.AlertLevelWarning,
					"hci:mac_mismatch:"+m.MachineCode,
					fmt.Sprintf("机器 MAC 与超融合 VM 不一致（%s）", m.DisplayName()),
					fmt.Sprintf("机器 %s 上报 MAC %v 与集群「%s」VM %s (%s) 的 MAC %v 不匹配，请人工核对，平台未自动解绑。", m.MachineCode, m.MACAddresses, cluster.Name, vm.Name, vm.VMID, vm.MACAddresses),
					map[string]any{"cluster_id": cluster.ID, "machine_code": m.MachineCode, "vm_id": vm.VMID, "agent_macs": m.MACAddresses, "vm_macs": vm.MACAddresses},
				)
			} else {
				o.resolveAlert(ctx, "hci:mac_mismatch:"+m.MachineCode)
			}
		}

		m.HCIVMName = vm.Name
		if vm.VCPU > 0 {
			m.HCIVCPU = vm.VCPU
		}
		if vm.MemoryMB > 0 {
			m.HCIMemoryMB = vm.MemoryMB
		}
		prevState := m.HCIPowerState
		m.HCIPowerState = vm.PowerState
		m.HCIPowerUpdatedAt = &now
		if vm.PowerState == domain.HCIPowerStopped {
			if m.HCIStoppedSince == nil || prevState != domain.HCIPowerStopped {
				m.HCIStoppedSince = &now
			}
			m.HCIIdleSince = nil
		} else if vm.PowerState == domain.HCIPowerRunning {
			m.HCIStoppedSince = nil
			if m.AgentStatus == "online" && m.ExecutionStatus == "idle" && m.HCIIdleSince == nil {
				m.HCIIdleSince = &now
			}
		}
		_, _ = o.repo.UpsertMachine(ctx, m)
		machines[i] = m
		res.UpdatedMachines++
	}

	// 2. 自动绑定存量未托管机器（有 MAC 的集群严禁回退 IP/主机名，防止 DHCP 误绑）
	shouldAutoBind := autoBind || OptionBool(cluster.ProviderOptions, "auto_bind_enabled", false)
	if shouldAutoBind {
		defaultPolicy := strings.ToLower(strings.TrimSpace(OptionString(cluster.ProviderOptions, "auto_bind_default_policy")))
		if !domain.ValidHCIPowerPolicy(defaultPolicy) || defaultPolicy == domain.HCIPolicyUnmanaged {
			defaultPolicy = domain.HCIPolicyElastic
		}

		macToVMs := make(map[string][]VMInfo)
		ipToVMs := make(map[string][]VMInfo)
		hostToVMs := make(map[string][]VMInfo)
		for _, vm := range vms {
			if _, used := boundVMIDs[vm.VMID]; used {
				continue
			}
			for _, mac := range vm.MACAddresses {
				macToVMs[mac] = append(macToVMs[mac], vm)
			}
			for _, ip := range vm.IPAddresses {
				ipToVMs[strings.TrimSpace(ip)] = append(ipToVMs[strings.TrimSpace(ip)], vm)
			}
			for _, h := range []string{vm.Hostname, vm.Name} {
				if key := strings.ToLower(strings.TrimSpace(h)); key != "" {
					hostToVMs[key] = append(hostToVMs[key], vm)
				}
			}
		}

		for i := range machines {
			m := machines[i]
			if m.IsHCIManaged() {
				continue
			}
			var matchedVM *VMInfo
			matchBy := ""

			// 优先 1:1 唯一 MAC 匹配
			if len(m.MACAddresses) > 0 {
				hits := make(map[string]VMInfo)
				for _, mac := range m.MACAddresses {
					for _, vm := range macToVMs[mac] {
						if _, used := boundVMIDs[vm.VMID]; !used {
							hits[vm.VMID] = vm
						}
					}
				}
				if len(hits) == 1 {
					for _, vm := range hits {
						v := vm
						matchedVM = &v
						matchBy = "mac"
					}
				}
			}

			// 仅当超融合集群未提供任何 MAC 时允许回退 IP / 主机名
			if matchedVM == nil && !clusterHasMACs {
				if ip := strings.TrimSpace(m.AdvertiseHost); ip != "" {
					cands := filterUnboundVMs(ipToVMs[ip], boundVMIDs)
					if len(cands) == 1 {
						v := cands[0]
						matchedVM = &v
						matchBy = "ip"
					}
				}
				if matchedVM == nil && strings.TrimSpace(m.Hostname) != "" {
					cands := filterUnboundVMs(hostToVMs[strings.ToLower(strings.TrimSpace(m.Hostname))], boundVMIDs)
					if len(cands) == 1 {
						v := cands[0]
						matchedVM = &v
						matchBy = "hostname"
					}
				}
			}

			if matchedVM == nil {
				continue
			}
			m.HCIClusterID = cluster.ID
			m.HCIVMID = matchedVM.VMID
			m.HCIVMName = matchedVM.Name
			m.HCIPowerPolicy = defaultPolicy
			m.HCIPowerState = matchedVM.PowerState
			m.HCIVCPU = matchedVM.VCPU
			m.HCIMemoryMB = matchedVM.MemoryMB
			m.HCIPowerUpdatedAt = &now
			if matchedVM.PowerState == domain.HCIPowerStopped {
				m.HCIStoppedSince = &now
			}
			if _, err := o.repo.UpsertMachine(ctx, m); err == nil {
				boundVMIDs[matchedVM.VMID] = m.MachineCode
				machines[i] = m
				res.AutoBound = append(res.AutoBound, SyncBoundItem{
					MachineCode: m.MachineCode,
					VMID:        matchedVM.VMID,
					VMName:      matchedVM.Name,
					MatchBy:     matchBy,
				})
			}
		}
	}

	return res, nil
}

// ReconcileCluster 执行单集群弹性编排（dryRun=true 时仅返回演练规划，不做任何副作用）。
func (o *Orchestrator) ReconcileCluster(ctx context.Context, clusterID string, dryRun bool) (ReconcilePreviewResult, error) {
	o.reconcileMu.Lock()
	defer o.reconcileMu.Unlock()

	cluster, err := o.repo.GetHCICluster(ctx, clusterID)
	if err != nil {
		return ReconcilePreviewResult{}, err
	}

	preview := ReconcilePreviewResult{
		ClusterID:           cluster.ID,
		ClusterName:         cluster.Name,
		DryRun:              dryRun,
		AutoScheduleEnabled: cluster.AutoScheduleEnabled,
		PlannedBoots:        []ReconcilePlanItem{},
		PlannedEvictions:    []ReconcilePlanItem{},
		PlannedIdleOff:      []ReconcilePlanItem{},
		BlockedReasons:      []string{},
	}

	var capSnap *domain.HCICapacitySnapshot
	if !dryRun {
		syncRes, sErr := o.syncClusterLocked(ctx, clusterID, false)
		if sErr != nil {
			return preview, sErr
		}
		capSnap = syncRes.Capacity
		if refreshed, rErr := o.repo.GetHCICluster(ctx, clusterID); rErr == nil {
			cluster = refreshed
		}
	} else {
		prov, pErr := o.buildProvider(cluster)
		if pErr == nil {
			if c, cErr := prov.GetCapacity(ctx); cErr == nil {
				capSnap = &c
			}
		}
		if capSnap == nil {
			capSnap = cluster.LastCapacitySnapshot
		}
	}
	preview.Capacity = capSnap

	// 1. 推进在途电源操作状态机（非 dryRun）
	if !dryRun {
		o.progressActivePowerOpsLocked(ctx, cluster)
	}

	machines, err := o.repo.ListMachines(ctx)
	if err != nil {
		return preview, err
	}
	activeAllocs, _ := o.repo.ListActiveAllocations(ctx)
	activeOps, _ := o.repo.ListActiveHCIPowerOperations(ctx)

	busyMachines := make(map[string]bool, len(activeAllocs))
	activeCountByTask := make(map[string]int)
	for _, a := range activeAllocs {
		busyMachines[a.MachineCode] = true
		activeCountByTask[a.TaskID]++
	}
	activeOpByMachine := make(map[string]domain.HCIPowerOperation, len(activeOps))
	bootingCount := 0
	bootingVCPU := 0
	bootingMemMB := 0
	for _, op := range activeOps {
		activeOpByMachine[op.MachineCode] = op
		if op.ClusterID == cluster.ID && (op.Action == "power_on" || op.Action == "reboot" || op.Action == "force_reboot") {
			bootingCount++
		}
	}

	now := time.Now().UTC()
	var clusterMachines []domain.Machine
	runningManagedCount := 0
	runningManagedVCPU := 0
	runningManagedMemMB := 0

	for _, m := range machines {
		if m.HCIClusterID != cluster.ID || m.HCIVMID == "" {
			continue
		}
		clusterMachines = append(clusterMachines, m)
		if m.HCIPowerState == domain.HCIPowerRunning || m.HCIPowerState == domain.HCIPowerStarting {
			runningManagedCount++
			runningManagedVCPU += maxInt(1, m.HCIVCPU)
			runningManagedMemMB += maxInt(1024, m.HCIMemoryMB)
		}
		if op, has := activeOpByMachine[m.MachineCode]; has && op.Action == "power_on" && m.HCIPowerState == domain.HCIPowerStopped {
			bootingVCPU += maxInt(1, m.HCIVCPU)
			bootingMemMB += maxInt(1024, m.HCIMemoryMB)
		}
	}

	// 计算双保险有效余量 = min(集群实时可用 - 预留安全余量, 平台预算配额 - 已占用)
	effFreeVCPU := 100000
	effFreeMemMB := 100000000
	if capSnap != nil {
		effFreeVCPU = maxInt(0, capSnap.AvailableVCPU-cluster.MinFreeVCPUReserve-bootingVCPU)
		effFreeMemMB = maxInt(0, capSnap.AvailableMemoryMB-cluster.MinFreeMemoryMBReserve-bootingMemMB)
	}
	if cluster.MaxVCPUBudget != nil && *cluster.MaxVCPUBudget > 0 {
		budgetLeft := maxInt(0, *cluster.MaxVCPUBudget-runningManagedVCPU-bootingVCPU)
		if budgetLeft < effFreeVCPU {
			effFreeVCPU = budgetLeft
		}
	}
	if cluster.MaxMemoryMBBudget != nil && *cluster.MaxMemoryMBBudget > 0 {
		budgetLeft := maxInt(0, *cluster.MaxMemoryMBBudget-runningManagedMemMB-bootingMemMB)
		if budgetLeft < effFreeMemMB {
			effFreeMemMB = budgetLeft
		}
	}

	preview.EffectiveFreeVCPU = effFreeVCPU
	preview.EffectiveFreeMemMB = effFreeMemMB
	preview.RunningManagedCount = runningManagedCount
	preview.BootingCount = bootingCount

	if !cluster.AutoScheduleEnabled {
		preview.BlockedReasons = append(preview.BlockedReasons, "集群未开启自动弹性开关机编排（auto_schedule_enabled=false）")
		return preview, nil
	}

	cpuOverheated := capSnap != nil && capSnap.CPUUsagePercent != nil && cluster.MaxCPUUsagePercent > 0 && *capSnap.CPUUsagePercent >= cluster.MaxCPUUsagePercent
	if cpuOverheated {
		preview.BlockedReasons = append(preview.BlockedReasons, fmt.Sprintf("集群物理 CPU 使用率 %.1f%% 已达到熔断线 %.1f%%，暂停自动开机", *capSnap.CPUUsagePercent, cluster.MaxCPUUsagePercent))
	}

	// 2. 计算当前待执行任务的机器缺口（单机、分布式扩容、后置聚合）
	demands := o.collectTaskDemands(ctx, activeCountByTask)
	demandedOS := make(map[string]bool)
	for _, d := range demands {
		for _, osName := range d.task.TargetOSTypes {
			demandedOS[strings.ToLower(strings.TrimSpace(osName))] = true
		}
	}

	plannedBootCodes := make(map[string]bool)
	plannedEvictCodes := make(map[string]bool)

	// 3. 按需求规划拉起关机 VM；若算力/台数不足则尝试安全置换异构空闲弹性机（先关后开）
	for _, d := range demands {
		remaining := d.shortfall
		for _, m := range clusterMachines {
			if remaining <= 0 {
				break
			}
			if plannedBootCodes[m.MachineCode] {
				continue
			}
			if _, hasOp := activeOpByMachine[m.MachineCode]; hasOp {
				continue
			}
			if m.HCIPowerState != domain.HCIPowerStopped {
				continue
			}
			policy := m.EffectiveHCIPowerPolicy()
			if policy != domain.HCIPolicyElastic && policy != domain.HCIPolicyAlwaysOn {
				continue
			}
			if m.HCIBackoffUntil != nil && m.HCIBackoffUntil.After(now) {
				continue
			}
			if !matchesTaskMachineScope(m, d.project, d.task) {
				continue
			}

			needVCPU := maxInt(1, m.HCIVCPU)
			needMem := maxInt(1024, m.HCIMemoryMB)

			if bootingCount >= maxInt(1, cluster.MaxConcurrentBooting) {
				preview.BlockedReasons = append(preview.BlockedReasons, fmt.Sprintf("已达单集群最大并发开机上限 (%d)", cluster.MaxConcurrentBooting))
				break
			}
			if cpuOverheated {
				break
			}
			vmCapHit := cluster.MaxRunningVMs != nil && *cluster.MaxRunningVMs > 0 && (runningManagedCount+bootingCount) >= *cluster.MaxRunningVMs
			resourceShort := effFreeVCPU < needVCPU || effFreeMemMB < needMem

			if vmCapHit || resourceShort {
				// 尝试同集群跨系统安全置换：仅驱逐完全空闲、非维护中、无控制台锁、过最短驻留期的异构 elastic VM
				victim := findEvictableVictim(cluster, clusterMachines, busyMachines, activeOpByMachine, plannedEvictCodes, m.OSType, demandedOS, now)
				if victim != nil {
					reason := fmt.Sprintf("为任务「%s」(%s) 腾出算力，安全关闭空闲异构机 %s", d.task.Name, m.OSType, victim.DisplayName())
					item := ReconcilePlanItem{
						MachineCode: victim.MachineCode,
						MachineName: victim.DisplayName(),
						VMID:        victim.HCIVMID,
						OSType:      victim.OSType,
						VCPU:        victim.HCIVCPU,
						MemoryMB:    victim.HCIMemoryMB,
						Action:      "power_off",
						Trigger:     "auto_evict",
						TaskID:      d.task.ID,
						Reason:      reason,
					}
					preview.PlannedEvictions = append(preview.PlannedEvictions, item)
					plannedEvictCodes[victim.MachineCode] = true
					if !dryRun {
						_, _ = o.dispatchPowerActionLocked(ctx, *victim, "power_off", "auto_evict", d.task.ID, reason, "")
					}
				} else {
					preview.BlockedReasons = append(preview.BlockedReasons, fmt.Sprintf("拉起 %s 需要 %d vCPU / %d MB，当前余量不足且无可安全置换的空闲机", m.DisplayName(), needVCPU, needMem))
				}
				continue
			}

			reason := fmt.Sprintf("响应任务「%s」算力需求按需唤醒虚拟机", d.task.Name)
			item := ReconcilePlanItem{
				MachineCode: m.MachineCode,
				MachineName: m.DisplayName(),
				VMID:        m.HCIVMID,
				OSType:      m.OSType,
				VCPU:        needVCPU,
				MemoryMB:    needMem,
				Action:      "power_on",
				Trigger:     "auto_demand",
				TaskID:      d.task.ID,
				Reason:      reason,
			}
			preview.PlannedBoots = append(preview.PlannedBoots, item)
			plannedBootCodes[m.MachineCode] = true
			bootingCount++
			effFreeVCPU = maxInt(0, effFreeVCPU-needVCPU)
			effFreeMemMB = maxInt(0, effFreeMemMB-needMem)
			remaining--

			if !dryRun {
				_, _ = o.dispatchPowerActionLocked(ctx, m, "power_on", "auto_demand", d.task.ID, reason, "")
			}
		}
	}

	// 4. 空闲冷却自动关机回收（严格遵守维护模式保护锁、控制台活跃锁、最短驻留期与温备台数）
	if cluster.IdleShutdownMinutes > 0 {
		idleThreshold := time.Duration(cluster.IdleShutdownMinutes) * time.Minute
		var idleCandidates []domain.Machine
		runningElasticOnline := 0
		for _, m := range clusterMachines {
			if m.HCIPowerState == domain.HCIPowerRunning && m.EffectiveHCIPowerPolicy() == domain.HCIPolicyElastic {
				runningElasticOnline++
			}
			if plannedEvictCodes[m.MachineCode] {
				continue
			}
			if _, hasOp := activeOpByMachine[m.MachineCode]; hasOp {
				continue
			}
			if isAutoShutdownProtected(cluster, m, busyMachines, now) {
				continue
			}
			if m.HCIIdleSince == nil || now.Sub(*m.HCIIdleSince) < idleThreshold {
				continue
			}
			idleCandidates = append(idleCandidates, m)
		}
		sort.Slice(idleCandidates, func(i, j int) bool {
			return idleCandidates[i].HCIIdleSince.Before(*idleCandidates[j].HCIIdleSince)
		})
		remainOnline := runningElasticOnline - len(plannedEvictCodes)
		for _, m := range idleCandidates {
			if remainOnline <= maxInt(0, cluster.WarmStandbyCount) {
				break
			}
			reason := fmt.Sprintf("空闲超过 %d 分钟，优雅关机回收集群算力", cluster.IdleShutdownMinutes)
			item := ReconcilePlanItem{
				MachineCode: m.MachineCode,
				MachineName: m.DisplayName(),
				VMID:        m.HCIVMID,
				OSType:      m.OSType,
				VCPU:        m.HCIVCPU,
				MemoryMB:    m.HCIMemoryMB,
				Action:      "power_off",
				Trigger:     "auto_idle",
				Reason:      reason,
			}
			preview.PlannedIdleOff = append(preview.PlannedIdleOff, item)
			remainOnline--
			if !dryRun {
				_, _ = o.dispatchPowerActionLocked(ctx, m, "power_off", "auto_idle", "", reason, "")
			}
		}
	}

	return preview, nil
}

// isAutoShutdownProtected 统一判定机器是否受自动关机/驱逐保护锁保护。
func isAutoShutdownProtected(cluster domain.HCICluster, m domain.Machine, busy map[string]bool, now time.Time) bool {
	if m.HCIPowerState != domain.HCIPowerRunning {
		return true
	}
	if m.EffectiveHCIPowerPolicy() != domain.HCIPolicyElastic {
		return true
	}
	if busy[m.MachineCode] || m.CurrentTaskID != "" || m.CurrentExecID != "" {
		return true
	}
	// 维护模式视同人工保护锁：绝不自动关机或驱逐
	if m.ExecutionStatus == "maintenance" {
		return true
	}
	if m.AgentStatus == "online" && m.ExecutionStatus != "idle" {
		return true
	}
	// 远程控制台排障活跃保护锁
	if m.HCIConsoleActiveUntil != nil && m.HCIConsoleActiveUntil.After(now) {
		return true
	}
	// 开机后最短驻留防抖保护
	if cluster.MinBootHoldMinutes > 0 && m.HCILastBootAt != nil {
		if now.Sub(*m.HCILastBootAt) < time.Duration(cluster.MinBootHoldMinutes)*time.Minute {
			return true
		}
	}
	return false
}

func findEvictableVictim(
	cluster domain.HCICluster,
	clusterMachines []domain.Machine,
	busy map[string]bool,
	activeOps map[string]domain.HCIPowerOperation,
	alreadyPlanned map[string]bool,
	wantOS string,
	demandedOS map[string]bool,
	now time.Time,
) *domain.Machine {
	var candidates []domain.Machine
	for _, m := range clusterMachines {
		if alreadyPlanned[m.MachineCode] {
			continue
		}
		if _, hasOp := activeOps[m.MachineCode]; hasOp {
			continue
		}
		if isAutoShutdownProtected(cluster, m, busy, now) {
			continue
		}
		if strings.EqualFold(strings.TrimSpace(m.OSType), strings.TrimSpace(wantOS)) {
			continue
		}
		if demandedOS[strings.ToLower(strings.TrimSpace(m.OSType))] {
			continue
		}
		candidates = append(candidates, m)
	}
	if len(candidates) == 0 {
		return nil
	}
	sort.Slice(candidates, func(i, j int) bool {
		if candidates[i].HCIIdleSince != nil && candidates[j].HCIIdleSince != nil {
			return candidates[i].HCIIdleSince.Before(*candidates[j].HCIIdleSince)
		}
		return candidates[i].HCIVCPU > candidates[j].HCIVCPU
	})
	v := candidates[0]
	return &v
}

type taskDemand struct {
	task      domain.Task
	project   domain.Project
	shortfall int
}

func (o *Orchestrator) collectTaskDemands(ctx context.Context, activeCountByTask map[string]int) []taskDemand {
	tasks, err := o.repo.ListTasks(ctx)
	if err != nil {
		return nil
	}
	var demands []taskDemand
	for _, t := range tasks {
		if domain.IsTerminalTaskStatus(t.Status) {
			continue
		}
		proj, err := o.repo.GetProject(ctx, t.ProjectID)
		if err != nil {
			continue
		}
		if t.Status == "aggregating" {
			allocs, _ := o.repo.ListAllocationsByTask(ctx, t.ID)
			hasAgg := false
			for _, a := range allocs {
				if a.Role == "aggregator" {
					hasAgg = true
					break
				}
			}
			if !hasAgg {
				demands = append(demands, taskDemand{task: t, project: proj, shortfall: 1})
			}
			continue
		}
		desired := maxInt(1, t.Parallelism)
		if t.QueueState == "ready" {
			if cases, cErr := o.repo.ListCasesByTask(ctx, t.ID); cErr == nil {
				pending := 0
				for _, c := range cases {
					if c.Status == "pending" && c.LeaseBatchID == "" {
						pending++
					}
				}
				if pending == 0 {
					continue
				}
				neededTotal := activeCountByTask[t.ID] + pending
				if neededTotal < desired {
					desired = neededTotal
				}
			}
		}
		shortfall := desired - activeCountByTask[t.ID]
		if shortfall > 0 {
			demands = append(demands, taskDemand{task: t, project: proj, shortfall: shortfall})
		}
	}
	// 按优先级高 -> 创建时间早排序
	sort.Slice(demands, func(i, j int) bool {
		if demands[i].task.Priority != demands[j].task.Priority {
			return demands[i].task.Priority > demands[j].task.Priority
		}
		return demands[i].task.CreatedAt.Before(demands[j].task.CreatedAt)
	})
	return demands
}

func matchesTaskMachineScope(m domain.Machine, proj domain.Project, task domain.Task) bool {
	if pref := strings.TrimSpace(task.PreferredMachineCode); pref != "" {
		if maxInt(1, task.Parallelism) == 1 && !strings.EqualFold(m.MachineCode, pref) {
			return false
		}
	}
	if len(proj.MachineCodes) > 0 {
		matched := false
		for _, code := range proj.MachineCodes {
			if code == m.MachineCode {
				matched = true
				break
			}
		}
		if !matched {
			return false
		}
	}
	if len(task.TargetOSTypes) > 0 {
		matched := false
		for _, osTarget := range task.TargetOSTypes {
			if strings.EqualFold(strings.TrimSpace(osTarget), strings.TrimSpace(m.OSType)) {
				matched = true
				break
			}
		}
		if !matched {
			return false
		}
	}
	return true
}

// progressActivePowerOpsLocked 推进指定集群在途电源操作：开机就绪收敛、超时退避、优雅关机超时升级强断电。
func (o *Orchestrator) progressActivePowerOpsLocked(ctx context.Context, cluster domain.HCICluster) {
	ops, err := o.repo.ListActiveHCIPowerOperations(ctx)
	if err != nil {
		return
	}
	now := time.Now().UTC()
	bootTimeout := time.Duration(maxInt(30, cluster.BootTimeoutSeconds)) * time.Second
	gracefulTimeout := time.Duration(maxInt(15, cluster.GracefulShutdownTimeoutSeconds)) * time.Second

	for _, op := range ops {
		if op.ClusterID != cluster.ID {
			continue
		}
		m, mErr := o.repo.GetMachine(ctx, op.MachineCode)
		if mErr != nil {
			op.Status = "cancelled"
			op.ErrorMessage = "目标机器已不存在"
			op.CompletedAt = &now
			_ = o.repo.UpdateHCIPowerOperation(ctx, op)
			continue
		}
		refTime := op.CreatedAt
		if op.StartedAt != nil {
			refTime = *op.StartedAt
		}

		switch op.Action {
		case "power_on":
			if m.AgentStatus == "online" {
				op.Status = "succeeded"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
				m.HCIPowerState = domain.HCIPowerRunning
				m.HCIBootFailures = 0
				m.HCIBackoffUntil = nil
				m.HCILastError = ""
				_, _ = o.repo.UpsertMachine(ctx, m)
				o.resolveAlert(ctx, "hci:boot_timeout:"+m.MachineCode)
				if o.dispatchWake != nil {
					o.dispatchWake()
				}
				continue
			}
			if now.Sub(refTime) > bootTimeout {
				op.Status = "failed"
				op.ErrorMessage = fmt.Sprintf("开机超过 %d 秒仍未收到 PZAgent 心跳就绪", cluster.BootTimeoutSeconds)
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)

				m.HCIBootFailures++
				backoffMin := int(math.Min(30, 5*math.Pow(2, float64(m.HCIBootFailures-1))))
				until := now.Add(time.Duration(backoffMin) * time.Minute)
				m.HCIBackoffUntil = &until
				m.HCILastError = op.ErrorMessage
				_, _ = o.repo.UpsertMachine(ctx, m)
				o.raiseAlert(ctx, domain.AlertLevelError,
					"hci:boot_timeout:"+m.MachineCode,
					fmt.Sprintf("虚拟机开机超时进入退避（%s）", m.DisplayName()),
					fmt.Sprintf("虚拟机 %s (%s) 开机等待 Agent 超时（连续失败 %d 次），已进入 %d 分钟退避冷却。", m.DisplayName(), m.MachineCode, m.HCIBootFailures, backoffMin),
					map[string]any{"cluster_id": cluster.ID, "machine_code": m.MachineCode, "vm_id": m.HCIVMID, "failures": m.HCIBootFailures, "backoff_minutes": backoffMin},
				)
			}

		case "power_off":
			if m.HCIPowerState == domain.HCIPowerStopped {
				op.Status = "succeeded"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
				continue
			}
			if now.Sub(refTime) > gracefulTimeout {
				op.Status = "cancelled"
				op.ErrorMessage = fmt.Sprintf("ACPI 优雅关机超过 %d 秒未停机，自动升级强制断电", cluster.GracefulShutdownTimeoutSeconds)
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
				_, _ = o.dispatchPowerActionLocked(ctx, m, "force_power_off", op.TriggerSource, op.TriggerTaskID, op.ErrorMessage, op.RequestedByUserID)
			}

		case "force_power_off":
			if m.HCIPowerState == domain.HCIPowerStopped {
				op.Status = "succeeded"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
			} else if now.Sub(refTime) > 120*time.Second {
				op.Status = "failed"
				op.ErrorMessage = "强制断电超时未收敛至 stopped"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
			}

		case "reboot", "force_reboot":
			if m.HCIPowerState == domain.HCIPowerRunning && m.AgentStatus == "online" && now.Sub(refTime) > 5*time.Second {
				op.Status = "succeeded"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
			} else if now.Sub(refTime) > bootTimeout {
				op.Status = "failed"
				op.ErrorMessage = "重启超时未恢复在线"
				op.CompletedAt = &now
				_ = o.repo.UpdateHCIPowerOperation(ctx, op)
			}
		}
	}
}

// DispatchManualPower 供管理面 API / 命令总线执行手动开关机与重启（含活跃任务租约拦截）。
func (o *Orchestrator) DispatchManualPower(ctx context.Context, machineCode, action, reason, userID string) (domain.HCIPowerOperation, error) {
	o.reconcileMu.Lock()
	defer o.reconcileMu.Unlock()

	m, err := o.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return domain.HCIPowerOperation{}, err
	}
	if !m.IsHCIManaged() {
		return domain.HCIPowerOperation{}, errors.New("该机器尚未绑定超融合集群与虚拟机")
	}

	if action == "power_off" || action == "force_power_off" || action == "reboot" || action == "force_reboot" {
		if activeAllocs, err := o.repo.ListActiveAllocations(ctx); err == nil {
			for _, a := range activeAllocs {
				if a.MachineCode == machineCode {
					return domain.HCIPowerOperation{}, errors.New("该机器正在执行自动化测试任务，严禁关机或重启")
				}
			}
		}
		if (action == "reboot" || action == "force_reboot") && m.HCIPowerState == domain.HCIPowerStopped {
			return domain.HCIPowerOperation{}, errors.New("虚拟机当前处于已关机状态，请直接执行开机")
		}
	}

	// 手动开机自动清除历史退避冷却期
	if action == "power_on" {
		m.HCIBootFailures = 0
		m.HCIBackoffUntil = nil
		m.HCILastError = ""
		_, _ = o.repo.UpsertMachine(ctx, m)
	}

	return o.dispatchPowerActionLocked(ctx, m, action, "manual", "", reason, userID)
}

func (o *Orchestrator) dispatchPowerActionLocked(
	ctx context.Context,
	m domain.Machine,
	action, triggerSource, triggerTaskID, reason, userID string,
) (domain.HCIPowerOperation, error) {
	cluster, err := o.repo.GetHCICluster(ctx, m.HCIClusterID)
	if err != nil {
		return domain.HCIPowerOperation{}, err
	}
	prov, err := o.buildProvider(cluster)
	if err != nil {
		return domain.HCIPowerOperation{}, err
	}

	now := time.Now().UTC()
	op := domain.HCIPowerOperation{
		ID:                uuid.NewString(),
		ClusterID:         cluster.ID,
		MachineCode:       m.MachineCode,
		VMID:              m.HCIVMID,
		Action:            action,
		Status:            "pending",
		TriggerSource:     triggerSource,
		TriggerTaskID:     triggerTaskID,
		Reason:            strings.TrimSpace(reason),
		RequestedByUserID: userID,
		StartedAt:         &now,
	}
	op, err = o.repo.CreateHCIPowerOperation(ctx, op)
	if err != nil {
		if errors.Is(err, store.ErrConflict) {
			return domain.HCIPowerOperation{}, errors.New("该机器已有进行中的电源操作，请稍候重试")
		}
		return domain.HCIPowerOperation{}, err
	}

	var res PowerActionResult
	switch action {
	case "power_on":
		res, err = prov.PowerOn(ctx, m.HCIVMID, op.ID)
	case "power_off":
		res, err = prov.Shutdown(ctx, m.HCIVMID, op.ID, op.Reason)
	case "force_power_off":
		res, err = prov.PowerOff(ctx, m.HCIVMID, op.ID, op.Reason)
	case "reboot":
		res, err = prov.Reboot(ctx, m.HCIVMID, op.ID, false)
	case "force_reboot":
		res, err = prov.Reboot(ctx, m.HCIVMID, op.ID, true)
	default:
		err = fmt.Errorf("不支持的电源动作: %s", action)
	}

	if err != nil {
		failAt := time.Now().UTC()
		op.Status = "failed"
		op.ErrorMessage = err.Error()
		op.CompletedAt = &failAt
		_ = o.repo.UpdateHCIPowerOperation(ctx, op)
		m.HCILastError = err.Error()
		_, _ = o.repo.UpsertMachine(ctx, m)
		return op, err
	}

	op.ProviderTaskID = res.ProviderTaskID
	doneAt := time.Now().UTC()
	switch action {
	case "power_on":
		m.HCILastBootAt = &doneAt
		m.HCIStoppedSince = nil
		m.HCILastError = ""
		if res.AlreadyInState && m.AgentStatus == "online" {
			op.Status = "succeeded"
			op.CompletedAt = &doneAt
			m.HCIPowerState = domain.HCIPowerRunning
		} else {
			op.Status = "waiting_ready"
			if res.PowerState == domain.HCIPowerRunning {
				m.HCIPowerState = domain.HCIPowerRunning
			} else {
				m.HCIPowerState = domain.HCIPowerStarting
			}
		}
	case "power_off":
		m.HCIIdleSince = nil
		if res.AlreadyInState || res.PowerState == domain.HCIPowerStopped {
			op.Status = "succeeded"
			op.CompletedAt = &doneAt
			m.HCIPowerState = domain.HCIPowerStopped
			m.HCIStoppedSince = &doneAt
		} else {
			op.Status = "graceful_stopping"
			m.HCIPowerState = domain.HCIPowerStopping
		}
	case "force_power_off":
		m.HCIIdleSince = nil
		if res.AlreadyInState || res.PowerState == domain.HCIPowerStopped {
			op.Status = "succeeded"
			op.CompletedAt = &doneAt
			m.HCIPowerState = domain.HCIPowerStopped
			m.HCIStoppedSince = &doneAt
		} else {
			op.Status = "dispatched"
			m.HCIPowerState = domain.HCIPowerStopping
		}
	case "reboot", "force_reboot":
		m.HCILastBootAt = &doneAt
		m.HCIIdleSince = nil
		op.Status = "waiting_ready"
		m.HCIPowerState = domain.HCIPowerStarting
	}
	m.HCIPowerUpdatedAt = &doneAt
	_, _ = o.repo.UpsertMachine(ctx, m)
	_ = o.repo.UpdateHCIPowerOperation(ctx, op)
	return op, nil
}

func hasMACIntersection(a, b []string) bool {
	set := make(map[string]struct{}, len(a))
	for _, mac := range a {
		if n := domain.NormalizeMACAddress(mac); n != "" {
			set[n] = struct{}{}
		}
	}
	for _, mac := range b {
		if n := domain.NormalizeMACAddress(mac); n != "" {
			if _, ok := set[n]; ok {
				return true
			}
		}
	}
	return false
}

func filterUnboundVMs(list []VMInfo, bound map[string]string) []VMInfo {
	out := make([]VMInfo, 0, len(list))
	for _, vm := range list {
		if _, used := bound[vm.VMID]; !used {
			out = append(out, vm)
		}
	}
	return out
}
