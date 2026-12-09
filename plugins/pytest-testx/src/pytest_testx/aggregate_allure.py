"""通用 Allure 多机分片后置聚合 CLI（`pytest-testx-aggregate-allure`）。

配合 TestX NG `commands.aggregate` 阶段使用：
1. 拉取全部执行机上传的 `allure_results` 分片 zip；
2. 带 Zip-Slip 防护安全解压合并到统一 `allure-results` 目录；
3. 若环境安装 `allure` CLI 则生成完整 Allure HTML 报告，否则产出轻量汇总 `index.html`；
4. 调用 `POST /api/v1/open/runs/{task_id}/finish` 回填聚合摘要与可选 `result_url`。
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
import zipfile
from pathlib import Path
from typing import List, Optional

from pytest_testx.client import OpenRunClient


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


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="TestX NG 通用 Allure 多机分片聚合器")
    parser.add_argument("--kind", default="allure_results", help="分片产物类别，默认 allure_results")
    parser.add_argument("--output-dir", default="", help="输出目录（默认使用临时目录）")
    parser.add_argument("--report-url", default="", help="可选报告外链模板，支持 {task_id} 占位符")
    args = parser.parse_args(argv)

    api_url = os.environ.get("TESTX_API_URL", "").rstrip("/")
    token = os.environ.get("TESTX_RUN_TOKEN", "").strip()
    task_id = os.environ.get("TESTX_TASK_ID", "").strip()
    if not (api_url and token and task_id):
        print(
            "[pytest-testx-aggregate-allure] 缺少 TESTX_API_URL / TESTX_RUN_TOKEN / TESTX_TASK_ID",
            file=sys.stderr,
        )
        return 2

    out_root = Path(args.output_dir or (Path(tempfile.gettempdir()) / f"testx-allure-agg-{task_id}"))
    shards_dir = out_root / "shards"
    merged_dir = out_root / "allure-results"
    report_dir = out_root / "report"
    for directory in (shards_dir, merged_dir, report_dir):
        directory.mkdir(parents=True, exist_ok=True)

    client = OpenRunClient(api_url, token, task_id, timeout=60.0)
    shards = client.list_shards(args.kind)

    downloaded = 0
    extracted = 0
    machines = set()
    for idx, sh in enumerate(shards):
        sid = str(sh.get("shard_id") or "")
        if not sid:
            continue
        if sh.get("machine_code"):
            machines.add(str(sh["machine_code"]))
        zip_path = shards_dir / f"{idx:03d}-{sid}.zip"
        zip_path.write_bytes(client.download_bytes(f"/shards/{urllib.parse.quote(sid)}/download"))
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

    summary = f"Allure 聚合完成：合并来自 {len(machines)} 台机器的 {downloaded} 份分片（{extracted} 个文件）"
    report_url = (args.report_url or os.environ.get("TESTX_REPORT_URL", "")).strip()
    if report_url:
        report_url = report_url.replace("{task_id}", task_id)

    client.finish(status="completed", summary=summary, result_url=report_url)
    print(f"[pytest-testx-aggregate-allure] {summary}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
