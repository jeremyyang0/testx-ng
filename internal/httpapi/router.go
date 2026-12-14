package httpapi

import (
	"context"
	"net/http"
	"os"
	"path/filepath"
	"strings"

	"github.com/danielgtaylor/huma/v2"
	"github.com/danielgtaylor/huma/v2/adapters/humachi"
	"github.com/go-chi/chi/v5"
	"github.com/go-chi/chi/v5/middleware"

	"testx/internal/command"
	"testx/internal/domain"
	"testx/internal/service"
)

// Dependencies 汇总 HTTP 路由装配所需的业务服务。
type Dependencies struct {
	Frameworks  *service.FrameworkService
	Bridge      *service.BridgeService
	OpenRuns    *service.OpenRunService
	Tokens      *service.TokenService
	Auth        *service.AuthService
	RBAC        *service.RBACService
	Credentials *service.CredentialService
	Notifier    *service.NotifierService
	Templates   *service.TemplateService
	Analytics   *service.AnalyticsService
	HCI         *service.HCIService
	Alerts      *service.AlertService
	Commands    *command.Bus
	Reports     service.ReportStorage
	WebDistDir  string
}

// NewRouter 装配 chi/v5 路由器与 huma/v2 OpenAPI 3.1 服务（自动暴露 /openapi.yaml 与 /docs）。
func NewRouter(deps Dependencies) http.Handler {
	r := chi.NewMux()
	r.Use(middleware.RequestID)
	r.Use(middleware.RealIP)
	r.Use(middleware.Recoverer)
	r.Use(corsMiddleware)
	r.Use(authMiddleware(deps.Auth, deps.RBAC))

	cfg := huma.DefaultConfig("TestX NG Execution Core", "1.3.0")
	cfg.Info.Description = "TestX 新一代中心化框架管理、平台原生 xrun 用例队列编排、生产运维基建、RBAC 权限治理与开放 HTTP 执行接入内核（Go + chi + huma/v2）。"
	cfg.Components.SecuritySchemes = map[string]*huma.SecurityScheme{
		"runTokenAuth": {
			Type:         "http",
			Scheme:       "bearer",
			BearerFormat: "OpaqueRunToken",
			Description:  "平台单次任务角色派发签发的 TESTX_RUN_TOKEN（Authorization: Bearer <token>）",
		},
	}

	api := humachi.New(r, cfg)

	bus := deps.Commands
	if bus == nil {
		if built, err := command.NewRegistry(command.Deps{
			Frameworks: deps.Frameworks,
			Bridge:     deps.Bridge,
			Templates:  deps.Templates,
			Analytics:  deps.Analytics,
			RBAC:       deps.RBAC,
			HCI:        deps.HCI,
		}); err == nil {
			bus = built
		}
	}

	registerHealthRoutes(api)
	registerFrameworkRoutes(api, deps.Frameworks, bus, deps.Auth)
	registerProjectRoutes(api, deps.Bridge, bus, deps.Auth)
	registerMachineRoutes(api, deps.Bridge)
	registerMachineOpsProxyRoutes(r, deps.Bridge)
	registerHCIRoutes(r, api, deps.HCI, deps.Bridge)
	registerAlertRoutes(api, deps.Alerts)
	registerTaskRoutes(r, api, deps.Bridge, bus, deps.Auth)
	registerAgentBridgeRoutes(api, deps.Bridge)
	registerOpenRunRoutes(r, api, deps.OpenRuns, deps.Tokens)
	registerOpsRoutes(r, api, deps, bus)
	registerAnalyticsAndTriageRoutes(api, deps.Analytics, bus, deps.Auth)
	registerCommandRoutes(api, bus, deps.Auth)
	registerRBACRoutes(api, deps.RBAC)

	// 路由全部注册完成后自动同步 OpenAPI + Chi 受控接口目录并幂等初始化默认超管与内置角色
	if deps.RBAC != nil {
		deps.RBAC.SetAPIScanner(func() []domain.APIRoute {
			return collectManagedAPIs(api)
		})
		adminUser, adminPass := "admin", "admin123"
		if deps.Auth != nil {
			adminUser = deps.Auth.AdminUsername()
			adminPass = deps.Auth.AdminPassword()
		}
		_ = deps.RBAC.EnsureSeeded(context.Background(), adminUser, adminPass)
	}

	mountWebSPA(r, deps.WebDistDir)

	return r
}

func corsMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		origin := req.Header.Get("Origin")
		if origin != "" {
			w.Header().Set("Access-Control-Allow-Origin", origin)
			w.Header().Set("Vary", "Origin")
		} else {
			w.Header().Set("Access-Control-Allow-Origin", "*")
		}
		w.Header().Set("Access-Control-Allow-Methods", "GET, POST, PUT, PATCH, DELETE, OPTIONS")
		w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type, Accept")
		if req.Method == http.MethodOptions {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, req)
	})
}

func mountWebSPA(r *chi.Mux, distDir string) {
	distDir = strings.TrimSpace(distDir)
	if distDir == "" {
		return
	}
	indexPath := filepath.Join(distDir, "index.html")
	if info, err := os.Stat(indexPath); err != nil || info.IsDir() {
		return
	}
	absDist, err := filepath.Abs(distDir)
	if err != nil {
		return
	}
	fileServer := http.FileServer(http.Dir(absDist))

	serveSPA := func(w http.ResponseWriter, req *http.Request) {
		p := req.URL.Path
		if strings.HasPrefix(p, "/api/") || p == "/api" || strings.HasPrefix(p, "/reports/") || p == "/openapi.yaml" || p == "/openapi.json" || p == "/docs" || p == "/healthz" {
			http.NotFound(w, req)
			return
		}
		clean := filepath.Clean(strings.TrimPrefix(p, "/"))
		if clean != "." && clean != "" && !strings.HasPrefix(clean, "..") {
			candidate := filepath.Join(absDist, clean)
			if info, statErr := os.Stat(candidate); statErr == nil && !info.IsDir() {
				fileServer.ServeHTTP(w, req)
				return
			}
		}
		http.ServeFile(w, req, filepath.Join(absDist, "index.html"))
	}

	r.Get("/", serveSPA)
	r.NotFound(serveSPA)
}

type healthOutput struct {
	Body struct {
		Status  string `json:"status" example:"ok"`
		Service string `json:"service" example:"testx-ng"`
	}
}

func registerHealthRoutes(api huma.API) {
	huma.Register(api, huma.Operation{
		OperationID: "health-check",
		Method:      http.MethodGet,
		Path:        "/healthz",
		Summary:     "服务健康检查",
		Tags:        []string{"System"},
	}, func(ctx context.Context, _ *struct{}) (*healthOutput, error) {
		out := &healthOutput{}
		out.Body.Status = "ok"
		out.Body.Service = "testx-ng"
		return out, nil
	})
}
