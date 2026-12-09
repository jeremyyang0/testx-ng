package service

import (
	"archive/zip"
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// ReportStorage 抽象可插拔测试报告托管存储（默认本地卷，后续可扩展 MinIO / S3）。
type ReportStorage interface {
	SaveReportArchive(taskID string, zipBytes []byte) (entryURL string, fileCount int, err error)
	ReportDir() string
	CleanupExpired(ttl time.Duration) (removed int, err error)
}

// LocalReportStorage 将聚合后的 Allure / Playwright HTML 报告解压托管至本地卷，通过 `/reports/{task_id}/` 直接在线访问。
type LocalReportStorage struct {
	rootDir       string
	shardDir      string
	publicBaseURL string
	logger        *slog.Logger
}

func NewLocalReportStorage(rootDir, shardDir, publicBaseURL string, logger *slog.Logger) *LocalReportStorage {
	if strings.TrimSpace(rootDir) == "" {
		rootDir = filepath.Join(".", "data", "reports")
	}
	if logger == nil {
		logger = slog.Default()
	}
	_ = os.MkdirAll(rootDir, 0o755)
	return &LocalReportStorage{
		rootDir:       rootDir,
		shardDir:      shardDir,
		publicBaseURL: strings.TrimRight(publicBaseURL, "/"),
		logger:        logger,
	}
}

func (s *LocalReportStorage) ReportDir() string {
	return s.rootDir
}

func (s *LocalReportStorage) SaveReportArchive(taskID string, zipBytes []byte) (string, int, error) {
	safeID := strings.TrimSpace(taskID)
	if safeID == "" || strings.ContainsAny(safeID, `/\..`) {
		return "", 0, errors.New("非法的 task_id")
	}
	zr, err := zip.NewReader(bytes.NewReader(zipBytes), int64(len(zipBytes)))
	if err != nil {
		return "", 0, fmt.Errorf("无效的报告 ZIP 归档: %w", err)
	}

	destDir := filepath.Join(s.rootDir, safeID)
	_ = os.RemoveAll(destDir)
	if err := os.MkdirAll(destDir, 0o755); err != nil {
		return "", 0, fmt.Errorf("创建报告目录失败: %w", err)
	}
	absDest, err := filepath.Abs(destDir)
	if err != nil {
		return "", 0, err
	}

	fileCount := 0
	var totalBytes int64
	const maxExtractedBytes int64 = 512 * 1024 * 1024 // 512MB 防 zip bomb
	hasRootIndex := false
	firstHTML := ""

	for _, f := range zr.File {
		if f.FileInfo().IsDir() {
			continue
		}
		cleanRel := filepath.Clean(f.Name)
		if filepath.IsAbs(cleanRel) || strings.HasPrefix(cleanRel, "..") {
			continue
		}
		targetPath := filepath.Join(absDest, cleanRel)
		if !strings.HasPrefix(targetPath, absDest+string(os.PathSeparator)) {
			continue
		}
		if err := os.MkdirAll(filepath.Dir(targetPath), 0o755); err != nil {
			return "", 0, err
		}
		rc, err := f.Open()
		if err != nil {
			return "", 0, err
		}
		out, err := os.Create(targetPath)
		if err != nil {
			_ = rc.Close()
			return "", 0, err
		}
		written, copyErr := io.Copy(out, io.LimitReader(rc, maxExtractedBytes-totalBytes+1))
		_ = out.Close()
		_ = rc.Close()
		if copyErr != nil {
			return "", 0, copyErr
		}
		totalBytes += written
		if totalBytes > maxExtractedBytes {
			_ = os.RemoveAll(destDir)
			return "", 0, errors.New("报告解压体积超过 512MB 安全上限")
		}
		fileCount++

		slashRel := filepath.ToSlash(cleanRel)
		if strings.EqualFold(slashRel, "index.html") {
			hasRootIndex = true
		} else if firstHTML == "" && strings.HasSuffix(strings.ToLower(slashRel), ".html") {
			firstHTML = slashRel
		}
	}

	if fileCount == 0 {
		_ = os.RemoveAll(destDir)
		return "", 0, errors.New("报告压缩包内无有效文件")
	}

	entryFile := "index.html"
	if !hasRootIndex && firstHTML != "" {
		entryFile = firstHTML
	}
	entryPath := fmt.Sprintf("/reports/%s/%s", safeID, entryFile)
	if s.publicBaseURL != "" {
		return s.publicBaseURL + entryPath, fileCount, nil
	}
	return entryPath, fileCount, nil
}

// CleanupExpired 按 TTL 清理过期托管报告与本地分片目录。
func (s *LocalReportStorage) CleanupExpired(ttl time.Duration) (int, error) {
	if ttl <= 0 {
		return 0, nil
	}
	cutoff := time.Now().Add(-ttl)
	removed := 0
	for _, base := range []string{s.rootDir, s.shardDir} {
		if strings.TrimSpace(base) == "" {
			continue
		}
		entries, err := os.ReadDir(base)
		if err != nil {
			continue
		}
		for _, entry := range entries {
			info, err := entry.Info()
			if err != nil {
				continue
			}
			if info.ModTime().Before(cutoff) {
				if err := os.RemoveAll(filepath.Join(base, entry.Name())); err == nil {
					removed++
				}
			}
		}
	}
	return removed, nil
}

// RunTTLCleaner 启动后台每日/每小时清理循环，自动释放过期报告与分片磁盘占用。
func (s *LocalReportStorage) RunTTLCleaner(ctx context.Context, ttlDays int) {
	if ttlDays <= 0 {
		return
	}
	ttl := time.Duration(ttlDays) * 24 * time.Hour
	ticker := time.NewTicker(1 * time.Hour)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			if removed, _ := s.CleanupExpired(ttl); removed > 0 {
				s.logger.Info("已按 TTL 清理过期报告与分片目录", "removed", removed, "ttl_days", ttlDays)
			}
		}
	}
}
