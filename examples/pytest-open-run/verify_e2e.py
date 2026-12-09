"""端到端闭环验证脚本（零第三方依赖）：
启动 1 个真实 Go `NG/testx` + 2 个真实 Rust `NG/pzagent`，实测 5 个 M1 黄金场景：
1. huma/v2 实时 /openapi.yaml 校验；
2. 零插件裸跑 pytest（退出码兜底 + SQLite WAL 实时日志）；
3. 平台原生 xrun 2 机分布式 pytest（首机 t=0 收集 → 2 机 batch_worker 抢占 → 用例明细聚合 → 自动终态收敛）；
4. 失败用例免收集重跑（retry_targets 直接预灌队列）；
5. 运行中取消任务（验证 Windows Job Object / 进程树秒级回收 + 机器恢复 idle）。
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
                TESTX_ROOT.parent / "pzagent-ng" / "target" / "debug" / f"pzagent{_BIN_EXT}",
                TESTX_ROOT.parent / "pzagent" / "target" / "debug" / f"pzagent{_BIN_EXT}",
            ]
            if cand.is_file()
        ),
        TESTX_ROOT.parent / "pzagent-ng" / "target" / "debug" / f"pzagent{_BIN_EXT}",
    )
)

SERVER_PORT = 18080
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
        with urllib.request.urlopen(req, timeout=10) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", "ignore")
        raise RuntimeError(f"{method} {path} -> HTTP {exc.code}: {body}") from exc


def http_text(path: str) -> str:
    with urllib.request.urlopen(BASE_URL + path, timeout=10) as resp:
        return resp.read().decode("utf-8")


def wait_until(desc: str, predicate, timeout_secs: float = 30.0, interval: float = 0.25):
    deadline = time.monotonic() + timeout_secs
    last_val = None
    while time.monotonic() < deadline:
        try:
            last_val = predicate()
            if last_val:
                return last_val
        except Exception:
            pass
        time.sleep(interval)
    raise TimeoutError(f"等待超时 ({timeout_secs}s): {desc}, last={last_val}")


def main() -> int:
    assert TESTX_BIN.is_file(), f"未找到 {TESTX_BIN}，请先构建 NG/testx"
    assert PZAGENT_BIN.is_file(), f"未找到 {PZAGENT_BIN}，请先构建 NG/pzagent"

    tmp_root = Path(tempfile.mkdtemp(prefix="pzauto-ng-e2e-"))
    procs: List[subprocess.Popen] = []

    try:
        # 1. 启动 Go TestX 后端
        srv_env = os.environ.copy()
        srv_env["TESTX_SERVER_ADDR"] = f"127.0.0.1:{SERVER_PORT}"
        srv_env["TESTX_OPEN_API_BASE_URL"] = f"{BASE_URL}/api/v1/open"
        srv_env["TESTX_HEARTBEAT_TIMEOUT_SECS"] = "15"
        srv_env.pop("TESTX_DATABASE_URL", None)

        srv_log = open(tmp_root / "testx.log", "w", encoding="utf-8")
        srv = subprocess.Popen(
            [str(TESTX_BIN)],
            env=srv_env,
            stdout=srv_log,
            stderr=subprocess.STDOUT,
        )
        procs.append(srv)

        wait_until("TestX /healthz 就绪", lambda: http_json("GET", "/healthz").get("status") == "ok", 15)
        print("[PASS] 0. Go testx.exe 启动成功并健康响应")

        # 场景 1：校验 huma/v2 实时生成的 /openapi.yaml
        openapi_yaml = http_text("/openapi.yaml")
        assert "openapi: 3.1.0" in openapi_yaml, "OpenAPI 版本异常"
        assert "/api/v1/open/runs/{task_id}/batches:claim" in openapi_yaml, "缺少 batches:claim 路由"
        assert "/api/v1/open/runs/{task_id}/cases:register" in openapi_yaml, "缺少 cases:register 路由"
        assert "/api/v1/open/runs/{task_id}/batches/{batch_id}/settle" in openapi_yaml, "缺少 settle 路由"
        print("[PASS] 1. huma/v2 实时 /openapi.yaml 校验通过（含 v1.2.0 CaseQueue & Settle 路由）")

        # 2. 启动 2 个真实 Rust pzagent.exe
        for idx, port in [(1, 19711), (2, 19712)]:
            agent_dir = tmp_root / f"agent-{idx}"
            a_env = os.environ.copy()
            a_env["PZAGENT_PLATFORM_URL"] = BASE_URL
            a_env["PZAGENT_MACHINE_CODE"] = f"ng-worker-{idx}"
            a_env["PZAGENT_BIND_HOST"] = "127.0.0.1"
            a_env["PZAGENT_API_PORT"] = str(port)
            a_env["PZAGENT_ADVERTISE_HOST"] = "127.0.0.1"
            a_env["PZAGENT_WORKSPACE_DIR"] = str(agent_dir / "ws")
            a_env["PZAGENT_DATA_DIR"] = str(agent_dir / "data")
            a_env["PZAGENT_HEARTBEAT_INTERVAL_SECS"] = "2"

            a_log = open(tmp_root / f"agent-{idx}.log", "w", encoding="utf-8")
            p = subprocess.Popen(
                [str(PZAGENT_BIN), "run"],
                env=a_env,
                stdout=a_log,
                stderr=subprocess.STDOUT,
            )
            procs.append(p)

        def two_machines_online():
            items = http_json("GET", "/api/v1/machines").get("items") or []
            online = [m for m in items if m.get("agent_status") == "online" and m.get("execution_status") == "idle"]
            return online if len(online) >= 2 else None

        machines = wait_until("2 台 Rust pzagent 注册上线", two_machines_online, 15)
        print(f"[PASS] 2. 2 台真实 Rust pzagent 注册上线: {[m['machine_code'] for m in machines]}")

        # 场景 2：零插件裸跑 pytest（验证 Core 退出码兜底 + SQLite WAL 实时日志）
        py_exe = sys.executable
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "pytest-bare",
                "display_name": "Pytest (裸跑零插件)",
                "is_active": True,
                "capabilities": {},
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "env": {"DEMO_FAIL": "0"},
                    "commands": {
                        "run": {"default": f'"{py_exe}" -m pytest -q tests/test_sample.py'},
                    },
                },
            },
        )
        bare_proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "demo-bare-pytest",
                "framework_name": "pytest-bare",
                "support_distributed": False,
            },
        )
        bare_task = http_json(
            "POST",
            "/api/v1/tasks",
            {
                "name": "裸跑零插件验证",
                "project_id": bare_proj["id"],
                "parallelism": 1,
            },
        )
        bare_done = wait_until(
            "裸跑任务完成",
            lambda: (t := http_json("GET", f"/api/v1/tasks/{bare_task['id']}")) if http_json("GET", f"/api/v1/tasks/{bare_task['id']}")["status"] in ("completed", "failed", "error") else None,
            30,
        )
        assert bare_done["status"] == "completed" and bare_done["result"] == "passed", f"裸跑结果异常: {bare_done}"
        bare_logs = http_json("GET", f"/api/v1/tasks/{bare_task['id']}/logs").get("items") or []
        combined_bare_log = "".join(item["content"] for b in bare_logs for item in b.get("items", []))
        assert "passed" in combined_bare_log, f"未采集到裸跑实时日志: {combined_bare_log!r}"
        print(f"[PASS] 3. 零插件裸跑 pytest 通过：status={bare_done['status']} result={bare_done['result']}，实时日志批次={len(bare_logs)}")

        # 等待机器完全回空闲
        wait_until("机器恢复 idle", two_machines_online, 10)

        # 场景 3：平台原生 xrun 2 机分布式 pytest（首机 t=0 收集 → 2 机 batch_worker 动态抢占 → 自动收敛）
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "pytest-xrun",
                "display_name": "Pytest (平台原生 xrun)",
                "is_active": True,
                "capabilities": {
                    "case_results": True,
                    "case_retry": True,
                    "case_queue_distributed": True,
                },
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "batch_mode": "agent_loop",
                    "batch_config": {
                        "max_batch_size": 2,
                        "lease_seconds": 120,
                        "heartbeat_interval_seconds": 30,
                        "continue_on_batch_failure": True,
                        "fatal_exit_codes": [3, 4],
                    },
                    "env": {
                        "PYTHONPATH": str(EXAMPLE_DIR),
                        "DEMO_FAIL": "1",
                    },
                    "commands": {
                        "collect": {"default": f'"{py_exe}" -m pytest --collect-only -q -p pytest_testx --testx-collect tests/test_sample.py'},
                        "run": {"default": f'"{py_exe}" -m pytest -q -p pytest_testx'},
                    },
                },
                "retry_config": {
                    "clear_params": ["keywords"],
                },
            },
        )
        xrun_proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "demo-xrun-pytest",
                "framework_name": "pytest-xrun",
                "support_distributed": True,
            },
        )
        dist_task = http_json(
            "POST",
            "/api/v1/tasks",
            {
                "name": "2机原生xrun分布式验证",
                "project_id": xrun_proj["id"],
                "parallelism": 2,
            },
        )
        assert dist_task["queue_state"] == "collecting", f"初始队列状态应为 collecting: {dist_task}"

        dist_done = wait_until(
            "2机分布式任务完成",
            lambda: (t := http_json("GET", f"/api/v1/tasks/{dist_task['id']}")) if http_json("GET", f"/api/v1/tasks/{dist_task['id']}")["status"] in ("completed", "failed", "error") else None,
            45,
        )
        assert dist_done["status"] == "completed" and dist_done["result"] == "failed", f"分布式收敛异常: {dist_done}"
        assert dist_done["total_cases"] == 7, f"预期 7 条用例: {dist_done}"
        assert dist_done["passed_cases"] == 5 and dist_done["failed_cases"] == 1 and dist_done["skipped_cases"] == 1, f"计数异常: {dist_done}"

        # 等两台 worker 退出并汇报 batches_completed
        def both_allocs_done():
            allocs = http_json("GET", f"/api/v1/tasks/{dist_task['id']}/allocations").get("items") or []
            if len(allocs) == 2 and all(a["status"] in ("released", "failed") for a in allocs):
                return allocs
            return None

        dist_allocs = wait_until("2台分布式 worker 租约释放", both_allocs_done, 15)
        dist_cases = http_json("GET", f"/api/v1/tasks/{dist_task['id']}/cases").get("items") or []
        worker_machines_used = {c["machine_code"] for c in dist_cases if c.get("machine_code")}
        print(
            f"[PASS] 4. 2机原生 xrun 分布式通过：total={dist_done['total_cases']} "
            f"(pass={dist_done['passed_cases']}, fail={dist_done['failed_cases']}, skip={dist_done['skipped_cases']}), "
            f"参与执行机={sorted(worker_machines_used)}, 各机批次数={[a['batches_completed'] for a in dist_allocs]}"
        )
        assert len(worker_machines_used) == 2, f"预期两台机器都抢到批次，实际仅: {worker_machines_used}"

        wait_until("机器恢复 idle", two_machines_online, 10)

        # 场景 4：失败用例免收集重跑（验证 retry_targets 直接预灌队列跳过 collect）
        retry_task = http_json("POST", f"/api/v1/tasks/{dist_task['id']}/retry", {})
        assert retry_task["queue_state"] == "ready", f"重跑任务应直接 queue_state=ready 跳过收集: {retry_task}"
        assert len(retry_task.get("retry_targets") or []) == 1, f"预期仅重跑 1 条失败用例: {retry_task}"
        retry_done = wait_until(
            "失败重跑任务完成",
            lambda: (t := http_json("GET", f"/api/v1/tasks/{retry_task['id']}")) if http_json("GET", f"/api/v1/tasks/{retry_task['id']}")["status"] in ("completed", "failed", "error") else None,
            30,
        )
        assert retry_done["total_cases"] == 1 and retry_done["failed_cases"] == 1, f"重跑应只跑 1 条失败用例: {retry_done}"
        print(f"[PASS] 5. 失败用例免收集重跑通过：queue_state=ready 直接执行 {retry_done['total_cases']} 条目标用例")

        wait_until("机器恢复 idle", two_machines_online, 10)

        # 场景 5：运行中取消任务（验证 Job Object 秒级强杀进程树 + 机器快速回 idle）
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "pytest-slow",
                "display_name": "Pytest (取消验证)",
                "is_active": True,
                "capabilities": {},
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "graceful_cancel_timeout": 2,
                    "env": {"DEMO_SLEEP_SECS": "25"},
                    "commands": {
                        "run": {"default": f'"{py_exe}" -m pytest -q tests/test_sample.py -k test_optional_slow'},
                    },
                },
            },
        )
        slow_proj = http_json(
            "POST",
            "/api/v1/projects",
            {"name": "demo-slow", "framework_name": "pytest-slow", "support_distributed": False},
        )
        slow_task = http_json(
            "POST",
            "/api/v1/tasks",
            {"name": "运行中取消与进程树清理验证", "project_id": slow_proj["id"], "parallelism": 1},
        )
        wait_until(
            "慢任务进入 running",
            lambda: http_json("GET", f"/api/v1/tasks/{slow_task['id']}")["status"] == "running",
            15,
        )
        cancel_t0 = time.monotonic()
        cancelled = http_json("POST", f"/api/v1/tasks/{slow_task['id']}/cancel", {"reason": "e2e_cancel_test"})
        assert cancelled["status"] == "cancelled"
        wait_until("取消后全部机器秒回 idle", two_machines_online, 10)
        cancel_elapsed = time.monotonic() - cancel_t0
        assert cancel_elapsed < 10.0, f"取消清理耗时过长: {cancel_elapsed:.2f}s"
        print(f"[PASS] 6. 运行中取消与进程树回收通过：25s 阻塞任务在 {cancel_elapsed:.2f}s 内被清理且机器恢复 idle")

        # 场景 7：真实进程硬崩溃 (os._exit(139)) 精准定责 + 同批剩余用例无损续跑
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "pytest-crash-recovery",
                "display_name": "Pytest (硬崩溃精准续跑验证)",
                "is_active": True,
                "capabilities": {
                    "case_results": True,
                    "case_retry": True,
                    "case_queue_distributed": True,
                },
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "batch_mode": "agent_loop",
                    "batch_config": {
                        "max_batch_size": 4,
                        "lease_seconds": 60,
                        "heartbeat_interval_seconds": 5,
                        "continue_on_batch_failure": True,
                    },
                    "env": {
                        "PYTHONPATH": str(EXAMPLE_DIR),
                        "DEMO_CRASH": "1",
                    },
                    "commands": {
                        "collect": {
                            "default": f'"{py_exe}" -m pytest --collect-only -q -p pytest_testx --testx-collect tests/test_resilience.py -k "crash"'
                        },
                        "run": {"default": f'"{py_exe}" -m pytest -q -p pytest_testx'},
                    },
                },
            },
        )
        crash_proj = http_json(
            "POST",
            "/api/v1/projects",
            {"name": "demo-crash", "framework_name": "pytest-crash-recovery", "support_distributed": True},
        )
        crash_task = http_json(
            "POST",
            "/api/v1/tasks",
            {"name": "真实 os._exit(139) 同批硬崩溃续跑验证", "project_id": crash_proj["id"], "parallelism": 1},
        )
        crash_done = wait_until(
            "硬崩溃任务收敛完成",
            lambda: (t := http_json("GET", f"/api/v1/tasks/{crash_task['id']}"))
            if http_json("GET", f"/api/v1/tasks/{crash_task['id']}")["status"] in ("completed", "failed", "error")
            else None,
            30,
        )
        crash_cases = {c["display_name"]: c for c in (http_json("GET", f"/api/v1/tasks/{crash_task['id']}/cases").get("items") or [])}
        assert crash_done["status"] == "completed" and crash_done["result"] == "failed", f"崩溃任务状态异常: {crash_done}"
        assert crash_done["passed_cases"] == 3 and crash_done["error_cases"] == 1, f"崩溃定责计数异常: {crash_done}"
        assert crash_cases["test_before_crash"]["status"] == "passed"
        assert crash_cases["test_hard_crash"]["status"] == "error", f"崩溃用例未精准判 error: {crash_cases['test_hard_crash']}"
        assert crash_cases["test_after_crash_1"]["status"] == "passed", "同批后续用例 1 未无损续跑"
        assert crash_cases["test_after_crash_2"]["status"] == "passed", "同批后续用例 2 未无损续跑"
        print(
            f"[PASS] 7. 真实 os._exit(139) 崩溃续跑通过：test_hard_crash 精准判 error "
            f"({crash_cases['test_hard_crash'].get('error_message')}), 同批剩余 3 条全部 passed"
        )

        wait_until("机器恢复 idle", two_machines_online, 10)

        # 场景 8：服务端三层无进展看门狗强杀卡死用例 + 同批后续用例无损续跑
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "pytest-watchdog",
                "display_name": "Pytest (服务端看门狗验证)",
                "is_active": True,
                "capabilities": {
                    "case_results": True,
                    "case_retry": True,
                    "case_queue_distributed": True,
                },
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "graceful_cancel_timeout": 1,
                    "batch_mode": "agent_loop",
                    "batch_config": {
                        "max_batch_size": 3,
                        "lease_seconds": 60,
                        "heartbeat_interval_seconds": 1,
                        "active_case_stall_seconds": 3,
                        "between_cases_stall_seconds": 10,
                        "continue_on_batch_failure": True,
                    },
                    "env": {
                        "PYTHONPATH": str(EXAMPLE_DIR),
                        "DEMO_HANG_SECS": "60",
                    },
                    "commands": {
                        "collect": {
                            "default": f'"{py_exe}" -m pytest --collect-only -q -p pytest_testx --testx-collect tests/test_resilience.py -k "hang"'
                        },
                        "run": {"default": f'"{py_exe}" -m pytest -q -p pytest_testx'},
                    },
                },
            },
        )
        wd_proj = http_json(
            "POST",
            "/api/v1/projects",
            {"name": "demo-watchdog", "framework_name": "pytest-watchdog", "support_distributed": True},
        )
        wd_t0 = time.monotonic()
        wd_task = http_json(
            "POST",
            "/api/v1/tasks",
            {"name": "服务端看门狗同批强杀与续跑验证", "project_id": wd_proj["id"], "parallelism": 1},
        )
        wd_done = wait_until(
            "看门狗任务收敛完成",
            lambda: (t := http_json("GET", f"/api/v1/tasks/{wd_task['id']}"))
            if http_json("GET", f"/api/v1/tasks/{wd_task['id']}")["status"] in ("completed", "failed", "error")
            else None,
            25,
        )
        wd_elapsed = time.monotonic() - wd_t0
        wd_cases = {c["display_name"]: c for c in (http_json("GET", f"/api/v1/tasks/{wd_task['id']}/cases").get("items") or [])}
        assert wd_done["status"] == "completed" and wd_done["result"] == "failed", f"看门狗任务状态异常: {wd_done}"
        assert wd_done["passed_cases"] == 1 and wd_done["error_cases"] == 1, f"看门狗计数异常: {wd_done}"
        assert wd_cases["test_hang_for_watchdog"]["status"] == "error"
        assert wd_cases["test_hang_for_watchdog"]["error_type"] == "worker_watchdog_timeout", f"看门狗错误类型异常: {wd_cases['test_hang_for_watchdog']}"
        assert wd_cases["test_after_hang"]["status"] == "passed", "被看门狗中止批次中的后续用例未无损续跑"
        assert wd_elapsed < 18.0, f"看门狗未能及时强杀 60s 挂死用例: elapsed={wd_elapsed:.2f}s"
        print(
            f"[PASS] 8. 服务端看门狗强杀通过：60s 挂死用例在 {wd_elapsed:.2f}s 内被精准判 error "
            f"(type={wd_cases['test_hang_for_watchdog']['error_type']}), 后续用例 test_after_hang 无损 passed"
        )

        print("\n=== 全部 8 项 M1 + 抗崩溃/看门狗 端到端闭环验证 PASSED ===")
        return 0
    finally:
        for p in procs:
            try:
                p.terminate()
            except Exception:
                pass
        for p in procs:
            try:
                p.wait(timeout=5)
            except Exception:
                try:
                    p.kill()
                except Exception:
                    pass
        shutil.rmtree(tmp_root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
