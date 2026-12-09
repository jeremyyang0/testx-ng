"""M3 端到端闭环验证：MarkRunner + Rust pzproc Python SDK + Go NG/testx + 2 台 Rust NG/pzagent + 自动 Aggregator 聚合。

验证链路：
1. MarkRunner 的 `subprocessx` 已切换至 Rust `pzproc` 底座；
2. 2 机平台原生 xrun 分布式执行 `markrunner open-run --collect` / `--run`：
   - 2 台 Rust `pzagent` 动态抢占 6 条用例；
   - 两台机分别将各自的 Allure 结果目录打包为 `allure_results` 分片 zip 上传至 `/runs/{task_id}/shards`；
3. 全部 Worker 退出后，Go `NG/testx` 自动将任务推进到 `aggregating` 阶段并派发 1 台空闲机执行 `markrunner open-run --aggregate`；
   - Aggregator 自动从 `/runs/{task_id}/shards` 拉取两台机上传的全部分片 zip 并合并成单份 `allure-results/` + `merged-summary.json` + `report/index.html`；
   - Aggregator 调用 `POST /finish` 回填 `result_url` 与汇总摘要，任务自动收敛为 `completed / failed`；
4. 点击/调用 `POST /api/v1/tasks/{id}/retry` 免收集重跑 1 条失败用例，同样完整走完 `worker` -> `aggregator` -> `completed`。
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Dict, List, Optional

EXAMPLE_DIR = Path(__file__).resolve().parent
TESTX_ROOT = EXAMPLE_DIR.parents[1]
_BIN_EXT = ".exe" if os.name == "nt" else ""
TESTX_BIN = Path(os.environ.get("TESTX_BIN") or (TESTX_ROOT / "bin" / f"testx{_BIN_EXT}"))
PZAGENT_BIN = Path(
    os.environ.get("PZAGENT_BIN")
    or next(
        (
            cand
            for cand in [
                TESTX_ROOT.parent / "pzagent" / "target" / "debug" / f"pzagent{_BIN_EXT}",
                TESTX_ROOT.parent / "pzagent-ng" / "target" / "debug" / f"pzagent{_BIN_EXT}",
            ]
            if cand.is_file()
        ),
        TESTX_ROOT.parent / "pzagent" / "target" / "debug" / f"pzagent{_BIN_EXT}",
    )
)
MR_ROOT = Path(os.environ.get("MARKRUNNER_ROOT") or r"F:\Code\PzAuto\Framework\markrunner")
MR_PYTHON = Path(
    os.environ.get("MARKRUNNER_PYTHON")
    or (MR_ROOT / ".venv" / ("Scripts" if os.name == "nt" else "bin") / f"python{_BIN_EXT}")
)

SERVER_PORT = 18083
BASE_URL = f"http://127.0.0.1:{SERVER_PORT}"


def http_json(method: str, path: str, payload: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
    url = BASE_URL + path
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    req = urllib.request.Request(
        url,
        data=data,
        method=method,
        headers={"Content-Type": "application/json"} if data is not None else {},
    )
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        raise RuntimeError(f"{method} {path} -> HTTP {exc.code}: {exc.read().decode('utf-8', 'ignore')}") from exc


def wait_until(desc: str, predicate, timeout_secs: float = 60.0, interval: float = 0.25):
    deadline = time.monotonic() + timeout_secs
    last = None
    while time.monotonic() < deadline:
        try:
            last = predicate()
            if last:
                return last
        except Exception:
            pass
        time.sleep(interval)
    raise TimeoutError(f"等待超时 ({timeout_secs}s): {desc}, last={last}")


def main() -> int:
    assert TESTX_BIN.is_file(), f"未找到 {TESTX_BIN}"
    assert PZAGENT_BIN.is_file(), f"未找到 {PZAGENT_BIN}"
    assert MR_PYTHON.is_file(), f"未找到 MarkRunner Python: {MR_PYTHON}"

    # 校验 MarkRunner 已启用 Rust pzproc 底座
    chk = subprocess.run(
        [str(MR_PYTHON), "-c", "from markrunner.process_manager import subprocessx; assert subprocessx.is_pzproc_active; print(subprocessx.backend_name)"],
        cwd=str(MR_ROOT),
        capture_output=True,
        text=True,
        check=True,
    )
    assert chk.stdout.strip() == "pzproc"
    print("[PASS] 0. MarkRunner subprocessx 已切换至 Rust pzproc 底座")

    tmp_root = Path(tempfile.mkdtemp(prefix="pzauto-m3-mr-e2e-"))
    agg_out = tmp_root / "merged-allure-output"
    procs: List[subprocess.Popen] = []

    try:
        # 1. 启动 Go TestX 后端
        srv_env = os.environ.copy()
        srv_env["TESTX_SERVER_ADDR"] = f"127.0.0.1:{SERVER_PORT}"
        srv_env["TESTX_OPEN_API_BASE_URL"] = f"{BASE_URL}/api/v1/open"
        srv_env["TESTX_HEARTBEAT_TIMEOUT_SECS"] = "20"
        srv_env.pop("TESTX_DATABASE_URL", None)
        srv_log = open(tmp_root / "testx.log", "w", encoding="utf-8")
        srv = subprocess.Popen([str(TESTX_BIN)], env=srv_env, stdout=srv_log, stderr=subprocess.STDOUT)
        procs.append(srv)

        wait_until("TestX /healthz", lambda: http_json("GET", "/healthz").get("status") == "ok", 15)

        # 2. 启动 2 台 Rust pzagent
        for idx, port in [(1, 19751), (2, 19752)]:
            a_dir = tmp_root / f"agent-{idx}"
            a_env = os.environ.copy()
            a_env["PZAGENT_PLATFORM_URL"] = BASE_URL
            a_env["PZAGENT_MACHINE_CODE"] = f"m3-mr-worker-{idx}"
            a_env["PZAGENT_BIND_HOST"] = "127.0.0.1"
            a_env["PZAGENT_API_PORT"] = str(port)
            a_env["PZAGENT_ADVERTISE_HOST"] = "127.0.0.1"
            a_env["PZAGENT_WORKSPACE_DIR"] = str(a_dir / "ws")
            a_env["PZAGENT_DATA_DIR"] = str(a_dir / "data")
            a_env["PZAGENT_HEARTBEAT_INTERVAL_SECS"] = "2"
            a_log = open(tmp_root / f"agent-{idx}.log", "w", encoding="utf-8")
            procs.append(subprocess.Popen([str(PZAGENT_BIN), "run"], env=a_env, stdout=a_log, stderr=subprocess.STDOUT))

        def two_idle():
            items = http_json("GET", "/api/v1/machines").get("items") or []
            idle = [m for m in items if m.get("agent_status") == "online" and m.get("execution_status") == "idle"]
            return idle if len(idle) >= 2 else None

        wait_until("2 台 Rust pzagent 在线", two_idle, 15)
        print("[PASS] 1. Go testx.exe 与 2 台 Rust pzagent.exe 启动就绪")

        # 3. 注册 MarkRunner Open Run v1.2 框架（含 collect / run / aggregate 三阶段）
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "markrunner-open",
                "display_name": "MarkRunner (Open Run v1.2 + Allure 自动聚合)",
                "is_active": True,
                "capabilities": {
                    "case_results": True,
                    "case_retry": True,
                    "report_link": True,
                    "case_queue_distributed": True,
                    "shard_artifacts": True,
                },
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "batch_mode": "agent_loop",
                    "batch_config": {
                        "max_batch_size": 2,
                        "lease_seconds": 120,
                        "heartbeat_interval_seconds": 5,
                        "continue_on_batch_failure": True,
                    },
                    "env": {
                        "PYTHONPATH": str(MR_ROOT),
                        "PYTHONUNBUFFERED": "1",
                        "MARKRUNNER_USE_PZPROC": "1",
                        "DEMO_MR_FAIL": "1",
                    },
                    "commands": {
                        "collect": {
                            "default": f'"{MR_PYTHON}" -m markrunner.cli open-run --collect -p tests/test_mr_sample.py'
                        },
                        "run": {
                            "default": f'"{MR_PYTHON}" -m markrunner.cli open-run --run'
                        },
                        "aggregate": {
                            "default": (
                                f'"{MR_PYTHON}" -m markrunner.cli open-run --aggregate '
                                f'--output-dir "{agg_out}" '
                                f'--report-url "http://127.0.0.1:{SERVER_PORT}/reports/{{task_id}}"'
                            )
                        },
                    },
                },
            },
        )
        proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "m3-markrunner-demo",
                "framework_name": "markrunner-open",
                "support_distributed": True,
            },
        )

        # 4. 触发 2 机分布式任务并验证自动 aggregator 聚合
        task = http_json(
            "POST",
            "/api/v1/tasks",
            {"name": "M3 MarkRunner 2机分布式 + 自动 Allure 聚合", "project_id": proj["id"], "parallelism": 2},
        )
        done = wait_until(
            "MarkRunner 分布式与自动聚合完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            60,
        )
        assert done["status"] == "completed" and done["result"] == "failed", f"任务状态异常: {done}"
        assert done["total_cases"] == 6 and done["passed_cases"] == 4 and done["failed_cases"] == 1 and done["skipped_cases"] == 1
        expected_url = f"http://127.0.0.1:{SERVER_PORT}/reports/{task['id']}"
        assert done.get("result_url") == expected_url, f"aggregator 未回填 result_url: {done}"
        assert "MarkRunner 聚合完成" in (done.get("summary") or ""), f"未收到 aggregator 摘要: {done}"

        allocs = http_json("GET", f"/api/v1/tasks/{task['id']}/allocations").get("items") or []
        worker_allocs = [a for a in allocs if a["role"] == "worker"]
        agg_allocs = [a for a in allocs if a["role"] == "aggregator"]
        assert len(worker_allocs) == 2, f"预期 2 个 worker 租约: {allocs}"
        assert len(agg_allocs) == 1, f"预期平台自动派发 1 个 aggregator 租约: {allocs}"

        shards = http_json("GET", f"/api/v1/tasks/{task['id']}/shards?kind=allure_results").get("items") or []
        shard_machines = sorted({s["machine_code"] for s in shards})
        assert len(shards) >= 2 and len(shard_machines) == 2, f"预期两台机均上传 allure_results 分片: {shards}"

        merged_summary = json.loads((agg_out / "merged-summary.json").read_text(encoding="utf-8"))
        assert merged_summary["shards_downloaded"] == len(shards)
        assert merged_summary["total"] == 6
        assert merged_summary["counts"]["passed"] == 4
        assert merged_summary["counts"]["failed"] == 1
        assert merged_summary["counts"]["skipped"] == 1
        assert (agg_out / "report" / "index.html").is_file()
        print(
            f"[PASS] 2. 2机 MarkRunner 分布式完成：total=6 (pass=4, fail=1, skip=1)，"
            f"Allure 分片={len(shards)} 来自 {shard_machines}"
        )
        print(
            f"[PASS] 3. 平台自动派发 aggregator 成功：合并 {merged_summary['total']} 条 Allure 结果、"
            f"产出 index.html 并回填 result_url={done['result_url']}"
        )

        wait_until("机器恢复 idle", two_idle, 15)

        # 5. 验证失败用例免收集重跑 + 再次自动聚合
        retry_task = http_json("POST", f"/api/v1/tasks/{task['id']}/retry", {})
        assert retry_task["queue_state"] == "ready"
        retry_done = wait_until(
            "重跑及自动聚合完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{retry_task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            45,
        )
        assert retry_done["total_cases"] == 1 and retry_done["failed_cases"] == 1
        assert retry_done.get("result_url") == f"http://127.0.0.1:{SERVER_PORT}/reports/{retry_task['id']}"
        print(f"[PASS] 4. MarkRunner 失败用例免收集重跑 + 自动聚合通过（queue_state=ready，total=1）")

        print("\n=== ALL 4 M3 MARKRUNNER + PZPROC + AUTO-AGGREGATOR E2E CHECKS PASSED! ===")
        return 0
    except Exception as exc:
        print(f"\n[FAIL] M3 E2E 验证失败: {exc}", file=sys.stderr)
        for name in ("testx.log", "agent-1.log", "agent-2.log"):
            p = tmp_root / name
            if p.is_file():
                print(f"\n--- {name} (tail) ---", file=sys.stderr)
                print(p.read_text(encoding="utf-8", errors="ignore")[-2500:], file=sys.stderr)
        return 1
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                try:
                    p.terminate()
                    p.wait(timeout=5)
                except Exception:
                    try:
                        p.kill()
                    except Exception:
                        pass
        shutil.rmtree(tmp_root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
