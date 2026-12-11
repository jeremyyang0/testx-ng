"""通用 Allure 多机分片后置聚合与报告发布 CLI（`pytest-testx-aggregate-allure`）。

配合 TestX NG `commands.aggregate` 阶段使用，支持三类发布模式（环境变量或参数可控）：
1. `hosted`（默认）：合并分片 → `allure generate` → 打包 ZIP 上传至 TestX NG 托管接口（`/reports/{task_id}/`），
   并支持 `--report-type` 预留未来其他报告类型托管；
2. `allure-server`：合并分片 → 打包 `allure-results.zip` 推送至外部 Allure Server（兼容 Allure3 与 Allure2 API）；
3. `both`：同时推送 TestX NG 托管与外部 Allure Server，按 `--primary-report` 选择主链接并在摘要记录备用地址。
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
import uuid
import zipfile
from datetime import datetime, timezone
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


def _zip_directory(src_dir: Path, zip_path: Path) -> int:
    count = 0
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for file_path in sorted(src_dir.rglob("*")):
            if not file_path.is_file():
                continue
            zf.write(file_path, arcname=file_path.relative_to(src_dir).as_posix())
            count += 1
    return count


def _publish_to_allure_server(
    merged_results_dir: Path,
    server_url: str,
    task_id: str,
    server_version: str = "3",
    timeout: float = 120.0,
) -> str:
    """将合并后的 allure-results 目录打包并上传到外部 Allure3 / Allure2 Server，返回在线报告 URL。"""
    base = server_url.rstrip("/")
    if not base:
        return ""
    with tempfile.TemporaryDirectory(prefix="testx-allure-srv-") as td:
        zip_path = Path(td) / f"{task_id}-allure-results.zip"
        if _zip_directory(merged_results_dir, zip_path) == 0:
            return ""
        field_name = "allure_results" if str(server_version).strip() == "3" else "allureResults"
        boundary = f"----TestXAllureSrv{uuid.uuid4().hex}"
        body = b"".join(
            [
                f"--{boundary}\r\n"
                f'Content-Disposition: form-data; name="{field_name}"; filename="{zip_path.name}"\r\n'
                f"Content-Type: application/x-zip-compressed\r\n\r\n".encode("utf-8"),
                zip_path.read_bytes(),
                f"\r\n--{boundary}--\r\n".encode("utf-8"),
            ]
        )
        req_up = urllib.request.Request(
            f"{base}/api/result",
            data=body,
            method="POST",
            headers={
                "Accept": "*/*",
                "Content-Type": f"multipart/form-data; boundary={boundary}",
            },
        )
        with urllib.request.urlopen(req_up, timeout=timeout) as resp:
            up_data = json.loads(resp.read().decode("utf-8") or "{}")
        result_uuid = str(up_data.get("uuid") or "").strip()
        if not result_uuid:
            raise RuntimeError(f"Allure Server 未返回 uuid: {up_data}")

        if str(server_version).strip() == "3":
            gen_payload: object = {"uuid": result_uuid}
        else:
            ts = datetime.now(timezone.utc).strftime("%Y%m%d%H%M%S")
            gen_payload = {
                "reportSpec": {
                    "path": ["testx", task_id],
                    "executorInfo": {"buildName": f"#{ts}"},
                },
                "results": [result_uuid],
                "deleteResults": False,
            }
        req_gen = urllib.request.Request(
            f"{base}/api/report",
            data=json.dumps(gen_payload).encode("utf-8"),
            method="POST",
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req_gen, timeout=timeout) as resp:
            gen_data = json.loads(resp.read().decode("utf-8") or "{}")
        return str(gen_data.get("url") or "").strip()


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="TestX NG 通用 Allure 多机分片聚合与报告发布器")
    parser.add_argument("--kind", default="allure_results", help="分片产物类别，默认 allure_results")
    parser.add_argument("--output-dir", default="", help="输出目录（默认使用临时目录）")
    parser.add_argument(
        "--report-backend",
        default="",
        choices=["", "hosted", "allure-server", "both"],
        help="报告发布模式：hosted（TestX 托管，默认）| allure-server | both",
    )
    parser.add_argument(
        "--report-type",
        default="",
        help="托管报告类型标识（默认 allure，预留 playwright/html/custom 等）",
    )
    parser.add_argument(
        "--allure-server-url",
        default="",
        help="外部 Allure Server 地址（如 http://10.0.4.110:5050），也可通过 TESTX_ALLURE_SERVER_URL 配置",
    )
    parser.add_argument(
        "--allure-server-version",
        default="",
        choices=["", "2", "3"],
        help="外部 Allure Server API 版本：3（默认）或 2",
    )
    parser.add_argument(
        "--primary-report",
        default="",
        choices=["", "hosted", "allure-server"],
        help="both 模式下回填至任务 result_url 的主链接来源，默认 hosted",
    )
    parser.add_argument("--report-url", default="", help="可选静态外链覆盖模板，支持 {task_id} 占位符")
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

    backend = (args.report_backend or os.environ.get("TESTX_REPORT_BACKEND", "hosted")).strip().lower() or "hosted"
    report_type = (args.report_type or os.environ.get("TESTX_REPORT_TYPE", "allure")).strip().lower() or "allure"
    allure_server_url = (args.allure_server_url or os.environ.get("TESTX_ALLURE_SERVER_URL", "")).strip()
    allure_server_version = (args.allure_server_version or os.environ.get("TESTX_ALLURE_SERVER_VERSION", "3")).strip() or "3"
    primary_report = (args.primary_report or os.environ.get("TESTX_PRIMARY_REPORT", "hosted")).strip().lower() or "hosted"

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

    hosted_url = ""
    allure_srv_url = ""
    extra_notes: List[str] = []

    if backend in ("hosted", "both"):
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

        report_zip = out_root / f"{task_id}-hosted-report.zip"
        _zip_directory(report_dir, report_zip)
        uploaded = client.upload_report_archive(report_zip, report_type=report_type)
        if uploaded and uploaded.get("result_url"):
            hosted_url = str(uploaded["result_url"])

    if backend in ("allure-server", "both"):
        if allure_server_url:
            try:
                allure_srv_url = _publish_to_allure_server(
                    merged_dir,
                    allure_server_url,
                    task_id,
                    server_version=allure_server_version,
                )
            except Exception as exc:
                print(f"[pytest-testx-aggregate-allure] 推送 Allure Server 失败: {exc}", file=sys.stderr)
                extra_notes.append(f"Allure Server 推送失败: {exc}")
        else:
            extra_notes.append("未配置 TESTX_ALLURE_SERVER_URL，跳过外部 Allure Server 推送")

    # 决定最终回填给任务的 result_url（允许 --report-url 显式覆盖）
    override_url = (args.report_url or os.environ.get("TESTX_REPORT_URL", "")).strip()
    if override_url:
        final_url = override_url.replace("{task_id}", task_id)
    elif backend == "allure-server":
        final_url = allure_srv_url or hosted_url
    elif backend == "both":
        if primary_report == "allure-server" and allure_srv_url:
            final_url = allure_srv_url
            if hosted_url:
                extra_notes.append(f"平台托管备份: {hosted_url}")
        else:
            final_url = hosted_url or allure_srv_url
            if allure_srv_url and final_url != allure_srv_url:
                extra_notes.append(f"Allure Server: {allure_srv_url}")
    else:
        final_url = hosted_url

    summary = f"Allure 聚合完成：合并来自 {len(machines)} 台机器的 {downloaded} 份分片（{extracted} 个文件）"
    if extra_notes:
        summary = f"{summary}；{'；'.join(extra_notes)}"

    client.finish(status="completed", summary=summary, result_url=final_url)
    print(f"[pytest-testx-aggregate-allure] {summary}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
