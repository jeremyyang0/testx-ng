package domain

import "time"

// FailureAnalysis 记录一次失败/异常测试任务的归因分类与处理闭环。
type FailureAnalysis struct {
	TaskID     string    `json:"task_id"`
	Status     string    `json:"status"`   // pending / in_progress / resolved / ignored
	Category   string    `json:"category"` // product_bug / test_script / environment / flaky / infra / other
	Owner      string    `json:"owner,omitempty"`
	RootCause  string    `json:"root_cause,omitempty"`
	Resolution string    `json:"resolution,omitempty"`
	IssueURL   string    `json:"issue_url,omitempty"`
	UpdatedBy  string    `json:"updated_by,omitempty"`
	CreatedAt  time.Time `json:"created_at"`
	UpdatedAt  time.Time `json:"updated_at"`
}

// FailureTriageItem 聚合失败任务基础信息与其当前处理记录，供失败分析看板展示。
type FailureTriageItem struct {
	Task     Task             `json:"task"`
	Analysis *FailureAnalysis `json:"analysis,omitempty"`
}

// DailyTrendPoint 记录单日任务执行通过/失败/异常分布。
type DailyTrendPoint struct {
	Date      string  `json:"date"` // YYYY-MM-DD
	Total     int     `json:"total"`
	Passed    int     `json:"passed"`
	Failed    int     `json:"failed"`
	Errored   int     `json:"errored"`
	PassRate  float64 `json:"pass_rate"`
	CaseTotal int     `json:"case_total"`
}

// FlakyCaseStat 统计近一段时间内跨任务出现过“既通过又失败”的不稳定用例。
type FlakyCaseStat struct {
	CaseKey       string     `json:"case_key"`
	DisplayName   string     `json:"display_name,omitempty"`
	TotalRuns     int        `json:"total_runs"`
	PassedRuns    int        `json:"passed_runs"`
	FailedRuns    int        `json:"failed_runs"`
	FailureRate   float64    `json:"failure_rate"`
	LastFailedAt  *time.Time `json:"last_failed_at,omitempty"`
	LastTaskID    string     `json:"last_task_id,omitempty"`
}

// FrameworkUsageStat 统计各测试框架在时间窗口内的执行占比与通过率。
type FrameworkUsageStat struct {
	FrameworkName string  `json:"framework_name"`
	TotalTasks    int     `json:"total_tasks"`
	PassedTasks   int     `json:"passed_tasks"`
	PassRate      float64 `json:"pass_rate"`
}

// AnalyticsOverview 汇总工作台质量度量与趋势数据。
type AnalyticsOverview struct {
	WindowDays         int                  `json:"window_days"`
	TotalTasks         int                  `json:"total_tasks"`
	CompletedTasks     int                  `json:"completed_tasks"`
	PassedTasks        int                  `json:"passed_tasks"`
	FailedTasks        int                  `json:"failed_tasks"`
	PendingFailures    int                  `json:"pending_failures"`
	TaskPassRate       float64              `json:"task_pass_rate"`
	DailyTrends        []DailyTrendPoint    `json:"daily_trends"`
	FlakyCases         []FlakyCaseStat      `json:"flaky_cases"`
	FrameworkBreakdown []FrameworkUsageStat `json:"framework_breakdown"`
}

// TaskNeedsFailureTriage 判断一个已终态任务是否需要进入失败分析闭环。
func TaskNeedsFailureTriage(t Task) bool {
	if !IsTerminalTaskStatus(t.Status) || t.Status == "cancelled" {
		return false
	}
	if t.Status == "failed" || t.Status == "error" || t.Status == "timeout" {
		return true
	}
	if t.Result == "failed" || t.Result == "error" {
		return true
	}
	return t.FailedCases > 0 || t.ErrorCases > 0
}
