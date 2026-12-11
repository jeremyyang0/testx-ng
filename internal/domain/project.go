package domain

import "time"

// Project 绑定单个测试框架并支持按需覆写框架执行配方。
type Project struct {
	ID                     string        `json:"id"`
	Name                   string        `json:"name"`
	Description            string        `json:"description,omitempty"`
	Repository             string        `json:"repository,omitempty"`
	ProjectTypes           []string      `json:"project_types,omitempty"`
	FrameworkName          string        `json:"framework_name"`
	SupportDistributed     bool          `json:"support_distributed"`
	RequireFailureHandling bool          `json:"require_failure_handling"`
	AutomationCoverage     float64       `json:"automation_coverage"`
	ExecutionSpecOverride  ExecutionSpec `json:"execution_spec_override,omitempty"`
	MachineCodes           []string      `json:"machine_codes,omitempty"`
	GitCredentialID        string        `json:"git_credential_id,omitempty"`
	CreatedAt              time.Time     `json:"created_at"`
	UpdatedAt              time.Time     `json:"updated_at"`
}
