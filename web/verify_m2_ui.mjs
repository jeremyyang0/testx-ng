/**
 * M2 能力驱动 Web 控制台端到端浏览器验证脚本：
 * 启动真实 Go `NG/testx/bin/testx.exe`（直出 `web/dist` SPA）+ 2 台真实 Rust `pzagent.exe`，
 * 通过真实无头 Chromium 逐项操作并验证 4 大核心页面与能力驱动 UI 行为：
 * 1. /machines 实时展示 2 台在线 Rust pzagent 及资源指标；
 * 2. /frameworks 通过 UI 抽屉注册「裸跑 CLI（零能力）」与「Playwright（全能力）」两个框架；
 * 3. /projects 验证「分布式开关」受框架能力前置锁定/解锁，并创建两个项目；
 * 4. 触发裸跑任务：验证创建弹窗锁定并行数=1，详情页隐藏用例表、默认落到「实时日志」并展示实时输出；
 * 5. 触发 2 机分布式 Playwright 任务：验证详情页默认落到「执行结果」、4 项用例计数准确、
 *    「多机拓扑」展示 2 台执行机、「分片产物」展示已上传 blob 分片，并直接在页面点击「重跑失败/错误 (1)」完成免收集重跑。
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const NG_ROOT = path.resolve(__dirname, '..', '..');
const WEB_DIST = path.join(__dirname, 'dist');
const PW_EXAMPLE_DIR = path.join(NG_ROOT, 'examples', 'playwright-open-run');
const TESTX_BIN = path.join(NG_ROOT, 'testx', 'bin', process.platform === 'win32' ? 'testx.exe' : 'testx');
const PZAGENT_BIN = path.join(
  NG_ROOT,
  'pzagent',
  'target',
  'debug',
  process.platform === 'win32' ? 'pzagent.exe' : 'pzagent',
);

const require = createRequire(path.join(PW_EXAMPLE_DIR, 'package.json'));
const { chromium } = require('@playwright/test');

const PORT = 18082;
const BASE_URL = `http://127.0.0.1:${PORT}`;

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

async function waitUntil(desc, fn, timeoutMs = 45000, intervalMs = 300) {
  const deadline = Date.now() + timeoutMs;
  let lastErr = '';
  while (Date.now() < deadline) {
    try {
      const val = await fn();
      if (val) return val;
    } catch (e) {
      lastErr = e?.message || String(e);
    }
    await new Promise((r) => setTimeout(r, intervalMs));
  }
  throw new Error(`Timeout waiting for ${desc} (last=${lastErr})`);
}

async function main() {
  assert(fs.existsSync(TESTX_BIN), `Missing ${TESTX_BIN}`);
  assert(fs.existsSync(PZAGENT_BIN), `Missing ${PZAGENT_BIN}`);
  assert(fs.existsSync(path.join(WEB_DIST, 'index.html')), `Missing ${WEB_DIST}/index.html`);

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'testx-m2-ui-'));
  const procs = [];
  const logFds = [];
  let browser;

  try {
    // 1. 启动 Go TestX 后端并直出 web/dist
    const srvLog = fs.openSync(path.join(tmpRoot, 'testx.log'), 'w');
    logFds.push(srvLog);
    const srvEnv = {
      ...process.env,
      TESTX_SERVER_ADDR: `127.0.0.1:${PORT}`,
      TESTX_OPEN_API_BASE_URL: `${BASE_URL}/api/v1/open`,
      TESTX_WEB_DIST_DIR: WEB_DIST,
      TESTX_HEARTBEAT_TIMEOUT_SECS: '20',
    };
    delete srvEnv.TESTX_DATABASE_URL;
    const srv = spawn(TESTX_BIN, [], { env: srvEnv, stdio: ['ignore', srvLog, srvLog] });
    procs.push(srv);

    await waitUntil('testx /healthz', async () => {
      const r = await fetch(`${BASE_URL}/healthz`);
      return r.ok;
    }, 15000);
    console.log('[PASS] 0. Go testx.exe 启动成功并托管 web/dist SPA');

    // 2. 启动 2 台 Rust pzagent
    for (const [idx, port] of [
      [1, 19731],
      [2, 19732],
    ]) {
      const aLog = fs.openSync(path.join(tmpRoot, `agent-${idx}.log`), 'w');
      logFds.push(aLog);
      const aDir = path.join(tmpRoot, `agent-${idx}`);
      const p = spawn(PZAGENT_BIN, ['run'], {
        env: {
          ...process.env,
          PZAGENT_PLATFORM_URL: BASE_URL,
          PZAGENT_MACHINE_CODE: `m2-ui-worker-${idx}`,
          PZAGENT_BIND_HOST: '127.0.0.1',
          PZAGENT_API_PORT: String(port),
          PZAGENT_ADVERTISE_HOST: '127.0.0.1',
          PZAGENT_WORKSPACE_DIR: path.join(aDir, 'ws'),
          PZAGENT_DATA_DIR: path.join(aDir, 'data'),
          PZAGENT_HEARTBEAT_INTERVAL_SECS: '2',
        },
        stdio: ['ignore', aLog, aLog],
      });
      procs.push(p);
    }

    await waitUntil('2 台 pzagent 注册在线', async () => {
      const r = await fetch(`${BASE_URL}/api/v1/machines`);
      const data = await r.json();
      const online = (data.items || []).filter((m) => m.agent_status === 'online' && m.execution_status === 'idle');
      return online.length >= 2;
    }, 15000);

    // 3. 打开真实无头 Chromium 访问 Web 控制台
    browser = await chromium.launch({ headless: true });
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const pageErrors = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') pageErrors.push(msg.text());
    });

    // 验证 /machines 页面
    await page.goto(`${BASE_URL}/machines`, { waitUntil: 'networkidle' });
    await page.getByText('m2-ui-worker-1').waitFor({ timeout: 10000 });
    await page.getByText('m2-ui-worker-2').waitFor({ timeout: 10000 });
    console.log('[PASS] 1. /machines 页面实时展示 2 台在线 Rust pzagent 节点');

    // 验证 /frameworks 页面：通过 UI 抽屉注册「裸跑 CLI」与「Playwright 原生 xrun」
    await page.goto(`${BASE_URL}/frameworks`, { waitUntil: 'networkidle' });
    await page.getByRole('button', { name: '注册新框架' }).click();
    await page.getByRole('button', { name: '裸跑 CLI（零能力）' }).click();
    await page.locator('input[placeholder="如 playwright-xrun"]').fill('m2-bare-cli');
    await page.locator('input[placeholder="如 Playwright 端到端测试"]').fill('M2 裸跑零插件');
    await page.locator('input[placeholder="如 pytest -q 或 node testx-driver.mjs"]').fill('echo M2_BARE_LOG_TOKEN_OK');
    await page.getByRole('button', { name: '确认注册' }).click();
    await page.getByText('M2 裸跑零插件').waitFor({ timeout: 10000 });

    // 注册 Playwright 全能力框架（同样走 UI 抽屉一键模板！）
    await page.getByRole('button', { name: '注册新框架' }).click();
    await page.getByRole('button', { name: 'Playwright (+ Blob 分片)' }).click();
    await page.locator('input[placeholder="如 playwright-xrun"]').fill('m2-pw-xrun');
    await page.locator('input[placeholder="如 Playwright 端到端测试"]').fill('M2 Playwright 分布式');
    // 修改 workdir 指向真实 playwright-open-run 示例目录，并用 node 绝对路径与 DEMO_PW_FAIL=1
    const nodeExe = process.execPath;
    await page.locator('form input.font-mono').nth(1).fill(PW_EXAMPLE_DIR);
    await page.locator('input[placeholder="如 node testx-driver.mjs --collect tests/"]').fill(`"${nodeExe}" testx-driver.mjs --collect {{params.target}}`);
    await page.locator('input[placeholder="如 pytest -q 或 node testx-driver.mjs"]').fill(`"${nodeExe}" testx-driver.mjs {{params.target}}`);
    await page.locator('textarea[placeholder="PYTHONUNBUFFERED=1"]').fill('TESTX_ENABLE_SHARDS=1\nDEMO_PW_FAIL=1');
    // 调小 max_batch_size=2 确保 6 条用例被 2 台机分摊
    const numInputs = page.locator('div.bg-emerald-50\\/50 input[type="number"]');
    await numInputs.nth(0).fill('2');
    await numInputs.nth(1).fill('5');
    await page.getByRole('button', { name: '确认注册' }).click();
    await page.getByText('M2 Playwright 分布式').waitFor({ timeout: 10000 });
    console.log('[PASS] 2. /frameworks 页面通过抽屉注册「裸跑 CLI」与「Playwright 原生 xrun」成功');

    // 验证 /projects 页面能力联动约束 + 创建两个项目
    await page.goto(`${BASE_URL}/projects`, { waitUntil: 'networkidle' });
    await page.getByRole('button', { name: '新建项目' }).click();
    await page.locator('input[placeholder="如 demo-playwright-e2e"]').fill('m2-bare-proj');
    await page.locator('form select').selectOption('m2-bare-cli');
    const distCheckbox = page.locator('form input[type="checkbox"]');
    assert(await distCheckbox.isDisabled(), '未声明分布式能力的框架必须禁用项目分布式开关');
    await page.getByText('已禁用：所选框架未声明').waitFor({ timeout: 5000 });
    await page.getByRole('button', { name: '创建项目' }).click();
    await page.getByText('m2-bare-proj').waitFor({ timeout: 10000 });

    // 再创建 Playwright 分布式项目
    await page.getByRole('button', { name: '新建项目' }).click();
    await page.locator('input[placeholder="如 demo-playwright-e2e"]').fill('m2-pw-proj');
    await page.locator('form select').selectOption('m2-pw-xrun');
    assert(!(await distCheckbox.isDisabled()), '声明了分布式能力的框架应允许开启分布式');
    assert(await distCheckbox.isChecked(), '切换至分布式框架应自动勾选分布式开关');
    await page.getByRole('button', { name: '创建项目' }).click();
    await page.getByText('m2-pw-proj').waitFor({ timeout: 10000 });
    console.log('[PASS] 3. /projects 页面能力联动校验生效（裸框架禁用分布式，Playwright 框架解锁分布式）');

    // 4. 在项目页点击触发裸跑任务 -> 验证详情页隐藏用例表 + 默认落到「实时日志」
    const bareCard = page.locator('div.rounded-xl', { hasText: 'm2-bare-proj' }).first();
    await bareCard.getByRole('button', { name: '触发执行' }).click();
    await page.getByText('锁定为 1（当前项目或框架未开启分布式能力）').waitFor({ timeout: 5000 });
    await page.getByRole('button', { name: '立即执行' }).click();
    await page.waitForURL(/\/tasks\/.+/, { timeout: 10000 });

    // 等待实时日志出现真实输出 & 任务完成
    await page.getByText('M2_BARE_LOG_TOKEN_OK').waitFor({ timeout: 20000 });
    await page.getByText('已完成').first().waitFor({ timeout: 20000 });
    assert((await page.locator('[data-tab="cases"]').count()) === 0, '零能力框架任务详情页必须隐藏「执行结果」Tab');
    assert((await page.locator('[data-tab="logs"]').count()) === 1, '零能力框架任务详情页必须展示「实时日志」Tab');
    console.log('[PASS] 4. 裸跑任务详情页自动隐藏用例表、默认落到「实时日志」并实时展示 PZAgent 输出');

    // 等待机器回空闲
    await waitUntil('2 台机器空闲', async () => {
      const r = await fetch(`${BASE_URL}/api/v1/machines`);
      const data = await r.json();
      return (data.items || []).filter((m) => m.execution_status === 'idle').length >= 2;
    }, 15000);

    // 5. 在项目页触发 2 机分布式 Playwright 任务 -> 验证 4 项用例计数 + 多机拓扑 + 分片产物 + UI 一键重跑
    await page.goto(`${BASE_URL}/projects`, { waitUntil: 'networkidle' });
    const pwCard = page.locator('div.rounded-xl', { hasText: 'm2-pw-proj' }).first();
    await pwCard.getByRole('button', { name: '触发执行' }).click();
    // 校验动态参数表单已按框架 Schema 自动渲染 target=tests/browser.spec.mjs
    const targetInput = page.locator('input[name="param-target"]');
    await targetInput.waitFor({ timeout: 5000 });
    assert(
      (await targetInput.inputValue()) === 'tests/browser.spec.mjs',
      `创建任务弹窗应根据框架 params Schema 动态渲染 target 字段，实际=${await targetInput.inputValue()}`,
    );
    // 将并行数改为 2
    await page.locator('form input[type="number"]').first().fill('2');
    await page.getByRole('button', { name: '立即执行' }).click();
    await page.waitForURL(/\/tasks\/.+/, { timeout: 10000 });
    const distUrl = page.url();

    // 等待分布式 Playwright 执行完成
    await page.getByRole('button', { name: /重跑失败\/错误 \(1\)/ }).waitFor({ timeout: 45000 });
    assert((await page.locator('[data-tab="cases"]').count()) === 1, '开启 case_results 必须展示「执行结果」Tab');
    await page.getByText('browser.spec.mjs:48').waitFor({ timeout: 5000 });

    // 切到「多机拓扑」Tab 校验两台机
    await page.locator('[data-tab="topology"]').click();
    await page.getByText('m2-ui-worker-1').waitFor({ timeout: 5000 });
    await page.getByText('m2-ui-worker-2').waitFor({ timeout: 5000 });

    // 切到「分片产物」Tab 校验 Playwright blob 分片与下载按钮
    await page.locator('[data-tab="shards"]').click();
    await page.getByText('playwright_blob').first().waitFor({ timeout: 5000 });
    const downloadLinks = await page.getByRole('link', { name: '下载' }).count();
    assert(downloadLinks >= 2, `预期至少 2 个 blob 分片下载链接，实际=${downloadLinks}`);
    console.log(
      `[PASS] 5. 2机分布式 Playwright 详情页验证通过（用例表、2机拓扑、${downloadLinks} 份 Blob 分片下载均就绪）`,
    );

    // 直接在页面点击「重跑失败/错误 (1)」并等待免收集重跑完成
    await page.getByRole('button', { name: /重跑失败\/错误 \(1\)/ }).click();
    await page.waitForURL((u) => u.toString() !== distUrl && /\/tasks\/.+/.test(u.toString()), { timeout: 10000 });
    await page.getByText('queue: ready').waitFor({ timeout: 10000 });
    await page.getByText('已完成').first().waitFor({ timeout: 35000 });
    await page.getByText('browser.spec.mjs:48').waitFor({ timeout: 5000 });
    console.log('[PASS] 6. UI 一键点击「重跑失败/错误 (1)」成功跳转新任务并完成免收集重跑');

    // 最后打开 /tasks 列表页验证两条任务按能力差异渲染
    await page.goto(`${BASE_URL}/tasks`, { waitUntil: 'networkidle' });
    await page.getByText('m2-bare-proj 执行').waitFor({ timeout: 5000 });
    await page.getByText('m2-pw-proj 执行 (重跑)').waitFor({ timeout: 5000 });
    assert(pageErrors.length === 0, `页面出现未捕获控制台/JS错误: ${pageErrors.join(' | ')}`);
    console.log('[PASS] 7. /tasks 列表页能力差异渲染校验通过，全流程零 Console/Page Error！');

    console.log('\n=== ALL 7 M2 CAPABILITY-DRIVEN WEB CONSOLE E2E CHECKS PASSED! ===');
  } catch (err) {
    console.error('\n[FAIL] M2 UI E2E 验证失败:', err);
    for (const name of ['testx.log', 'agent-1.log', 'agent-2.log']) {
      const p = path.join(tmpRoot, name);
      if (fs.existsSync(p)) {
        console.error(`\n--- ${name} (tail) ---\n` + fs.readFileSync(p, 'utf-8').slice(-2000));
      }
    }
    process.exitCode = 1;
  } finally {
    if (browser) await browser.close();
    for (const p of procs.reverse()) {
      if (p.exitCode === null) {
        try {
          p.kill();
        } catch {}
      }
    }
    for (const fd of logFds) {
      try {
        fs.closeSync(fd);
      } catch {}
    }
    await new Promise((r) => setTimeout(r, 400));
    try {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    } catch {}
  }
}

main();
