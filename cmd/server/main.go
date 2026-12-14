package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"testx/internal/command"
	"testx/internal/config"
	"testx/internal/httpapi"
	"testx/internal/service"
	"testx/internal/store"
	"testx/internal/store/memory"
	"testx/internal/store/postgres"
)

func main() {
	logger := slog.New(slog.NewTextHandler(os.Stdout, &slog.HandlerOptions{Level: slog.LevelInfo}))
	cfg := config.LoadFromEnv()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	var repo store.Store
	if cfg.DatabaseURL != "" {
		pgStore, err := postgres.New(ctx, cfg.DatabaseURL, cfg.ShardDir)
		if err != nil {
			logger.Error("初始化 PostgreSQL 存储失败", "error", err)
			os.Exit(1)
		}
		defer pgStore.Close()
		repo = pgStore
		logger.Info("已连接 PostgreSQL 存储并完成数据库迁移")
	} else {
		repo = memory.New()
		logger.Info("未配置 TESTX_DATABASE_URL，使用内存仓储启动（适合本地联调与验证）")
	}

	tokenSvc := service.NewTokenService(repo)
	frameworkSvc := service.NewFrameworkService(repo)
	if seeded, err := frameworkSvc.EnsureDefaultFrameworks(ctx); err != nil {
		logger.Warn("初始化默认测试框架失败", "error", err)
	} else if seeded > 0 {
		logger.Info("已初始化默认测试框架（MarkRunner / Pytest）", "count", seeded)
	}
	rbacSvc, err := service.NewRBACService(repo)
	if err != nil {
		logger.Error("初始化 Casbin RBAC 权限引擎失败", "error", err)
		os.Exit(1)
	}
	authSvc := service.NewAuthService(cfg.AuthEnabled, cfg.AdminUsername, cfg.AdminPassword, cfg.JWTSecret)
	authSvc.SetRBAC(rbacSvc)
	authSvc.SetGuestReadEnabled(cfg.GuestReadEnabled)
	credSvc := service.NewCredentialService(repo, cfg.SecretKey)
	notifierSvc := service.NewNotifierService(repo, cfg.PublicBaseURL, logger)
	alertSvc := service.NewAlertService(repo)
	hciSvc := service.NewHCIService(repo, cfg.SecretKey, alertSvc, cfg.HCIOrchestratorInterval, logger)
	reportStorage := service.NewLocalReportStorage(cfg.ReportDir, cfg.ShardDir, cfg.PublicBaseURL, logger)

	openRunSvc := service.NewOpenRunService(repo, tokenSvc)
	openRunSvc.SetNotifier(notifierSvc)
	openRunSvc.SetReportStorage(reportStorage)

	bridgeSvc := service.NewBridgeService(repo, tokenSvc)
	bridgeSvc.SetNotifier(notifierSvc)

	dispatcher := service.NewDispatcher(repo, tokenSvc, cfg.OpenAPIBaseURL, cfg.HeartbeatTimeout, logger)
	dispatcher.SetCredentials(credSvc)
	dispatcher.SetNotifier(notifierSvc)

	bridgeSvc.SetDispatcher(dispatcher)
	openRunSvc.SetDispatcher(dispatcher)
	if cfg.HCIEnabled {
		dispatcher.SetHCIWake(hciSvc.Orchestrator().Notify)
		bridgeSvc.SetHCIWake(hciSvc.Orchestrator().Notify)
		hciSvc.Orchestrator().SetDispatchWake(dispatcher.Notify)
	}

	templateSvc := service.NewTemplateService(repo, bridgeSvc, logger)
	analyticsSvc := service.NewAnalyticsService(repo)
	cmdBus, err := command.NewRegistry(command.Deps{
		Frameworks: frameworkSvc,
		Bridge:     bridgeSvc,
		Templates:  templateSvc,
		Analytics:  analyticsSvc,
		RBAC:       rbacSvc,
		HCI:        hciSvc,
	})
	if err != nil {
		logger.Error("初始化统一命令总线失败", "error", err)
		os.Exit(1)
	}
	logger.Info("已注册统一业务命令总线", "commands", len(cmdBus.All()))

	go dispatcher.Run(ctx)
	go templateSvc.RunCronLoop(ctx)
	go reportStorage.RunTTLCleaner(ctx, cfg.ArtifactTTLDays)
	if cfg.HCIEnabled {
		go hciSvc.Orchestrator().Run(ctx)
	}

	handler := httpapi.NewRouter(httpapi.Dependencies{
		Frameworks:  frameworkSvc,
		Bridge:      bridgeSvc,
		OpenRuns:    openRunSvc,
		Tokens:      tokenSvc,
		Auth:        authSvc,
		RBAC:        rbacSvc,
		Credentials: credSvc,
		Notifier:    notifierSvc,
		Templates:   templateSvc,
		Analytics:   analyticsSvc,
		HCI:         hciSvc,
		Alerts:      alertSvc,
		Commands:    cmdBus,
		Reports:     reportStorage,
		WebDistDir:  cfg.WebDistDir,
	})

	srv := &http.Server{
		Addr:              cfg.ServerAddr,
		Handler:           handler,
		ReadHeaderTimeout: 10 * time.Second,
	}

	baseURL := cfg.ServerAddr
	if strings.HasPrefix(baseURL, ":") {
		baseURL = "127.0.0.1" + baseURL
	}
	baseURL = "http://" + baseURL

	go func() {
		logger.Info("TestX NG 执行内核已启动",
			"addr", cfg.ServerAddr,
			"open_api_base_url", cfg.OpenAPIBaseURL,
			"public_base_url", cfg.PublicBaseURL,
			"auth_enabled", cfg.AuthEnabled,
			"report_dir", cfg.ReportDir,
			"artifact_ttl_days", cfg.ArtifactTTLDays,
			"web_ui", baseURL+"/",
			"docs", baseURL+"/docs",
		)
		if err := srv.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			logger.Error("HTTP 服务异常退出", "error", err)
			stop()
		}
	}()

	<-ctx.Done()
	logger.Info("收到停止信号，正在优雅关闭 TestX NG")

	shutdownCtx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := srv.Shutdown(shutdownCtx); err != nil {
		logger.Error("优雅关闭超时", "error", err)
	}
}
