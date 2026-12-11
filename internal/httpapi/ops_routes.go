package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"

	"github.com/danielgtaylor/huma/v2"
	"github.com/go-chi/chi/v5"

	"testx/internal/command"
	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

func registerOpsRoutes(
	r *chi.Mux,
	api huma.API,
	deps Dependencies,
	bus *command.Bus,
) {
	registerAuthRoutes(api, deps.Auth, deps.RBAC)
	if deps.Credentials != nil {
		registerGitCredentialRoutes(api, deps.Credentials)
	}
	if deps.Notifier != nil {
		registerWebhookRoutes(api, deps.Notifier)
	}
	if deps.Templates != nil {
		registerTemplateRoutes(api, deps.Templates, bus, deps.Auth)
	}
	if deps.Reports != nil {
		registerHostedReportRoutes(r, deps.OpenRuns, deps.Tokens, deps.Reports)
	}
}

// --- Git Credentials ---

type createGitCredentialInput struct {
	Body struct {
		Name        string `json:"name" minLength:"1" maxLength:"120"`
		HostPattern string `json:"host_pattern,omitempty"`
		AuthType    string `json:"auth_type,omitempty" enum:"token,basic" default:"token"`
		Username    string `json:"username,omitempty"`
		Secret      string `json:"secret" minLength:"1"`
	}
}

type gitCredentialOutput struct {
	Body domain.GitCredential
}

type gitCredentialListOutput struct {
	Body struct {
		Items []domain.GitCredential `json:"items"`
	}
}

type idPathInput struct {
	ID string `path:"id" minLength:"1"`
}

func registerGitCredentialRoutes(api huma.API, svc *service.CredentialService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-git-credential",
		Method:        http.MethodPost,
		Path:          "/api/v1/git-credentials",
		Summary:       "创建加密 Git 凭据（AES-256-GCM 落盘，永不回传明文）",
		Tags:          []string{"Security"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createGitCredentialInput) (*gitCredentialOutput, error) {
		cred, err := svc.Create(ctx, in.Body.Name, in.Body.HostPattern, in.Body.AuthType, in.Body.Username, in.Body.Secret)
		if err != nil {
			if errors.Is(err, store.ErrConflict) {
				return nil, huma.Error409Conflict("凭据名称已存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &gitCredentialOutput{Body: cred}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-git-credentials",
		Method:      http.MethodGet,
		Path:        "/api/v1/git-credentials",
		Summary:     "查询 Git 凭据列表（仅元信息）",
		Tags:        []string{"Security"},
	}, func(ctx context.Context, _ *struct{}) (*gitCredentialListOutput, error) {
		items, err := svc.List(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询凭据失败", err)
		}
		out := &gitCredentialListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-git-credential",
		Method:      http.MethodDelete,
		Path:        "/api/v1/git-credentials/{id}",
		Summary:     "删除 Git 凭据",
		Tags:        []string{"Security"},
	}, func(ctx context.Context, in *idPathInput) (*struct{}, error) {
		if err := svc.Delete(ctx, in.ID); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("凭据不存在", err)
			}
			return nil, huma.Error500InternalServerError("删除凭据失败", err)
		}
		return nil, nil
	})
}

// --- Webhooks ---

type webhookPayload struct {
	Name      string   `json:"name" minLength:"1" maxLength:"120"`
	Channel   string   `json:"channel,omitempty" enum:"webhook,feishu,dingtalk,wecom" default:"webhook"`
	URL       string   `json:"url" minLength:"1"`
	Secret    string   `json:"secret,omitempty"`
	Events    []string `json:"events,omitempty"`
	ProjectID string   `json:"project_id,omitempty"`
	IsActive  bool     `json:"is_active" default:"true"`
}

type createWebhookInput struct {
	Body webhookPayload
}

type updateWebhookInput struct {
	ID   string `path:"id" minLength:"1"`
	Body webhookPayload
}

type webhookOutput struct {
	Body domain.NotificationWebhook
}

type webhookListOutput struct {
	Body struct {
		Items []domain.NotificationWebhook `json:"items"`
	}
}

type simpleStatusOutput struct {
	Body struct {
		OK      bool   `json:"ok"`
		Message string `json:"message,omitempty"`
	}
}

func registerWebhookRoutes(api huma.API, svc *service.NotifierService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-webhook",
		Method:        http.MethodPost,
		Path:          "/api/v1/webhooks",
		Summary:       "创建任务终态通知 Webhook（支持通用 Webhook / 飞书 / 钉钉 / 企微）",
		Tags:          []string{"Notifications"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createWebhookInput) (*webhookOutput, error) {
		hook, err := svc.Create(ctx, domain.NotificationWebhook{
			Name:      in.Body.Name,
			Channel:   in.Body.Channel,
			URL:       in.Body.URL,
			Secret:    in.Body.Secret,
			Events:    in.Body.Events,
			ProjectID: in.Body.ProjectID,
			IsActive:  in.Body.IsActive,
		})
		if err != nil {
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &webhookOutput{Body: hook}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-webhook",
		Method:      http.MethodPut,
		Path:        "/api/v1/webhooks/{id}",
		Summary:     "更新通知 Webhook",
		Tags:        []string{"Notifications"},
	}, func(ctx context.Context, in *updateWebhookInput) (*webhookOutput, error) {
		hook, err := svc.Update(ctx, domain.NotificationWebhook{
			ID:        in.ID,
			Name:      in.Body.Name,
			Channel:   in.Body.Channel,
			URL:       in.Body.URL,
			Secret:    in.Body.Secret,
			Events:    in.Body.Events,
			ProjectID: in.Body.ProjectID,
			IsActive:  in.Body.IsActive,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("通知配置不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &webhookOutput{Body: hook}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-webhooks",
		Method:      http.MethodGet,
		Path:        "/api/v1/webhooks",
		Summary:     "查询通知 Webhook 列表",
		Tags:        []string{"Notifications"},
	}, func(ctx context.Context, _ *struct{}) (*webhookListOutput, error) {
		items, err := svc.List(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询通知列表失败", err)
		}
		out := &webhookListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-webhook",
		Method:      http.MethodDelete,
		Path:        "/api/v1/webhooks/{id}",
		Summary:     "删除通知 Webhook",
		Tags:        []string{"Notifications"},
	}, func(ctx context.Context, in *idPathInput) (*struct{}, error) {
		if err := svc.Delete(ctx, in.ID); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("通知配置不存在", err)
			}
			return nil, huma.Error500InternalServerError("删除通知配置失败", err)
		}
		return nil, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "test-webhook",
		Method:      http.MethodPost,
		Path:        "/api/v1/webhooks/{id}/test",
		Summary:     "发送一条测试通知验证连通性",
		Tags:        []string{"Notifications"},
	}, func(ctx context.Context, in *idPathInput) (*simpleStatusOutput, error) {
		if err := svc.SendTest(ctx, in.ID); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("通知配置不存在", err)
			}
			return nil, huma.Error400BadRequest("发送测试通知失败: "+err.Error(), err)
		}
		out := &simpleStatusOutput{}
		out.Body.OK = true
		out.Body.Message = "测试通知已发送"
		return out, nil
	})
}

// --- Task Templates & Cron ---

type templatePayload struct {
	Name                 string            `json:"name" minLength:"1" maxLength:"150"`
	Description          string            `json:"description,omitempty"`
	ProjectID            string            `json:"project_id" minLength:"1"`
	Branch               string            `json:"branch,omitempty"`
	Parallelism          int               `json:"parallelism,omitempty" default:"1"`
	PreferredMachineCode string            `json:"preferred_machine_code,omitempty"`
	TargetOSTypes        []string          `json:"target_os_types,omitempty"`
	RequireScreen        bool              `json:"require_screen,omitempty"`
	TimeoutSeconds       int               `json:"timeout_seconds,omitempty" default:"3600"`
	Params               map[string]any    `json:"params,omitempty"`
	ExtraCLIArgs         string            `json:"extra_cli_args,omitempty"`
	SetupScript          string            `json:"setup_script,omitempty"`
	SetupShell           string            `json:"setup_shell,omitempty"`
	SetupEnv             map[string]string `json:"setup_env,omitempty"`
	TeardownScript       string            `json:"teardown_script,omitempty"`
	TeardownShell        string            `json:"teardown_shell,omitempty"`
	TeardownEnv          map[string]string `json:"teardown_env,omitempty"`
	ScheduleType         string            `json:"schedule_type,omitempty" enum:",none,interval,cron"`
	CronExpr             string            `json:"cron_expr,omitempty"`
	IntervalMinutes      int               `json:"interval_minutes,omitempty"`
	CronEnabled          bool              `json:"cron_enabled,omitempty"`
}

type createTemplateInput struct {
	Body templatePayload
}

type updateTemplateInput struct {
	ID   string `path:"id" minLength:"1"`
	Body templatePayload
}

type runTemplateInput struct {
	ID   string `path:"id" minLength:"1"`
	Body struct {
		Name        string `json:"name,omitempty"`
		Description string `json:"description,omitempty"`
	}
}

type templateOutput struct {
	Body domain.TaskTemplate
}

type templateListOutput struct {
	Body struct {
		Items []domain.TaskTemplate `json:"items"`
	}
}

func registerTemplateRoutes(api huma.API, svc *service.TemplateService, bus *command.Bus, auth *service.AuthService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-template",
		Method:        http.MethodPost,
		Path:          "/api/v1/templates",
		Summary:       "创建可复用执行模板（支持 5 段 Cron 定时调度）",
		Tags:          []string{"Templates"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createTemplateInput) (*templateOutput, error) {
		res, err := bus.Run(ctx, "template.create", map[string]any{
			"name":                   in.Body.Name,
			"description":            in.Body.Description,
			"project_id":             in.Body.ProjectID,
			"branch":                 in.Body.Branch,
			"parallelism":            in.Body.Parallelism,
			"preferred_machine_code": in.Body.PreferredMachineCode,
			"target_os_types":        in.Body.TargetOSTypes,
			"require_screen":         in.Body.RequireScreen,
			"timeout_seconds":        in.Body.TimeoutSeconds,
			"params":                 in.Body.Params,
			"extra_cli_args":         in.Body.ExtraCLIArgs,
			"setup_script":           in.Body.SetupScript,
			"setup_shell":            in.Body.SetupShell,
			"setup_env":              in.Body.SetupEnv,
			"teardown_script":        in.Body.TeardownScript,
			"teardown_shell":         in.Body.TeardownShell,
			"teardown_env":           in.Body.TeardownEnv,
			"schedule_type":          in.Body.ScheduleType,
			"cron_expr":              in.Body.CronExpr,
			"interval_minutes":       in.Body.IntervalMinutes,
			"cron_enabled":           in.Body.CronEnabled,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &templateOutput{Body: res.Data.(domain.TaskTemplate)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-template",
		Method:      http.MethodPut,
		Path:        "/api/v1/templates/{id}",
		Summary:     "更新执行模板或启停 Cron 定时任务",
		Tags:        []string{"Templates"},
	}, func(ctx context.Context, in *updateTemplateInput) (*templateOutput, error) {
		res, err := bus.Run(ctx, "template.update", map[string]any{
			"template_id":            in.ID,
			"name":                   in.Body.Name,
			"description":            in.Body.Description,
			"project_id":             in.Body.ProjectID,
			"branch":                 in.Body.Branch,
			"parallelism":            in.Body.Parallelism,
			"preferred_machine_code": in.Body.PreferredMachineCode,
			"target_os_types":        in.Body.TargetOSTypes,
			"require_screen":         in.Body.RequireScreen,
			"timeout_seconds":        in.Body.TimeoutSeconds,
			"params":                 in.Body.Params,
			"extra_cli_args":         in.Body.ExtraCLIArgs,
			"setup_script":           in.Body.SetupScript,
			"setup_shell":            in.Body.SetupShell,
			"setup_env":              in.Body.SetupEnv,
			"teardown_script":        in.Body.TeardownScript,
			"teardown_shell":         in.Body.TeardownShell,
			"teardown_env":           in.Body.TeardownEnv,
			"schedule_type":          in.Body.ScheduleType,
			"cron_expr":              in.Body.CronExpr,
			"interval_minutes":       in.Body.IntervalMinutes,
			"cron_enabled":           in.Body.CronEnabled,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &templateOutput{Body: res.Data.(domain.TaskTemplate)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-templates",
		Method:      http.MethodGet,
		Path:        "/api/v1/templates",
		Summary:     "查询执行模板列表",
		Tags:        []string{"Templates"},
	}, func(ctx context.Context, _ *struct{}) (*templateListOutput, error) {
		items, err := svc.List(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询模板列表失败", err)
		}
		out := &templateListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-template",
		Method:      http.MethodGet,
		Path:        "/api/v1/templates/{id}",
		Summary:     "查询单个执行模板详情",
		Tags:        []string{"Templates"},
	}, func(ctx context.Context, in *idPathInput) (*templateOutput, error) {
		tpl, err := svc.Get(ctx, in.ID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("模板不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询模板失败", err)
		}
		return &templateOutput{Body: tpl}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-template",
		Method:      http.MethodDelete,
		Path:        "/api/v1/templates/{id}",
		Summary:     "删除执行模板",
		Tags:        []string{"Templates"},
	}, func(ctx context.Context, in *idPathInput) (*struct{}, error) {
		if _, err := bus.Run(ctx, "template.delete", map[string]any{
			"template_id": in.ID,
		}, webCommandContext(ctx, auth)); err != nil {
			return nil, commandErrorToHuma(err)
		}
		return nil, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "run-template",
		Method:        http.MethodPost,
		Path:          "/api/v1/templates/{id}/run",
		Summary:       "从模板一键触发一次测试执行任务（支持覆盖任务名称与描述）",
		Tags:          []string{"Templates"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *runTemplateInput) (*taskOutput, error) {
		res, err := bus.Run(ctx, "template.run", map[string]any{
			"template_id": in.ID,
			"name":        in.Body.Name,
			"description": in.Body.Description,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &taskOutput{Body: res.Data.(domain.Task)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-template-tasks",
		Method:      http.MethodGet,
		Path:        "/api/v1/templates/{id}/tasks",
		Summary:     "查询由指定执行模板触发过的历史任务列表",
		Tags:        []string{"Templates"},
	}, func(ctx context.Context, in *idPathInput) (*taskListOutput, error) {
		items, err := svc.ListTasks(ctx, in.ID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("模板不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询模板历史任务失败", err)
		}
		out := &taskListOutput{}
		out.Body.Items = items
		return out, nil
	})
}

// --- Hosted HTML Report Upload & Static Serving ---

func registerHostedReportRoutes(
	r *chi.Mux,
	openRuns *service.OpenRunService,
	tokens *service.TokenService,
	reports service.ReportStorage,
) {
	// Open Run 报告归档上传（接收 ZIP 压缩包并自动解压托管至 `/reports/{task_id}/`）
	r.Post("/api/v1/open/runs/{task_id}/report", func(w http.ResponseWriter, req *http.Request) {
		taskID := chi.URLParam(req, "task_id")
		tok, err := tokens.Verify(req.Context(), req.Header.Get("Authorization"), taskID)
		if err != nil {
			writeOpenTokenError(w, err)
			return
		}

		reportType := strings.TrimSpace(req.URL.Query().Get("report_type"))
		entryFile := strings.TrimSpace(req.URL.Query().Get("entry"))
		var zipBytes []byte
		ct := strings.ToLower(req.Header.Get("Content-Type"))
		if strings.HasPrefix(ct, "multipart/form-data") {
			if err := req.ParseMultipartForm(128 << 20); err != nil {
				http.Error(w, "解析 multipart 报告失败: "+err.Error(), http.StatusBadRequest)
				return
			}
			if reportType == "" {
				reportType = strings.TrimSpace(req.FormValue("report_type"))
			}
			if entryFile == "" {
				entryFile = strings.TrimSpace(req.FormValue("entry"))
			}
			file, _, err := req.FormFile("file")
			if err != nil {
				http.Error(w, "缺少 file 字段", http.StatusBadRequest)
				return
			}
			defer file.Close()
			zipBytes, err = io.ReadAll(io.LimitReader(file, 256<<20))
			if err != nil {
				http.Error(w, "读取报告文件失败", http.StatusBadRequest)
				return
			}
		} else {
			var err error
			zipBytes, err = io.ReadAll(io.LimitReader(req.Body, 256<<20))
			if err != nil {
				http.Error(w, "读取报告内容失败", http.StatusBadRequest)
				return
			}
		}

		meta, err := openRuns.UploadReportArchiveWithOptions(req.Context(), tok, zipBytes, service.ReportUploadOptions{
			ReportType: reportType,
			EntryFile:  entryFile,
		})
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusCreated)
		_ = json.NewEncoder(w).Encode(map[string]any{
			"ok":          true,
			"task_id":     taskID,
			"report_type": meta.ReportType,
			"entry_file":  meta.EntryFile,
			"result_url":  meta.EntryURL,
			"file_count":  meta.FileCount,
		})
	})

	// 静态报告托管路由：/reports/{task_id}/*
	reportDir := reports.ReportDir()
	if absDir, err := filepath.Abs(reportDir); err == nil {
		_ = os.MkdirAll(absDir, 0o755)
		fs := http.StripPrefix("/reports/", http.FileServer(http.Dir(absDir)))
		r.Get("/reports/*", func(w http.ResponseWriter, req *http.Request) {
			fs.ServeHTTP(w, req)
		})
	}
}

func writeOpenTokenError(w http.ResponseWriter, err error) {
	w.Header().Set("Content-Type", "application/json")
	if errors.Is(err, service.ErrTokenRevoked) {
		w.WriteHeader(http.StatusConflict)
		_ = json.NewEncoder(w).Encode(map[string]string{"error": "token_revoked", "detail": err.Error()})
		return
	}
	w.WriteHeader(http.StatusUnauthorized)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": "unauthorized", "detail": err.Error()})
}
