"""TestX NG Open Run Protocol v1.2 零依赖 HTTP 客户端。"""

from __future__ import annotations

import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple


class OpenRunClient:
    """直连 TestX NG `/api/v1/open/runs/{task_id}/*` 的轻量客户端（仅用标准库）。"""

    def __init__(self, base_url: str, token: str, task_id: str, timeout: float = 15.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.task_id = task_id
        self.timeout = timeout
        self.revoked = False

    def request_json(
        self,
        method: str,
        subpath: str,
        payload: Optional[Dict[str, Any]] = None,
        timeout: Optional[float] = None,
    ) -> Optional[Dict[str, Any]]:
        if self.revoked:
            return None
        url = f"{self.base_url}/runs/{self.task_id}{subpath}"
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8") if payload is not None else None
        headers = {"Authorization": f"Bearer {self.token}"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=timeout or self.timeout) as resp:
                raw = resp.read().decode("utf-8")
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as exc:
            if exc.code in (401, 409):
                self.revoked = True
                print(
                    f"[pytest-testx] run_token 已吊销或过期 (HTTP {exc.code})，停止后续上报。",
                    file=sys.stderr,
                )
                return None
            detail = exc.read().decode("utf-8", "ignore")
            print(f"[pytest-testx] HTTP {exc.code} 调用 {subpath} 失败: {detail}", file=sys.stderr)
            return None
        except Exception as exc:
            print(f"[pytest-testx] 调用 {subpath} 异常: {exc}", file=sys.stderr)
            return None

    def download_bytes(self, subpath: str, timeout: float = 60.0) -> bytes:
        url = f"{self.base_url}/runs/{self.task_id}{subpath}"
        req = urllib.request.Request(
            url,
            method="GET",
            headers={"Authorization": f"Bearer {self.token}"},
        )
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.read()

    def register_cases(self, items: List[Dict[str, Any]], chunk_size: int = 500) -> None:
        if not items:
            self.request_json("POST", "/cases:register", {"chunk_index": 0, "is_final": True, "cases": []})
            return
        total_chunks = (len(items) + chunk_size - 1) // chunk_size
        for idx in range(total_chunks):
            chunk = items[idx * chunk_size : (idx + 1) * chunk_size]
            self.request_json(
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
        self.request_json("POST", "/cases:batch", payload)

    def finish(
        self,
        status: str,
        summary: str,
        result_url: str = "",
        error_message: str = "",
    ) -> None:
        payload: Dict[str, Any] = {"status": status, "summary": summary}
        if result_url:
            payload["result_url"] = result_url
        if error_message:
            payload["error_message"] = error_message
        self.request_json("POST", "/finish", payload)

    def list_shards(self, kind: str) -> List[Dict[str, Any]]:
        query = urllib.parse.quote(kind)
        resp = self.request_json("GET", f"/shards?kind={query}", timeout=30.0) or {}
        items = resp.get("items")
        return items if isinstance(items, list) else []

    def upload_shard(
        self,
        kind: str,
        zip_path: Path,
        shard_name: str,
        batch_id: str = "",
        timeout: float = 300.0,
        max_retries: int = 3,
        retry_delay: float = 1.0,
    ) -> bool:
        if self.revoked or not zip_path.is_file():
            return False
        fields: List[Tuple[str, str]] = [("kind", kind), ("shard_name", shard_name)]
        if batch_id:
            fields.append(("batch_id", batch_id))
        boundary = f"----PytestTestX{uuid.uuid4().hex}"
        chunks: List[bytes] = []
        for k, v in fields:
            chunks.append(
                f"--{boundary}\r\n"
                f'Content-Disposition: form-data; name="{k}"\r\n\r\n'
                f"{v}\r\n".encode("utf-8")
            )
        chunks.append(
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="file"; filename="{shard_name}"\r\n'
            f"Content-Type: application/octet-stream\r\n\r\n".encode("utf-8")
        )
        chunks.append(zip_path.read_bytes())
        chunks.append(f"\r\n--{boundary}--\r\n".encode("utf-8"))
        body = b"".join(chunks)
        url = f"{self.base_url}/runs/{self.task_id}/shards"
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Content-Type": f"multipart/form-data; boundary={boundary}",
        }
        attempts = max(1, int(max_retries))
        for attempt in range(1, attempts + 1):
            if self.revoked:
                return False
            req = urllib.request.Request(url, data=body, method="POST", headers=headers)
            try:
                with urllib.request.urlopen(req, timeout=timeout):
                    return True
            except urllib.error.HTTPError as exc:
                if exc.code in (401, 409):
                    self.revoked = True
                    print(
                        f"[pytest-testx] 上传分片时 run_token 已吊销或过期 (HTTP {exc.code})，停止重试。",
                        file=sys.stderr,
                    )
                    return False
                detail = exc.read().decode("utf-8", "ignore")
                print(
                    f"[pytest-testx] 上传分片产物失败 (第 {attempt}/{attempts} 次, HTTP {exc.code}): {detail}",
                    file=sys.stderr,
                )
                if exc.code != 429 and exc.code < 500:
                    return False
            except Exception as exc:
                print(
                    f"[pytest-testx] 上传分片产物异常 (第 {attempt}/{attempts} 次): {exc}",
                    file=sys.stderr,
                )
            if attempt < attempts and retry_delay > 0:
                time.sleep(retry_delay * attempt)
        return False

    def upload_report_archive(
        self,
        zip_path: Path,
        report_type: str = "allure",
        entry_file: str = "",
        timeout: float = 120.0,
    ) -> Optional[Dict[str, Any]]:
        """上传静态报告 ZIP 至 TestX NG 托管接口（默认 allure，预留 playwright/html/custom 等多类型报告）。"""
        if self.revoked or not zip_path.is_file():
            return None
        query_params = {"report_type": report_type or "allure"}
        if entry_file:
            query_params["entry"] = entry_file
        qs = urllib.parse.urlencode(query_params)
        boundary = f"----PytestTestXReport{uuid.uuid4().hex}"
        chunks: List[bytes] = [
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="file"; filename="{zip_path.name}"\r\n'
            f"Content-Type: application/zip\r\n\r\n".encode("utf-8"),
            zip_path.read_bytes(),
            f"\r\n--{boundary}--\r\n".encode("utf-8"),
        ]
        req = urllib.request.Request(
            f"{self.base_url}/runs/{self.task_id}/report?{qs}",
            data=b"".join(chunks),
            method="POST",
            headers={
                "Authorization": f"Bearer {self.token}",
                "Content-Type": f"multipart/form-data; boundary={boundary}",
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                raw = resp.read().decode("utf-8")
                return json.loads(raw) if raw else {}
        except Exception as exc:
            print(f"[pytest-testx] 上传托管报告归档失败: {exc}", file=sys.stderr)
            return None
