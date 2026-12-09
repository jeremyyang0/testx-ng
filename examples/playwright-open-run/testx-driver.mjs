/**
 * 轻量跨平台 Playwright 启动封装：
 * - `--collect` 模式：执行 `playwright test --list` 并置 `TESTX_PW_COLLECT=1` 触发用例队列注册；
 * - 默认执行模式：自动读取 `TESTX_BATCH_CASES_FILE` 或 `TESTX_RETRY_TARGETS_FILE` 传给 `playwright test`
 *   （当存在批次/重跑目标时，仅保留 CLI 选项参数，过滤掉外层传入的测试目录位置参数，避免 Playwright 将两者 OR 扩大范围）；
 * - 若开启 `TESTX_ENABLE_SHARDS=1`，为每批分配独立临时 `TESTX_SHARD_BLOB_DIR`，并在 Playwright 退出且 blob zip 完整落盘后
 *   通过 Open Run v1.2 `POST /runs/{task_id}/shards` 上传分片产物，随后自动清理临时目录。
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const cliPath = require.resolve('@playwright/test/cli');

const rawArgs = process.argv.slice(2);
const isCollect = rawArgs.includes('--collect');
const extraArgs = rawArgs.filter((a) => a !== '--collect');

// 需要紧跟一个值参数的常用 Playwright CLI 选项
const FLAGS_WITH_VALUE = new Set([
  '-c',
  '--config',
  '--project',
  '-g',
  '--grep',
  '--grep-invert',
  '-j',
  '--workers',
  '--retries',
  '--timeout',
  '--reporter',
  '--output',
  '--shard',
]);

function keepFlagsOnly(args) {
  const out = [];
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg.startsWith('-')) {
      out.push(arg);
      if (FLAGS_WITH_VALUE.has(arg) && i + 1 < args.length) {
        out.push(args[++i]);
      }
    }
  }
  return out;
}

function readLines(filePath) {
  if (!filePath || !fs.existsSync(filePath)) return [];
  return fs
    .readFileSync(filePath, 'utf-8')
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter(Boolean);
}

async function uploadBlobShards(blobDir) {
  const apiUrl = (process.env.TESTX_API_URL || '').replace(/\/+$/, '');
  const token = (process.env.TESTX_RUN_TOKEN || '').trim();
  const taskId = (process.env.TESTX_TASK_ID || '').trim();
  const batchId = (process.env.TESTX_BATCH_ID || '').trim();
  if (!apiUrl || !token || !taskId || !blobDir || !fs.existsSync(blobDir)) return;

  const files = fs
    .readdirSync(blobDir)
    .filter((f) => f.endsWith('.zip'))
    .map((f) => path.join(blobDir, f));

  for (const filePath of files) {
    try {
      const bytes = fs.readFileSync(filePath);
      const shardName = `${batchId || 'standalone'}-${path.basename(filePath)}`;
      const form = new FormData();
      form.append('kind', 'playwright_blob');
      form.append('shard_name', shardName);
      if (batchId) form.append('batch_id', batchId);
      form.append('file', new Blob([bytes]), shardName);

      const resp = await fetch(`${apiUrl}/runs/${taskId}/shards`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${token}` },
        body: form,
      });
      if (!resp.ok) {
        console.error(`[testx-driver] shard upload HTTP ${resp.status}: ${await resp.text()}`);
      } else {
        console.log(`[testx-driver] uploaded playwright blob shard: ${shardName} (${bytes.length} bytes)`);
      }
    } catch (err) {
      console.error('[testx-driver] shard upload error:', err?.message || err);
    }
  }
}

async function main() {
  const env = { ...process.env };
  let pwArgs = ['test', ...extraArgs];
  let tempBlobDir = '';

  if (isCollect) {
    env.TESTX_PW_COLLECT = '1';
    pwArgs = ['test', '--list', ...extraArgs];
  } else {
    const batchTargets = readLines(process.env.TESTX_BATCH_CASES_FILE);
    const retryTargets = readLines(process.env.TESTX_RETRY_TARGETS_FILE);
    const targets = batchTargets.length > 0 ? batchTargets : retryTargets;
    if (targets.length > 0) {
      pwArgs = ['test', ...keepFlagsOnly(extraArgs), ...targets];
    }

    if (process.env.TESTX_ENABLE_SHARDS === '1') {
      tempBlobDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pw-blob-'));
      env.TESTX_SHARD_BLOB_DIR = tempBlobDir;
    }
  }

  const res = spawnSync(process.execPath, [cliPath, ...pwArgs], {
    stdio: 'inherit',
    env,
  });

  if (tempBlobDir) {
    try {
      await uploadBlobShards(tempBlobDir);
    } finally {
      fs.rmSync(tempBlobDir, { recursive: true, force: true });
    }
  }

  if (res.error) {
    console.error('[testx-driver] spawn playwright failed:', res.error);
    process.exit(2);
  }
  process.exit(res.status ?? 1);
}

main();
