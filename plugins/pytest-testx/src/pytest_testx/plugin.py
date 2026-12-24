"""TestX NG Open Run Protocol v1.2 pytest11 自动发现插件。

本地开发未注入 TESTX_API_URL / TESTX_RUN_TOKEN / TESTX_TASK_ID 时完全静默无开销；
由 PZAgent 调度启动时自动完成：
1. `--testx-collect` 收集并注册用例队列（`/cases:register`）；
2. `TESTX_BATCH_CASES_FILE` / `TESTX_RETRY_TARGETS_FILE` 自动接管目标用例列表；
3. 实时上报用例 `running` 与终态（`/cases:batch`），支持进程硬崩溃精准定责；
4. 开启分片产物时在 `pytest_unconfigure` 自动打包上传 Allure 结果分片；
5. 收到 `401`/`409` token 吊销时优雅早停 pytest 会话。
"""

from __future__ import annotations

import os
import sys
import tempfile
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional

import pytest

from pytest_testx.client import OpenRunClient


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def _read_lines(path_str: str) -> List[str]:
    if not path_str:
        return []
    path = Path(path_str)
    if not path.is_file():
        return []
    return [line.strip() for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def _is_xdist_worker(config: pytest.Config) -> bool:
    return hasattr(config, "workerinput") or bool(os.environ.get("PYTEST_XDIST_WORKER", "").strip())


class TestXOpenRunPlugin:
    """挂载到 pytest pluginmanager 的 TestX 执行上报插件。"""

    def __init__(
        self,
        client: OpenRunClient,
        collect_mode: bool,
        role: str,
        batch_id: str,
        allure_dir: Optional[Path] = None,
        agent_managed_shards: bool = False,
    ) -> None:
        self.client = client
        self.collect_mode = collect_mode
        self.role = role
        self.batch_id = batch_id
        self.allure_dir = allure_dir
        self.agent_managed_shards = agent_managed_shards
        self._session: Optional[pytest.Session] = None
        self._pending_buffer: List[Dict[str, Any]] = []
        self._seen_terminal: Dict[str, str] = {}
        self._case_started_at: Dict[str, str] = {}
        self._case_started_mono: Dict[str, float] = {}
        self._case_pending_final: Dict[str, Dict[str, Any]] = {}
        self._counts = {"passed": 0, "failed": 0, "error": 0, "skipped": 0}
        self._collection_errors: List[str] = []

    def pytest_sessionstart(self, session: pytest.Session) -> None:
        self._session = session

    def _flush(self) -> None:
        if not self._pending_buffer:
            return
        chunk = self._pending_buffer
        self._pending_buffer = []
        self.client.upsert_cases(chunk, batch_id=self.batch_id)

    def pytest_collectreport(self, report: pytest.CollectReport) -> None:
        if report.failed:
            detail = str(getattr(report, "longreprtext", "") or report.longrepr).strip()
            tail = detail.splitlines()[-1].strip() if detail else "collection error"
            self._collection_errors.append(f"{report.nodeid}: {tail}"[:500])

    def pytest_collection_finish(self, session: pytest.Session) -> None:
        has_collect_error = bool(self._collection_errors) or getattr(session, "testsfailed", 0) > 0
        if self.collect_mode:
            if has_collect_error:
                err_count = len(self._collection_errors) or int(getattr(session, "testsfailed", 0))
                print(
                    f"[pytest-testx] 检测到 {err_count} 个用例收集错误，放弃注册用例队列并中止任务。",
                    file=sys.stderr,
                )
                return
            items = [{"case_key": item.nodeid, "display_name": item.name} for item in session.items]
            self.client.register_cases(items)
            return
        if has_collect_error:
            return
        if not self.batch_id and session.items:
            pending = [
                {"case_key": item.nodeid, "display_name": item.name, "status": "pending"}
                for item in session.items
            ]
            for i in range(0, len(pending), 200):
                self.client.upsert_cases(pending[i : i + 200])

    def pytest_runtest_logstart(self, nodeid: str, location: Any) -> None:
        """用例真正开始执行时立刻上报 running，供平台在进程硬崩溃或看门狗强杀时精准定责。"""
        if self.collect_mode or self.client.revoked:
            return
        self._flush()
        # 失败重跑（pytest-rerunfailures）会再次触发 logstart，保留首次开始时间以反映整条用例真实耗时
        started_at = self._case_started_at.get(nodeid)
        if started_at is None:
            started_at = _utc_now_iso()
            self._case_started_at[nodeid] = started_at
            self._case_started_mono[nodeid] = time.monotonic()
        self.client.upsert_cases(
            [
                {
                    "case_key": nodeid,
                    "display_name": nodeid.split("::")[-1],
                    "status": "running",
                    "started_at": started_at,
                }
            ],
            batch_id=self.batch_id,
        )

    def _finalize_case(self, nodeid: str) -> None:
        final = self._case_pending_final.pop(nodeid, None)
        if final is None:
            return
        started_at = self._case_started_at.pop(nodeid, None)
        started_mono = self._case_started_mono.pop(nodeid, None)
        completed_dt = datetime.now(timezone.utc)
        completed_at = completed_dt.isoformat()

        exec_time: Optional[float] = None
        if started_at:
            try:
                start_dt = datetime.fromisoformat(started_at)
                diff = (completed_dt - start_dt).total_seconds()
                if diff >= 0:
                    exec_time = round(diff, 4)
            except Exception:
                exec_time = None
        if exec_time is None and started_mono is not None:
            exec_time = round(max(0.0, time.monotonic() - started_mono), 4)
        if exec_time is None:
            exec_time = round(float(final.get("fallback_duration", 0.0) or 0.0), 4)

        payload: Dict[str, Any] = {
            "case_key": nodeid,
            "display_name": nodeid.split("::")[-1],
            "status": final["status"],
            "execution_time": exec_time,
            "completed_at": completed_at,
            "error_message": final["error_message"],
        }
        if started_at:
            payload["started_at"] = started_at
        self._pending_buffer.append(payload)

    def pytest_runtest_logreport(self, report: pytest.TestReport) -> None:
        if self.collect_mode:
            return
        # pytest-rerunfailures 中间重试阶段 outcome 为 "rerun"，不提前锁定终态
        if getattr(report, "outcome", "") == "rerun":
            return
        status: Optional[str] = None
        if report.when == "call":
            if report.passed:
                status = "passed"
            elif report.failed:
                # 兼容 markrunner phase_status 标注（非断言异常归类为 error/broken，与 Allure 保持一致）
                mr_status = str(getattr(report, "_markrunner_failure_status", "") or "").lower()
                status = "error" if mr_status in ("error", "broken") else "failed"
            elif report.skipped:
                status = "skipped"
        elif report.when == "setup":
            if report.skipped:
                status = "skipped"
            elif report.failed:
                status = "error"
        elif report.when == "teardown" and report.failed:
            status = "error"
        elif report.when == "???" or getattr(report, "outcome", "") == "error":
            status = "error"

        if not status:
            return
        prev = self._seen_terminal.get(report.nodeid)
        if prev is not None and status != "error":
            return
        if prev is not None and prev != status and self._counts.get(prev, 0) > 0:
            self._counts[prev] -= 1
        if prev != status:
            self._seen_terminal[report.nodeid] = status
            self._counts[status] = self._counts.get(status, 0) + 1

        err_msg = ""
        if report.failed or status == "error":
            err_msg = str(
                getattr(report, "longreprtext", "") or getattr(report, "longrepr", "") or ""
            )[:8000]

        existing = self._case_pending_final.get(report.nodeid)
        prev_err = existing["error_message"] if existing else ""
        merged_err = err_msg or prev_err
        prev_fallback = float(existing.get("fallback_duration", 0.0) or 0.0) if existing else 0.0
        phase_dur = float(getattr(report, "duration", 0.0) or 0.0)
        self._case_pending_final[report.nodeid] = {
            "status": status,
            "error_message": merged_err,
            "fallback_duration": prev_fallback + max(0.0, phase_dur),
        }

    def pytest_runtest_logfinish(self, nodeid: str, location: Any) -> None:
        """单条用例（含 setup/call/teardown）全部结束后计算完整耗时并立即刷盘终态。"""
        if self.collect_mode:
            return
        self._finalize_case(nodeid)
        self._flush()
        if self.client.revoked and self._session is not None:
            self._session.shouldstop = "TestX run_token revoked"

    def pytest_runtest_teardown(self, item: pytest.Item) -> None:
        if self.client.revoked:
            item.session.shouldstop = "TestX run_token revoked"

    def pytest_sessionfinish(self, session: pytest.Session, exitstatus: int) -> None:
        if self.collect_mode:
            return
        for nodeid in list(self._case_pending_final.keys()):
            self._finalize_case(nodeid)
        self._flush()
        # 仅单机无后置聚合且未启用分片产物时主动调 /finish；
        # batch_worker 与分片聚合阶段由平台状态机收敛（避免提前吊销 run_token 阻断分片上传）。
        if (
            self.role == "standalone"
            and not self.batch_id
            and not self.allure_dir
            and not self.agent_managed_shards
            and not self.client.revoked
        ):
            total = sum(self._counts.values())
            summary = (
                f"共 {total} 条用例：通过 {self._counts['passed']}，"
                f"失败 {self._counts['failed']}，错误 {self._counts['error']}，跳过 {self._counts['skipped']}"
            )
            status = "error" if (self._collection_errors or exitstatus not in (0, 1, 5)) else "completed"
            error_message = ""
            if self._collection_errors:
                error_message = (
                    f"用例收集失败（共 {len(self._collection_errors)} 处错误）：{self._collection_errors[0]}"
                )
            self.client.finish(status=status, summary=summary, error_message=error_message)

    @pytest.hookimpl(trylast=True)
    def pytest_unconfigure(self, config: pytest.Config) -> None:
        # 当 pzagent 已托管分片目录时，由 pzagent 在进程退出后统一打包上传，避免重复上传
        if self.agent_managed_shards:
            return
        # 兼容旧版 pzagent：在 allure-pytest 完整落盘后打包上传当前批次的 Allure 结果分片 zip
        if self.collect_mode or not self.allure_dir or not self.allure_dir.is_dir() or self.client.revoked:
            return
        files = [p for p in self.allure_dir.rglob("*") if p.is_file()]
        if not files:
            return
        shard_name = f"{self.batch_id or 'standalone'}-allure-results.zip"
        with tempfile.TemporaryDirectory(prefix="pytest-testx-shard-") as td:
            zip_path = Path(td) / shard_name
            with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                for file_path in files:
                    zf.write(file_path, arcname=file_path.relative_to(self.allure_dir).as_posix())
            self.client.upload_shard("allure_results", zip_path, shard_name, batch_id=self.batch_id)


def pytest_addoption(parser: pytest.Parser) -> None:
    group = parser.getgroup("testx", "TestX NG Open Run Protocol integration")
    group.addoption(
        "--testx-collect",
        action="store_true",
        default=False,
        help="将收集到的用例注册到 TestX 平台原生 xrun 用例队列（/cases:register）",
    )
    group.addoption(
        "--testx-allure-shard",
        action="store_true",
        default=False,
        help="测试结束后自动打包上传 allure-results 分片到 TestX 平台",
    )


@pytest.hookimpl(tryfirst=True)
def pytest_configure(config: pytest.Config) -> None:
    api_url = os.environ.get("TESTX_API_URL", "").strip()
    token = os.environ.get("TESTX_RUN_TOKEN", "").strip()
    task_id = os.environ.get("TESTX_TASK_ID", "").strip()
    if not (api_url and token and task_id):
        return

    collect_mode = bool(config.getoption("--testx-collect", False))
    agent_managed_shards = os.environ.get("TESTX_AGENT_MANAGED_SHARDS", "").strip() == "1"
    agent_shard_dir = os.environ.get("TESTX_SHARD_DIR", "").strip()
    shard_kind = os.environ.get("TESTX_SHARD_KIND", "").strip().lower()

    resolved_agent_shard_dir: Optional[Path] = None
    if not collect_mode and agent_shard_dir and shard_kind in ("", "allure_results"):
        resolved_agent_shard_dir = Path(agent_shard_dir).resolve()
        resolved_agent_shard_dir.mkdir(parents=True, exist_ok=True)
        # 在 allure-pytest 的 pytest_configure 之前重定向 allure_report_dir（含 xdist worker），
        # 确保即使进程遭遇 os._exit(1) / 崩溃 / 看门狗强杀，已落盘结果也可由 pzagent 自动打包上传。
        if hasattr(config.option, "allure_report_dir"):
            config.option.allure_report_dir = str(resolved_agent_shard_dir)
        if hasattr(config.option, "clean_alluredir"):
            config.option.clean_alluredir = False

    # pytest-xdist worker 进程仅执行目录重定向，避免与 controller 重复上报用例或并发上传分片
    if _is_xdist_worker(config):
        return

    # 避免重复注册（例如旧项目同时手动传入 -p pytest_testx 时）
    if config.pluginmanager.has_plugin("testx_open_run"):
        return

    role = os.environ.get("TESTX_ROLE", "standalone").strip().lower() or "standalone"
    batch_id = os.environ.get("TESTX_BATCH_ID", "").strip()

    if not collect_mode:
        batch_targets = _read_lines(os.environ.get("TESTX_BATCH_CASES_FILE", ""))
        retry_targets = _read_lines(os.environ.get("TESTX_RETRY_TARGETS_FILE", ""))
        selected = batch_targets or retry_targets
        if selected:
            config.args[:] = selected

    enable_shards = (
        bool(config.getoption("--testx-allure-shard", False))
        or os.environ.get("TESTX_ENABLE_SHARDS", "").strip() == "1"
        or (agent_managed_shards and bool(agent_shard_dir))
    )
    allure_dir: Optional[Path] = None
    if not collect_mode and enable_shards:
        if resolved_agent_shard_dir is not None:
            allure_dir = resolved_agent_shard_dir
        else:
            raw_allure = (
                getattr(config.option, "allure_report_dir", None)
                or os.environ.get("TESTX_ALLURE_SHARD_DIR", "")
                or os.environ.get("MARKRUNNER_ALLURE_METADATA_PATH", "")
                or os.environ.get("MARK_RUNNER_ALLURE_METADATA_PATH", "")
            )
            if raw_allure:
                # 提前解析为绝对路径，避免测试过程中 os.chdir() 导致 pytest_unconfigure 找不到相对路径
                allure_dir = Path(str(raw_allure)).resolve()

    client = OpenRunClient(api_url, token, task_id)
    config.pluginmanager.register(
        TestXOpenRunPlugin(
            client,
            collect_mode,
            role,
            batch_id,
            allure_dir=allure_dir,
            agent_managed_shards=agent_managed_shards,
        ),
        name="testx_open_run",
    )
