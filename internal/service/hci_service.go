package service

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"sort"
	"strings"
	"time"

	"github.com/google/uuid"

	icrypto "testx/internal/crypto"
	"testx/internal/domain"
	"testx/internal/hci"
	"testx/internal/store"
)

// HCIService 负责超融合集群配置加密管理、连通性测试、VM 绑定、电源控制与远程控制台会话编排。
type HCIService struct {
	repo         store.Store
	cipher       *icrypto.Cipher
	orchestrator *hci.Orchestrator
	consoleProxy *hci.ConsoleProxyManager
	alerts       *AlertService
	logger       *slog.Logger
}

func NewHCIService(
	repo store.Store,
	secretKey string,
	alerts *AlertService,
	interval time.Duration,
	logger *slog.Logger,
) *HCIService {
	if logger == nil {
		logger = slog.Default()
	}
	svc := &HCIService{
		repo:         repo,
		cipher:       icrypto.NewCipher(secretKey),
		consoleProxy: hci.NewConsoleProxyManager(repo, logger),
		alerts:       alerts,
		logger:       logger,
	}
	svc.orchestrator = hci.NewOrchestrator(repo, svc.decryptClusterConfig, alerts, interval, logger)
	return svc
}

func (s *HCIService) Orchestrator() *hci.Orchestrator {
	return s.orchestrator
}

func (s *HCIService) ConsoleProxy() *hci.ConsoleProxyManager {
	return s.consoleProxy
}

func (s *HCIService) decryptClusterConfig(cluster domain.HCICluster) (hci.ClusterConfig, error) {
	cfg := hci.ClusterConfig{
		Cluster:      cluster,
		ExtraHeaders: map[string]string{},
	}
	if cluster.AuthSecretCiphertext != "" && cluster.AuthSecretNonce != "" {
		plain, err := s.cipher.Decrypt(cluster.AuthSecretCiphertext, cluster.AuthSecretNonce)
		if err != nil {
			return hci.ClusterConfig{}, fmt.Errorf("解密超融合凭据失败: %w", err)
		}
		cfg.PlainAuthSecret = plain
	}
	if cluster.ExtraHeadersCiphertext != "" && cluster.ExtraHeadersNonce != "" {
		plainJSON, err := s.cipher.Decrypt(cluster.ExtraHeadersCiphertext, cluster.ExtraHeadersNonce)
		if err != nil {
			return hci.ClusterConfig{}, fmt.Errorf("解密超融合扩展请求头失败: %w", err)
		}
		_ = json.Unmarshal([]byte(plainJSON), &cfg.ExtraHeaders)
	}
	return cfg, nil
}

// HCIClusterUpsertInput 定义超融合集群创建/更新入参（更新时密钥留空默认保留原值）。
type HCIClusterUpsertInput struct {
	Name                           string
	ProviderType                   string
	BaseURL                        string
	AuthType                       string
	AuthUsername                   string
	AuthSecret                     *string
	ClearAuthSecret                bool
	AuthHeaderName                 string
	ExtraHeaders                   map[string]string
	ClearExtraHeaders              bool
	ProviderOptions                map[string]any
	VerifySSL                      *bool
	TimeoutSeconds                 *int
	Enabled                        *bool
	AutoScheduleEnabled            *bool
	Description                    string
	MaxVCPUBudget                  *int
	MaxMemoryMBBudget              *int
	MaxRunningVMs                  *int
	MinFreeVCPUReserve             *int
	MinFreeMemoryMBReserve         *int
	MaxCPUUsagePercent             *float64
	MaxConcurrentBooting           *int
	IdleShutdownMinutes            *int
	MinBootHoldMinutes             *int
	BootTimeoutSeconds             *int
	GracefulShutdownTimeoutSeconds *int
	WarmStandbyCount               *int
}

func (s *HCIService) encryptExtraHeaders(hdrs map[string]string) (string, string, []string, error) {
	clean := make(map[string]string)
	keys := make([]string, 0, len(hdrs))
	for k, v := range hdrs {
		k = strings.TrimSpace(k)
		if k == "" {
			continue
		}
		clean[k] = v
		keys = append(keys, k)
	}
	if len(clean) == 0 {
		return "", "", []string{}, nil
	}
	sort.Strings(keys)
	raw, _ := json.Marshal(clean)
	ct, nonce, err := s.cipher.Encrypt(string(raw))
	if err != nil {
		return "", "", nil, err
	}
	return ct, nonce, keys, nil
}

func defaultClusterTemplate() domain.HCICluster {
	return domain.HCICluster{
		ProviderType:                   domain.HCIProviderSangforSCP,
		AuthType:                       "sangfor_ec2",
		AuthHeaderName:                 "X-API-Key",
		ProviderOptions:                map[string]any{},
		VerifySSL:                      false,
		TimeoutSeconds:                 30,
		Enabled:                        true,
		AutoScheduleEnabled:            true,
		MinFreeVCPUReserve:             4,
		MinFreeMemoryMBReserve:         4096,
		MaxCPUUsagePercent:             85.0,
		MaxConcurrentBooting:           3,
		IdleShutdownMinutes:            10,
		MinBootHoldMinutes:             5,
		BootTimeoutSeconds:             240,
		GracefulShutdownTimeoutSeconds: 90,
		WarmStandbyCount:               0,
	}
}

func (s *HCIService) applyClusterInput(c *domain.HCICluster, in HCIClusterUpsertInput) error {
	if name := strings.TrimSpace(in.Name); name != "" {
		c.Name = name
	}
	if strings.TrimSpace(c.Name) == "" {
		return errors.New("集群名称不能为空")
	}
	if pt := strings.ToLower(strings.TrimSpace(in.ProviderType)); pt != "" {
		c.ProviderType = pt
	}
	switch c.ProviderType {
	case domain.HCIProviderSangforSCP, domain.HCIProviderGenericHTTP, domain.HCIProviderMock:
	default:
		return fmt.Errorf("不支持的驱动类型: %s", c.ProviderType)
	}
	if in.BaseURL != "" || c.ProviderType == domain.HCIProviderMock {
		c.BaseURL = strings.TrimRight(strings.TrimSpace(in.BaseURL), "/")
	}
	if c.ProviderType == domain.HCIProviderMock && c.BaseURL == "" {
		c.BaseURL = "mock://" + c.ID
	}
	if c.ProviderType != domain.HCIProviderMock && c.BaseURL == "" {
		return errors.New("集群接口地址（base_url）不能为空")
	}
	if at := strings.ToLower(strings.TrimSpace(in.AuthType)); at != "" {
		c.AuthType = at
	}
	if c.ProviderType == domain.HCIProviderMock {
		c.AuthType = "none"
	}
	if in.AuthUsername != "" {
		c.AuthUsername = strings.TrimSpace(in.AuthUsername)
	}
	if in.AuthHeaderName != "" {
		c.AuthHeaderName = strings.TrimSpace(in.AuthHeaderName)
	}
	if in.ClearAuthSecret {
		c.AuthSecretCiphertext = ""
		c.AuthSecretNonce = ""
	} else if in.AuthSecret != nil && strings.TrimSpace(*in.AuthSecret) != "" {
		ct, nonce, err := s.cipher.Encrypt(strings.TrimSpace(*in.AuthSecret))
		if err != nil {
			return fmt.Errorf("加密超融合密钥失败: %w", err)
		}
		c.AuthSecretCiphertext = ct
		c.AuthSecretNonce = nonce
	}
	c.HasAuthSecret = c.AuthSecretCiphertext != ""

	if in.ClearExtraHeaders {
		c.ExtraHeadersCiphertext = ""
		c.ExtraHeadersNonce = ""
		c.ExtraHeaderKeys = []string{}
	} else if len(in.ExtraHeaders) > 0 {
		ct, nonce, keys, err := s.encryptExtraHeaders(in.ExtraHeaders)
		if err != nil {
			return fmt.Errorf("加密附加请求头失败: %w", err)
		}
		c.ExtraHeadersCiphertext = ct
		c.ExtraHeadersNonce = nonce
		c.ExtraHeaderKeys = keys
	}

	if in.ProviderOptions != nil {
		c.ProviderOptions = in.ProviderOptions
	}
	if in.VerifySSL != nil {
		c.VerifySSL = *in.VerifySSL
	}
	if in.TimeoutSeconds != nil && *in.TimeoutSeconds > 0 {
		c.TimeoutSeconds = *in.TimeoutSeconds
	}
	if in.Enabled != nil {
		c.Enabled = *in.Enabled
	}
	if in.AutoScheduleEnabled != nil {
		c.AutoScheduleEnabled = *in.AutoScheduleEnabled
	}
	c.Description = strings.TrimSpace(in.Description)

	c.MaxVCPUBudget = positiveIntPtr(in.MaxVCPUBudget)
	c.MaxMemoryMBBudget = positiveIntPtr(in.MaxMemoryMBBudget)
	c.MaxRunningVMs = positiveIntPtr(in.MaxRunningVMs)
	if in.MinFreeVCPUReserve != nil && *in.MinFreeVCPUReserve >= 0 {
		c.MinFreeVCPUReserve = *in.MinFreeVCPUReserve
	}
	if in.MinFreeMemoryMBReserve != nil && *in.MinFreeMemoryMBReserve >= 0 {
		c.MinFreeMemoryMBReserve = *in.MinFreeMemoryMBReserve
	}
	if in.MaxCPUUsagePercent != nil && *in.MaxCPUUsagePercent > 0 {
		c.MaxCPUUsagePercent = *in.MaxCPUUsagePercent
	}
	if in.MaxConcurrentBooting != nil && *in.MaxConcurrentBooting >= 1 {
		c.MaxConcurrentBooting = *in.MaxConcurrentBooting
	}
	if in.IdleShutdownMinutes != nil && *in.IdleShutdownMinutes >= 0 {
		c.IdleShutdownMinutes = *in.IdleShutdownMinutes
	}
	if in.MinBootHoldMinutes != nil && *in.MinBootHoldMinutes >= 0 {
		c.MinBootHoldMinutes = *in.MinBootHoldMinutes
	}
	if in.BootTimeoutSeconds != nil && *in.BootTimeoutSeconds >= 30 {
		c.BootTimeoutSeconds = *in.BootTimeoutSeconds
	}
	if in.GracefulShutdownTimeoutSeconds != nil && *in.GracefulShutdownTimeoutSeconds >= 15 {
		c.GracefulShutdownTimeoutSeconds = *in.GracefulShutdownTimeoutSeconds
	}
	if in.WarmStandbyCount != nil && *in.WarmStandbyCount >= 0 {
		c.WarmStandbyCount = *in.WarmStandbyCount
	}
	return nil
}

func positiveIntPtr(v *int) *int {
	if v == nil || *v <= 0 {
		return nil
	}
	cp := *v
	return &cp
}

func (s *HCIService) CreateCluster(ctx context.Context, in HCIClusterUpsertInput) (domain.HCICluster, error) {
	c := defaultClusterTemplate()
	c.ID = uuid.NewString()
	if err := s.applyClusterInput(&c, in); err != nil {
		return domain.HCICluster{}, err
	}
	return s.repo.CreateHCICluster(ctx, c)
}

func (s *HCIService) UpdateCluster(ctx context.Context, id string, in HCIClusterUpsertInput) (domain.HCICluster, error) {
	c, err := s.repo.GetHCICluster(ctx, id)
	if err != nil {
		return domain.HCICluster{}, err
	}
	if err := s.applyClusterInput(&c, in); err != nil {
		return domain.HCICluster{}, err
	}
	hci.ResetSangforSCPCaches()
	return s.repo.UpdateHCICluster(ctx, c)
}

func (s *HCIService) GetCluster(ctx context.Context, id string) (domain.HCICluster, error) {
	return s.repo.GetHCICluster(ctx, id)
}

func (s *HCIService) ListClusters(ctx context.Context) ([]domain.HCICluster, error) {
	return s.repo.ListHCIClusters(ctx)
}

func (s *HCIService) DeleteCluster(ctx context.Context, id string, force bool) error {
	if _, err := s.repo.GetHCICluster(ctx, id); err != nil {
		return err
	}
	machines, _ := s.repo.ListMachines(ctx)
	boundCount := 0
	for _, m := range machines {
		if m.HCIClusterID == id {
			boundCount++
		}
	}
	if boundCount > 0 && !force {
		return fmt.Errorf("该集群仍绑定 %d 台测试机，请先解绑或勾选强制删除", boundCount)
	}
	for _, m := range machines {
		if m.HCIClusterID == id {
			m.HCIClusterID = ""
			m.HCIVMID = ""
			m.HCIVMName = ""
			m.HCIPowerPolicy = domain.HCIPolicyUnmanaged
			m.HCIPowerState = domain.HCIPowerUnknown
			_, _ = s.repo.UpsertMachine(ctx, m)
		}
	}
	return s.repo.DeleteHCICluster(ctx, id)
}

func (s *HCIService) TestCluster(ctx context.Context, id string) (hci.ClusterHealth, *domain.HCICapacitySnapshot, error) {
	cluster, err := s.repo.GetHCICluster(ctx, id)
	if err != nil {
		return hci.ClusterHealth{}, nil, err
	}
	cfg, err := s.decryptClusterConfig(cluster)
	if err != nil {
		return hci.ClusterHealth{}, nil, err
	}
	prov, err := hci.BuildProvider(cfg)
	if err != nil {
		return hci.ClusterHealth{}, nil, err
	}
	health, err := prov.Health(ctx)
	if err != nil {
		cluster.LastError = err.Error()
		_, _ = s.repo.UpdateHCICluster(ctx, cluster)
		return hci.ClusterHealth{}, nil, err
	}
	var capPtr *domain.HCICapacitySnapshot
	if capSnap, cErr := prov.GetCapacity(ctx); cErr == nil {
		capPtr = &capSnap
		cluster.LastCapacitySnapshot = capPtr
	}
	now := time.Now().UTC()
	cluster.LastSyncedAt = &now
	cluster.LastError = ""
	_, _ = s.repo.UpdateHCICluster(ctx, cluster)
	return health, capPtr, nil
}

func (s *HCIService) GetClusterCapacity(ctx context.Context, id string, refresh bool) (domain.HCICapacitySnapshot, error) {
	cluster, err := s.repo.GetHCICluster(ctx, id)
	if err != nil {
		return domain.HCICapacitySnapshot{}, err
	}
	if !refresh && cluster.LastCapacitySnapshot != nil {
		return *cluster.LastCapacitySnapshot, nil
	}
	cfg, err := s.decryptClusterConfig(cluster)
	if err != nil {
		return domain.HCICapacitySnapshot{}, err
	}
	prov, err := hci.BuildProvider(cfg)
	if err != nil {
		return domain.HCICapacitySnapshot{}, err
	}
	capSnap, err := prov.GetCapacity(ctx)
	if err != nil {
		return domain.HCICapacitySnapshot{}, err
	}
	now := time.Now().UTC()
	cluster.LastCapacitySnapshot = &capSnap
	cluster.LastSyncedAt = &now
	cluster.LastError = ""
	_, _ = s.repo.UpdateHCICluster(ctx, cluster)
	return capSnap, nil
}

func (s *HCIService) ListClusterGroups(ctx context.Context, id string) ([]hci.ServerGroup, error) {
	cluster, err := s.repo.GetHCICluster(ctx, id)
	if err != nil {
		return nil, err
	}
	cfg, err := s.decryptClusterConfig(cluster)
	if err != nil {
		return nil, err
	}
	prov, err := hci.BuildProvider(cfg)
	if err != nil {
		return nil, err
	}
	return prov.ListGroups(ctx)
}

// ClusterVMItem 在超融合 VM 信息上附加平台内已绑定的机器标识。
type ClusterVMItem struct {
	hci.VMInfo
	BoundMachineCode string `json:"bound_machine_code,omitempty"`
	BoundMachineName string `json:"bound_machine_name,omitempty"`
}

func (s *HCIService) ListClusterVMs(ctx context.Context, id string) ([]ClusterVMItem, error) {
	cluster, err := s.repo.GetHCICluster(ctx, id)
	if err != nil {
		return nil, err
	}
	cfg, err := s.decryptClusterConfig(cluster)
	if err != nil {
		return nil, err
	}
	prov, err := hci.BuildProvider(cfg)
	if err != nil {
		return nil, err
	}
	vms, err := prov.ListVMs(ctx)
	if err != nil {
		return nil, err
	}
	machines, _ := s.repo.ListMachines(ctx)
	boundByVM := make(map[string]domain.Machine)
	for _, m := range machines {
		if m.HCIClusterID == id && m.HCIVMID != "" {
			boundByVM[m.HCIVMID] = m
		}
	}
	out := make([]ClusterVMItem, 0, len(vms))
	for _, vm := range vms {
		item := ClusterVMItem{VMInfo: vm}
		if m, ok := boundByVM[vm.VMID]; ok {
			item.BoundMachineCode = m.MachineCode
			item.BoundMachineName = m.DisplayName()
		}
		out = append(out, item)
	}
	return out, nil
}

func (s *HCIService) SyncCluster(ctx context.Context, id string, autoBind bool) (hci.SyncResult, error) {
	return s.orchestrator.SyncCluster(ctx, id, autoBind)
}

func (s *HCIService) PreviewReconcile(ctx context.Context, id string) (hci.ReconcilePreviewResult, error) {
	return s.orchestrator.ReconcileCluster(ctx, id, true)
}

func (s *HCIService) ReconcileCluster(ctx context.Context, id string) (hci.ReconcilePreviewResult, error) {
	return s.orchestrator.ReconcileCluster(ctx, id, false)
}

func (s *HCIService) ListPowerOperations(ctx context.Context, clusterID string, limit int) ([]domain.HCIPowerOperation, error) {
	return s.repo.ListHCIPowerOperations(ctx, clusterID, limit)
}

// MachineHCIBindingInput 描述单机绑定/解绑超融合 VM 与电源策略入参。
type MachineHCIBindingInput struct {
	ClusterID   string
	VMID        string
	VMName      string
	PowerPolicy string
	VCPU        int
	MemoryMB    int
}

func (s *HCIService) UpdateMachineHCIBinding(ctx context.Context, machineCode string, in MachineHCIBindingInput) (domain.Machine, error) {
	m, err := s.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return domain.Machine{}, err
	}
	clusterID := strings.TrimSpace(in.ClusterID)
	vmID := strings.TrimSpace(in.VMID)
	if clusterID == "" || vmID == "" {
		// 解绑超融合
		m.HCIClusterID = ""
		m.HCIVMID = ""
		m.HCIVMName = ""
		m.HCIPowerPolicy = domain.HCIPolicyUnmanaged
		m.HCIPowerState = domain.HCIPowerUnknown
		m.HCILastError = ""
		m.HCIBootFailures = 0
		m.HCIBackoffUntil = nil
		return s.repo.UpsertMachine(ctx, m)
	}

	cluster, err := s.repo.GetHCICluster(ctx, clusterID)
	if err != nil {
		return domain.Machine{}, errors.New("所选超融合集群不存在")
	}

	// 检查该 VM 是否已被同集群另一台机器绑定
	if all, lErr := s.repo.ListMachines(ctx); lErr == nil {
		for _, other := range all {
			if other.MachineCode != machineCode && other.HCIClusterID == clusterID && other.HCIVMID == vmID {
				return domain.Machine{}, fmt.Errorf("虚拟机 %s 已被机器 %s 绑定", vmID, other.DisplayName())
			}
		}
	}

	policy := strings.ToLower(strings.TrimSpace(in.PowerPolicy))
	if policy == "" {
		policy = domain.HCIPolicyElastic
	}
	if !domain.ValidHCIPowerPolicy(policy) {
		return domain.Machine{}, fmt.Errorf("不支持的电源策略: %s", policy)
	}

	m.HCIClusterID = cluster.ID
	m.HCIVMID = vmID
	m.HCIVMName = strings.TrimSpace(in.VMName)
	m.HCIPowerPolicy = policy
	if in.VCPU > 0 {
		m.HCIVCPU = in.VCPU
	}
	if in.MemoryMB > 0 {
		m.HCIMemoryMB = in.MemoryMB
	}

	// 尝试实时拉取一次 VM 规格与电源态
	if cfg, cErr := s.decryptClusterConfig(cluster); cErr == nil {
		if prov, pErr := hci.BuildProvider(cfg); pErr == nil {
			if vm, vErr := prov.GetVM(ctx, vmID); vErr == nil {
				now := time.Now().UTC()
				m.HCIVMName = vm.Name
				if vm.VCPU > 0 {
					m.HCIVCPU = vm.VCPU
				}
				if vm.MemoryMB > 0 {
					m.HCIMemoryMB = vm.MemoryMB
				}
				m.HCIPowerState = vm.PowerState
				m.HCIPowerUpdatedAt = &now
			}
		}
	}
	if m.HCIPowerState == "" || m.HCIPowerState == domain.HCIPowerUnknown {
		if m.AgentStatus == "online" {
			m.HCIPowerState = domain.HCIPowerRunning
		}
	}
	saved, err := s.repo.UpsertMachine(ctx, m)
	if err == nil {
		saved.HCIClusterName = cluster.Name
	}
	return saved, err
}

func (s *HCIService) PowerOnMachine(ctx context.Context, machineCode, reason, userID string) (domain.HCIPowerOperation, error) {
	if strings.TrimSpace(reason) == "" {
		reason = "管理员手动开机"
	}
	return s.orchestrator.DispatchManualPower(ctx, machineCode, "power_on", reason, userID)
}

func (s *HCIService) PowerOffMachine(ctx context.Context, machineCode string, force bool, reason, userID string) (domain.HCIPowerOperation, error) {
	action := "power_off"
	if force {
		action = "force_power_off"
	}
	if strings.TrimSpace(reason) == "" {
		if force {
			reason = "管理员手动强制断电"
		} else {
			reason = "管理员手动优雅关机"
		}
	}
	return s.orchestrator.DispatchManualPower(ctx, machineCode, action, reason, userID)
}

func (s *HCIService) RebootMachine(ctx context.Context, machineCode string, force bool, reason, userID string) (domain.HCIPowerOperation, error) {
	action := "reboot"
	if force {
		action = "force_reboot"
	}
	if strings.TrimSpace(reason) == "" {
		if force {
			reason = "管理员手动强制重启"
		} else {
			reason = "管理员手动优雅重启"
		}
	}
	return s.orchestrator.DispatchManualPower(ctx, machineCode, action, reason, userID)
}

// CreateConsoleResult 返回打开同源远程控制台的完整状态（若关机且 auto_wake=true 则先返回 waking 状态）。
type CreateConsoleResult struct {
	Status          string `json:"status"` // ready / waking
	SessionID       string `json:"session_id,omitempty"`
	ProxyURL        string `json:"proxy_url,omitempty"`
	Protocol        string `json:"protocol,omitempty"`
	ConsoleType     string `json:"console_type,omitempty"`
	ReadOnly        bool   `json:"read_only"`
	AutoReadOnly    bool   `json:"auto_read_only"`
	IsMock          bool   `json:"is_mock,omitempty"`
	MachineCode     string `json:"machine_code"`
	MachineName     string `json:"machine_name"`
	PowerState      string `json:"power_state"`
	ExecutionStatus string `json:"execution_status"`
	PowerOpID       string `json:"power_operation_id,omitempty"`
	Message         string `json:"message,omitempty"`
}

// OpenMachineConsole 创建同源 noVNC 代理会话；若 VM 关机且 autoWake=true 自动触发开机并返回 waking。
func (s *HCIService) OpenMachineConsole(ctx context.Context, machineCode, userID string, autoWake bool, readOnly *bool) (CreateConsoleResult, error) {
	m, err := s.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return CreateConsoleResult{}, err
	}
	if !m.IsHCIManaged() {
		return CreateConsoleResult{}, errors.New("该机器尚未绑定超融合虚拟机，无法打开远程控制台")
	}
	cluster, err := s.repo.GetHCICluster(ctx, m.HCIClusterID)
	if err != nil {
		return CreateConsoleResult{}, errors.New("关联的超融合集群不存在")
	}

	// 判断是否正在执行测试任务：默认自动开启观摩只读模式
	hasTaskRunning := m.ExecutionStatus == "running" || m.ExecutionStatus == "preparing" || m.CurrentTaskID != ""
	if !hasTaskRunning {
		if allocs, aErr := s.repo.ListActiveAllocations(ctx); aErr == nil {
			for _, a := range allocs {
				if a.MachineCode == machineCode {
					hasTaskRunning = true
					break
				}
			}
		}
	}
	effectiveRO := hasTaskRunning
	if readOnly != nil {
		effectiveRO = *readOnly
	}

	cfg, err := s.decryptClusterConfig(cluster)
	if err != nil {
		return CreateConsoleResult{}, err
	}
	prov, err := hci.BuildProvider(cfg)
	if err != nil {
		return CreateConsoleResult{}, err
	}

	// 先核对实时电源态
	powerState := m.HCIPowerState
	if vm, vErr := prov.GetVM(ctx, m.HCIVMID); vErr == nil {
		powerState = vm.PowerState
		now := time.Now().UTC()
		m.HCIPowerState = vm.PowerState
		m.HCIPowerUpdatedAt = &now
		_, _ = s.repo.UpsertMachine(ctx, m)
	}

	if powerState == domain.HCIPowerStopped || powerState == domain.HCIPowerStopping {
		if !autoWake {
			return CreateConsoleResult{}, errors.New("虚拟机处于关机状态，请先开机或开启自动唤醒")
		}
		op, pErr := s.PowerOnMachine(ctx, machineCode, "打开远程控制台自动唤醒虚拟机", userID)
		if pErr != nil && !strings.Contains(pErr.Error(), "已有进行中") {
			return CreateConsoleResult{}, pErr
		}
		return CreateConsoleResult{
			Status:          "waking",
			ReadOnly:        effectiveRO,
			AutoReadOnly:    hasTaskRunning,
			MachineCode:     m.MachineCode,
			MachineName:     m.DisplayName(),
			PowerState:      domain.HCIPowerStarting,
			ExecutionStatus: m.ExecutionStatus,
			PowerOpID:       op.ID,
			Message:         "虚拟机已关机，正在自动拉起开机...",
		}, nil
	}
	if powerState == domain.HCIPowerStarting {
		return CreateConsoleResult{
			Status:          "waking",
			ReadOnly:        effectiveRO,
			AutoReadOnly:    hasTaskRunning,
			MachineCode:     m.MachineCode,
			MachineName:     m.DisplayName(),
			PowerState:      domain.HCIPowerStarting,
			ExecutionStatus: m.ExecutionStatus,
			Message:         "虚拟机正在开机中，请稍候...",
		}, nil
	}

	cs, err := prov.GetConsole(ctx, m.HCIVMID)
	if err != nil {
		return CreateConsoleResult{}, err
	}
	sess, err := s.consoleProxy.CreateSession(ctx, m, cluster, cs, userID, effectiveRO)
	if err != nil {
		return CreateConsoleResult{}, err
	}
	return CreateConsoleResult{
		Status:          "ready",
		SessionID:       sess.SessionID,
		ProxyURL:        sess.EntryProxyURL(),
		Protocol:        sess.Protocol,
		ConsoleType:     sess.ConsoleType,
		ReadOnly:        sess.ReadOnly,
		AutoReadOnly:    hasTaskRunning,
		IsMock:          sess.IsMock,
		MachineCode:     m.MachineCode,
		MachineName:     m.DisplayName(),
		PowerState:      powerState,
		ExecutionStatus: m.ExecutionStatus,
	}, nil
}
