package hci

import (
	"context"
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"

	"testx/internal/domain"
)

type mockClusterState struct {
	mu            sync.RWMutex
	totalVCPU     int
	totalMemoryMB int
	maxHostVCPU   int
	maxHostMemMB  int
	vms           map[string]*VMInfo
	groups        []ServerGroup
}

var (
	mockClustersMu sync.Mutex
	mockClusters   = make(map[string]*mockClusterState)
)

// ResetMockClusters 清空进程内 Mock 集群状态（供单元测试隔离使用）。
func ResetMockClusters() {
	mockClustersMu.Lock()
	defer mockClustersMu.Unlock()
	mockClusters = make(map[string]*mockClusterState)
}

func getOrCreateMockState(key string) *mockClusterState {
	mockClustersMu.Lock()
	defer mockClustersMu.Unlock()
	if st, ok := mockClusters[key]; ok {
		return st
	}
	vms := map[string]*VMInfo{
		"vm-win10-01": {
			VMID: "vm-win10-01", Name: "win10-pool-01", PowerState: domain.HCIPowerRunning,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.1.11"}, MACAddresses: []string{"52:54:00:10:01:01"},
			Hostname: "win10-pool-01", OSFamily: "Win10", HostName: "hci-host-01", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-win10-02": {
			VMID: "vm-win10-02", Name: "win10-pool-02", PowerState: domain.HCIPowerRunning,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.1.12"}, MACAddresses: []string{"52:54:00:10:01:02"},
			Hostname: "win10-pool-02", OSFamily: "Win10", HostName: "hci-host-01", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-win10-03": {
			VMID: "vm-win10-03", Name: "win10-pool-03", PowerState: domain.HCIPowerRunning,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.1.13"}, MACAddresses: []string{"52:54:00:10:01:03"},
			Hostname: "win10-pool-03", OSFamily: "Win10", HostName: "hci-host-02", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-win10-04": {
			VMID: "vm-win10-04", Name: "win10-pool-04", PowerState: domain.HCIPowerRunning,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.1.14"}, MACAddresses: []string{"52:54:00:10:01:04"},
			Hostname: "win10-pool-04", OSFamily: "Win10", HostName: "hci-host-02", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-kylin-01": {
			VMID: "vm-kylin-01", Name: "kylin-x86-pool-01", PowerState: domain.HCIPowerStopped,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.2.11"}, MACAddresses: []string{"52:54:00:20:02:01"},
			Hostname: "kylin-x86-pool-01", OSFamily: "麒麟(x86)", HostName: "hci-host-01", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-kylin-02": {
			VMID: "vm-kylin-02", Name: "kylin-x86-pool-02", PowerState: domain.HCIPowerStopped,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.2.12"}, MACAddresses: []string{"52:54:00:20:02:02"},
			Hostname: "kylin-x86-pool-02", OSFamily: "麒麟(x86)", HostName: "hci-host-01", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-kylin-03": {
			VMID: "vm-kylin-03", Name: "kylin-x86-pool-03", PowerState: domain.HCIPowerStopped,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.2.13"}, MACAddresses: []string{"52:54:00:20:02:03"},
			Hostname: "kylin-x86-pool-03", OSFamily: "麒麟(x86)", HostName: "hci-host-02", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
		"vm-kylin-04": {
			VMID: "vm-kylin-04", Name: "kylin-x86-pool-04", PowerState: domain.HCIPowerStopped,
			VCPU: 4, MemoryMB: 8192, IPAddresses: []string{"10.10.2.14"}, MACAddresses: []string{"52:54:00:20:02:04"},
			Hostname: "kylin-x86-pool-04", OSFamily: "麒麟(x86)", HostName: "hci-host-02", GroupID: "grp-autotest", GroupName: "自动化测试",
		},
	}
	st := &mockClusterState{
		totalVCPU:     24,
		totalMemoryMB: 65536,
		maxHostVCPU:   32,
		maxHostMemMB:  131072,
		vms:           vms,
		groups: []ServerGroup{
			{ID: "grp-root", Name: "默认根分组", Path: "/默认根分组", AZID: "az-mock-1", VMCount: 8},
			{ID: "grp-autotest", Name: "自动化测试", ParentID: "grp-root", Path: "/默认根分组/自动化测试", AZID: "az-mock-1", VMCount: 8},
		},
	}
	mockClusters[key] = st
	return st
}

// MockProvider 提供进程内超融合演练集群，支持自定义总核数、VM 列表与电源态切换。
type MockProvider struct {
	clusterID string
	name      string
	key       string
	options   map[string]any
	state     *mockClusterState
}

func NewMockProvider(cfg ClusterConfig) *MockProvider {
	key := strings.TrimSpace(cfg.Cluster.BaseURL)
	if key == "" {
		key = "mock://" + cfg.Cluster.ID
	}
	st := getOrCreateMockState(key)
	// 允许通过 provider_options 覆盖 mock 集群总核数/内存便于单测验证容量不足置换场景
	if opts := cfg.Cluster.ProviderOptions; len(opts) > 0 {
		st.mu.Lock()
		if v, ok := asInt(opts["mock_total_vcpu"]); ok && v > 0 {
			st.totalVCPU = v
		}
		if v, ok := asInt(opts["mock_total_memory_mb"]); ok && v > 0 {
			st.totalMemoryMB = v
		}
		st.mu.Unlock()
	}
	return &MockProvider{
		clusterID: cfg.Cluster.ID,
		name:      cfg.Cluster.Name,
		key:       key,
		options:   cfg.Cluster.ProviderOptions,
		state:     st,
	}
}

// SetMockVM 允许测试代码注入或覆盖 Mock 集群内的虚拟机记录。
func SetMockVM(baseURL string, vm VMInfo) {
	st := getOrCreateMockState(baseURL)
	st.mu.Lock()
	defer st.mu.Unlock()
	cp := vm
	st.vms[vm.VMID] = &cp
}

// DeleteMockVM 允许测试代码模拟外部超融合侧删除虚拟机。
func DeleteMockVM(baseURL, vmID string) {
	st := getOrCreateMockState(baseURL)
	st.mu.Lock()
	defer st.mu.Unlock()
	delete(st.vms, vmID)
}

func (p *MockProvider) Health(_ context.Context) (ClusterHealth, error) {
	return ClusterHealth{
		Status:          "ok",
		ClusterName:     p.name,
		ProviderVersion: "mock-1.0",
		Message:         "Mock 超融合演练集群连通正常",
	}, nil
}

func (p *MockProvider) GetCapacity(_ context.Context) (domain.HCICapacitySnapshot, error) {
	p.state.mu.RLock()
	defer p.state.mu.RUnlock()
	var allocVCPU, allocMem, runningCount int
	for _, vm := range p.state.vms {
		if vm.PowerState == domain.HCIPowerRunning || vm.PowerState == domain.HCIPowerStarting {
			allocVCPU += vm.VCPU
			allocMem += vm.MemoryMB
			runningCount++
		}
	}
	availVCPU := p.state.totalVCPU - allocVCPU
	if availVCPU < 0 {
		availVCPU = 0
	}
	availMem := p.state.totalMemoryMB - allocMem
	if availMem < 0 {
		availMem = 0
	}
	cpuPct := 0.0
	if p.state.totalVCPU > 0 {
		cpuPct = float64(allocVCPU) / float64(p.state.totalVCPU) * 100.0 * 0.72
	}
	memPct := 0.0
	if p.state.totalMemoryMB > 0 {
		memPct = float64(allocMem) / float64(p.state.totalMemoryMB) * 100.0 * 0.80
	}
	now := time.Now().UTC()
	return domain.HCICapacitySnapshot{
		TotalVCPU:          p.state.totalVCPU,
		AllocatedVCPU:      allocVCPU,
		AvailableVCPU:      availVCPU,
		TotalMemoryMB:      p.state.totalMemoryMB,
		AllocatedMemoryMB:  allocMem,
		AvailableMemoryMB:  availMem,
		CPUUsagePercent:    &cpuPct,
		MemoryUsagePercent: &memPct,
		RunningVMCount:     runningCount,
		MaxHostVCPU:        p.state.maxHostVCPU,
		MaxHostMemoryMB:    p.state.maxHostMemMB,
		SampledAt:          &now,
	}, nil
}

func (p *MockProvider) ListGroups(_ context.Context) ([]ServerGroup, error) {
	p.state.mu.RLock()
	defer p.state.mu.RUnlock()
	out := make([]ServerGroup, len(p.state.groups))
	copy(out, p.state.groups)
	return out, nil
}

func (p *MockProvider) ListVMs(_ context.Context) ([]VMInfo, error) {
	p.state.mu.RLock()
	defer p.state.mu.RUnlock()
	groupFilter := strings.TrimSpace(OptionString(p.options, "group_id"))
	groupNameFilter := strings.TrimSpace(OptionString(p.options, "group_name"))
	out := make([]VMInfo, 0, len(p.state.vms))
	for _, vm := range p.state.vms {
		if groupFilter != "" && vm.GroupID != groupFilter {
			continue
		}
		if groupNameFilter != "" && !strings.EqualFold(vm.GroupName, groupNameFilter) {
			continue
		}
		out = append(out, *vm)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].VMID < out[j].VMID })
	return out, nil
}

func (p *MockProvider) GetVM(_ context.Context, vmID string) (VMInfo, error) {
	p.state.mu.RLock()
	defer p.state.mu.RUnlock()
	vm, ok := p.state.vms[vmID]
	if !ok {
		return VMInfo{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: fmt.Sprintf("Mock VM 不存在: %s", vmID)}
	}
	return *vm, nil
}

func (p *MockProvider) PowerOn(_ context.Context, vmID, requestID string) (PowerActionResult, error) {
	p.state.mu.Lock()
	defer p.state.mu.Unlock()
	vm, ok := p.state.vms[vmID]
	if !ok {
		return PowerActionResult{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: "Mock VM 不存在: " + vmID}
	}
	if vm.PowerState == domain.HCIPowerRunning {
		return PowerActionResult{Accepted: true, AlreadyInState: true, PowerState: domain.HCIPowerRunning}, nil
	}
	vm.PowerState = domain.HCIPowerRunning
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerRunning,
		ProviderTaskID: "mock-on-" + requestID,
	}, nil
}

func (p *MockProvider) Shutdown(_ context.Context, vmID, requestID, _ string) (PowerActionResult, error) {
	p.state.mu.Lock()
	defer p.state.mu.Unlock()
	vm, ok := p.state.vms[vmID]
	if !ok {
		return PowerActionResult{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: "Mock VM 不存在: " + vmID}
	}
	if vm.PowerState == domain.HCIPowerStopped {
		return PowerActionResult{Accepted: true, AlreadyInState: true, PowerState: domain.HCIPowerStopped}, nil
	}
	// 支持通过 provider_options.mock_hang_graceful_shutdown=true 测试超时升级强断电逻辑
	if OptionBool(p.options, "mock_hang_graceful_shutdown", false) {
		vm.PowerState = domain.HCIPowerStopping
		return PowerActionResult{
			Accepted:       true,
			PowerState:     domain.HCIPowerStopping,
			ProviderTaskID: "mock-hang-off-" + requestID,
		}, nil
	}
	vm.PowerState = domain.HCIPowerStopped
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerStopped,
		ProviderTaskID: "mock-off-" + requestID,
	}, nil
}

func (p *MockProvider) PowerOff(_ context.Context, vmID, requestID, _ string) (PowerActionResult, error) {
	p.state.mu.Lock()
	defer p.state.mu.Unlock()
	vm, ok := p.state.vms[vmID]
	if !ok {
		return PowerActionResult{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: "Mock VM 不存在: " + vmID}
	}
	if vm.PowerState == domain.HCIPowerStopped {
		return PowerActionResult{Accepted: true, AlreadyInState: true, PowerState: domain.HCIPowerStopped}, nil
	}
	vm.PowerState = domain.HCIPowerStopped
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerStopped,
		ProviderTaskID: "mock-force-off-" + requestID,
	}, nil
}

func (p *MockProvider) Reboot(_ context.Context, vmID, requestID string, _ bool) (PowerActionResult, error) {
	p.state.mu.Lock()
	defer p.state.mu.Unlock()
	vm, ok := p.state.vms[vmID]
	if !ok {
		return PowerActionResult{}, &ProviderError{Kind: ErrKindNotFound, StatusCode: 404, Message: "Mock VM 不存在: " + vmID}
	}
	vm.PowerState = domain.HCIPowerRunning
	return PowerActionResult{
		Accepted:       true,
		PowerState:     domain.HCIPowerRunning,
		ProviderTaskID: "mock-reboot-" + requestID,
	}, nil
}

func (p *MockProvider) GetTask(_ context.Context, providerTaskID string) (*ProviderTaskStatus, error) {
	if strings.HasPrefix(providerTaskID, "mock-hang-off-") {
		return &ProviderTaskStatus{TaskID: providerTaskID, Status: "running", Message: "mock graceful hanging"}, nil
	}
	return &ProviderTaskStatus{TaskID: providerTaskID, Status: "succeeded"}, nil
}

func (p *MockProvider) GetConsole(_ context.Context, vmID string) (ConsoleSession, error) {
	vm, err := p.GetVM(context.Background(), vmID)
	if err != nil {
		return ConsoleSession{}, err
	}
	if vm.PowerState != domain.HCIPowerRunning {
		return ConsoleSession{}, &ProviderError{Kind: ErrKindPermanent, StatusCode: 409, Message: "虚拟机未处于开机状态，无法打开控制台"}
	}
	return ConsoleSession{
		URL:         "mock-console://" + vm.VMID,
		Protocol:    "vnc",
		ConsoleType: "novnc",
		ExpiresIn:   3600,
	}, nil
}

func asInt(v any) (int, bool) {
	switch n := v.(type) {
	case int:
		return n, true
	case int64:
		return int(n), true
	case float64:
		return int(n), true
	default:
		return 0, false
	}
}
