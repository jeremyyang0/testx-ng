package service

import (
	"context"
	"errors"
	"math"
	"sort"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

// AnalyticsService 负责失败分析处理闭环、每日通过率趋势与跨任务不稳定用例（Flaky）统计。
type AnalyticsService struct {
	repo store.Store
}

func NewAnalyticsService(repo store.Store) *AnalyticsService {
	return &AnalyticsService{repo: repo}
}

func (s *AnalyticsService) GetFailureAnalysis(ctx context.Context, taskID string) (domain.FailureAnalysis, error) {
	if _, err := s.repo.GetTask(ctx, taskID); err != nil {
		return domain.FailureAnalysis{}, err
	}
	fa, err := s.repo.GetFailureAnalysis(ctx, taskID)
	if errors.Is(err, store.ErrNotFound) {
		return domain.FailureAnalysis{
			TaskID:   taskID,
			Status:   "pending",
			Category: "other",
		}, nil
	}
	return fa, err
}

func (s *AnalyticsService) SaveFailureAnalysis(ctx context.Context, fa domain.FailureAnalysis) (domain.FailureAnalysis, error) {
	if _, err := s.repo.GetTask(ctx, fa.TaskID); err != nil {
		return domain.FailureAnalysis{}, err
	}
	fa.Status = strings.ToLower(strings.TrimSpace(fa.Status))
	if fa.Status == "" {
		fa.Status = "pending"
	}
	switch fa.Status {
	case "pending", "in_progress", "resolved", "ignored":
	default:
		return domain.FailureAnalysis{}, errors.New("status 仅支持 pending / in_progress / resolved / ignored")
	}

	fa.Category = strings.ToLower(strings.TrimSpace(fa.Category))
	if fa.Category == "" {
		fa.Category = "other"
	}
	switch fa.Category {
	case "product_bug", "test_script", "environment", "flaky", "infra", "other":
	default:
		return domain.FailureAnalysis{}, errors.New("category 不合法")
	}
	if fa.IssueURL != "" && !isSafeHTTPURL(fa.IssueURL) {
		return domain.FailureAnalysis{}, errors.New("issue_url 必须为 http:// 或 https:// 协议")
	}
	fa.Owner = strings.TrimSpace(fa.Owner)
	fa.RootCause = strings.TrimSpace(fa.RootCause)
	fa.Resolution = strings.TrimSpace(fa.Resolution)
	fa.IssueURL = strings.TrimSpace(fa.IssueURL)
	return s.repo.UpsertFailureAnalysis(ctx, fa)
}

// ListFailureTriageItems 返回所有需要失败分析的终态任务及其当前处理状态。
func (s *AnalyticsService) ListFailureTriageItems(ctx context.Context, statusFilter, projectID string) ([]domain.FailureTriageItem, error) {
	tasks, err := s.repo.ListTasks(ctx)
	if err != nil {
		return nil, err
	}
	analyses, err := s.repo.ListFailureAnalyses(ctx)
	if err != nil {
		return nil, err
	}
	byTask := make(map[string]domain.FailureAnalysis, len(analyses))
	for _, a := range analyses {
		byTask[a.TaskID] = a
	}

	statusFilter = strings.ToLower(strings.TrimSpace(statusFilter))
	projectID = strings.TrimSpace(projectID)

	out := make([]domain.FailureTriageItem, 0)
	for _, task := range tasks {
		if projectID != "" && task.ProjectID != projectID {
			continue
		}
		if !domain.TaskNeedsFailureTriage(task) {
			continue
		}
		fa, has := byTask[task.ID]
		effectiveStatus := "pending"
		var ptr *domain.FailureAnalysis
		if has {
			effectiveStatus = fa.Status
			copied := fa
			ptr = &copied
		}
		if statusFilter != "" && statusFilter != "all" && effectiveStatus != statusFilter {
			continue
		}
		out = append(out, domain.FailureTriageItem{
			Task:     task,
			Analysis: ptr,
		})
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].Task.CreatedAt.After(out[j].Task.CreatedAt)
	})
	return out, nil
}

// Overview 计算时间窗口内的通过率趋势、待处理失败数、框架分布及不稳定用例 Top 榜。
func (s *AnalyticsService) Overview(ctx context.Context, days int, projectID string) (domain.AnalyticsOverview, error) {
	if days <= 0 {
		days = 14
	}
	if days > 90 {
		days = 90
	}
	tasks, err := s.repo.ListTasks(ctx)
	if err != nil {
		return domain.AnalyticsOverview{}, err
	}
	analyses, err := s.repo.ListFailureAnalyses(ctx)
	if err != nil {
		return domain.AnalyticsOverview{}, err
	}
	analysisByTask := make(map[string]domain.FailureAnalysis, len(analyses))
	for _, a := range analyses {
		analysisByTask[a.TaskID] = a
	}

	now := time.Now().UTC()
	startDay := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, time.UTC).AddDate(0, 0, -(days - 1))

	trendMap := make(map[string]*domain.DailyTrendPoint, days)
	orderedDates := make([]string, 0, days)
	for i := 0; i < days; i++ {
		d := startDay.AddDate(0, 0, i).Format("2006-01-02")
		orderedDates = append(orderedDates, d)
		trendMap[d] = &domain.DailyTrendPoint{Date: d}
	}

	fwMap := make(map[string]*domain.FrameworkUsageStat)
	projectID = strings.TrimSpace(projectID)

	type caseAgg struct {
		displayName  string
		total        int
		passed       int
		failed       int
		lastFailedAt *time.Time
		lastTaskID   string
	}
	caseStats := make(map[string]*caseAgg)

	overview := domain.AnalyticsOverview{
		WindowDays: days,
	}

	windowTasks := make([]domain.Task, 0)
	for _, task := range tasks {
		if projectID != "" && task.ProjectID != projectID {
			continue
		}
		if task.CreatedAt.Before(startDay) {
			continue
		}
		windowTasks = append(windowTasks, task)
		overview.TotalTasks++

		dateKey := task.CreatedAt.UTC().Format("2006-01-02")
		dayPoint := trendMap[dateKey]

		fw := fwMap[task.FrameworkName]
		if fw == nil {
			fw = &domain.FrameworkUsageStat{FrameworkName: task.FrameworkName}
			fwMap[task.FrameworkName] = fw
		}
		fw.TotalTasks++

		if domain.IsTerminalTaskStatus(task.Status) && task.Status != "cancelled" {
			overview.CompletedTasks++
			if dayPoint != nil {
				dayPoint.Total++
				dayPoint.CaseTotal += task.TotalCases
			}
			isPassed := task.Status == "completed" && task.Result != "failed" && task.Result != "error" && task.FailedCases == 0 && task.ErrorCases == 0
			if isPassed {
				overview.PassedTasks++
				fw.PassedTasks++
				if dayPoint != nil {
					dayPoint.Passed++
				}
			} else if task.Status == "error" || task.Status == "timeout" || task.Result == "error" {
				overview.FailedTasks++
				if dayPoint != nil {
					dayPoint.Errored++
				}
			} else {
				overview.FailedTasks++
				if dayPoint != nil {
					dayPoint.Failed++
				}
			}

			if domain.TaskNeedsFailureTriage(task) {
				fa, has := analysisByTask[task.ID]
				if !has || fa.Status == "pending" || fa.Status == "in_progress" {
					overview.PendingFailures++
				}
			}
		}
	}

	if overview.CompletedTasks > 0 {
		overview.TaskPassRate = round1(float64(overview.PassedTasks) * 100.0 / float64(overview.CompletedTasks))
	}

	// 汇总最近最多 120 个任务的用例结果识别跨任务不稳定用例（同时出现过 passed 与 failed/error）。
	sort.Slice(windowTasks, func(i, j int) bool { return windowTasks[i].CreatedAt.After(windowTasks[j].CreatedAt) })
	limit := len(windowTasks)
	if limit > 120 {
		limit = 120
	}
	for _, task := range windowTasks[:limit] {
		if !task.FrameworkSnapshot.Capabilities.CaseResults {
			continue
		}
		cases, cErr := s.repo.ListCasesByTask(ctx, task.ID)
		if cErr != nil {
			continue
		}
		for _, c := range cases {
			if c.Status != "passed" && c.Status != "failed" && c.Status != "error" {
				continue
			}
			agg := caseStats[c.CaseKey]
			if agg == nil {
				agg = &caseAgg{displayName: c.DisplayName}
				caseStats[c.CaseKey] = agg
			}
			if agg.displayName == "" && c.DisplayName != "" {
				agg.displayName = c.DisplayName
			}
			agg.total++
			if c.Status == "passed" {
				agg.passed++
			} else {
				agg.failed++
				ts := task.CreatedAt
				if c.CompletedAt != nil {
					ts = *c.CompletedAt
				}
				if agg.lastFailedAt == nil || ts.After(*agg.lastFailedAt) {
					copied := ts
					agg.lastFailedAt = &copied
					agg.lastTaskID = task.ID
				}
			}
		}
	}

	overview.DailyTrends = make([]domain.DailyTrendPoint, 0, len(orderedDates))
	for _, d := range orderedDates {
		pt := trendMap[d]
		if pt.Total > 0 {
			pt.PassRate = round1(float64(pt.Passed) * 100.0 / float64(pt.Total))
		}
		overview.DailyTrends = append(overview.DailyTrends, *pt)
	}

	overview.FrameworkBreakdown = make([]domain.FrameworkUsageStat, 0, len(fwMap))
	for _, item := range fwMap {
		if item.TotalTasks > 0 {
			item.PassRate = round1(float64(item.PassedTasks) * 100.0 / float64(item.TotalTasks))
		}
		overview.FrameworkBreakdown = append(overview.FrameworkBreakdown, *item)
	}
	sort.Slice(overview.FrameworkBreakdown, func(i, j int) bool {
		return overview.FrameworkBreakdown[i].TotalTasks > overview.FrameworkBreakdown[j].TotalTasks
	})

	overview.FlakyCases = make([]domain.FlakyCaseStat, 0)
	for key, agg := range caseStats {
		if agg.passed > 0 && agg.failed > 0 {
			overview.FlakyCases = append(overview.FlakyCases, domain.FlakyCaseStat{
				CaseKey:      key,
				DisplayName:  agg.displayName,
				TotalRuns:    agg.total,
				PassedRuns:   agg.passed,
				FailedRuns:   agg.failed,
				FailureRate:  round1(float64(agg.failed) * 100.0 / float64(agg.total)),
				LastFailedAt: agg.lastFailedAt,
				LastTaskID:   agg.lastTaskID,
			})
		}
	}
	sort.Slice(overview.FlakyCases, func(i, j int) bool {
		if overview.FlakyCases[i].FailedRuns != overview.FlakyCases[j].FailedRuns {
			return overview.FlakyCases[i].FailedRuns > overview.FlakyCases[j].FailedRuns
		}
		return overview.FlakyCases[i].FailureRate > overview.FlakyCases[j].FailureRate
	})
	if len(overview.FlakyCases) > 20 {
		overview.FlakyCases = overview.FlakyCases[:20]
	}

	return overview, nil
}

func round1(v float64) float64 {
	return math.Round(v*10) / 10
}
