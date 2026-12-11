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

// TemplateService 管理可复用执行模板与内置 5 段 Cron 定时触发调度。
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

// RunTemplate 从指定模板一键创建并派发一次测试执行任务。
func (s *TemplateService) RunTemplate(ctx context.Context, id string, customName string) (domain.Task, error) {
	tpl, err := s.repo.GetTemplate(ctx, id)
	if err != nil {
		return domain.Task{}, err
	}
	name := strings.TrimSpace(customName)
	if name == "" {
		name = fmt.Sprintf("%s (%s)", tpl.Name, time.Now().Format("01-02 15:04"))
	}
	task, err := s.bridge.CreateTask(ctx, CreateTaskInput{
		Name:           name,
		ProjectID:      tpl.ProjectID,
		Parallelism:    tpl.Parallelism,
		TargetOSTypes:  tpl.TargetOSTypes,
		Branch:         tpl.Branch,
		Params:         tpl.Params,
		SetupScript:    tpl.SetupScript,
		SetupEnv:       tpl.SetupEnv,
		TeardownScript: tpl.TeardownScript,
		TeardownEnv:    tpl.TeardownEnv,
		TimeoutSeconds: tpl.TimeoutSeconds,
	})
	if err != nil {
		return domain.Task{}, err
	}
	now := time.Now().UTC()
	tpl.LastTriggeredAt = &now
	_ = s.updateLastTriggered(ctx, tpl)
	return task, nil
}

func (s *TemplateService) updateLastTriggered(ctx context.Context, tpl domain.TaskTemplate) error {
	_, err := s.repo.UpdateTemplate(ctx, tpl)
	return err
}

// RunCronLoop 启动后台定时调度循环（按分钟粒度扫描所有开启 cron_enabled 的模板）。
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

// TickCron 执行一次 Cron 匹配检查（每分钟对同一模板最多触发一次）。
func (s *TemplateService) TickCron(ctx context.Context, now time.Time) int {
	templates, err := s.repo.ListTemplates(ctx)
	if err != nil || len(templates) == 0 {
		return 0
	}
	triggered := 0
	minuteFloor := now.Truncate(time.Minute)
	for _, tpl := range templates {
		if !tpl.CronEnabled || strings.TrimSpace(tpl.CronExpr) == "" {
			continue
		}
		if tpl.LastTriggeredAt != nil && !tpl.LastTriggeredAt.Truncate(time.Minute).Before(minuteFloor) {
			continue
		}
		ok, err := MatchCron5(tpl.CronExpr, now)
		if err != nil || !ok {
			continue
		}
		task, err := s.RunTemplate(ctx, tpl.ID, fmt.Sprintf("[定时] %s (%s)", tpl.Name, now.Format("2006-01-02 15:04")))
		if err != nil {
			s.logger.Warn("定时模板触发任务失败", "template_id", tpl.ID, "name", tpl.Name, "error", err)
			continue
		}
		triggered++
		s.logger.Info("定时模板已触发测试任务", "template_id", tpl.ID, "task_id", task.ID, "cron", tpl.CronExpr)
	}
	return triggered
}

func (s *TemplateService) validate(ctx context.Context, tpl *domain.TaskTemplate) error {
	tpl.Name = strings.TrimSpace(tpl.Name)
	tpl.ProjectID = strings.TrimSpace(tpl.ProjectID)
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
	if tpl.TimeoutSeconds <= 0 {
		tpl.TimeoutSeconds = 3600
	}
	if tpl.CronExpr != "" {
		if _, err := MatchCron5(tpl.CronExpr, time.Now()); err != nil {
			return fmt.Errorf("非法 5 段 Cron 表达式 (%s): %w", tpl.CronExpr, err)
		}
	} else if tpl.CronEnabled {
		return errors.New("开启定时触发时必须填写 5 段 Cron 表达式")
	}
	return nil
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
