"""标准 Playwright 测试框架零改动接入 TestX NG 端到端验证脚本（零第三方 Python 依赖）：
启动 1 个真实 Go `NG/testx` + 2 个真实 Rust `NG/pzagent`，实测 4 大真实无头 Chromium 场景：
1. 零 Reporter 裸跑 Playwright（`--reporter=list` 禁用全部上报插件，验证退出码兜底 + SQLite WAL 实时日志）；
2. 平台原生 xrun 2 机分布式 Playwright 真实浏览器测试：
   - 首机 `playwright test --list` 收集入队 -> 2 台 Rust `pzagent` 动态抢占批次；
   - 校验两台机均执行真实 Chromium 用例，汇总 total=6 (passed=4, failed=1, skipped=1)；
   - 校验两台机上传全部 Playwright `blob` 分片产物至 `/runs/{task_id}/shards`；
   - 通过管理端 `/api/v1/tasks/{task_id}/shards/{shard_id}/download` 下载全部 `.zip` 分片，
     并运行官方 `playwright merge-reports --reporter=html` 真实合并生成单份 `index.html` 报告！
3. 失败浏览器用例免收集重跑（`POST /api/v1/tasks/{id}/retry` -> `queue_state=ready` 直接执行 1 条失败用例）；
4. 60s 挂死浏览器用例触发服务端看门狗（`active_case_stall_seconds=5`）-> Rust `pzproc-core` Win32 Job Object
   清理 Node + Chromium 进程树 -> 精准定责挂死用例为 `error` -> 同批剩余浏览器用例无损续跑通过！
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

SERVER_PORT = 18081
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
        body = exc.read().decode("utf-8", "ignore")
        raise RuntimeError(f"{method} {path} -> HTTP {exc.code}: {body}") from exc


def http_bytes(path: str) -> bytes:
    with urllib.request.urlopen(BASE_URL + path, timeout=30) as resp:
        return resp.read()


def wait_until(desc: str, predicate, timeout_secs: float = 60.0, interval: float = 0.3):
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


def wait_all_machines_idle(expected: int = 2, timeout_secs: float = 20.0):
    def _check():
        items = http_json("GET", "/api/v1/machines").get("items") or []
        idle = [m for m in items if m.get("agent_status") == "online" and m.get("execution_status") == "idle"]
        return idle if len(idle) >= expected else None

    return wait_until(f"{expected} 台机器恢复 idle", _check, timeout_secs)


def main() -> int:
    assert TESTX_BIN.is_file(), f"未找到 {TESTX_BIN}，请先构建 NG/testx"
    assert PZAGENT_BIN.is_file(), f"未找到 {PZAGENT_BIN}，请先构建 NG/pzagent"

    node_exe = shutil.which("node")
    assert node_exe, "未找到 node 可执行文件"
    pw_cli = EXAMPLE_DIR / "node_modules" / "@playwright" / "test" / "cli.js"
    assert pw_cli.is_file(), f"未找到 {pw_cli}，请先在 {EXAMPLE_DIR} 运行 npm install"

    tmp_root = Path(tempfile.mkdtemp(prefix="pzauto-ng-pw-e2e-"))
    procs: List[subprocess.Popen] = []

    try:
        # 0. 启动 Go TestX 后端
        srv_env = os.environ.copy()
        srv_env["TESTX_SERVER_ADDR"] = f"127.0.0.1:{SERVER_PORT}"
        srv_env["TESTX_OPEN_API_BASE_URL"] = f"{BASE_URL}/api/v1/open"
        srv_env["TESTX_HEARTBEAT_TIMEOUT_SECS"] = "20"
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

        # 启动 2 个真实 Rust pzagent.exe
        for idx, port in [(1, 19721), (2, 19722)]:
            agent_dir = tmp_root / f"agent-{idx}"
            a_env = os.environ.copy()
            a_env["PZAGENT_PLATFORM_URL"] = BASE_URL
            a_env["PZAGENT_MACHINE_CODE"] = f"ng-pw-worker-{idx}"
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

        machines = wait_all_machines_idle(2, 15)
        print(f"[PASS] 1. 2 台真实 Rust pzagent 注册上线: {[m['machine_code'] for m in machines]}")

        # =====================================================================
        # 场景 1：零 Reporter 裸跑标准 Playwright（--reporter=list 禁用全部上报插件）
        # =====================================================================
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "playwright-bare",
                "display_name": "Playwright (裸跑零 Reporter)",
                "is_active": True,
                "capabilities": {},
                "execution_spec": {
                    "shell": "auto",
                    "workdir": str(EXAMPLE_DIR),
                    "env": {"DEMO_PW_FAIL": "0"},
                    "commands": {
                        "run": {
                            "default": f'"{node_exe}" "{pw_cli}" test --reporter=list tests/browser.spec.mjs'
                        },
                    },
                },
            },
        )
        bare_proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "demo-bare-playwright",
                "framework_name": "playwright-bare",
                "support_distributed": False,
            },
        )
        bare_task = http_json(
            "POST",
            "/api/v1/tasks",
            {
                "name": "裸跑标准 Playwright 浏览器测试",
                "project_id": bare_proj["id"],
                "parallelism": 1,
            },
        )
        bare_done = wait_until(
            "裸跑 Playwright 完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{bare_task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            45,
        )
        assert bare_done["status"] == "completed" and bare_done["result"] == "passed", f"裸跑结果异常: {bare_done}"
        bare_logs = http_json("GET", f"/api/v1/tasks/{bare_task['id']}/logs").get("items") or []
        bare_log_text = "\n".join(item.get("content", "") for b in bare_logs for item in (b.get("items") or []))
        assert "5 passed" in bare_log_text, f"未在实时日志中看到 Playwright 输出: {bare_log_text[-500:]}"
        print(f"[PASS] 2. 零 Reporter 裸跑标准 Playwright 成功（退出码兜底 passed，实时日志批次={len(bare_logs)}）")
        wait_all_machines_idle(2, 15)

        # =====================================================================
        # 场景 2：2 机分布式平台原生 xrun + Playwright Blob 分片上传 & merge-reports
        # =====================================================================
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "playwright-xrun",
                "display_name": "Playwright (Open Run v1.2 + Blob Shards)",
                "is_active": True,
                "capabilities": {
                    "case_results": True,
                    "case_retry": True,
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
                        "DEMO_PW_FAIL": "1",
                        "TESTX_ENABLE_SHARDS": "1",
                    },
                    "commands": {
                        "collect": {
                            "default": f'"{node_exe}" testx-driver.mjs --collect tests/browser.spec.mjs'
                        },
                        "run": {
                            "default": f'"{node_exe}" testx-driver.mjs tests/browser.spec.mjs'
                        },
                    },
                },
            },
        )
        dist_proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "demo-xrun-playwright",
                "framework_name": "playwright-xrun",
                "support_distributed": True,
            },
        )
        dist_task = http_json(
            "POST",
            "/api/v1/tasks",
            {
                "name": "2机分布式 Playwright + Blob 报告合并验证",
                "project_id": dist_proj["id"],
                "parallelism": 2,
            },
        )
        dist_done = wait_until(
            "2机分布式 Playwright 完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{dist_task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            60,
        )
        assert dist_done["status"] == "completed", f"分布式任务状态异常: {dist_done}"
        assert dist_done["result"] == "failed", f"预期含 1 条失败用例 result=failed: {dist_done}"
        assert dist_done["total_cases"] == 6, f"总用例数异常: {dist_done}"
        assert dist_done["passed_cases"] == 4, f"通过数异常: {dist_done}"
        assert dist_done["failed_cases"] == 1, f"失败数异常: {dist_done}"
        assert dist_done["skipped_cases"] == 1, f"跳过数异常: {dist_done}"

        dist_cases = http_json("GET", f"/api/v1/tasks/{dist_task['id']}/cases").get("items") or []
        dist_allocs = http_json("GET", f"/api/v1/tasks/{dist_task['id']}/allocations").get("items") or []
        used_machines = sorted({c.get("machine_code") for c in dist_cases if c.get("machine_code")})
        assert len(used_machines) == 2, f"预期 2 台执行机共同分担浏览器用例，实际: {used_machines}, allocs={dist_allocs}"
        batch_counts = {a["machine_code"]: a.get("batches_completed", 0) for a in dist_allocs}
        print(
            f"[PASS] 3. 2机分布式 Playwright 真实 Chromium 完成："
            f"total={dist_done['total_cases']} (passed={dist_done['passed_cases']}, "
            f"failed={dist_done['failed_cases']}, skipped={dist_done['skipped_cases']}), "
            f"各机批次数={batch_counts}"
        )

        # 校验两台机上传的 Playwright blob 分片并运行官方 merge-reports --reporter=html
        shards = http_json(
            "GET", f"/api/v1/tasks/{dist_task['id']}/shards?kind=playwright_blob"
        ).get("items") or []
        shard_machines = sorted({s.get("machine_code") for s in shards if s.get("machine_code")})
        assert len(shards) >= 2, f"预期至少上传 2 份 blob 分片，实际: {shards}"
        assert len(shard_machines) == 2, f"预期 2 台执行机均上传了 blob 分片，实际: {shard_machines}"

        blob_dir = tmp_root / "downloaded-blobs"
        blob_dir.mkdir(parents=True, exist_ok=True)
        for idx, sh in enumerate(shards):
            payload = http_bytes(f"/api/v1/tasks/{dist_task['id']}/shards/{sh['shard_id']}/download")
            assert len(payload) == sh["size_bytes"] and len(payload) > 100, f"分片大小异常: {sh}"
            (blob_dir / f"report-{idx}-{sh['machine_code']}.zip").write_bytes(payload)

        html_out = tmp_root / "merged-html-report"
        merge_env = os.environ.copy()
        merge_env["PLAYWRIGHT_HTML_OPEN"] = "never"
        merge_env["PLAYWRIGHT_HTML_REPORT"] = str(html_out)
        merge_res = subprocess.run(
            [node_exe, str(pw_cli), "merge-reports", "--reporter=html", str(blob_dir)],
            cwd=str(EXAMPLE_DIR),
            env=merge_env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert merge_res.returncode == 0, f"playwright merge-reports 失败: stdout={merge_res.stdout}\nstderr={merge_res.stderr}"
        index_html = html_out / "index.html"
        assert index_html.is_file() and index_html.stat().st_size > 1000, f"未生成有效合并 HTML 报告: {index_html}"
        print(
            f"[PASS] 4. Playwright Blob 分片上传与合并验证通过："
            f"分片数={len(shards)} (来自 {shard_machines}) -> 合并生成 index.html ({index_html.stat().st_size} bytes)"
        )
        wait_all_machines_idle(2, 15)

        # =====================================================================
        # 场景 3：失败浏览器用例免收集重跑（queue_state=ready）
        # =====================================================================
        retry_task = http_json("POST", f"/api/v1/tasks/{dist_task['id']}/retry", {})
        assert retry_task["queue_state"] == "ready", f"重跑任务应直接跳过 collect 进入 ready: {retry_task}"
        retry_done = wait_until(
            "失败浏览器用例重跑完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{retry_task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            45,
        )
        assert retry_done["total_cases"] == 1 and retry_done["failed_cases"] == 1, f"重跑统计异常: {retry_done}"
        retry_cases = http_json("GET", f"/api/v1/tasks/{retry_task['id']}/cases").get("items") or []
        assert len(retry_cases) == 1 and "browser.spec.mjs:" in retry_cases[0]["case_key"], f"重跑用例不匹配: {retry_cases}"
        print(f"[PASS] 5. Playwright 失败用例免收集重跑成功（queue_state=ready，精准重跑 1 条: {retry_cases[0]['case_key']}）")
        wait_all_machines_idle(2, 15)

        # =====================================================================
        # 场景 4：60s 浏览器挂死 -> 服务端看门狗强杀 Node+Chromium 进程树 -> 同批后续用例无损续跑
        # =====================================================================
        http_json(
            "POST",
            "/api/v1/frameworks",
            {
                "name": "playwright-watchdog",
                "display_name": "Playwright (看门狗抗挂死验证)",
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
                    "graceful_cancel_timeout": 2,
                    "batch_config": {
                        "max_batch_size": 3,
                        "lease_seconds": 120,
                        "heartbeat_interval_seconds": 1,
                        "active_case_stall_seconds": 5,
                        "between_cases_stall_seconds": 20,
                        "continue_on_batch_failure": True,
                    },
                    "env": {
                        "DEMO_PW_HANG_SECS": "60",
                    },
                    "commands": {
                        "collect": {
                            "default": f'"{node_exe}" testx-driver.mjs --collect tests/resilience.spec.mjs'
                        },
                        "run": {
                            "default": f'"{node_exe}" testx-driver.mjs tests/resilience.spec.mjs'
                        },
                    },
                },
            },
        )
        wd_proj = http_json(
            "POST",
            "/api/v1/projects",
            {
                "name": "demo-watchdog-playwright",
                "framework_name": "playwright-watchdog",
                "support_distributed": True,
            },
        )
        t_start = time.monotonic()
        wd_task = http_json(
            "POST",
            "/api/v1/tasks",
            {
                "name": "Playwright 浏览器挂死看门狗强杀与同批续跑验证",
                "project_id": wd_proj["id"],
                "parallelism": 1,
            },
        )
        wd_done = wait_until(
            "看门狗挂死恢复完成",
            lambda: (
                t
                if (t := http_json("GET", f"/api/v1/tasks/{wd_task['id']}")).get("status")
                in ("completed", "failed", "error")
                else None
            ),
            45,
        )
        elapsed = time.monotonic() - t_start
        assert elapsed < 35.0, f"60s 挂死未被看门狗及时强杀！耗时={elapsed:.2f}s"
        assert wd_done["status"] == "completed" and wd_done["result"] == "failed", f"看门狗任务状态异常: {wd_done}"
        assert wd_done["total_cases"] == 3, f"看门狗总用例数异常: {wd_done}"
        assert wd_done["passed_cases"] == 2 and wd_done["error_cases"] == 1, f"预期 2 passed + 1 error，实际: {wd_done}"

        wd_cases = http_json("GET", f"/api/v1/tasks/{wd_task['id']}/cases").get("items") or []
        by_name = {c.get("display_name", ""): c for c in wd_cases}
        before_c = next((c for name, c in by_name.items() if "挂死前" in name), None)
        hang_c = next((c for name, c in by_name.items() if "永久挂死" in name), None)
        after_c = next((c for name, c in by_name.items() if "无损续跑" in name), None)
        assert before_c and before_c["status"] == "passed", f"挂死前用例状态异常: {before_c}"
        assert hang_c and hang_c["status"] == "error", f"挂死用例应精准定责为 error: {hang_c}"
        assert after_c and after_c["status"] == "passed", f"同批后续用例未被无损续跑通过: {after_c}"

        wd_allocs = http_json("GET", f"/api/v1/tasks/{wd_task['id']}/allocations").get("items") or []
        assert sum(a.get("batches_completed", 0) for a in wd_allocs) >= 2, f"预期至少跨 2 个批次完成续跑: {wd_allocs}"
        wait_all_machines_idle(2, 15)
        print(
            f"[PASS] 6. 60s Playwright 浏览器挂死在 {elapsed:.2f}s 内被服务端看门狗精准强杀并回收 Chromium 进程树，"
            f"挂死用例={hang_c['status']}({hang_c.get('error_type') or 'interrupted'})，同批第 3 条用例已无损续跑 passed！"
        )

        print("\n=== ALL 6 STANDARD PLAYWRIGHT E2E CHECKS PASSED! ===")
        return 0
    except Exception as exc:
        print(f"\n[FAIL] Playwright E2E 验证失败: {exc}", file=sys.stderr)
        for name in ("testx.log", "agent-1.log", "agent-2.log"):
            p = tmp_root / name
            if p.is_file():
                print(f"\n--- {name} (tail) ---", file=sys.stderr)
                print(p.read_text(encoding="utf-8", errors="ignore")[-3000:], file=sys.stderr)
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
