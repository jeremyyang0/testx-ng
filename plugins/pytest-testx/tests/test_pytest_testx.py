"""pytest-testx 独立插件包端到端单测（使用标准库本地 Mock Open Run HTTP 服务）。"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
import zipfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from typing import Any, Dict, List, Tuple


class _MockOpenRunState:
    def __init__(self, revoke_after_batch: bool = False) -> None:
        self.registered: List[Dict[str, Any]] = []
        self.batches: List[Dict[str, Any]] = []
        self.finishes: List[Dict[str, Any]] = []
        self.shards: List[Tuple[str, str, str, bytes]] = []
        self.hosted_reports: List[Tuple[str, bytes]] = []
        self.allure_server_uploads: List[bytes] = []
        self.revoke_after_batch = revoke_after_batch


def _start_mock_server(state: _MockOpenRunState) -> Tuple[HTTPServer, str]:
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

        def _write_json(self, code: int, body: Dict[str, Any]) -> None:
            raw = json.dumps(body).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_POST(self) -> None:  # noqa: N802
            length = int(self.headers.get("Content-Length") or "0")
            raw = self.rfile.read(length)
            if self.path.endswith("/cases:register"):
                state.registered.append(json.loads(raw.decode("utf-8")))
                self._write_json(200, {"ok": True})
                return
            if self.path.endswith("/cases:batch"):
                if state.revoke_after_batch and len(state.batches) >= 1:
                    self._write_json(409, {"error": "token_revoked"})
                    return
                state.batches.append(json.loads(raw.decode("utf-8")))
                self._write_json(200, {"ok": True})
                return
            if self.path.endswith("/finish"):
                state.finishes.append(json.loads(raw.decode("utf-8")))
                self._write_json(200, {"ok": True})
                return
            if self.path.endswith("/shards"):
                # 提取 multipart 中的 ZIP 负载（以 PK\x03\x04 定位到尾 boundary）
                pk_idx = raw.find(b"PK\x03\x04")
                end_idx = raw.rfind(b"\r\n------PytestTestX")
                zip_bytes = raw[pk_idx:end_idx] if pk_idx >= 0 and end_idx > pk_idx else b""
                sid = f"shard-{len(state.shards) + 1}"
                state.shards.append((sid, "m-node-1", f"{sid}.zip", zip_bytes))
                self._write_json(200, {"shard_id": sid})
                return
            parsed = urllib.parse.urlparse(self.path)
            if parsed.path.endswith("/report") and "/runs/" in parsed.path:
                qs = urllib.parse.parse_qs(parsed.query)
                rtype = (qs.get("report_type") or ["allure"])[0]
                state.hosted_reports.append((rtype, raw))
                self._write_json(
                    201,
                    {
                        "ok": True,
                        "report_type": rtype,
                        "result_url": "http://testx.local/reports/task-101/index.html",
                    },
                )
                return
            if parsed.path == "/api/result":
                state.allure_server_uploads.append(raw)
                self._write_json(200, {"uuid": "allure-uuid-99"})
                return
            if parsed.path == "/api/report":
                self._write_json(200, {"url": "http://allure.local/report/allure-uuid-99/index.html"})
                return
            self._write_json(404, {"error": "not found"})

        def do_GET(self) -> None:  # noqa: N802
            parsed = urllib.parse.urlparse(self.path)
            if parsed.path.endswith("/shards"):
                items = [
                    {"shard_id": sid, "machine_code": mc, "shard_name": name}
                    for sid, mc, name, _ in state.shards
                ]
                self._write_json(200, {"items": items})
                return
            if "/shards/" in parsed.path and parsed.path.endswith("/download"):
                sid = parsed.path.split("/shards/")[1].split("/download")[0]
                for item_sid, _, _, data in state.shards:
                    if item_sid == sid:
                        self.send_response(200)
                        self.send_header("Content-Type", "application/zip")
                        self.send_header("Content-Length", str(len(data)))
                        self.end_headers()
                        self.wfile.write(data)
                        return
            self._write_json(404, {"error": "not found"})

    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"http://{host}:{port}/api/v1/open"


class TestPytestTestXPackage(unittest.TestCase):
    def _create_sample_suite(self, root: Path) -> Path:
        test_file = root / "test_demo.py"
        test_file.write_text(
            "import pytest\n"
            "def test_pass():\n"
            "    assert 1 + 1 == 2\n"
            "def test_fail():\n"
            "    assert 1 == 2\n"
            "@pytest.mark.skip(reason='skip demo')\n"
            "def test_skip():\n"
            "    pass\n",
            encoding="utf-8",
        )
        return test_file

    def test_01_auto_discovery_collect_standalone_batch_shard_and_aggregate(self) -> None:
        state = _MockOpenRunState()
        server, base_url = _start_mock_server(state)
        try:
            with tempfile.TemporaryDirectory(prefix="pytest-testx-test-") as td:
                root = Path(td)
                self._create_sample_suite(root)

                base_env = os.environ.copy()
                base_env.update(
                    {
                        "TESTX_API_URL": base_url,
                        "TESTX_RUN_TOKEN": "tok-demo",
                        "TESTX_TASK_ID": "task-101",
                    }
                )

                # 1) 不传 -p，验证 pytest11 entry point 自动发现 + --testx-collect 注册用例
                res_collect = subprocess.run(
                    [sys.executable, "-m", "pytest", "--collect-only", "--testx-collect", "-q"],
                    cwd=str(root),
                    env=base_env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res_collect.returncode, 0, res_collect.stdout + res_collect.stderr)
                self.assertEqual(len(state.registered), 1)
                keys = [c["case_key"] for c in state.registered[0]["cases"]]
                self.assertEqual(len(keys), 3)

                # 2) 单机模式执行并自动调用 /finish
                res_run = subprocess.run(
                    [sys.executable, "-m", "pytest", "-q"],
                    cwd=str(root),
                    env={**base_env, "TESTX_ROLE": "standalone"},
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res_run.returncode, 1)
                self.assertEqual(len(state.finishes), 1)
                self.assertEqual(state.finishes[0]["status"], "completed")
                self.assertIn("通过 1", state.finishes[0]["summary"])
                self.assertIn("失败 1", state.finishes[0]["summary"])
                self.assertIn("跳过 1", state.finishes[0]["summary"])

                # 3) batch_worker 模式仅执行批次文件用例，并上传 Allure 分片 zip（不主动调 /finish）
                batch_file = root / "batch.txt"
                batch_file.write_text("test_demo.py::test_pass\n", encoding="utf-8")
                shard_dir = root / "allure-shard"
                shard_dir.mkdir()
                (shard_dir / "result-1.json").write_text('{"name":"test_pass"}', encoding="utf-8")
                batch_env = {
                    **base_env,
                    "TESTX_ROLE": "worker",
                    "TESTX_BATCH_ID": "batch-9",
                    "TESTX_BATCH_CASES_FILE": str(batch_file),
                    "TESTX_ENABLE_SHARDS": "1",
                    "TESTX_ALLURE_SHARD_DIR": str(shard_dir),
                }
                res_batch = subprocess.run(
                    [sys.executable, "-m", "pytest", "-q"],
                    cwd=str(root),
                    env=batch_env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res_batch.returncode, 0, res_batch.stdout + res_batch.stderr)
                self.assertEqual(len(state.finishes), 1, "batch_worker 不应调用 /finish")
                self.assertEqual(len(state.shards), 1)
                with zipfile.ZipFile(root / "check.zip", "w") as _:
                    pass
                self.assertTrue(state.shards[0][3].startswith(b"PK\x03\x04"))

                # 4) 调用独立 CLI `pytest-testx-aggregate-allure` 合并分片并回填 report_url
                agg_out = root / "agg-out"
                res_agg = subprocess.run(
                    [
                        sys.executable,
                        "-m",
                        "pytest_testx.aggregate_allure",
                        "--output-dir",
                        str(agg_out),
                        "--report-url",
                        "http://reports.local/{task_id}/index.html",
                    ],
                    cwd=str(root),
                    env=base_env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res_agg.returncode, 0, res_agg.stdout + res_agg.stderr)
                self.assertTrue((agg_out / "allure-results" / "result-1.json").is_file())
                self.assertTrue((agg_out / "report" / "index.html").is_file())
                self.assertEqual(len(state.finishes), 2)
                self.assertEqual(
                    state.finishes[1]["result_url"],
                    "http://reports.local/task-101/index.html",
                )
        finally:
            server.shutdown()
            server.server_close()

    def test_02_revoked_token_stops_session_early(self) -> None:
        state = _MockOpenRunState(revoke_after_batch=True)
        server, base_url = _start_mock_server(state)
        try:
            with tempfile.TemporaryDirectory(prefix="pytest-testx-revoke-") as td:
                root = Path(td)
                self._create_sample_suite(root)
                env = os.environ.copy()
                env.update(
                    {
                        "TESTX_API_URL": base_url,
                        "TESTX_RUN_TOKEN": "tok-revoked",
                        "TESTX_TASK_ID": "task-102",
                        "TESTX_ROLE": "standalone",
                    }
                )
                res = subprocess.run(
                    [sys.executable, "-m", "pytest", "-q"],
                    cwd=str(root),
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertNotEqual(res.returncode, 0)
                self.assertEqual(len(state.finishes), 0, "token 吊销后不应继续调 /finish")
        finally:
            server.shutdown()
            server.server_close()

    def test_03_dual_backend_hosted_and_allure_server(self) -> None:
        state = _MockOpenRunState()
        server, base_url = _start_mock_server(state)
        server_origin = base_url.replace("/api/v1/open", "")
        try:
            with tempfile.TemporaryDirectory(prefix="pytest-testx-dual-") as td:
                root = Path(td)
                # 预置一份 Allure 分片 zip
                shard_zip = root / "s1.zip"
                with zipfile.ZipFile(shard_zip, "w") as zf:
                    zf.writestr("case-1-result.json", '{"name":"demo","status":"passed"}')
                state.shards.append(("shard-1", "node-1", "s1.zip", shard_zip.read_bytes()))

                env = os.environ.copy()
                env.update(
                    {
                        "TESTX_API_URL": base_url,
                        "TESTX_RUN_TOKEN": "tok-dual",
                        "TESTX_TASK_ID": "task-101",
                        "TESTX_REPORT_BACKEND": "both",
                        "TESTX_REPORT_TYPE": "allure",
                        "TESTX_ALLURE_SERVER_URL": server_origin,
                        "TESTX_ALLURE_SERVER_VERSION": "3",
                        "TESTX_PRIMARY_REPORT": "allure-server",
                    }
                )
                agg_out = root / "agg-dual"
                res = subprocess.run(
                    [sys.executable, "-m", "pytest_testx.aggregate_allure", "--output-dir", str(agg_out)],
                    cwd=str(root),
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                self.assertEqual(len(state.hosted_reports), 1)
                self.assertEqual(state.hosted_reports[0][0], "allure")
                self.assertEqual(len(state.allure_server_uploads), 1)
                self.assertEqual(len(state.finishes), 1)
                self.assertEqual(
                    state.finishes[0]["result_url"],
                    "http://allure.local/report/allure-uuid-99/index.html",
                )
                self.assertIn("http://testx.local/reports/task-101/index.html", state.finishes[0]["summary"])
        finally:
            server.shutdown()
            server.server_close()

    def test_04_collect_error_aborts_case_registration(self) -> None:
        state = _MockOpenRunState()
        server, base_url = _start_mock_server(state)
        try:
            with tempfile.TemporaryDirectory(prefix="pytest-testx-collect-err-") as td:
                root = Path(td)
                self._create_sample_suite(root)
                (root / "test_broken_import.py").write_text(
                    "import nonexistent_module_for_testx_collect_check\n"
                    "def test_never_collected():\n"
                    "    assert True\n",
                    encoding="utf-8",
                )
                env = os.environ.copy()
                env.update(
                    {
                        "TESTX_API_URL": base_url,
                        "TESTX_RUN_TOKEN": "tok-collect-err",
                        "TESTX_TASK_ID": "task-104",
                    }
                )
                res = subprocess.run(
                    [sys.executable, "-m", "pytest", "--collect-only", "--testx-collect", "-q"],
                    cwd=str(root),
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
                self.assertIn("放弃注册用例队列", res.stderr)
                self.assertEqual(
                    len(state.registered),
                    0,
                    f"收集出错时绝不能向平台注册部分用例: registered={state.registered}",
                )
        finally:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    unittest.main()
