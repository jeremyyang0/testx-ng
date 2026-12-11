package service

import (
	"archive/zip"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"
)

var reportTypePattern = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{0,31}$`)

// ReportUploadOptions 描述托管报告的扩展类型与入口页（默认 allure，预留 playwright/html/junit 等其他报告托管）。
type ReportUploadOptions struct {
	ReportType string `json:"report_type,omitempty"`
	EntryFile  string `json:"entry_file,omitempty"`
}

// ReportArchiveMeta 记录托管报告元数据（落盘至 reports/{task_id}/.testx-report.json）。
type ReportArchiveMeta struct {
	ReportType string    `json:"report_type"`
	EntryFile  string    `json:"entry_file"`
	EntryURL   string    `json:"entry_url"`
	FileCount  int       `json:"file_count"`
	UploadedAt time.Time `json:"uploaded_at"`
}

// ReportStorage 抽象可插拔测试报告托管存储（默认本地卷，支持多类型静态报告托管，后续可扩展 MinIO / S3）。
type ReportStorage interface {
	SaveReportArchive(taskID string, zipBytes []byte) (entryURL string, fileCount int, err error)
	SaveReportArchiveWithOptions(taskID string, zipBytes []byte, opts ReportUploadOptions) (ReportArchiveMeta, error)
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
	meta, err := s.SaveReportArchiveWithOptions(taskID, zipBytes, ReportUploadOptions{ReportType: "allure"})
	if err != nil {
		return "", 0, err
	}
	return meta.EntryURL, meta.FileCount, nil
}

func (s *LocalReportStorage) SaveReportArchiveWithOptions(taskID string, zipBytes []byte, opts ReportUploadOptions) (ReportArchiveMeta, error) {
	safeID := strings.TrimSpace(taskID)
	if safeID == "" || strings.ContainsAny(safeID, `/\..`) {
		return ReportArchiveMeta{}, errors.New("非法的 task_id")
	}
	reportType := strings.ToLower(strings.TrimSpace(opts.ReportType))
	if reportType == "" {
		reportType = "allure"
	}
	if !reportTypePattern.MatchString(reportType) {
		return ReportArchiveMeta{}, fmt.Errorf("非法的 report_type: %q", opts.ReportType)
	}
	customEntry := filepath.ToSlash(strings.TrimPrefix(filepath.Clean(strings.TrimSpace(opts.EntryFile)), "/"))
	if customEntry == "." || strings.HasPrefix(customEntry, "..") {
		customEntry = ""
	}

	zr, err := zip.NewReader(bytes.NewReader(zipBytes), int64(len(zipBytes)))
	if err != nil {
		return ReportArchiveMeta{}, fmt.Errorf("无效的报告 ZIP 归档: %w", err)
	}

	destDir := filepath.Join(s.rootDir, safeID)
	_ = os.RemoveAll(destDir)
	if err := os.MkdirAll(destDir, 0o755); err != nil {
		return ReportArchiveMeta{}, fmt.Errorf("创建报告目录失败: %w", err)
	}
	absDest, err := filepath.Abs(destDir)
	if err != nil {
		return ReportArchiveMeta{}, err
	}

	fileCount := 0
	var totalBytes int64
	const maxExtractedBytes int64 = 512 * 1024 * 1024 // 512MB 防 zip bomb
	hasRootIndex := false
	hasCustomEntry := false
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
			return ReportArchiveMeta{}, err
		}
		rc, err := f.Open()
		if err != nil {
			return ReportArchiveMeta{}, err
		}
		out, err := os.Create(targetPath)
		if err != nil {
			_ = rc.Close()
			return ReportArchiveMeta{}, err
		}
		written, copyErr := io.Copy(out, io.LimitReader(rc, maxExtractedBytes-totalBytes+1))
		_ = out.Close()
		_ = rc.Close()
		if copyErr != nil {
			return ReportArchiveMeta{}, copyErr
		}
		totalBytes += written
		if totalBytes > maxExtractedBytes {
			_ = os.RemoveAll(destDir)
			return ReportArchiveMeta{}, errors.New("报告解压体积超过 512MB 安全上限")
		}
		fileCount++

		slashRel := filepath.ToSlash(cleanRel)
		if customEntry != "" && strings.EqualFold(slashRel, customEntry) {
			hasCustomEntry = true
		}
		if strings.EqualFold(slashRel, "index.html") {
			hasRootIndex = true
		} else if firstHTML == "" && strings.HasSuffix(strings.ToLower(slashRel), ".html") {
			firstHTML = slashRel
		}
	}

	if fileCount == 0 {
		_ = os.RemoveAll(destDir)
		return ReportArchiveMeta{}, errors.New("报告压缩包内无有效文件")
	}

	entryFile := "index.html"
	if hasCustomEntry {
		entryFile = customEntry
	} else if !hasRootIndex && firstHTML != "" {
		entryFile = firstHTML
	}
	entryPath := fmt.Sprintf("/reports/%s/%s", safeID, entryFile)
	entryURL := entryPath
	if s.publicBaseURL != "" {
		entryURL = s.publicBaseURL + entryPath
	}
	meta := ReportArchiveMeta{
		ReportType: reportType,
		EntryFile:  entryFile,
		EntryURL:   entryURL,
		FileCount:  fileCount,
		UploadedAt: time.Now().UTC(),
	}
	if rawMeta, err := json.MarshalIndent(meta, "", "  "); err == nil {
		_ = os.WriteFile(filepath.Join(absDest, ".testx-report.json"), rawMeta, 0o644)
	}
	return meta, nil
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
