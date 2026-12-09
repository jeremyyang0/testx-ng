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

type executionLifecycleInput struct {
	ExecutionID string `path:"execution_id" minLength:"1"`
	Body        struct {
		TaskID           string    `json:"task_id" minLength:"1"`
		MachineCode      string    `json:"machine_code" minLength:"1"`
		AgentInstanceID  string    `json:"agent_instance_id" required:"false"`
		Phase            string    `json:"phase" enum:"preparing,running,exited"`
		Stage            string    `json:"stage,omitempty" required:"false" enum:"git,setup,collect,run,aggregate,cancel"`
		ExitCode         *int      `json:"exit_code,omitempty" required:"false"`
		BatchesCompleted int       `json:"batches_completed,omitempty" required:"false" minimum:"0"`
		Cancelled        bool      `json:"cancelled" required:"false"`
		TimedOut         bool      `json:"timed_out" required:"false"`
		ErrorMessage     string    `json:"error_message,omitempty" required:"false"`
		Timestamp        time.Time `json:"timestamp"`
	}
}

type simpleAckOutput struct {
	Body struct {
		OK      bool   `json:"ok"`
		Message string `json:"message,omitempty"`
	}
}

type logBatchInput struct {
	Body struct {
		TaskID      string           `json:"task_id" minLength:"1"`
		ExecutionID string           `json:"execution_id" minLength:"1"`
		MachineCode string           `json:"machine_code" minLength:"1"`
		SessionID   string           `json:"session_id" minLength:"1"`
		Items       []domain.LogItem `json:"items" minItems:"1" maxItems:"500"`
	}
}

type logBatchOutput struct {
	Body struct {
		AckSequence int64 `json:"ack_sequence"`
	}
}

func registerAgentBridgeRoutes(api huma.API, svc *service.BridgeService) {
	huma.Register(api, huma.Operation{
		OperationID: "report-execution-lifecycle",
		Method:      http.MethodPost,
		Path:        "/api/v1/agent/executions/{execution_id}/lifecycle",
		Summary:     "PZAgent 回报单机进程生命周期（含 batch_worker 统计与退出码兜底收敛）",
		Tags:        []string{"AgentBridge"},
	}, func(ctx context.Context, in *executionLifecycleInput) (*simpleAckOutput, error) {
		err := svc.HandleExecutionLifecycle(ctx, service.LifecycleInput{
			ExecutionID:      in.ExecutionID,
			TaskID:           in.Body.TaskID,
			MachineCode:      in.Body.MachineCode,
			Phase:            in.Body.Phase,
			Stage:            in.Body.Stage,
			ExitCode:         in.Body.ExitCode,
			BatchesCompleted: in.Body.BatchesCompleted,
			Cancelled:        in.Body.Cancelled,
			TimedOut:         in.Body.TimedOut,
			ErrorMessage:     in.Body.ErrorMessage,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("任务不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		out := &simpleAckOutput{}
		out.Body.OK = true
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "upload-execution-logs-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/agent/logs/batch",
		Summary:     "PZAgent 批量直传执行日志（返回 ack_sequence 驱动本地 WAL 清理）",
		Tags:        []string{"AgentBridge"},
	}, func(ctx context.Context, in *logBatchInput) (*logBatchOutput, error) {
		ack, err := svc.AppendLogBatch(ctx, domain.LogBatch{
			TaskID:      in.Body.TaskID,
			ExecutionID: in.Body.ExecutionID,
			MachineCode: in.Body.MachineCode,
			SessionID:   in.Body.SessionID,
			Items:       in.Body.Items,
		})
		if err != nil {
			return nil, huma.Error500InternalServerError("日志落盘失败", err)
		}
		out := &logBatchOutput{}
		out.Body.AckSequence = ack
		return out, nil
	})
}
