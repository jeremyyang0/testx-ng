package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/danielgtaylor/huma/v2"
	"github.com/go-chi/chi/v5"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

var runTokenSecurity = []map[string][]string{{"runTokenAuth": {}}}

type openStatusInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		Status    string `json:"status,omitempty" enum:"preparing,collecting,running,aggregating"`
		Phase     string `json:"phase,omitempty"`
		Progress  *int   `json:"progress,omitempty" minimum:"0" maximum:"100"`
		Summary   string `json:"summary,omitempty"`
		ResultURL string `json:"result_url,omitempty"`
	}
}

type openFinishInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		Status       string `json:"status" enum:"completed,failed,error"`
		Result       string `json:"result,omitempty" enum:"passed,failed,error"`
		Summary      string `json:"summary,omitempty"`
		ErrorMessage string `json:"error_message,omitempty"`
		ResultURL    string `json:"result_url,omitempty"`
	}
}

type openCaseRegisterItem struct {
	CaseID                string   `json:"case_id,omitempty"`
	CaseKey               string   `json:"case_key" minLength:"1"`
	DisplayName           string   `json:"display_name,omitempty"`
	EstimatedDurationSecs *float64 `json:"estimated_duration_secs,omitempty"`
}

type openCaseRegisterInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		ChunkIndex int                    `json:"chunk_index" required:"false" minimum:"0" default:"0"`
		IsFinal    bool                   `json:"is_final" required:"false" default:"true"`
		Cases      []openCaseRegisterItem `json:"cases" maxItems:"2000"`
	}
}

type openCaseRegisterOutput struct {
	Body service.CaseRegisterOutput
}

type openBatchClaimInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		MaxBatchSize int `json:"max_batch_size,omitempty" required:"false" minimum:"1" maximum:"500"`
		LeaseSeconds int `json:"lease_seconds,omitempty" required:"false" minimum:"30" maximum:"7200" default:"600"`
	}
}

type openBatchClaimOutput struct {
	Body domain.BatchClaimResult
}

type openBatchHeartbeatInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	BatchID       string `path:"batch_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		ExtendSeconds            int `json:"extend_seconds,omitempty" required:"false" minimum:"10" maximum:"7200" default:"600"`
		ActiveCaseStallSeconds   int `json:"active_case_stall_seconds,omitempty" required:"false" minimum:"0"`
		BetweenCasesStallSeconds int `json:"between_cases_stall_seconds,omitempty" required:"false" minimum:"0"`
		BatchHardLimitSeconds    int `json:"batch_hard_limit_seconds,omitempty" required:"false" minimum:"0"`
	}
}

type openBatchHeartbeatOutput struct {
	Body domain.BatchHeartbeatResult
}

type openBatchSettleInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	BatchID       string `path:"batch_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		ExitCode         *int   `json:"exit_code,omitempty" required:"false"`
		ErrorType        string `json:"error_type,omitempty" required:"false"`
		ErrorMessage     string `json:"error_message,omitempty" required:"false"`
		KilledByWatchdog bool   `json:"killed_by_watchdog,omitempty" required:"false"`
		TimedOut         bool   `json:"timed_out,omitempty" required:"false"`
	}
}

type openBatchSettleOutput struct {
	Body domain.BatchSettleResult
}

type openBatchReleaseInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	BatchID       string `path:"batch_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		Reason         string `json:"reason,omitempty"`
		OnlyUnfinished *bool  `json:"only_unfinished,omitempty"`
	}
}

type openBatchReleaseOutput struct {
	Body service.BatchReleaseOutput
}

type openCaseItem struct {
	CaseID        string     `json:"case_id,omitempty"`
	CaseKey       string     `json:"case_key,omitempty" doc:"用例唯一标识（优先字段）"`
	NodeID        string     `json:"nodeid,omitempty" doc:"兼容别名（等同于 case_key）"`
	DisplayName   string     `json:"display_name,omitempty"`
	Status        string     `json:"status" enum:"pending,running,passed,failed,error,skipped,cancelled"`
	ExecutionTime *float64   `json:"execution_time,omitempty"`
	StartedAt     *time.Time `json:"started_at,omitempty"`
	CompletedAt   *time.Time `json:"completed_at,omitempty"`
	ErrorMessage  string     `json:"error_message,omitempty"`
	ErrorType     string     `json:"error_type,omitempty"`
	StackTrace    string     `json:"stack_trace,omitempty"`
	Output        string     `json:"output,omitempty"`
	MachineCode   string     `json:"machine_code,omitempty"`
}

type openCaseBatchInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		BatchID string         `json:"batch_id,omitempty"`
		Cases   []openCaseItem `json:"cases" minItems:"1" maxItems:"500"`
	}
}

type openShardListInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Kind          string `query:"kind" doc:"可选产物类型过滤"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
}

type openShardListOutput struct {
	Body struct {
		TaskID string             `json:"task_id"`
		Items  []domain.ShardMeta `json:"items"`
	}
}

type openCoordinatorReportInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		Ready             bool           `json:"ready" required:"false"`
		EndpointURL       string         `json:"endpoint_url,omitempty" required:"false"`
		Metadata          map[string]any `json:"metadata,omitempty" required:"false"`
		AcceptMoreWorkers bool           `json:"accept_more_workers" required:"false" default:"true"`
		RemainingWork     *int           `json:"remaining_work,omitempty" required:"false" minimum:"0"`
	}
}

type openCoordinatorGetInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
}

type openWorkerStatusInput struct {
	TaskID        string `path:"task_id" minLength:"1"`
	AllocationID  string `path:"allocation_id" minLength:"1"`
	Authorization string `header:"Authorization" doc:"Bearer <TESTX_RUN_TOKEN>"`
	Body          struct {
		Status string `json:"status" enum:"registered,failed,released"`
		Reason string `json:"reason,omitempty"`
	}
}

type openAckOutput struct {
	Body service.RunAck
}

type openCaseBatchOutput struct {
	Body service.CaseBatchOutput
}

type openCoordinatorOutput struct {
	Body struct {
		TaskID            string         `json:"task_id"`
		Ready             bool           `json:"ready"`
		EndpointURL       string         `json:"endpoint_url,omitempty"`
		Metadata          map[string]any `json:"metadata,omitempty"`
		AcceptMoreWorkers bool           `json:"accept_more_workers"`
		RemainingWork     *int           `json:"remaining_work,omitempty"`
		RetryAfterMS      int            `json:"retry_after_ms,omitempty"`
		UpdatedAt         *time.Time     `json:"updated_at,omitempty"`
	}
}

func registerOpenRunRoutes(r *chi.Mux, api huma.API, svc *service.OpenRunService, tokens *service.TokenService) {
	// --- Core ---
	huma.Register(api, huma.Operation{
		OperationID: "open-update-run-status",
		Method:      http.MethodPatch,
		Path:        "/api/v1/open/runs/{task_id}/status",
		Summary:     "[Open v1.1 / Core] 更新运行状态、进度、摘要或外部报告链接",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openStatusInput) (*openAckOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		ack, err := svc.UpdateStatus(ctx, tok, service.StatusUpdateInput{
			Status:    in.Body.Status,
			Phase:     in.Body.Phase,
			Progress:  in.Body.Progress,
			Summary:   in.Body.Summary,
			ResultURL: in.Body.ResultURL,
		})
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openAckOutput{Body: ack}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-finish-run",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/finish",
		Summary:     "[Open v1.1 / Core] 主动声明任务终态与摘要",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openFinishInput) (*openAckOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		ack, err := svc.FinishRun(ctx, tok, service.FinishInput{
			Status:       in.Body.Status,
			Result:       in.Body.Result,
			Summary:      in.Body.Summary,
			ErrorMessage: in.Body.ErrorMessage,
			ResultURL:    in.Body.ResultURL,
		})
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openAckOutput{Body: ack}, nil
	})

	// --- CaseQueue（平台原生 xrun）---
	huma.Register(api, huma.Operation{
		OperationID: "open-register-cases",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/cases:register",
		Summary:     "[Open v1.1 / CaseQueue] 收集阶段分片注册全量用例队列",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openCaseRegisterInput) (*openCaseRegisterOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		items := make([]domain.CaseResult, 0, len(in.Body.Cases))
		for _, c := range in.Body.Cases {
			items = append(items, domain.CaseResult{
				CaseID:                strings.TrimSpace(c.CaseID),
				CaseKey:               strings.TrimSpace(c.CaseKey),
				DisplayName:           strings.TrimSpace(c.DisplayName),
				EstimatedDurationSecs: c.EstimatedDurationSecs,
				Status:                "pending",
			})
		}
		res, err := svc.RegisterCases(ctx, tok, items, in.Body.IsFinal)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openCaseRegisterOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-claim-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/batches:claim",
		Summary:     "[Open v1.1 / CaseQueue] 动态抢占认领下一批待执行用例",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openBatchClaimInput) (*openBatchClaimOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		res, err := svc.ClaimBatch(ctx, tok, in.Body.MaxBatchSize, in.Body.LeaseSeconds)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openBatchClaimOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-heartbeat-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/batches/{batch_id}/heartbeat",
		Summary:     "[Open v1.2 / CaseQueue] 长耗时批次租约续期与三层无进展看门狗检测",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openBatchHeartbeatInput) (*openBatchHeartbeatOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		limits := domain.BatchWatchdogLimits{
			ActiveCaseStall:   time.Duration(in.Body.ActiveCaseStallSeconds) * time.Second,
			BetweenCasesStall: time.Duration(in.Body.BetweenCasesStallSeconds) * time.Second,
			BatchHardLimit:    time.Duration(in.Body.BatchHardLimitSeconds) * time.Second,
		}
		res, err := svc.HeartbeatBatch(ctx, tok, in.BatchID, in.Body.ExtendSeconds, limits)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openBatchHeartbeatOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-settle-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/batches/{batch_id}/settle",
		Summary:     "[Open v1.2 / CaseQueue] 批次退出/崩溃/看门狗强杀后精准定责与未跑用例无损续跑",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openBatchSettleInput) (*openBatchSettleOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		res, err := svc.SettleBatch(ctx, tok, in.BatchID, domain.BatchSettleInput{
			ExitCode:         in.Body.ExitCode,
			ErrorType:        in.Body.ErrorType,
			ErrorMessage:     in.Body.ErrorMessage,
			KilledByWatchdog: in.Body.KilledByWatchdog,
			TimedOut:         in.Body.TimedOut,
		})
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openBatchSettleOutput{Body: res}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-release-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/batches/{batch_id}/release",
		Summary:     "[Open v1.1 / CaseQueue] 主动归还当前批次内未终态用例",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openBatchReleaseInput) (*openBatchReleaseOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		onlyUnfinished := true
		if in.Body.OnlyUnfinished != nil {
			onlyUnfinished = *in.Body.OnlyUnfinished
		}
		res, err := svc.ReleaseBatch(ctx, tok, in.BatchID, onlyUnfinished)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openBatchReleaseOutput{Body: res}, nil
	})

	// --- Cases ---
	huma.Register(api, huma.Operation{
		OperationID: "open-batch-upsert-cases",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/cases:batch",
		Summary:     "[Open v1.1 / case_results] 批量上报用例执行明细（免客户端 sync_version）",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openCaseBatchInput) (*openCaseBatchOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		items := make([]domain.CaseResult, 0, len(in.Body.Cases))
		for _, c := range in.Body.Cases {
			caseKey := strings.TrimSpace(c.CaseKey)
			if caseKey == "" {
				caseKey = strings.TrimSpace(c.NodeID)
			}
			if caseKey == "" {
				return nil, huma.Error400BadRequest("每条用例必须提供 case_key（或兼容字段 nodeid）")
			}
			items = append(items, domain.CaseResult{
				CaseID:        strings.TrimSpace(c.CaseID),
				CaseKey:       caseKey,
				DisplayName:   strings.TrimSpace(c.DisplayName),
				Status:        c.Status,
				ExecutionTime: c.ExecutionTime,
				StartedAt:     c.StartedAt,
				CompletedAt:   c.CompletedAt,
				ErrorMessage:  c.ErrorMessage,
				ErrorType:     c.ErrorType,
				StackTrace:    c.StackTrace,
				Output:        c.Output,
				MachineCode:   strings.TrimSpace(c.MachineCode),
			})
		}
		res, err := svc.BatchUpsertCases(ctx, tok, strings.TrimSpace(in.Body.BatchID), items)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openCaseBatchOutput{Body: res}, nil
	})

	// --- Shards（元数据查询走 Huma，二进制流上传/下载挂在 chi 避免大内存缓冲）---
	huma.Register(api, huma.Operation{
		OperationID: "open-list-shards",
		Method:      http.MethodGet,
		Path:        "/api/v1/open/runs/{task_id}/shards",
		Summary:     "[Open v1.1 / shard_artifacts] 查询任务已上传的全部产物分片清单",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openShardListInput) (*openShardListOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		items, err := svc.ListShards(ctx, tok, in.Kind)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		out := &openShardListOutput{}
		out.Body.TaskID = in.TaskID
		out.Body.Items = items
		return out, nil
	})

	r.Post("/api/v1/open/runs/{task_id}/shards", func(w http.ResponseWriter, req *http.Request) {
		taskID := chi.URLParam(req, "task_id")
		tok, err := tokens.Verify(req.Context(), req.Header.Get("Authorization"), taskID)
		if err != nil {
			writeRawTokenError(w, err)
			return
		}
		// 骨架期使用 32MiB 表单内存阈值；接入对象存储/本地卷后改为流式 MultipartReader 直落盘。
		if err := req.ParseMultipartForm(32 << 20); err != nil {
			http.Error(w, "解析 multipart/form-data 失败", http.StatusBadRequest)
			return
		}
		kind := strings.TrimSpace(req.FormValue("kind"))
		if kind == "" {
			http.Error(w, "缺少必填字段 kind", http.StatusBadRequest)
			return
		}
		file, header, err := req.FormFile("file")
		if err != nil {
			http.Error(w, "缺少上传文件 file", http.StatusBadRequest)
			return
		}
		defer file.Close()

		data, err := io.ReadAll(io.LimitReader(file, 256<<20))
		if err != nil {
			http.Error(w, "读取上传流失败", http.StatusBadRequest)
			return
		}
		shardName := strings.TrimSpace(req.FormValue("shard_name"))
		if shardName == "" && header != nil {
			shardName = header.Filename
		}
		meta, err := svc.SaveShard(req.Context(), tok, kind, shardName, req.FormValue("batch_id"), data)
		if err != nil {
			writeRawServiceError(w, err)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusCreated)
		_ = json.NewEncoder(w).Encode(meta)
	})

	r.Get("/api/v1/open/runs/{task_id}/shards/{shard_id}/download", func(w http.ResponseWriter, req *http.Request) {
		taskID := chi.URLParam(req, "task_id")
		shardID := chi.URLParam(req, "shard_id")
		tok, err := tokens.Verify(req.Context(), req.Header.Get("Authorization"), taskID)
		if err != nil {
			writeRawTokenError(w, err)
			return
		}
		meta, payload, err := svc.GetShard(req.Context(), tok, shardID)
		if err != nil {
			writeRawServiceError(w, err)
			return
		}
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, meta.ShardName))
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(payload)
	})

	// --- CustomDistributed（custom_coordinator 预留扩展）---
	huma.Register(api, huma.Operation{
		OperationID: "open-report-coordinator",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/coordinator",
		Summary:     "[Open v1.1 / custom_coordinator] 自定义 Master 上报协调端点",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openCoordinatorReportInput) (*openCoordinatorOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		info, err := svc.ReportCoordinator(ctx, tok, domain.CoordinatorInfo{
			Ready:             in.Body.Ready,
			EndpointURL:       strings.TrimSpace(in.Body.EndpointURL),
			Metadata:          in.Body.Metadata,
			AcceptMoreWorkers: in.Body.AcceptMoreWorkers,
			RemainingWork:     in.Body.RemainingWork,
		})
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		out := &openCoordinatorOutput{}
		out.Body.TaskID = in.TaskID
		out.Body.Ready = info.Ready
		out.Body.EndpointURL = info.EndpointURL
		out.Body.Metadata = info.Metadata
		out.Body.AcceptMoreWorkers = info.AcceptMoreWorkers
		out.Body.RemainingWork = info.RemainingWork
		out.Body.UpdatedAt = info.UpdatedAt
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-get-coordinator",
		Method:      http.MethodGet,
		Path:        "/api/v1/open/runs/{task_id}/coordinator",
		Summary:     "[Open v1.1 / custom_coordinator] 自定义 Worker 轮询获取 Master 协调端点",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openCoordinatorGetInput) (*openCoordinatorOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		info, err := svc.GetCoordinator(ctx, tok)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		out := &openCoordinatorOutput{}
		out.Body.TaskID = in.TaskID
		out.Body.Ready = info.Ready
		out.Body.EndpointURL = info.EndpointURL
		out.Body.Metadata = info.Metadata
		out.Body.AcceptMoreWorkers = info.AcceptMoreWorkers
		out.Body.RemainingWork = info.RemainingWork
		out.Body.UpdatedAt = info.UpdatedAt
		if !info.Ready {
			out.Body.RetryAfterMS = 1000
		}
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "open-report-worker-status",
		Method:      http.MethodPost,
		Path:        "/api/v1/open/runs/{task_id}/workers/{allocation_id}/status",
		Summary:     "[Open v1.1 / custom_coordinator] 上报自定义分布式子节点状态",
		Tags:        []string{"OpenRunV1"},
		Security:    runTokenSecurity,
	}, func(ctx context.Context, in *openWorkerStatusInput) (*openAckOutput, error) {
		tok, err := verifyRunToken(ctx, tokens, in.Authorization, in.TaskID)
		if err != nil {
			return nil, err
		}
		ack, err := svc.ReportWorkerStatus(ctx, tok, in.AllocationID, in.Body.Status, in.Body.Reason)
		if err != nil {
			return nil, mapOpenRunError(err)
		}
		return &openAckOutput{Body: ack}, nil
	})
}

func verifyRunToken(ctx context.Context, tokens *service.TokenService, authHeader, taskID string) (domain.RunToken, error) {
	tok, err := tokens.Verify(ctx, authHeader, taskID)
	if err != nil {
		if errors.Is(err, service.ErrTokenRevoked) {
			return domain.RunToken{}, huma.Error409Conflict("run_token 已被吊销，请停止上报并退出", err)
		}
		return domain.RunToken{}, huma.Error401Unauthorized("run_token 无效或已过期", err)
	}
	return tok, nil
}

func mapOpenRunError(err error) error {
	switch {
	case errors.Is(err, store.ErrNotFound):
		return huma.Error404NotFound("任务、批次、分片或租约不存在", err)
	case errors.Is(err, service.ErrForbiddenRole), errors.Is(err, service.ErrCapabilityDisabled):
		return huma.Error403Forbidden(err.Error(), err)
	case errors.Is(err, service.ErrTaskAlreadyClosed):
		return huma.Error409Conflict(err.Error(), err)
	case errors.Is(err, service.ErrInvalidReportURL):
		return huma.Error400BadRequest(err.Error(), err)
	default:
		return huma.Error400BadRequest(err.Error(), err)
	}
}

func writeRawTokenError(w http.ResponseWriter, err error) {
	if errors.Is(err, service.ErrTokenRevoked) {
		http.Error(w, "run_token 已被吊销", http.StatusConflict)
		return
	}
	http.Error(w, "run_token 无效或已过期", http.StatusUnauthorized)
}

func writeRawServiceError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, store.ErrNotFound):
		http.Error(w, err.Error(), http.StatusNotFound)
	case errors.Is(err, service.ErrForbiddenRole), errors.Is(err, service.ErrCapabilityDisabled):
		http.Error(w, err.Error(), http.StatusForbidden)
	case errors.Is(err, service.ErrTaskAlreadyClosed):
		http.Error(w, err.Error(), http.StatusConflict)
	default:
		http.Error(w, err.Error(), http.StatusBadRequest)
	}
}
