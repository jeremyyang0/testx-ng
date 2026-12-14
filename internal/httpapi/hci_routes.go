package httpapi

import (
	"context"
	"errors"
	"net/http"
	"strings"

	"github.com/danielgtaylor/huma/v2"
	"github.com/go-chi/chi/v5"

	"testx/internal/domain"
	"testx/internal/hci"
	"testx/internal/service"
	"testx/internal/store"
)

type hciProviderTypesOutput struct {
	Body struct {
		Items []hci.ProviderTypeOption `json:"items"`
	}
}

type hciClusterListOutput struct {
	Body struct {
		Items []domain.HCICluster `json:"items"`
	}
}

type hciClusterDetailOutput struct {
	Body domain.HCICluster
}

type hciClusterIDInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
}

type hciClusterDeleteInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
	Force     bool   `query:"force" default:"false"`
}

type hciClusterBody struct {
	Name                           string            `json:"name" minLength:"1"`
	ProviderType                   string            `json:"provider_type,omitempty" required:"false"`
	BaseURL                        string            `json:"base_url,omitempty" required:"false"`
	AuthType                       string            `json:"auth_type,omitempty" required:"false"`
	AuthUsername                   string            `json:"auth_username,omitempty" required:"false"`
	AuthSecret                     *string           `json:"auth_secret,omitempty" required:"false"`
	ClearAuthSecret                bool              `json:"clear_auth_secret,omitempty" required:"false"`
	AuthHeaderName                 string            `json:"auth_header_name,omitempty" required:"false"`
	ExtraHeaders                   map[string]string `json:"extra_headers,omitempty" required:"false"`
	ClearExtraHeaders              bool              `json:"clear_extra_headers,omitempty" required:"false"`
	ProviderOptions                map[string]any    `json:"provider_options,omitempty" required:"false"`
	VerifySSL                      *bool             `json:"verify_ssl,omitempty" required:"false"`
	TimeoutSeconds                 *int              `json:"timeout_seconds,omitempty" required:"false"`
	Enabled                        *bool             `json:"enabled,omitempty" required:"false"`
	AutoScheduleEnabled            *bool             `json:"auto_schedule_enabled,omitempty" required:"false"`
	Description                    string            `json:"description,omitempty" required:"false"`
	MaxVCPUBudget                  *int              `json:"max_vcpu_budget,omitempty" required:"false"`
	MaxMemoryMBBudget              *int              `json:"max_memory_mb_budget,omitempty" required:"false"`
	MaxRunningVMs                  *int              `json:"max_running_vms,omitempty" required:"false"`
	MinFreeVCPUReserve             *int              `json:"min_free_vcpu_reserve,omitempty" required:"false"`
	MinFreeMemoryMBReserve         *int              `json:"min_free_memory_mb_reserve,omitempty" required:"false"`
	MaxCPUUsagePercent             *float64          `json:"max_cpu_usage_percent,omitempty" required:"false"`
	MaxConcurrentBooting           *int              `json:"max_concurrent_booting,omitempty" required:"false"`
	IdleShutdownMinutes            *int              `json:"idle_shutdown_minutes,omitempty" required:"false"`
	MinBootHoldMinutes             *int              `json:"min_boot_hold_minutes,omitempty" required:"false"`
	BootTimeoutSeconds             *int              `json:"boot_timeout_seconds,omitempty" required:"false"`
	GracefulShutdownTimeoutSeconds *int              `json:"graceful_shutdown_timeout_seconds,omitempty" required:"false"`
	WarmStandbyCount               *int              `json:"warm_standby_count,omitempty" required:"false"`
}

func (b hciClusterBody) toServiceInput() service.HCIClusterUpsertInput {
	return service.HCIClusterUpsertInput{
		Name:                           b.Name,
		ProviderType:                   b.ProviderType,
		BaseURL:                        b.BaseURL,
		AuthType:                       b.AuthType,
		AuthUsername:                   b.AuthUsername,
		AuthSecret:                     b.AuthSecret,
		ClearAuthSecret:                b.ClearAuthSecret,
		AuthHeaderName:                 b.AuthHeaderName,
		ExtraHeaders:                   b.ExtraHeaders,
		ClearExtraHeaders:              b.ClearExtraHeaders,
		ProviderOptions:                b.ProviderOptions,
		VerifySSL:                      b.VerifySSL,
		TimeoutSeconds:                 b.TimeoutSeconds,
		Enabled:                        b.Enabled,
		AutoScheduleEnabled:            b.AutoScheduleEnabled,
		Description:                    b.Description,
		MaxVCPUBudget:                  b.MaxVCPUBudget,
		MaxMemoryMBBudget:              b.MaxMemoryMBBudget,
		MaxRunningVMs:                  b.MaxRunningVMs,
		MinFreeVCPUReserve:             b.MinFreeVCPUReserve,
		MinFreeMemoryMBReserve:         b.MinFreeMemoryMBReserve,
		MaxCPUUsagePercent:             b.MaxCPUUsagePercent,
		MaxConcurrentBooting:           b.MaxConcurrentBooting,
		IdleShutdownMinutes:            b.IdleShutdownMinutes,
		MinBootHoldMinutes:             b.MinBootHoldMinutes,
		BootTimeoutSeconds:             b.BootTimeoutSeconds,
		GracefulShutdownTimeoutSeconds: b.GracefulShutdownTimeoutSeconds,
		WarmStandbyCount:               b.WarmStandbyCount,
	}
}

type hciClusterCreateInput struct {
	Body hciClusterBody
}

type hciClusterUpdateInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
	Body      hciClusterBody
}

type hciClusterTestOutput struct {
	Body struct {
		Health   hci.ClusterHealth           `json:"health"`
		Capacity *domain.HCICapacitySnapshot `json:"capacity,omitempty"`
	}
}

type hciCapacityQueryInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
	Refresh   bool   `query:"refresh" default:"false"`
}

type hciCapacityOutput struct {
	Body domain.HCICapacitySnapshot
}

type hciGroupsOutput struct {
	Body struct {
		Items []hci.ServerGroup `json:"items"`
	}
}

type hciVMsOutput struct {
	Body struct {
		Items []service.ClusterVMItem `json:"items"`
	}
}

type hciSyncInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
	Body      struct {
		AutoBind bool `json:"auto_bind" required:"false"`
	}
}

type hciSyncOutput struct {
	Body hci.SyncResult
}

type hciOpsInput struct {
	ClusterID string `path:"cluster_id" minLength:"1"`
	Limit     int    `query:"limit" default:"50" minimum:"1" maximum:"200"`
}

type hciOpsOutput struct {
	Body struct {
		Items []domain.HCIPowerOperation `json:"items"`
	}
}

type hciReconcileOutput struct {
	Body hci.ReconcilePreviewResult
}

type machineHCIBindingInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	Body        struct {
		ClusterID   string `json:"cluster_id,omitempty" required:"false"`
		VMID        string `json:"vm_id,omitempty" required:"false"`
		VMName      string `json:"vm_name,omitempty" required:"false"`
		PowerPolicy string `json:"power_policy,omitempty" required:"false"`
		VCPU        int    `json:"vcpu,omitempty" required:"false"`
		MemoryMB    int    `json:"memory_mb,omitempty" required:"false"`
	}
}

type machinePowerActionInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	Body        struct {
		Force  bool   `json:"force,omitempty" required:"false"`
		Reason string `json:"reason,omitempty" required:"false"`
	}
}

type machinePowerOpOutput struct {
	Body domain.HCIPowerOperation
}

type machineConsoleCreateInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	Body        struct {
		AutoWake bool  `json:"auto_wake,omitempty" required:"false" default:"true"`
		ReadOnly *bool `json:"read_only,omitempty" required:"false"`
	}
}

type machineConsoleCreateOutput struct {
	Body service.CreateConsoleResult
}

type machineConsoleHeartbeatInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	SessionID   string `path:"session_id" minLength:"1"`
	Body        struct {
		ReadOnly *bool `json:"read_only,omitempty" required:"false"`
	}
}

type machineConsoleSessionPathInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	SessionID   string `path:"session_id" minLength:"1"`
}

type hciClusterSummaryItem struct {
	ID                  string `json:"id"`
	Name                string `json:"name"`
	ProviderType        string `json:"provider_type"`
	Enabled             bool   `json:"enabled"`
	AutoScheduleEnabled bool   `json:"auto_schedule_enabled"`
}

type hciClusterSummaryOutput struct {
	Body struct {
		Items []hciClusterSummaryItem `json:"items"`
	}
}

func registerHCIRoutes(r *chi.Mux, api huma.API, hciSvc *service.HCIService, bridge *service.BridgeService) {
	if hciSvc == nil {
		return
	}

	// --- 系统管理：超融合集群管理（仅 admin 默认可管，禁止 AI/MCP 调用） ---

	huma.Register(api, huma.Operation{
		OperationID: "list-hci-provider-types",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/provider-types",
		Summary:     "查询支持的超融合南向驱动与鉴权方式",
		Tags:        []string{"HCI"},
	}, func(_ context.Context, _ *struct{}) (*hciProviderTypesOutput, error) {
		out := &hciProviderTypesOutput{}
		out.Body.Items = hci.SupportedProviderTypes()
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-hci-clusters",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters",
		Summary:     "查询已接入的超融合集群列表",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, _ *struct{}) (*hciClusterListOutput, error) {
		items, err := hciSvc.ListClusters(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询超融合集群失败", err)
		}
		out := &hciClusterListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "create-hci-cluster",
		Method:      http.MethodPost,
		Path:        "/api/v1/system/hci-clusters",
		Summary:     "新增超融合集群配置",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterCreateInput) (*hciClusterDetailOutput, error) {
		c, err := hciSvc.CreateCluster(ctx, in.Body.toServiceInput())
		if err != nil {
			if errors.Is(err, store.ErrConflict) {
				return nil, huma.Error409Conflict("集群名称已存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &hciClusterDetailOutput{Body: c}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-hci-cluster",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}",
		Summary:     "查看超融合集群详情",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciClusterDetailOutput, error) {
		c, err := hciSvc.GetCluster(ctx, in.ClusterID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("超融合集群不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询超融合集群失败", err)
		}
		return &hciClusterDetailOutput{Body: c}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-hci-cluster",
		Method:      http.MethodPut,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}",
		Summary:     "更新超融合集群配置与弹性策略",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterUpdateInput) (*hciClusterDetailOutput, error) {
		c, err := hciSvc.UpdateCluster(ctx, in.ClusterID, in.Body.toServiceInput())
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("超融合集群不存在", err)
			}
			if errors.Is(err, store.ErrConflict) {
				return nil, huma.Error409Conflict("集群名称已被占用", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &hciClusterDetailOutput{Body: c}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-hci-cluster",
		Method:      http.MethodDelete,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}",
		Summary:     "删除超融合集群（force=true 时自动解绑关联测试机）",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterDeleteInput) (*simpleAckOutput, error) {
		if err := hciSvc.DeleteCluster(ctx, in.ClusterID, in.Force); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("超融合集群不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		out.Body.Message = "超融合集群已删除"
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "test-hci-cluster",
		Method:      http.MethodPost,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/test",
		Summary:     "测试超融合集群连通性、分组范围与算力容量",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciClusterTestOutput, error) {
		health, capPtr, err := hciSvc.TestCluster(ctx, in.ClusterID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("超融合集群不存在", err)
			}
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		out := &hciClusterTestOutput{}
		out.Body.Health = health
		out.Body.Capacity = capPtr
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-hci-cluster-capacity",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/capacity",
		Summary:     "查询超融合集群实时或缓存算力容量",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciCapacityQueryInput) (*hciCapacityOutput, error) {
		capSnap, err := hciSvc.GetClusterCapacity(ctx, in.ClusterID, in.Refresh)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("超融合集群不存在", err)
			}
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		return &hciCapacityOutput{Body: capSnap}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-hci-cluster-groups",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/groups",
		Summary:     "获取超融合集群云主机资源分组树",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciGroupsOutput, error) {
		items, err := hciSvc.ListClusterGroups(ctx, in.ClusterID)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		out := &hciGroupsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-hci-cluster-vms",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/vms",
		Summary:     "查询超融合集群受控分组内的虚拟机清单与绑定状态",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciVMsOutput, error) {
		items, err := hciSvc.ListClusterVMs(ctx, in.ClusterID)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		out := &hciVMsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "sync-hci-cluster",
		Method:      http.MethodPost,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/sync",
		Summary:     "同步超融合虚拟机状态并可选执行 MAC 强一致自动绑定",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciSyncInput) (*hciSyncOutput, error) {
		res, err := hciSvc.SyncCluster(ctx, in.ClusterID, in.Body.AutoBind)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		return &hciSyncOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-hci-cluster-operations",
		Method:      http.MethodGet,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/operations",
		Summary:     "查询超融合集群电源操作流水记录",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciOpsInput) (*hciOpsOutput, error) {
		items, err := hciSvc.ListPowerOperations(ctx, in.ClusterID, in.Limit)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询电源操作流水失败", err)
		}
		out := &hciOpsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "preview-hci-reconcile",
		Method:      http.MethodPost,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/reconcile-preview",
		Summary:     "弹性电源编排 Dry-Run 演练预览（无副作用）",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciReconcileOutput, error) {
		res, err := hciSvc.PreviewReconcile(ctx, in.ClusterID)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		return &hciReconcileOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "run-hci-reconcile",
		Method:      http.MethodPost,
		Path:        "/api/v1/system/hci-clusters/{cluster_id}/reconcile",
		Summary:     "立即触发一轮超融合弹性电源编排",
		Tags:        []string{"HCI"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciReconcileOutput, error) {
		res, err := hciSvc.ReconcileCluster(ctx, in.ClusterID)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		return &hciReconcileOutput{Body: res}, nil
	})

	// --- 测试机级超融合绑定、电源控制与远程控制台（归属 Machines，tester/admin 可用） ---

	huma.Register(api, huma.Operation{
		OperationID: "list-machine-hci-clusters",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines/hci/clusters",
		Summary:     "获取已启用的超融合集群摘要（供测试机绑定下拉选择）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, _ *struct{}) (*hciClusterSummaryOutput, error) {
		clusters, err := hciSvc.ListClusters(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询超融合集群失败", err)
		}
		items := make([]hciClusterSummaryItem, 0, len(clusters))
		for _, c := range clusters {
			if c.Enabled {
				items = append(items, hciClusterSummaryItem{
					ID: c.ID, Name: c.Name, ProviderType: c.ProviderType,
					Enabled: c.Enabled, AutoScheduleEnabled: c.AutoScheduleEnabled,
				})
			}
		}
		out := &hciClusterSummaryOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-machine-hci-cluster-vms",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines/hci/clusters/{cluster_id}/vms",
		Summary:     "查询指定集群下的虚拟机清单（供测试机绑定下拉选择）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *hciClusterIDInput) (*hciVMsOutput, error) {
		items, err := hciSvc.ListClusterVMs(ctx, in.ClusterID)
		if err != nil {
			return nil, huma.Error502BadGateway(err.Error(), err)
		}
		out := &hciVMsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-machine-hci-binding",
		Method:      http.MethodPut,
		Path:        "/api/v1/machines/{machine_code}/hci-binding",
		Summary:     "绑定或解绑测试机超融合虚拟机与电源策略",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineHCIBindingInput) (*machineDetailOutput, error) {
		saved, err := hciSvc.UpdateMachineHCIBinding(ctx, in.MachineCode, service.MachineHCIBindingInput{
			ClusterID:   in.Body.ClusterID,
			VMID:        in.Body.VMID,
			VMName:      in.Body.VMName,
			PowerPolicy: in.Body.PowerPolicy,
			VCPU:        in.Body.VCPU,
			MemoryMB:    in.Body.MemoryMB,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		if bridge != nil {
			saved, _ = bridge.EnrichMachine(ctx, currentUserID(ctx), saved)
		}
		return &machineDetailOutput{Body: saved}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "power-on-machine",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/power-on",
		Summary:     "手动拉起超融合测试机开机",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machinePowerActionInput) (*machinePowerOpOutput, error) {
		op, err := hciSvc.PowerOnMachine(ctx, in.MachineCode, in.Body.Reason, currentUserID(ctx))
		if err != nil {
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &machinePowerOpOutput{Body: op}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "power-off-machine",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/power-off",
		Summary:     "手动关闭超融合测试机（支持强制断电）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machinePowerActionInput) (*machinePowerOpOutput, error) {
		op, err := hciSvc.PowerOffMachine(ctx, in.MachineCode, in.Body.Force, in.Body.Reason, currentUserID(ctx))
		if err != nil {
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &machinePowerOpOutput{Body: op}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "reboot-machine",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/reboot",
		Summary:     "手动重启超融合测试机（支持强制重启）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machinePowerActionInput) (*machinePowerOpOutput, error) {
		op, err := hciSvc.RebootMachine(ctx, in.MachineCode, in.Body.Force, in.Body.Reason, currentUserID(ctx))
		if err != nil {
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &machinePowerOpOutput{Body: op}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-machine-console",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/console",
		Summary:     "创建超融合虚拟机同源 noVNC 远程控制台会话（支持关机自动唤醒与观摩只读）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineConsoleCreateInput) (*machineConsoleCreateOutput, error) {
		res, err := hciSvc.OpenMachineConsole(ctx, in.MachineCode, currentUserID(ctx), in.Body.AutoWake, in.Body.ReadOnly)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &machineConsoleCreateOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "heartbeat-machine-console",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/console/{session_id}/heartbeat",
		Summary:     "续约控制台防关机活跃保护锁并同步观摩只读模式",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineConsoleHeartbeatInput) (*simpleAckOutput, error) {
		sess := hciSvc.ConsoleProxy().HeartbeatSession(ctx, in.SessionID, in.Body.ReadOnly)
		if sess == nil {
			return nil, huma.Error404NotFound("控制台会话已过期")
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "close-machine-console",
		Method:      http.MethodDelete,
		Path:        "/api/v1/machines/{machine_code}/console/{session_id}",
		Summary:     "关闭远程控制台会话并释放活跃保护锁",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineConsoleSessionPathInput) (*simpleAckOutput, error) {
		hciSvc.ConsoleProxy().CloseSession(ctx, in.SessionID)
		out := &simpleAckOutput{}
		out.Body.OK = true
		return out, nil
	})

	// --- 同源控制台 HTTP + WebSocket 反向代理（由 192-bit session_id 鉴权，放行 JWT） ---
	r.HandleFunc("/api/v1/machines/console-proxy/{session_id}/entry", func(w http.ResponseWriter, req *http.Request) {
		sid := chi.URLParam(req, "session_id")
		hciSvc.ConsoleProxy().ServeProxy(w, req, sid, "entry")
	})
	r.HandleFunc("/api/v1/machines/console-proxy/{session_id}/*", func(w http.ResponseWriter, req *http.Request) {
		sid := chi.URLParam(req, "session_id")
		sub := strings.TrimLeft(chi.URLParam(req, "*"), "/")
		hciSvc.ConsoleProxy().ServeProxy(w, req, sid, sub)
	})
}
