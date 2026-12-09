"""通用 Allure 分片后置聚合脚本（零第三方依赖，配合 TestX NG `commands.aggregate` 阶段使用）。

适用于所有基于 pytest + allure-pytest 的测试框架（如原生 pytest、markrunner 等）：
1. 通过 `GET /api/v1/open/runs/{task_id}/shards?kind=allure_results` 拉取全部执行机上传的分片 zip；
2. 解压合并至统一 `allure-results` 目录，若系统安装 `allure` CLI 则生成完整 Allure HTML 报告，否则生成汇总 `index.html`；
3. 调用 `POST /api/v1/open/runs/{task_id}/finish` 回填聚合摘要与可选 `result_url`。
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path
from typing import Any, Dict, List, Optional


def _req(method: str, url: str, token: str, payload: Optional[Dict[str, Any]] = None) -> bytes:
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8") if payload is not None else None
    headers = {"Authorization": f"Bearer {token}"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def _safe_extract(zip_path: Path, dest_dir: Path) -> int:
    count = 0
    root = dest_dir.resolve()
    with zipfile.ZipFile(zip_path, "r") as zf:
        for info in zf.infolist():
            if info.is_dir():
                continue
            target = (root / info.filename).resolve()
            if not str(target).startswith(str(root)):
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with zf.open(info, "r") as src, open(target, "wb") as out:
                shutil.copyfileobj(src, out)
            count += 1
    return count


def main() -> int:
    parser = argparse.ArgumentParser(description="TestX NG 通用 Allure 多机分片聚合器")
    parser.add_argument("--kind", default="allure_results")
    parser.add_argument("--output-dir", default="")
    parser.add_argument("--report-url", default="")
    args = parser.parse_args()

    api_url = os.environ.get("TESTX_API_URL", "").rstrip("/")
    token = os.environ.get("TESTX_RUN_TOKEN", "").strip()
    task_id = os.environ.get("TESTX_TASK_ID", "").strip()
    if not (api_url and token and task_id):
        print("[aggregate_allure] 缺少 TESTX_API_URL / TESTX_RUN_TOKEN / TESTX_TASK_ID", file=sys.stderr)
        return 2

    out_root = Path(args.output_dir or (Path(tempfile.gettempdir()) / f"testx-allure-agg-{task_id}"))
    shards_dir = out_root / "shards"
    merged_dir = out_root / "allure-results"
    report_dir = out_root / "report"
    for d in (shards_dir, merged_dir, report_dir):
        d.mkdir(parents=True, exist_ok=True)

    list_url = f"{api_url}/runs/{task_id}/shards?kind={urllib.parse.quote(args.kind)}"
    shards: List[Dict[str, Any]] = json.loads(_req("GET", list_url, token).decode("utf-8")).get("items") or []

    downloaded = 0
    extracted = 0
    machines = set()
    for idx, sh in enumerate(shards):
        sid = str(sh.get("shard_id") or "")
        if not sid:
            continue
        if sh.get("machine_code"):
            machines.add(str(sh["machine_code"]))
        dl_url = f"{api_url}/runs/{task_id}/shards/{urllib.parse.quote(sid)}/download"
        zip_path = shards_dir / f"{idx:03d}-{sid}.zip"
        zip_path.write_bytes(_req("GET", dl_url, token))
        downloaded += 1
        extracted += _safe_extract(zip_path, merged_dir)

    allure_bin = shutil.which("allure")
    if allure_bin and extracted > 0:
        subprocess.run([allure_bin, "generate", str(merged_dir), "-o", str(report_dir), "--clean"], check=False)
    index_html = report_dir / "index.html"
    if not index_html.is_file():
        index_html.write_text(
            f"<!doctype html><html><meta charset='utf-8'><body>"
            f"<h1>Allure 聚合报告 ({task_id})</h1>"
            f"<p>已合并来自 {len(machines)} 台机器的 {downloaded} 份分片（{extracted} 个文件）</p>"
            f"</body></html>",
            encoding="utf-8",
        )

    finish_payload: Dict[str, Any] = {
        "status": "completed",
        "summary": f"Allure 聚合完成：合并来自 {len(machines)} 台机器的 {downloaded} 份分片（{extracted} 个文件）",
    }
    report_url = (args.report_url or os.environ.get("TESTX_REPORT_URL", "")).strip()
    if report_url:
        finish_payload["result_url"] = report_url.replace("{task_id}", task_id)

    _req("POST", f"{api_url}/runs/{task_id}/finish", token, finish_payload)
    print(f"[aggregate_allure] {finish_payload['summary']}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
