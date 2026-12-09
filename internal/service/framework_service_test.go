package service

import (
	"testing"

	"testx/internal/domain"
)

func TestResolveExecutionCommandsCrossOSAndOverride(t *testing.T) {
	fw := domain.Framework{
		Name:        "pytest",
		DisplayName: "Pytest",
		Capabilities: domain.FrameworkCapabilities{
			CaseResults:          true,
			CaseRetry:            true,
			CaseQueueDistributed: true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Setup: domain.OSCommandSet{
				Windows: `py -3 -m venv .venv && .venv\Scripts\pip install -r requirements.txt`,
				Linux:   `python3 -m venv .venv && .venv/bin/pip install -r requirements.txt`,
			},
			Commands: domain.StageCommands{
				Collect: domain.OSCommandSet{
					Windows: `.venv\Scripts\pytest --collect-only -p pytest_testx`,
					Linux:   `.venv/bin/pytest --collect-only -p pytest_testx`,
				},
				Run: domain.OSCommandSet{
					Windows: `.venv\Scripts\pytest -p pytest_testx {{params.extra_args}}`,
					Linux:   `.venv/bin/pytest -p pytest_testx {{params.extra_args}}`,
				},
			},
		},
	}

	proj := domain.Project{
		Name:               "demo",
		FrameworkName:      "pytest",
		SupportDistributed: true,
		ExecutionSpecOverride: domain.ExecutionSpec{
			Setup: domain.OSCommandSet{
				Linux: "uv sync",
			},
		},
	}

	winCmd, err := ResolveExecutionCommands(fw, proj, "worker", "Win11", map[string]any{"extra_args": "-q"}, nil, "main")
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if winCmd.BatchMode != "agent_loop" {
		t.Fatalf("expected default batch mode agent_loop, got %s", winCmd.BatchMode)
	}
	if winCmd.CollectCommand != `.venv\Scripts\pytest --collect-only -p pytest_testx` {
		t.Fatalf("unexpected win collect: %s", winCmd.CollectCommand)
	}
	if winCmd.RunCommand != `.venv\Scripts\pytest -p pytest_testx -q` {
		t.Fatalf("unexpected win run: %s", winCmd.RunCommand)
	}

	linuxCmd, err := ResolveExecutionCommands(fw, proj, "run", "Ubuntu", nil, nil, "main")
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if linuxCmd.SetupCommand != "uv sync" {
		t.Fatalf("expected project override on linux setup, got: %s", linuxCmd.SetupCommand)
	}
}
