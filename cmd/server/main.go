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
		logger.Info("已连接 PostgreSQL 存储并完成核心迁移")
	} else {
		repo = memory.New()
		logger.Info("未配置 TESTX_DATABASE_URL，使用内存仓储启动（适合本地联调与验证）")
	}

	tokenSvc := service.NewTokenService(repo)
	frameworkSvc := service.NewFrameworkService(repo)
	openRunSvc := service.NewOpenRunService(repo, tokenSvc)
	bridgeSvc := service.NewBridgeService(repo, tokenSvc)

	dispatcher := service.NewDispatcher(repo, tokenSvc, cfg.OpenAPIBaseURL, cfg.HeartbeatTimeout, logger)
	bridgeSvc.SetDispatcher(dispatcher)
	openRunSvc.SetDispatcher(dispatcher)

	go dispatcher.Run(ctx)

	handler := httpapi.NewRouter(httpapi.Dependencies{
		Frameworks: frameworkSvc,
		Bridge:     bridgeSvc,
		OpenRuns:   openRunSvc,
		Tokens:     tokenSvc,
		WebDistDir: cfg.WebDistDir,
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
			"web_ui", baseURL+"/",
			"web_dist_dir", cfg.WebDistDir,
			"docs", baseURL+"/docs",
			"openapi", baseURL+"/openapi.yaml",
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
