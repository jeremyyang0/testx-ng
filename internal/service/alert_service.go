package service

import (
	"context"
	"strings"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// AlertService 负责站内系统告警的去重落库、查询与已处理流转。
type AlertService struct {
	repo store.Store
}

func NewAlertService(repo store.Store) *AlertService {
	return &AlertService{repo: repo}
}

// Raise 触发或刷新一条同指纹 open 态告警（指纹非空时若存在未处理告警则原地更新避免刷屏）。
func (s *AlertService) Raise(
	ctx context.Context,
	level, source, fingerprint, title, message string,
	payload map[string]any,
) (domain.SystemAlert, error) {
	if s == nil || s.repo == nil {
		return domain.SystemAlert{}, nil
	}
	level = strings.ToLower(strings.TrimSpace(level))
	switch level {
	case domain.AlertLevelInfo, domain.AlertLevelWarning, domain.AlertLevelError, domain.AlertLevelCritical:
	default:
		level = domain.AlertLevelWarning
	}
	source = strings.TrimSpace(source)
	if source == "" {
		source = "system"
	}
	alert := domain.SystemAlert{
		ID:          uuid.NewString(),
		Level:       level,
		Status:      domain.AlertStatusOpen,
		Source:      source,
		Fingerprint: strings.TrimSpace(fingerprint),
		Title:       strings.TrimSpace(title),
		Message:     strings.TrimSpace(message),
		Payload:     payload,
	}
	return s.repo.UpsertSystemAlert(ctx, alert)
}

func (s *AlertService) List(ctx context.Context, status, source string, limit int) ([]domain.SystemAlert, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	return s.repo.ListSystemAlerts(ctx, strings.ToLower(strings.TrimSpace(status)), strings.TrimSpace(source), limit)
}

func (s *AlertService) CountOpen(ctx context.Context) (int, error) {
	return s.repo.CountOpenSystemAlerts(ctx)
}

func (s *AlertService) Resolve(ctx context.Context, id, resolvedBy string) (domain.SystemAlert, error) {
	return s.repo.ResolveSystemAlert(ctx, strings.TrimSpace(id), strings.TrimSpace(resolvedBy))
}

func (s *AlertService) ResolveBatch(ctx context.Context, ids []string, resolvedBy string) (int, error) {
	return s.repo.ResolveSystemAlertsBatch(ctx, ids, strings.TrimSpace(resolvedBy))
}

func (s *AlertService) ResolveByFingerprint(ctx context.Context, fingerprint, resolvedBy string) error {
	fp := strings.TrimSpace(fingerprint)
	if s == nil || s.repo == nil || fp == "" {
		return nil
	}
	alerts, err := s.repo.ListSystemAlerts(ctx, domain.AlertStatusOpen, "", 200)
	if err != nil {
		return err
	}
	var ids []string
	for _, a := range alerts {
		if a.Fingerprint == fp {
			ids = append(ids, a.ID)
		}
	}
	if len(ids) == 0 {
		return nil
	}
	_, err = s.repo.ResolveSystemAlertsBatch(ctx, ids, strings.TrimSpace(resolvedBy))
	return err
}
