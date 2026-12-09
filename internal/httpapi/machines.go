package httpapi

import (
	"context"
	"net/http"
	"time"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/domain"
	"testx/internal/service"
)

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

func registerMachineRoutes(api huma.API, svc *service.BridgeService) {
	huma.Register(api, huma.Operation{
		OperationID: "list-machines",
		Method:      http.MethodGet,
		Path:        "/api/v1/machines",
		Summary:     "查询资源池测试机器列表",
		Tags:        []string{"Machines"},
	}, func(ctx context.Context, _ *struct{}) (*machineListOutput, error) {
		items, err := svc.ListMachines(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询机器列表失败", err)
		}
		out := &machineListOutput{}
		out.Body.Items = items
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
