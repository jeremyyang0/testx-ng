package service

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// TemplateService 管理可复用执行模板与定时触发调度（支持手动 / 固定间隔分钟 / 5 段 Cron）。
type TemplateService struct {
	repo   store.Store
	bridge *BridgeService
	logger *slog.Logger
}

func NewTemplateService(repo store.Store, bridge *BridgeService, logger *slog.Logger) *TemplateService {
	if logger == nil {
		logger = slog.Default()
	}
	return &TemplateService{
		repo:   repo,
		bridge: bridge,
		logger: logger,
	}
}

func (s *TemplateService) Create(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	if err := s.validate(ctx, &tpl); err != nil {
		return domain.TaskTemplate{}, err
	}
	tpl.ID = uuid.NewString()
	tpl.NextRunAt = ComputeNextRunAt(tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled, time.Now())
	return s.repo.CreateTemplate(ctx, tpl)
}

func (s *TemplateService) Update(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	if err := s.validate(ctx, &tpl); err != nil {
		return domain.TaskTemplate{}, err
	}
	if tpl.LastTriggeredAt == nil {
		if existing, err := s.repo.GetTemplate(ctx, tpl.ID); err == nil {
			tpl.LastTriggeredAt = existing.LastTriggeredAt
		}
	}
	tpl.NextRunAt = ComputeNextRunAt(tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled, time.Now())
	return s.repo.UpdateTemplate(ctx, tpl)
}

func (s *TemplateService) Get(ctx context.Context, id string) (domain.TaskTemplate, error) {
	return s.repo.GetTemplate(ctx, id)
}

func (s *TemplateService) List(ctx context.Context) ([]domain.TaskTemplate, error) {
	return s.repo.ListTemplates(ctx)
}

func (s *TemplateService) Delete(ctx context.Context, id string) error {
	return s.repo.DeleteTemplate(ctx, id)
}

func (s *TemplateService) ListTasks(ctx context.Context, templateID string) ([]domain.Task, error) {
	if _, err := s.repo.GetTemplate(ctx, templateID); err != nil {
		return nil, err
	}
	return s.repo.ListTasksByTemplate(ctx, templateID)
}

// RunTemplate 从指定模板一键创建并派发一次测试执行任务。
func (s *TemplateService) RunTemplate(ctx context.Context, id string, customName string) (domain.Task, error) {
	return s.RunTemplateWithOptions(ctx, id, customName, "")
}

// RunTemplateWithOptions 支持覆盖本次任务的自定义名称与描述，并记录模板来源与下次定时时间。
func (s *TemplateService) RunTemplateWithOptions(ctx context.Context, id, customName, customDescription string) (domain.Task, error) {
	tpl, err := s.repo.GetTemplate(ctx, id)
	if err != nil {
		return domain.Task{}, err
	}
	now := time.Now()
	name := strings.TrimSpace(customName)
	if name == "" {
		name = fmt.Sprintf("%s (%s)", tpl.Name, now.Format("01-02 15:04"))
	}
	desc := strings.TrimSpace(customDescription)
	if desc == "" {
		desc = tpl.Description
	}
	params := make(map[string]any, len(tpl.Params)+1)
	for k, v := range tpl.Params {
		params[k] = v
	}
	if tpl.RequireScreen {
		params["require_screen"] = true
	}

	task, err := s.bridge.CreateTask(ctx, CreateTaskInput{
		Name:                 name,
		Description:          desc,
		TemplateID:           tpl.ID,
		ProjectID:            tpl.ProjectID,
		Parallelism:          tpl.Parallelism,
		PreferredMachineCode: tpl.PreferredMachineCode,
		TargetOSTypes:        tpl.TargetOSTypes,
		Branch:               tpl.Branch,
		Params:               params,
		ExtraCLIArgs:         tpl.ExtraCLIArgs,
		SetupScript:          tpl.SetupScript,
		SetupShell:           tpl.SetupShell,
		SetupEnv:             tpl.SetupEnv,
		TeardownScript:       tpl.TeardownScript,
		TeardownShell:        tpl.TeardownShell,
		TeardownEnv:          tpl.TeardownEnv,
		TimeoutSeconds:       tpl.TimeoutSeconds,
	})
	if err != nil {
		return domain.Task{}, err
	}
	nowUTC := now.UTC()
	tpl.LastTriggeredAt = &nowUTC
	tpl.NextRunAt = ComputeNextRunAt(tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled, now)
	_ = s.updateTriggerState(ctx, tpl)
	return task, nil
}

func (s *TemplateService) updateTriggerState(ctx context.Context, tpl domain.TaskTemplate) error {
	_, err := s.repo.UpdateTemplate(ctx, tpl)
	return err
}

// RunCronLoop 启动后台定时调度循环（每 30 秒扫描启用了间隔或 Cron 定时的模板）。
func (s *TemplateService) RunCronLoop(ctx context.Context) {
	ticker := time.NewTicker(30 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case now := <-ticker.C:
			s.TickCron(ctx, now)
		}
	}
}

// TickCron 执行一次定时匹配检查，同时支持固定间隔（interval）与 5 段 Cron（cron），每分钟防重。
func (s *TemplateService) TickCron(ctx context.Context, now time.Time) int {
	templates, err := s.repo.ListTemplates(ctx)
	if err != nil || len(templates) == 0 {
		return 0
	}
	triggered := 0
	minuteFloor := now.Truncate(time.Minute)
	for _, tpl := range templates {
		if !tpl.CronEnabled {
			continue
		}
		stype := normalizeScheduleType(tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes)
		if stype == "none" {
			continue
		}
		if tpl.LastTriggeredAt != nil && !tpl.LastTriggeredAt.Truncate(time.Minute).Before(minuteFloor) {
			continue
		}

		shouldFire := false
		switch stype {
		case "interval":
			if tpl.IntervalMinutes < 1 {
				continue
			}
			if tpl.NextRunAt != nil {
				shouldFire = !now.Before(*tpl.NextRunAt)
			} else if tpl.LastTriggeredAt == nil {
				shouldFire = true
			} else {
				shouldFire = now.Sub(*tpl.LastTriggeredAt) >= time.Duration(tpl.IntervalMinutes)*time.Minute
			}
		case "cron":
			if strings.TrimSpace(tpl.CronExpr) == "" {
				continue
			}
			if tpl.NextRunAt != nil && !now.Before(*tpl.NextRunAt) {
				shouldFire = true
			} else if ok, err := MatchCron5(tpl.CronExpr, now); err == nil && ok {
				shouldFire = true
			}
		}
		if !shouldFire {
			continue
		}

		task, err := s.RunTemplateWithOptions(
			ctx,
			tpl.ID,
			fmt.Sprintf("[定时] %s (%s)", tpl.Name, now.Format("2006-01-02 15:04")),
			tpl.Description,
		)
		if err != nil {
			s.logger.Warn("定时模板触发任务失败", "template_id", tpl.ID, "name", tpl.Name, "error", err)
			continue
		}
		triggered++
		s.logger.Info("定时模板已触发测试任务", "template_id", tpl.ID, "task_id", task.ID, "schedule_type", stype)
	}
	return triggered
}

func (s *TemplateService) validate(ctx context.Context, tpl *domain.TaskTemplate) error {
	tpl.Name = strings.TrimSpace(tpl.Name)
	tpl.Description = strings.TrimSpace(tpl.Description)
	tpl.ProjectID = strings.TrimSpace(tpl.ProjectID)
	tpl.PreferredMachineCode = strings.TrimSpace(tpl.PreferredMachineCode)
	tpl.ExtraCLIArgs = strings.TrimSpace(tpl.ExtraCLIArgs)
	tpl.SetupScript = strings.TrimSpace(tpl.SetupScript)
	tpl.SetupEnv = cloneStringMap(tpl.SetupEnv)
	tpl.TeardownScript = strings.TrimSpace(tpl.TeardownScript)
	tpl.TeardownEnv = cloneStringMap(tpl.TeardownEnv)
	tpl.CronExpr = strings.TrimSpace(tpl.CronExpr)

	if tpl.Name == "" || tpl.ProjectID == "" {
		return errors.New("模板名称与所属项目不能为空")
	}
	if _, err := s.repo.GetProject(ctx, tpl.ProjectID); err != nil {
		return fmt.Errorf("所属项目不存在: %w", err)
	}
	if tpl.Parallelism <= 0 {
		tpl.Parallelism = 1
	}
	if tpl.TimeoutSeconds < 0 {
		tpl.TimeoutSeconds = 0
	}

	tpl.ScheduleType = normalizeScheduleType(tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes)
	switch tpl.ScheduleType {
	case "none":
		if tpl.CronEnabled {
			return errors.New("启用定时前必须选择触发方式（固定间隔或 Cron）")
		}
		tpl.CronExpr = ""
		tpl.IntervalMinutes = 0
	case "interval":
		if tpl.IntervalMinutes < 1 {
			return errors.New("固定间隔分钟数必须 >= 1")
		}
		tpl.CronExpr = ""
	case "cron":
		if tpl.CronExpr == "" {
			return errors.New("选择 Cron 定时时必须填写 5 段 Cron 表达式")
		}
		if _, err := MatchCron5(tpl.CronExpr, time.Now()); err != nil {
			return fmt.Errorf("非法 5 段 Cron 表达式 (%s): %w", tpl.CronExpr, err)
		}
		tpl.IntervalMinutes = 0
	default:
		return fmt.Errorf("不支持的定时类型: %s", tpl.ScheduleType)
	}
	return nil
}

func normalizeScheduleType(raw, cronExpr string, intervalMinutes int) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "cron":
		return "cron"
	case "interval":
		return "interval"
	case "none":
		return "none"
	case "":
		if strings.TrimSpace(cronExpr) != "" {
			return "cron"
		}
		if intervalMinutes > 0 {
			return "interval"
		}
		return "none"
	default:
		return strings.ToLower(strings.TrimSpace(raw))
	}
}

// ComputeNextRunAt 根据触发方式与基准时间计算下一次触发时间（未启用或手动模式返回 nil）。
func ComputeNextRunAt(scheduleType, cronExpr string, intervalMinutes int, enabled bool, base time.Time) *time.Time {
	if !enabled {
		return nil
	}
	stype := normalizeScheduleType(scheduleType, cronExpr, intervalMinutes)
	switch stype {
	case "interval":
		if intervalMinutes < 1 {
			return nil
		}
		next := base.Add(time.Duration(intervalMinutes) * time.Minute).UTC()
		return &next
	case "cron":
		if strings.TrimSpace(cronExpr) == "" {
			return nil
		}
		next, ok := NextCronTime(cronExpr, base)
		if !ok {
			return nil
		}
		u := next.UTC()
		return &u
	default:
		return nil
	}
}

// NextCronTime 向前搜索匹配 5 段 Cron 表达式的最近一个触发分钟（最多向后扫描 366 天）。
func NextCronTime(expr string, after time.Time) (time.Time, bool) {
	fields := strings.Fields(strings.TrimSpace(expr))
	if len(fields) != 5 {
		return time.Time{}, false
	}
	if _, err := MatchCron5(expr, after); err != nil {
		return time.Time{}, false
	}
	cur := after.Truncate(time.Minute).Add(time.Minute)
	limit := cur.AddDate(1, 0, 2)
	for cur.Before(limit) {
		if ok, _ := matchCronField(fields[3], int(cur.Month()), 1, 12); !ok {
			cur = time.Date(cur.Year(), cur.Month()+1, 1, 0, 0, 0, 0, cur.Location())
			continue
		}
		if ok, _ := matchCronField(fields[2], cur.Day(), 1, 31); !ok {
			cur = time.Date(cur.Year(), cur.Month(), cur.Day()+1, 0, 0, 0, 0, cur.Location())
			continue
		}
		if ok, _ := matchCronField(fields[4], int(cur.Weekday()), 0, 6); !ok {
			cur = time.Date(cur.Year(), cur.Month(), cur.Day()+1, 0, 0, 0, 0, cur.Location())
			continue
		}
		if ok, _ := matchCronField(fields[1], cur.Hour(), 0, 23); !ok {
			cur = cur.Truncate(time.Hour).Add(time.Hour)
			continue
		}
		if ok, _ := matchCronField(fields[0], cur.Minute(), 0, 59); !ok {
			cur = cur.Add(time.Minute)
			continue
		}
		return cur, true
	}
	return time.Time{}, false
}

// MatchCron5 校验并匹配标准 5 段 Cron 表达式：`分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-6)`。
func MatchCron5(expr string, t time.Time) (bool, error) {
	fields := strings.Fields(strings.TrimSpace(expr))
	if len(fields) != 5 {
		return false, errors.New("必须为 5 段空格分隔表达式（分 时 日 月 周）")
	}
	checks := []struct {
		field string
		val   int
		min   int
		max   int
	}{
		{fields[0], t.Minute(), 0, 59},
		{fields[1], t.Hour(), 0, 23},
		{fields[2], t.Day(), 1, 31},
		{fields[3], int(t.Month()), 1, 12},
		{fields[4], int(t.Weekday()), 0, 6},
	}
	for _, c := range checks {
		ok, err := matchCronField(c.field, c.val, c.min, c.max)
		if err != nil {
			return false, err
		}
		if !ok {
			return false, nil
		}
	}
	return true, nil
}

func matchCronField(expr string, val, minVal, maxVal int) (bool, error) {
	for _, part := range strings.Split(expr, ",") {
		part = strings.TrimSpace(part)
		if part == "" {
			return false, errors.New("空片段")
		}
		step := 1
		rangePart := part
		if strings.Contains(part, "/") {
			segs := strings.Split(part, "/")
			if len(segs) != 2 {
				return false, fmt.Errorf("非法步长片段: %s", part)
			}
			rangePart = segs[0]
			parsedStep, err := strconv.Atoi(segs[1])
			if err != nil || parsedStep <= 0 {
				return false, fmt.Errorf("非法步长数值: %s", part)
			}
			step = parsedStep
		}

		lo, hi := minVal, maxVal
		if rangePart != "*" {
			if strings.Contains(rangePart, "-") {
				bounds := strings.Split(rangePart, "-")
				if len(bounds) != 2 {
					return false, fmt.Errorf("非法区间: %s", part)
				}
				a, err1 := strconv.Atoi(bounds[0])
				b, err2 := strconv.Atoi(bounds[1])
				if err1 != nil || err2 != nil || a < minVal || b > maxVal || a > b {
					return false, fmt.Errorf("区间越界: %s", part)
				}
				lo, hi = a, b
			} else {
				single, err := strconv.Atoi(rangePart)
				if err != nil || single < minVal || single > maxVal {
					return false, fmt.Errorf("数值越界: %s", part)
				}
				lo = single
				if !strings.Contains(part, "/") {
					hi = single
				}
			}
		}

		if val >= lo && val <= hi && (val-lo)%step == 0 {
			return true, nil
		}
	}
	return false, nil
}
