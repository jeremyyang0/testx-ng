package httpapi

import (
	"context"
	"errors"
	"net/http"
	"time"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

func currentUserID(ctx context.Context) string {
	if u := CurrentUserFromContext(ctx); u != nil {
		return u.ID
	}
	return "default-admin"
}

type machineRegisterInput struct {
	Body struct {
		MachineCode     string   `json:"machine_code" minLength:"1"`
		ProtocolVersion int      `json:"protocol_version" required:"false" default:"3"`
		AgentInstanceID string   `json:"agent_instance_id" minLength:"1"`
		AgentVersion    string   `json:"agent_version" required:"false"`
		Hostname        string   `json:"hostname"`
		OSType          string   `json:"os_type"`
		OSRaw           string   `json:"os_raw,omitempty"`
		Arch            string   `json:"arch"`
		AdvertiseHost   string   `json:"advertise_host"`
		APIPort         int      `json:"api_port"`
		MACAddress      string   `json:"mac_address,omitempty"`
		MACAddresses    []string `json:"mac_addresses,omitempty"`
	}
}

type machineRegisterOutput struct {
	Body struct {
		MachineCode              string `json:"machine_code"`
		ConfigVersion            int    `json:"config_version"`
		HeartbeatIntervalSeconds int    `json:"heartbeat_interval_seconds"`
	}
}

type machineHeartbeatInput struct {
	Body struct {
		MachineCode        string                  `json:"machine_code" minLength:"1"`
		ProtocolVersion    int                     `json:"protocol_version" required:"false" default:"3"`
		AgentInstanceID    string                  `json:"agent_instance_id" minLength:"1"`
		AgentSyncVersion   int64                   `json:"agent_sync_version"`
		ExecutionStatus    string                  `json:"execution_status"`
		CurrentExecutionID string                  `json:"current_execution_id,omitempty" required:"false"`
		CurrentTaskID      string                  `json:"current_task_id,omitempty" required:"false"`
		ScreenAvailable    bool                    `json:"screen_available" required:"false"`
		ScreenReason       string                  `json:"screen_reason,omitempty" required:"false"`
		Hostname           string                  `json:"hostname,omitempty" required:"false"`
		AdvertiseHost      string                  `json:"advertise_host,omitempty" required:"false"`
		APIPort            int                     `json:"api_port,omitempty" required:"false"`
		MACAddress         string                  `json:"mac_address,omitempty" required:"false"`
		MACAddresses       []string                `json:"mac_addresses,omitempty" required:"false"`
		Resources          domain.MachineResources `json:"resources" required:"false"`
		Timestamp          time.Time               `json:"timestamp"`
	}
}

type machineHeartbeatOutput struct {
	Body struct {
		OK                 bool     `json:"ok"`
		CancelExecutionIDs []string `json:"cancel_execution_ids"`
	}
}

type machineListOutput struct {
	Body struct {
		Items []domain.Machine `json:"items"`
	}
}

type machineCodePathInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
}

type machineDetailOutput struct {
	Body domain.Machine
}

type machineUpdateInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	Body        struct {
		Name          *string   `json:"name,omitempty" required:"false"`
		Description   *string   `json:"description,omitempty" required:"false"`
		HCINameLocked *bool     `json:"hci_name_locked,omitempty" required:"false"`
		ProjectIDs    *[]string `json:"project_ids,omitempty" required:"false"`
	}
}

type machineTasksInput struct {
	MachineCode string `path:"machine_code" minLength:"1"`
	Limit       int    `query:"limit" default:"30" minimum:"1" maximum:"200"`
}

type machineTasksOutput struct {
	Body struct {
		Items []domain.Task `json:"items"`
	}
}

type machineBatchEditInput struct {
	Body struct {
		MachineCodes   []string `json:"machine_codes" minItems:"1"`
		ProjectMode    string   `json:"project_mode,omitempty" required:"false" default:"keep" enum:"keep,append,remove,replace"`
		ProjectIDs     []string `json:"project_ids,omitempty" required:"false"`
		HCIPowerPolicy string   `json:"hci_power_policy,omitempty" required:"false"`
	}
}

type machineBatchEditOutput struct {
	Body struct {
		Items []service.BatchEditResultItem `json:"items"`
	}
}

type favoriteListOutput struct {
	Body struct {
		MachineCodes []string `json:"machine_codes"`
	}
}

func registerMachineRoutes(api huma.API, svc *service.BridgeService) {
	huma.Register(api, huma.Operation{
		OperationID: "list-machines",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines",
		Summary:     "查询资源池测试机器列表（含项目归属、超融合状态与个人收藏）",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, _ *struct{}) (*machineListOutput, error) {
		items, err := svc.ListMachines(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询机器列表失败", err)
		}
		enriched, _ := svc.EnrichMachines(ctx, currentUserID(ctx), items)
		out := &machineListOutput{}
		out.Body.Items = enriched
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-machine",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines/{machine_code}",
		Summary:     "查看单台测试机详情",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineCodePathInput) (*machineDetailOutput, error) {
		m, err := svc.GetMachine(ctx, in.MachineCode)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询机器失败", err)
		}
		enriched, _ := svc.EnrichMachine(ctx, currentUserID(ctx), m)
		return &machineDetailOutput{Body: enriched}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-machine",
		Method:      http.MethodPut,
		Path:        "/api/v1/machines/{machine_code}",
		Summary:     "编辑测试机展示名、备注与所属项目",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineUpdateInput) (*machineDetailOutput, error) {
		saved, err := svc.UpdateMachine(ctx, in.MachineCode, service.UpdateMachineInput{
			Name:          in.Body.Name,
			Description:   in.Body.Description,
			HCINameLocked: in.Body.HCINameLocked,
			ProjectIDs:    in.Body.ProjectIDs,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		enriched, _ := svc.EnrichMachine(ctx, currentUserID(ctx), saved)
		return &machineDetailOutput{Body: enriched}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-machine",
		Method:      http.MethodDelete,
		Path:        "/api/v1/machines/{machine_code}",
		Summary:     "删除已下线或废弃的测试机记录",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineCodePathInput) (*simpleAckOutput, error) {
		if err := svc.DeleteMachine(ctx, in.MachineCode); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		out.Body.Message = "测试机已删除"
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-machine-tasks",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines/{machine_code}/tasks",
		Summary:     "查询单台测试机的历史执行任务列表",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineTasksInput) (*machineTasksOutput, error) {
		items, err := svc.ListTasksByMachine(ctx, in.MachineCode, in.Limit)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询机器历史任务失败", err)
		}
		out := &machineTasksOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "batch-edit-machines",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/batch-edit",
		Summary:     "批量编辑测试机所属项目与超融合电源策略",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineBatchEditInput) (*machineBatchEditOutput, error) {
		items := svc.BatchEditMachines(ctx, service.BatchEditMachinesInput{
			MachineCodes:   in.Body.MachineCodes,
			ProjectMode:    in.Body.ProjectMode,
			ProjectIDs:     in.Body.ProjectIDs,
			HCIPowerPolicy: in.Body.HCIPowerPolicy,
		})
		out := &machineBatchEditOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-favorite-machines",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines/favorites",
		Summary:     "获取当前用户个人收藏的测试机清单",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, _ *struct{}) (*favoriteListOutput, error) {
		codes, err := svc.ListFavoriteMachineCodes(ctx, currentUserID(ctx))
		if err != nil {
			return nil, huma.Error500InternalServerError("查询收藏列表失败", err)
		}
		out := &favoriteListOutput{}
		out.Body.MachineCodes = codes
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "add-favorite-machine",
		Method:      http.MethodPost,
		Path:        "/api/v1/machines/{machine_code}/favorite",
		Summary:     "收藏测试机",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineCodePathInput) (*simpleAckOutput, error) {
		if err := svc.AddFavoriteMachine(ctx, currentUserID(ctx), in.MachineCode); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("机器不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "remove-favorite-machine",
		Method:      http.MethodDelete,
		Path:        "/api/v1/machines/{machine_code}/favorite",
		Summary:     "取消收藏测试机",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, in *machineCodePathInput) (*simpleAckOutput, error) {
		if err := svc.RemoveFavoriteMachine(ctx, currentUserID(ctx), in.MachineCode); err != nil {
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "register-machine",
		Method:      http.MethodPost,
		Path:        "/api/v1/agent/machines/register",
		Summary:     "PZAgent 启动注册机器信息与实例 ID",
		Tags:        []string{"AgentBridge"},
	}, func(ctx context.Context, in *machineRegisterInput) (*machineRegisterOutput, error) {
		m, err := svc.RegisterMachine(ctx, domain.Machine{
			MachineCode:     in.Body.MachineCode,
			ProtocolVersion: in.Body.ProtocolVersion,
			AgentInstanceID: in.Body.AgentInstanceID,
			AgentVersion:    in.Body.AgentVersion,
			Hostname:        in.Body.Hostname,
			OSType:          in.Body.OSType,
			OSRaw:           in.Body.OSRaw,
			Arch:            in.Body.Arch,
			AdvertiseHost:   in.Body.AdvertiseHost,
			APIPort:         in.Body.APIPort,
			MACAddress:      in.Body.MACAddress,
			MACAddresses:    in.Body.MACAddresses,
			ScreenAvailable: true,
		})
		if err != nil {
			return nil, huma.Error500InternalServerError("注册机器失败", err)
		}
		out := &machineRegisterOutput{}
		out.Body.MachineCode = m.MachineCode
		out.Body.ConfigVersion = 1
		out.Body.HeartbeatIntervalSeconds = 10
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "machine-heartbeat",
		Method:      http.MethodPost,
		Path:        "/api/v1/agent/machines/heartbeat",
		Summary:     "PZAgent 周期心跳与资源上报",
		Tags:        []string{"AgentBridge"},
	}, func(ctx context.Context, in *machineHeartbeatInput) (*machineHeartbeatOutput, error) {
		_, cancelIDs, err := svc.MachineHeartbeat(ctx, domain.Machine{
			MachineCode:      in.Body.MachineCode,
			ProtocolVersion:  in.Body.ProtocolVersion,
			AgentInstanceID:  in.Body.AgentInstanceID,
			AgentSyncVersion: in.Body.AgentSyncVersion,
			ExecutionStatus:  in.Body.ExecutionStatus,
			CurrentExecID:    in.Body.CurrentExecutionID,
			CurrentTaskID:    in.Body.CurrentTaskID,
			ScreenAvailable:  in.Body.ScreenAvailable,
			ScreenReason:     in.Body.ScreenReason,
			Hostname:         in.Body.Hostname,
			AdvertiseHost:    in.Body.AdvertiseHost,
			APIPort:          in.Body.APIPort,
			MACAddress:       in.Body.MACAddress,
			MACAddresses:     in.Body.MACAddresses,
			Resources:        in.Body.Resources,
		})
		if err != nil {
			return nil, huma.Error500InternalServerError("处理心跳失败", err)
		}
		out := &machineHeartbeatOutput{}
		out.Body.OK = true
		out.Body.CancelExecutionIDs = cancelIDs
		return out, nil
	})
}
