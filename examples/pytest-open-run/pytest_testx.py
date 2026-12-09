"""TestX Open Run Protocol v1.1.0 极简 pytest 对接插件（零第三方依赖）。

环境变量约定（由 pzagent 自动注入）：
- TESTX_API_URL: 开放接口基地址，如 http://127.0.0.1:8080/api/v1/open
- TESTX_RUN_TOKEN: 单次任务角色 Bearer Token
- TESTX_TASK_ID: 平台任务 ID
- TESTX_ROLE: standalone / collector / worker / aggregator
- TESTX_BATCH_ID: 平台原生 xrun 当前批次 ID（batch_worker 模式存在）
- TESTX_BATCH_CASES_FILE: 当前批次待执行 case_key 文件（每行一条）
- TESTX_RETRY_TARGETS_FILE: 单机选中重跑目标 case_key 文件（每行一条）
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional

import pytest


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def _read_lines(path_str: str) -> List[str]:
    if not path_str:
        return []
    path = Path(path_str)
    if not path.is_file():
        return []
    return [line.strip() for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


class _OpenRunClient:
    def __init__(self, base_url: str, token: str, task_id: str) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.task_id = task_id
        self.revoked = False

    def _request(self, method: str, subpath: str, payload: Dict[str, Any]) -> Optional[Dict[str, Any]]:
        if self.revoked:
            return None
        url = f"{self.base_url}/runs/{self.task_id}{subpath}"
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        req = urllib.request.Request(
            url,
            data=data,
            method=method,
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer {self.token}",
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=15) as resp:
                raw = resp.read().decode("utf-8")
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as exc:
            if exc.code in (401, 409):
                self.revoked = True
                print(f"[pytest_testx] run_token revoked/expired (HTTP {exc.code}), stopping.", file=sys.stderr)
                return None
            print(f"[pytest_testx] HTTP {exc.code} calling {subpath}: {exc.read().decode('utf-8', 'ignore')}", file=sys.stderr)
            return None
        except Exception as exc:
            print(f"[pytest_testx] request error calling {subpath}: {exc}", file=sys.stderr)
            return None

    def register_cases(self, items: List[Dict[str, Any]], chunk_size: int = 500) -> None:
        if not items:
            self._request("POST", "/cases:register", {"chunk_index": 0, "is_final": True, "cases": []})
            return
        total_chunks = (len(items) + chunk_size - 1) // chunk_size
        for idx in range(total_chunks):
            chunk = items[idx * chunk_size : (idx + 1) * chunk_size]
            self._request(
                "POST",
                "/cases:register",
                {"chunk_index": idx, "is_final": idx == total_chunks - 1, "cases": chunk},
            )

    def upsert_cases(self, cases: List[Dict[str, Any]], batch_id: str = "") -> None:
        if not cases:
            return
        payload: Dict[str, Any] = {"cases": cases}
        if batch_id:
            payload["batch_id"] = batch_id
        self._request("POST", "/cases:batch", payload)

    def finish(self, status: str, summary: str) -> None:
        self._request("POST", "/finish", {"status": status, "summary": summary})


class _TestXPlugin:
    def __init__(self, client: _OpenRunClient, collect_mode: bool, role: str, batch_id: str) -> None:
        self.client = client
        self.collect_mode = collect_mode
        self.role = role
        self.batch_id = batch_id
        self._pending_buffer: List[Dict[str, Any]] = []
        self._seen_terminal: Dict[str, str] = {}
        self._counts = {"passed": 0, "failed": 0, "error": 0, "skipped": 0}

    def _flush(self) -> None:
        if not self._pending_buffer:
            return
        chunk = self._pending_buffer
        self._pending_buffer = []
        self.client.upsert_cases(chunk, batch_id=self.batch_id)

    def pytest_collection_finish(self, session: pytest.Session) -> None:
        if self.collect_mode:
            items = [{"case_key": item.nodeid, "display_name": item.name} for item in session.items]
            self.client.register_cases(items)
            return
        # 单机非批次模式下预登记 pending 用例，前端可立即展示总用例数与进度条。
        if not self.batch_id and session.items:
            pending = [
                {"case_key": item.nodeid, "display_name": item.name, "status": "pending"}
                for item in session.items
            ]
            for i in range(0, len(pending), 200):
                self.client.upsert_cases(pending[i : i + 200])

    def pytest_runtest_logstart(self, nodeid: str, location) -> None:
        """用例真正开始执行时立刻上报 running，供平台在进程硬崩溃/看门狗强杀时精准定责且不误伤后续 pending 用例。"""
        if self.collect_mode or self.client.revoked:
            return
        self._flush()
        self.client.upsert_cases(
            [
                {
                    "case_key": nodeid,
                    "display_name": nodeid.split("::")[-1],
                    "status": "running",
                    "started_at": _utc_now_iso(),
                }
            ],
            batch_id=self.batch_id,
        )

    def pytest_runtest_logreport(self, report: pytest.TestReport) -> None:
        if self.collect_mode:
            return
        status: Optional[str] = None
        if report.when == "call":
            if report.passed:
                status = "passed"
            elif report.failed:
                status = "failed"
            elif report.skipped:
                status = "skipped"
        elif report.when == "setup":
            if report.skipped:
                status = "skipped"
            elif report.failed:
                status = "error"
        elif report.when == "teardown" and report.failed:
            status = "error"

        if not status:
            return
        if report.nodeid in self._seen_terminal and status != "error":
            return
        self._seen_terminal[report.nodeid] = status
        self._counts[status] = self._counts.get(status, 0) + 1

        err_msg = ""
        if report.failed:
            err_msg = str(getattr(report, "longreprtext", "") or report.longrepr)[:8000]

        self._pending_buffer.append(
            {
                "case_key": report.nodeid,
                "display_name": report.nodeid.split("::")[-1],
                "status": status,
                "execution_time": round(float(getattr(report, "duration", 0.0) or 0.0), 4),
                "completed_at": _utc_now_iso(),
                "error_message": err_msg,
            }
        )
        if len(self._pending_buffer) >= 20:
            self._flush()
        if self.client.revoked and hasattr(report, "nodeid"):
            pass

    def pytest_runtest_teardown(self, item: pytest.Item) -> None:
        if self.client.revoked:
            item.session.shouldstop = "TestX run_token revoked"

    def pytest_sessionfinish(self, session: pytest.Session, exitstatus: int) -> None:
        if self.collect_mode:
            return
        self._flush()
        # 仅单机 owner 主动调 /finish；batch_worker 每个子批次只报用例结果，由平台在队列全部终态时统一收敛。
        if self.role == "standalone" and not self.batch_id and not self.client.revoked:
            total = sum(self._counts.values())
            summary = (
                f"共 {total} 条用例：通过 {self._counts['passed']}，"
                f"失败 {self._counts['failed']}，错误 {self._counts['error']}，跳过 {self._counts['skipped']}"
            )
            status = "completed" if exitstatus in (0, 1, 5) else "error"
            self.client.finish(status=status, summary=summary)


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption(
        "--testx-collect",
        action="store_true",
        default=False,
        help="将收集到的用例注册到 TestX 平台原生 xrun 用例队列（/cases:register）",
    )


def pytest_configure(config: pytest.Config) -> None:
    api_url = os.environ.get("TESTX_API_URL", "").strip()
    token = os.environ.get("TESTX_RUN_TOKEN", "").strip()
    task_id = os.environ.get("TESTX_TASK_ID", "").strip()
    if not (api_url and token and task_id):
        return

    collect_mode = bool(config.getoption("--testx-collect", False))
    role = os.environ.get("TESTX_ROLE", "standalone").strip().lower() or "standalone"
    batch_id = os.environ.get("TESTX_BATCH_ID", "").strip()

    # 若处于平台原生 xrun batch_worker 或选中重跑模式，自动以目标用例清单覆盖 pytest 目标参数。
    if not collect_mode:
        batch_targets = _read_lines(os.environ.get("TESTX_BATCH_CASES_FILE", ""))
        retry_targets = _read_lines(os.environ.get("TESTX_RETRY_TARGETS_FILE", ""))
        selected = batch_targets or retry_targets
        if selected:
            config.args[:] = selected

    client = _OpenRunClient(api_url, token, task_id)
    config.pluginmanager.register(_TestXPlugin(client, collect_mode, role, batch_id), name="testx_open_run")
