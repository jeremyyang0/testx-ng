/**
 * TestX Open Run Protocol v1.2.0 标准 Playwright Reporter（零第三方依赖，使用 Node 内置 fetch）。
 *
 * 自动响应以下环境变量（由 pzagent 注入）：
 * - TESTX_API_URL / TESTX_RUN_TOKEN / TESTX_TASK_ID / TESTX_ROLE / TESTX_BATCH_ID
 * - TESTX_PW_COLLECT=1（配合 `playwright test --list` 执行收集入队 /cases:register）
 * - TESTX_SHARD_BLOB_DIR（若存在 Playwright blob 产物，自动流式上传至 /shards）
 */

import fs from 'node:fs';
import path from 'node:path';

function stripAnsi(text) {
  return String(text || '').replace(/\x1b\[[0-9;]*m/g, '');
}

function toPosixRelative(rootDir, absFile) {
  const rel = path.relative(rootDir || process.cwd(), absFile || '');
  return rel.split(path.sep).join('/');
}

function buildCaseKey(test, rootDir) {
  const rel = toPosixRelative(rootDir, test.location?.file || '');
  const line = test.location?.line || 1;
  return `${rel}:${line}`;
}

function buildDisplayName(test) {
  const parts = typeof test.titlePath === 'function' ? test.titlePath().filter(Boolean) : [test.title];
  // 去掉首段项目名/文件名重复前缀，保留套件+用例可读名
  return parts.length > 2 ? parts.slice(1).join(' › ') : parts.join(' › ');
}

function mapStatus(pwStatus) {
  switch (pwStatus) {
    case 'passed':
      return 'passed';
    case 'failed':
      return 'failed';
    case 'skipped':
      return 'skipped';
    case 'timedOut':
    case 'interrupted':
      return 'error';
    default:
      return 'failed';
  }
}

export default class TestXReporter {
  constructor() {
    this.apiUrl = (process.env.TESTX_API_URL || '').replace(/\/+$/, '');
    this.token = (process.env.TESTX_RUN_TOKEN || '').trim();
    this.taskId = (process.env.TESTX_TASK_ID || '').trim();
    this.role = (process.env.TESTX_ROLE || 'standalone').trim().toLowerCase();
    this.batchId = (process.env.TESTX_BATCH_ID || '').trim();
    this.collectMode = process.env.TESTX_PW_COLLECT === '1';
    this.blobDir = (process.env.TESTX_SHARD_BLOB_DIR || '').trim();

    this.enabled = Boolean(this.apiUrl && this.token && this.taskId);
    this.revoked = false;
    this.rootDir = process.cwd();
    this.buffer = [];
    this.counts = { passed: 0, failed: 0, error: 0, skipped: 0 };
    this.pendingOps = [];
  }

  async _postJson(subpath, body) {
    if (!this.enabled || this.revoked) return null;
    const url = `${this.apiUrl}/runs/${this.taskId}${subpath}`;
    try {
      const resp = await fetch(url, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${this.token}`,
        },
        body: JSON.stringify(body),
      });
      if (resp.status === 401 || resp.status === 409) {
        this.revoked = true;
        console.error(`[testx-reporter] run_token revoked/expired (HTTP ${resp.status})`);
        return null;
      }
      if (!resp.ok) {
        const txt = await resp.text();
        console.error(`[testx-reporter] POST ${subpath} -> HTTP ${resp.status}: ${txt}`);
        return null;
      }
      return await resp.json();
    } catch (err) {
      console.error(`[testx-reporter] request error on ${subpath}:`, err?.message || err);
      return null;
    }
  }

  _track(promise) {
    this.pendingOps.push(promise);
    return promise;
  }

  async _flushCases() {
    if (this.buffer.length === 0) return;
    const chunk = this.buffer.splice(0, this.buffer.length);
    const payload = { cases: chunk };
    if (this.batchId) payload.batch_id = this.batchId;
    await this._postJson('/cases:batch', payload);
  }

  onBegin(config, suite) {
    if (!this.enabled) return;
    this.rootDir = config.rootDir || process.cwd();
    const tests = suite.allTests();

    if (this.collectMode) {
      const items = tests.map((t) => ({
        case_key: buildCaseKey(t, this.rootDir),
        display_name: buildDisplayName(t),
      }));
      this._track(this._registerAll(items));
      return;
    }

    // 单机非批次模式预登记 pending
    if (!this.batchId && tests.length > 0) {
      const pending = tests.map((t) => ({
        case_key: buildCaseKey(t, this.rootDir),
        display_name: buildDisplayName(t),
        status: 'pending',
      }));
      this._track(this._postJson('/cases:batch', { cases: pending }));
    }
  }

  async _registerAll(items) {
    const chunkSize = 500;
    if (items.length === 0) {
      await this._postJson('/cases:register', { chunk_index: 0, is_final: true, cases: [] });
      return;
    }
    const totalChunks = Math.ceil(items.length / chunkSize);
    for (let i = 0; i < totalChunks; i++) {
      await this._postJson('/cases:register', {
        chunk_index: i,
        is_final: i === totalChunks - 1,
        cases: items.slice(i * chunkSize, (i + 1) * chunkSize),
      });
    }
  }

  onTestBegin(test) {
    if (!this.enabled || this.collectMode || this.revoked) return;
    // 先把上一条终态冲刷落库，再立即上报当前用例 running，保证崩溃/看门狗精准定责。
    const item = {
      case_key: buildCaseKey(test, this.rootDir),
      display_name: buildDisplayName(test),
      status: 'running',
      started_at: new Date().toISOString(),
    };
    const payload = { cases: [item] };
    if (this.batchId) payload.batch_id = this.batchId;
    this._track(
      (async () => {
        await this._flushCases();
        await this._postJson('/cases:batch', payload);
      })(),
    );
  }

  onTestEnd(test, result) {
    if (!this.enabled || this.collectMode || this.revoked) return;
    const status = mapStatus(result.status);
    this.counts[status] = (this.counts[status] || 0) + 1;

    const errMsg = result.error ? stripAnsi(result.error.message || '').slice(0, 8000) : '';
    const stack = result.error ? stripAnsi(result.error.stack || '').slice(0, 16000) : '';

    this.buffer.push({
      case_key: buildCaseKey(test, this.rootDir),
      display_name: buildDisplayName(test),
      status,
      execution_time: Number(((result.duration || 0) / 1000).toFixed(4)),
      completed_at: new Date().toISOString(),
      error_message: errMsg,
      stack_trace: stack,
    });
    if (this.buffer.length >= 10) {
      this._track(this._flushCases());
    }
  }

  async _uploadBlobShards() {
    if (!this.blobDir || !fs.existsSync(this.blobDir) || this.revoked) return;
    const files = fs
      .readdirSync(this.blobDir)
      .filter((f) => f.endsWith('.zip'))
      .map((f) => path.join(this.blobDir, f));

    for (const filePath of files) {
      try {
        const bytes = fs.readFileSync(filePath);
        const form = new FormData();
        form.append('kind', 'playwright_blob');
        form.append('shard_name', `${this.batchId || 'standalone'}-${path.basename(filePath)}`);
        if (this.batchId) form.append('batch_id', this.batchId);
        form.append('file', new Blob([bytes]), path.basename(filePath));

        const resp = await fetch(`${this.apiUrl}/runs/${this.taskId}/shards`, {
          method: 'POST',
          headers: { Authorization: `Bearer ${this.token}` },
          body: form,
        });
        if (!resp.ok) {
          console.error(`[testx-reporter] shard upload HTTP ${resp.status}: ${await resp.text()}`);
        }
      } catch (err) {
        console.error('[testx-reporter] shard upload error:', err?.message || err);
      }
    }
  }

  async onEnd(result) {
    if (!this.enabled) return;
    await Promise.allSettled(this.pendingOps);
    this.pendingOps = [];

    if (this.collectMode) {
      return;
    }

    await this._flushCases();
    if (process.env.TESTX_REPORTER_UPLOAD_SHARDS === '1') {
      await this._uploadBlobShards();
    }

    if (this.role === 'standalone' && !this.batchId && !this.revoked) {
      const total = this.counts.passed + this.counts.failed + this.counts.error + this.counts.skipped;
      const summary = `Playwright 共 ${total} 条用例：通过 ${this.counts.passed}，失败 ${this.counts.failed}，错误 ${this.counts.error}，跳过 ${this.counts.skipped}`;
      const status = result.status === 'timedout' ? 'error' : 'completed';
      await this._postJson('/finish', { status, summary });
    }
  }
}
