import { useEffect, useState } from 'react';
import { Blocks, Edit3, Plus, Sparkles, Trash2, X } from 'lucide-react';
import { api, type CreateFrameworkPayload } from '../api/client';
import type { Framework, FrameworkCapabilities, ParamSpec } from '../api/types';
import { CAPABILITY_DEFS, CapabilityBadges } from '../components/Badges';

interface FrameworkFormState {
  name: string;
  display_name: string;
  description: string;
  is_active: boolean;
  capabilities: FrameworkCapabilities;
  shell: string;
  workdir: string;
  batch_mode: string;
  graceful_cancel_timeout: number;
  setup_default: string;
  collect_default: string;
  run_default: string;
  run_windows: string;
  run_linux: string;
  aggregate_default: string;
  max_batch_size: number;
  lease_seconds: number;
  heartbeat_interval_seconds: number;
  active_case_stall_seconds: number;
  between_cases_stall_seconds: number;
  env_text: string;
  clear_params_text: string;
  params: ParamSpec[];
}

const EMPTY_CAPS: FrameworkCapabilities = {
  case_results: false,
  case_retry: false,
  report_link: false,
  case_queue_distributed: false,
  shard_artifacts: false,
  custom_coordinator: false,
};

function defaultForm(): FrameworkFormState {
  return {
    name: '',
    display_name: '',
    description: '',
    is_active: true,
    capabilities: { ...EMPTY_CAPS },
    shell: 'auto',
    workdir: '.',
    batch_mode: 'agent_loop',
    graceful_cancel_timeout: 15,
    setup_default: '',
    collect_default: '',
    run_default: '',
    run_windows: '',
    run_linux: '',
    aggregate_default: '',
    max_batch_size: 10,
    lease_seconds: 600,
    heartbeat_interval_seconds: 30,
    active_case_stall_seconds: 0,
    between_cases_stall_seconds: 180,
    env_text: '',
    clear_params_text: '',
    params: [],
  };
}

function frameworkToForm(fw: Framework): FrameworkFormState {
  const bc = fw.execution_spec?.batch_config || {};
  const cmds = fw.execution_spec?.commands || {};
  const envLines = Object.entries(fw.execution_spec?.env || {})
    .map(([k, v]) => `${k}=${v}`)
    .join('\n');
  return {
    name: fw.name,
    display_name: fw.display_name,
    description: fw.description || '',
    is_active: fw.is_active,
    capabilities: { ...EMPTY_CAPS, ...fw.capabilities },
    shell: fw.execution_spec?.shell || 'auto',
    workdir: fw.execution_spec?.workdir || '.',
    batch_mode: fw.execution_spec?.batch_mode || 'agent_loop',
    graceful_cancel_timeout: fw.execution_spec?.graceful_cancel_timeout || 15,
    setup_default: fw.execution_spec?.setup?.default || '',
    collect_default: cmds.collect?.default || '',
    run_default: cmds.run?.default || '',
    run_windows: cmds.run?.windows || '',
    run_linux: cmds.run?.linux || '',
    aggregate_default: cmds.aggregate?.default || '',
    max_batch_size: bc.max_batch_size || 10,
    lease_seconds: bc.lease_seconds || 600,
    heartbeat_interval_seconds: bc.heartbeat_interval_seconds || 30,
    active_case_stall_seconds: bc.active_case_stall_seconds || 0,
    between_cases_stall_seconds: bc.between_cases_stall_seconds || 180,
    env_text: envLines,
    clear_params_text: (fw.retry_config?.clear_params || []).join(', '),
    params: fw.params ? fw.params.map((p) => ({ ...p })) : [],
  };
}

function parseEnvText(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const idx = line.indexOf('=');
    if (idx > 0) {
      out[line.slice(0, idx).trim()] = line.slice(idx + 1).trim();
    }
  }
  return out;
}

const PRESETS: Record<string, Partial<FrameworkFormState>> = {
  bare: {
    name: 'cli-bare',
    display_name: '通用 CLI 裸跑（零插件）',
    description: '无需对接任何开放 HTTP 接口，仅依靠实时日志采集与进程退出码自动收敛任务状态',
    capabilities: { ...EMPTY_CAPS },
    run_default: 'echo "hello from bare cli"',
    collect_default: '',
    env_text: '',
    params: [],
  },
  pytest: {
    name: 'pytest-xrun',
    display_name: 'Pytest (Open Run v1.2 原生 xrun)',
    description: '接入极简 pytest_testx 插件，支持平台原生用例队列分布式抢占、三层看门狗与失败免收集重跑',
    capabilities: {
      case_results: true,
      case_retry: true,
      report_link: false,
      case_queue_distributed: true,
      shard_artifacts: false,
      custom_coordinator: false,
    },
    collect_default: 'python -m pytest --collect-only -p pytest_testx {{params.target}}',
    run_default: 'python -m pytest -q -p pytest_testx',
    max_batch_size: 4,
    heartbeat_interval_seconds: 15,
    active_case_stall_seconds: 300,
    env_text: 'PYTHONUNBUFFERED=1',
    clear_params_text: 'keywords, markers',
    params: [
      { key: 'target', label: '测试目标路径', field_type: 'string', default_value: 'tests/', description: 'pytest 收集目录' },
      { key: 'keywords', label: '关键字过滤 (-k)', field_type: 'string', description: '重跑时自动清空' },
    ],
  },
  playwright: {
    name: 'playwright-xrun',
    display_name: 'Playwright (Open Run v1.2 + Blob 分片)',
    description: '标准 Node.js Playwright 浏览器测试框架，支持多机分布式执行、Blob 分片上传与失败重跑',
    capabilities: {
      case_results: true,
      case_retry: true,
      report_link: false,
      case_queue_distributed: true,
      shard_artifacts: true,
      custom_coordinator: false,
    },
    collect_default: 'node testx-driver.mjs --collect {{params.target}}',
    run_default: 'node testx-driver.mjs {{params.target}}',
    max_batch_size: 4,
    heartbeat_interval_seconds: 15,
    active_case_stall_seconds: 180,
    env_text: 'TESTX_ENABLE_SHARDS=1',
    params: [
      { key: 'target', label: 'Spec 测试文件', field_type: 'string', default_value: 'tests/browser.spec.mjs' },
    ],
  },
  pytest_allure: {
    name: 'pytest-allure-xrun',
    display_name: 'Pytest (+ Allure 自动聚合)',
    description: '标准 pytest Open Run v1.2 插件（适用于原生 pytest 及 markrunner 等全部 pytest 系框架），支持多机 Allure 分片上传与后置自动聚合',
    capabilities: {
      case_results: true,
      case_retry: true,
      report_link: true,
      case_queue_distributed: true,
      shard_artifacts: true,
      custom_coordinator: false,
    },
    collect_default: 'python -m pytest --collect-only --testx-collect -q -p pytest_testx {{params.target}}',
    run_default: 'python -m pytest -q -p pytest_testx --alluredir=./tmp-allure-results',
    aggregate_default: 'python aggregate_allure.py',
    max_batch_size: 10,
    heartbeat_interval_seconds: 15,
    active_case_stall_seconds: 300,
    env_text: 'PYTHONUNBUFFERED=1\nTESTX_ENABLE_SHARDS=1',
    clear_params_text: 'keywords, markers',
    params: [
      { key: 'target', label: '测试目标路径', field_type: 'string', default_value: 'tests/' },
      { key: 'keywords', label: '关键字 (-k)', field_type: 'string' },
      { key: 'markers', label: '标签 (-m)', field_type: 'string' },
    ],
  },
};

export function FrameworksPage() {
  const [frameworks, setFrameworks] = useState<Framework[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editingName, setEditingName] = useState<string | null>(null);
  const [form, setForm] = useState<FrameworkFormState>(defaultForm());
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState('');

  const load = async () => {
    try {
      const list = await api.listFrameworks();
      setFrameworks(list);
      setError('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载框架失败');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, []);

  const openCreate = () => {
    setEditingName(null);
    setForm(defaultForm());
    setFormError('');
    setDrawerOpen(true);
  };

  const openEdit = (fw: Framework) => {
    setEditingName(fw.name);
    setForm(frameworkToForm(fw));
    setFormError('');
    setDrawerOpen(true);
  };

  const applyPreset = (key: keyof typeof PRESETS) => {
    const preset = PRESETS[key];
    setForm((prev) => ({
      ...defaultForm(),
      ...preset,
      name: editingName ? prev.name : preset.name || prev.name,
      capabilities: { ...EMPTY_CAPS, ...(preset.capabilities || {}) },
      params: preset.params ? preset.params.map((p) => ({ ...p })) : [],
    }));
  };

  const toggleCap = (key: keyof FrameworkCapabilities) => {
    setForm((prev) => {
      const next = { ...prev.capabilities, [key]: !prev.capabilities[key] };
      // 能力依赖自动联动校验
      if ((key === 'case_retry' || key === 'case_queue_distributed') && next[key]) {
        next.case_results = true;
      }
      if (key === 'case_results' && !next.case_results) {
        next.case_retry = false;
        next.case_queue_distributed = false;
      }
      return { ...prev, capabilities: next };
    });
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setFormError('');
    try {
      const clearParams = form.clear_params_text
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean);

      const payload: CreateFrameworkPayload = {
        name: form.name.trim(),
        display_name: form.display_name.trim(),
        description: form.description.trim() || undefined,
        is_active: form.is_active,
        capabilities: form.capabilities,
        execution_spec: {
          shell: form.shell || 'auto',
          workdir: form.workdir.trim() || '.',
          batch_mode: form.capabilities.case_queue_distributed ? form.batch_mode || 'agent_loop' : undefined,
          graceful_cancel_timeout: Math.max(1, form.graceful_cancel_timeout || 15),
          env: parseEnvText(form.env_text),
          setup: form.setup_default.trim() ? { default: form.setup_default.trim() } : undefined,
          batch_config: form.capabilities.case_queue_distributed
            ? {
                max_batch_size: Math.max(1, form.max_batch_size || 10),
                lease_seconds: Math.max(30, form.lease_seconds || 600),
                heartbeat_interval_seconds: Math.max(1, form.heartbeat_interval_seconds || 30),
                active_case_stall_seconds: Math.max(0, form.active_case_stall_seconds || 0),
                between_cases_stall_seconds: Math.max(10, form.between_cases_stall_seconds || 180),
                continue_on_batch_failure: true,
              }
            : undefined,
          commands: {
            collect: form.collect_default.trim() ? { default: form.collect_default.trim() } : undefined,
            run: {
              default: form.run_default.trim() || undefined,
              windows: form.run_windows.trim() || undefined,
              linux: form.run_linux.trim() || undefined,
            },
            aggregate: form.aggregate_default.trim() ? { default: form.aggregate_default.trim() } : undefined,
          },
        },
        retry_config: clearParams.length > 0 ? { clear_params: clearParams } : undefined,
        params: form.params.filter((p) => p.key.trim() && p.label.trim()),
      };

      if (editingName) {
        const { name: _omit, ...updatePayload } = payload;
        await api.updateFramework(editingName, updatePayload);
      } else {
        await api.createFramework(payload);
      }
      setDrawerOpen(false);
      await load();
    } catch (err) {
      setFormError(err instanceof Error ? err.message : '保存框架失败');
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (name: string) => {
    if (!window.confirm(`确认删除框架 "${name}"？历史任务已冻结能力快照不受影响。`)) return;
    try {
      await api.deleteFramework(name);
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '删除框架失败');
    }
  };

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-xl font-semibold text-slate-900">中心化测试框架注册中心</h1>
          <p className="mt-1 text-sm text-slate-500">
            在平台统一声明框架能力清单、跨 OS 执行配方与看门狗参数；Rust `pzagent` 零发版适配任意语言与测试框架
          </p>
        </div>
        <button
          type="button"
          onClick={openCreate}
          className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white shadow-xs hover:bg-indigo-700"
        >
          <Plus className="h-4 w-4" />
          注册新框架
        </button>
      </div>

      {error && (
        <div className="rounded-xl bg-rose-50 px-4 py-3 text-sm text-rose-700 ring-1 ring-rose-200">{error}</div>
      )}

      {loading ? (
        <div className="rounded-xl bg-white p-10 text-center text-sm text-slate-400 ring-1 ring-slate-200">
          正在加载框架配置...
        </div>
      ) : frameworks.length === 0 ? (
        <div className="rounded-xl bg-white p-12 text-center ring-1 ring-slate-200">
          <Blocks className="mx-auto h-10 w-10 text-slate-300" />
          <div className="mt-3 text-sm font-medium text-slate-700">尚未注册任何测试框架</div>
          <p className="mt-1 text-xs text-slate-500">
            点击右上角「注册新框架」，可使用内置的裸跑 CLI / Pytest / Playwright 模板一键生成
          </p>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {frameworks.map((fw) => (
            <div
              key={fw.name}
              className="flex flex-col justify-between rounded-xl bg-white p-5 shadow-xs ring-1 ring-slate-200/90"
            >
              <div>
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <div className="flex items-center gap-2">
                      <h3 className="text-base font-semibold text-slate-900">{fw.display_name}</h3>
                      <span className="rounded bg-slate-100 px-2 py-0.5 font-mono text-xs text-slate-600">
                        {fw.name}
                      </span>
                    </div>
                    {fw.description && <p className="mt-1 text-xs text-slate-500">{fw.description}</p>}
                  </div>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={() => openEdit(fw)}
                      title="编辑框架"
                      className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-indigo-600"
                    >
                      <Edit3 className="h-4 w-4" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleDelete(fw.name)}
                      title="删除框架"
                      className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600"
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                </div>

                <div className="mt-3">
                  <CapabilityBadges capabilities={fw.capabilities} />
                </div>

                <div className="mt-4 space-y-1.5 rounded-lg bg-slate-50 p-3 font-mono text-xs text-slate-700 ring-1 ring-slate-200/60">
                  {fw.execution_spec?.commands?.collect?.default && (
                    <div className="truncate" title={fw.execution_spec.commands.collect.default}>
                      <span className="mr-2 font-sans font-semibold text-indigo-600">COLLECT</span>
                      {fw.execution_spec.commands.collect.default}
                    </div>
                  )}
                  <div
                    className="truncate"
                    title={
                      fw.execution_spec?.commands?.run?.default ||
                      fw.execution_spec?.commands?.run?.windows ||
                      fw.execution_spec?.commands?.run?.linux ||
                      ''
                    }
                  >
                    <span className="mr-2 font-sans font-semibold text-emerald-700">RUN</span>
                    {fw.execution_spec?.commands?.run?.default ||
                      fw.execution_spec?.commands?.run?.windows ||
                      fw.execution_spec?.commands?.run?.linux ||
                      '-'}
                  </div>
                  {fw.execution_spec?.commands?.aggregate?.default && (
                    <div className="truncate" title={fw.execution_spec.commands.aggregate.default}>
                      <span className="mr-2 font-sans font-semibold text-violet-700">AGG</span>
                      {fw.execution_spec.commands.aggregate.default}
                    </div>
                  )}
                  {fw.capabilities.case_queue_distributed && fw.execution_spec?.batch_config && (
                    <div className="pt-1 font-sans text-[11px] text-slate-500">
                      批次上限 {fw.execution_spec.batch_config.max_batch_size || 10} · 心跳{' '}
                      {fw.execution_spec.batch_config.heartbeat_interval_seconds || 30}s · 单用例看门狗{' '}
                      {fw.execution_spec.batch_config.active_case_stall_seconds || 0}s
                    </div>
                  )}
                </div>
              </div>

              <div className="mt-3 flex items-center justify-between text-xs text-slate-400">
                <span>动态参数：{fw.params?.length || 0} 项</span>
                <span>工作目录：{fw.execution_spec?.workdir || '.'}</span>
              </div>
            </div>
          ))}
        </div>
      )}

      {drawerOpen && (
        <div className="fixed inset-0 z-50 flex justify-end bg-slate-900/50 backdrop-blur-xs">
          <div className="flex h-full w-full max-w-2xl flex-col bg-white shadow-2xl">
            <div className="flex items-center justify-between border-b border-slate-100 px-6 py-4">
              <h2 className="text-base font-semibold text-slate-900">
                {editingName ? `编辑框架：${editingName}` : '注册新测试框架'}
              </h2>
              <button
                type="button"
                onClick={() => setDrawerOpen(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-600"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            <form onSubmit={handleSave} className="flex-1 space-y-5 overflow-y-auto px-6 py-5">
              {!editingName && (
                <div className="rounded-xl bg-indigo-50/70 p-3.5 ring-1 ring-indigo-200/80">
                  <div className="mb-2 flex items-center gap-1.5 text-xs font-semibold text-indigo-900">
                    <Sparkles className="h-3.5 w-3.5" />
                    内置典型配方一键填充
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <button
                      type="button"
                      onClick={() => applyPreset('bare')}
                      className="rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-slate-700 shadow-2xs ring-1 ring-slate-200 hover:bg-slate-50"
                    >
                      裸跑 CLI（零能力）
                    </button>
                    <button
                      type="button"
                      onClick={() => applyPreset('pytest')}
                      className="rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-indigo-700 shadow-2xs ring-1 ring-indigo-200 hover:bg-indigo-50"
                    >
                      Pytest (原生 xrun)
                    </button>
                    <button
                      type="button"
                      onClick={() => applyPreset('playwright')}
                      className="rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-emerald-700 shadow-2xs ring-1 ring-emerald-200 hover:bg-emerald-50"
                    >
                      Playwright (+ Blob 分片)
                    </button>
                    <button
                      type="button"
                      onClick={() => applyPreset('pytest_allure')}
                      className="rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-violet-700 shadow-2xs ring-1 ring-violet-200 hover:bg-violet-50"
                    >
                      Pytest (+ Allure 自动聚合)
                    </button>
                  </div>
                </div>
              )}

              {formError && (
                <div className="rounded-lg bg-rose-50 px-3.5 py-2.5 text-sm text-rose-700 ring-1 ring-rose-200">
                  {formError}
                </div>
              )}

              <div className="grid grid-cols-2 gap-4">
                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">框架唯一标识 *</label>
                  <input
                    type="text"
                    required
                    disabled={Boolean(editingName)}
                    value={form.name}
                    onChange={(e) => setForm({ ...form, name: e.target.value })}
                    placeholder="如 playwright-xrun"
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-sm disabled:bg-slate-100"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">展示名称 *</label>
                  <input
                    type="text"
                    required
                    value={form.display_name}
                    onChange={(e) => setForm({ ...form, display_name: e.target.value })}
                    placeholder="如 Playwright 端到端测试"
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                  />
                </div>
              </div>

              <div>
                <label className="mb-1 block text-xs font-medium text-slate-700">框架说明</label>
                <input
                  type="text"
                  value={form.description}
                  onChange={(e) => setForm({ ...form, description: e.target.value })}
                  className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                />
              </div>

              <div>
                <div className="mb-2 text-xs font-semibold uppercase tracking-wide text-slate-500">
                  可选增强能力声明（决定项目配置、创建表单与任务详情渲染）
                </div>
                <div className="grid grid-cols-2 gap-2.5">
                  {CAPABILITY_DEFS.map((def) => {
                    const checked = form.capabilities[def.key];
                    return (
                      <label
                        key={def.key}
                        className={`flex cursor-pointer items-start gap-2.5 rounded-xl border p-3 transition ${
                          checked
                            ? 'border-indigo-500 bg-indigo-50/40'
                            : 'border-slate-200 bg-white hover:bg-slate-50'
                        }`}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleCap(def.key)}
                          className="mt-0.5 h-4 w-4 rounded border-slate-300 text-indigo-600"
                        />
                        <div>
                          <div className="text-xs font-semibold text-slate-800">{def.label}</div>
                          <div className="mt-0.5 text-[11px] leading-snug text-slate-500">{def.desc}</div>
                        </div>
                      </label>
                    );
                  })}
                </div>
              </div>

              <div className="space-y-3 rounded-xl border border-slate-200 p-4">
                <div className="text-xs font-semibold uppercase tracking-wide text-slate-500">
                  去语言化跨 OS 执行配方
                </div>
                <div className="grid grid-cols-3 gap-3">
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">Shell</label>
                    <select
                      value={form.shell}
                      onChange={(e) => setForm({ ...form, shell: e.target.value })}
                      className="w-full rounded-lg border border-slate-300 bg-white px-2.5 py-2 text-sm"
                    >
                      <option value="auto">auto</option>
                      <option value="cmd">cmd</option>
                      <option value="powershell">powershell</option>
                      <option value="bash">bash</option>
                      <option value="sh">sh</option>
                    </select>
                  </div>
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">工作目录 (workdir)</label>
                    <input
                      type="text"
                      value={form.workdir}
                      onChange={(e) => setForm({ ...form, workdir: e.target.value })}
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">优雅取消宽限(秒)</label>
                    <input
                      type="number"
                      min={1}
                      value={form.graceful_cancel_timeout}
                      onChange={(e) =>
                        setForm({ ...form, graceful_cancel_timeout: Number.parseInt(e.target.value || '15', 10) })
                      }
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                    />
                  </div>
                </div>

                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">
                    Setup 环境准备命令（可选，每台机仅跑 1 次）
                  </label>
                  <input
                    type="text"
                    value={form.setup_default}
                    onChange={(e) => setForm({ ...form, setup_default: e.target.value })}
                    placeholder="如 npm ci 或 pip install -r requirements.txt"
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                  />
                </div>

                {form.capabilities.shard_artifacts && (
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">
                      Aggregate 后置聚合命令（可选，全部 Worker 退出后自动派发 1 台机合并分片报告）
                    </label>
                    <input
                      type="text"
                      value={form.aggregate_default}
                      onChange={(e) => setForm({ ...form, aggregate_default: e.target.value })}
                      placeholder="如 python aggregate_allure.py"
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                )}

                {form.capabilities.case_queue_distributed && (
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">
                      Collect 收集入队命令（首机执行，向 /cases:register 注册用例）
                    </label>
                    <input
                      type="text"
                      value={form.collect_default}
                      onChange={(e) => setForm({ ...form, collect_default: e.target.value })}
                      placeholder="如 node testx-driver.mjs --collect tests/"
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                )}

                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">Run 核心执行命令（default） *</label>
                  <input
                    type="text"
                    required={!form.run_windows && !form.run_linux}
                    value={form.run_default}
                    onChange={(e) => setForm({ ...form, run_default: e.target.value })}
                    placeholder="如 pytest -q 或 node testx-driver.mjs"
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                  />
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-500">Run（Windows 覆写，可选）</label>
                    <input
                      type="text"
                      value={form.run_windows}
                      onChange={(e) => setForm({ ...form, run_windows: e.target.value })}
                      className="w-full rounded-lg border border-slate-300 px-3 py-1.5 font-mono text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-500">Run（Linux 覆写，可选）</label>
                    <input
                      type="text"
                      value={form.run_linux}
                      onChange={(e) => setForm({ ...form, run_linux: e.target.value })}
                      className="w-full rounded-lg border border-slate-300 px-3 py-1.5 font-mono text-xs"
                    />
                  </div>
                </div>

                {form.capabilities.shard_artifacts && (
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">
                      Aggregate 后置聚合命令（可选，全部 Worker 退出后自动派发 1 台机合并分片报告）
                    </label>
                    <input
                      type="text"
                      value={form.aggregate_default}
                      onChange={(e) => setForm({ ...form, aggregate_default: e.target.value })}
                      placeholder="如 python aggregate_allure.py"
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                )}

                {form.capabilities.case_queue_distributed && (
                  <div className="grid grid-cols-4 gap-3 rounded-lg bg-emerald-50/50 p-3 ring-1 ring-emerald-200/70">
                    <div>
                      <label className="mb-1 block text-[11px] font-medium text-emerald-900">单批最大用例</label>
                      <input
                        type="number"
                        min={1}
                        value={form.max_batch_size}
                        onChange={(e) =>
                          setForm({ ...form, max_batch_size: Number.parseInt(e.target.value || '10', 10) })
                        }
                        className="w-full rounded border border-emerald-300 bg-white px-2 py-1 text-xs"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] font-medium text-emerald-900">心跳间隔(秒)</label>
                      <input
                        type="number"
                        min={1}
                        value={form.heartbeat_interval_seconds}
                        onChange={(e) =>
                          setForm({ ...form, heartbeat_interval_seconds: Number.parseInt(e.target.value || '30', 10) })
                        }
                        className="w-full rounded border border-emerald-300 bg-white px-2 py-1 text-xs"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] font-medium text-emerald-900">单用例看门狗(秒)</label>
                      <input
                        type="number"
                        min={0}
                        value={form.active_case_stall_seconds}
                        onChange={(e) =>
                          setForm({ ...form, active_case_stall_seconds: Number.parseInt(e.target.value || '0', 10) })
                        }
                        className="w-full rounded border border-emerald-300 bg-white px-2 py-1 text-xs"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] font-medium text-emerald-900">切换卡死上限(秒)</label>
                      <input
                        type="number"
                        min={10}
                        value={form.between_cases_stall_seconds}
                        onChange={(e) =>
                          setForm({
                            ...form,
                            between_cases_stall_seconds: Number.parseInt(e.target.value || '180', 10),
                          })
                        }
                        className="w-full rounded border border-emerald-300 bg-white px-2 py-1 text-xs"
                      />
                    </div>
                  </div>
                )}

                <div className="grid grid-cols-2 gap-3">
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">环境变量（每行 KEY=VALUE）</label>
                    <textarea
                      rows={3}
                      value={form.env_text}
                      onChange={(e) => setForm({ ...form, env_text: e.target.value })}
                      placeholder="PYTHONUNBUFFERED=1"
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs font-medium text-slate-700">
                      重跑时自动清空的参数键（逗号分隔）
                    </label>
                    <input
                      type="text"
                      value={form.clear_params_text}
                      onChange={(e) => setForm({ ...form, clear_params_text: e.target.value })}
                      placeholder="keywords, markers"
                      className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                    />
                  </div>
                </div>
              </div>

              <div className="space-y-2.5 rounded-xl border border-slate-200 p-4">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold uppercase tracking-wide text-slate-500">
                    动态表单参数 Schema（创建任务时自动渲染）
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      setForm({
                        ...form,
                        params: [...form.params, { key: '', label: '', field_type: 'string', default_value: '' }],
                      })
                    }
                    className="rounded-md bg-slate-100 px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-200"
                  >
                    + 添加参数
                  </button>
                </div>
                {form.params.map((p, idx) => (
                  <div key={idx} className="grid grid-cols-12 gap-2">
                    <input
                      type="text"
                      placeholder="key"
                      value={p.key}
                      onChange={(e) => {
                        const next = [...form.params];
                        next[idx] = { ...p, key: e.target.value };
                        setForm({ ...form, params: next });
                      }}
                      className="col-span-3 rounded border border-slate-300 px-2 py-1.5 font-mono text-xs"
                    />
                    <input
                      type="text"
                      placeholder="展示名"
                      value={p.label}
                      onChange={(e) => {
                        const next = [...form.params];
                        next[idx] = { ...p, label: e.target.value };
                        setForm({ ...form, params: next });
                      }}
                      className="col-span-3 rounded border border-slate-300 px-2 py-1.5 text-xs"
                    />
                    <select
                      value={p.field_type}
                      onChange={(e) => {
                        const next = [...form.params];
                        next[idx] = { ...p, field_type: e.target.value as ParamSpec['field_type'] };
                        setForm({ ...form, params: next });
                      }}
                      className="col-span-2 rounded border border-slate-300 bg-white px-2 py-1.5 text-xs"
                    >
                      <option value="string">string</option>
                      <option value="int">int</option>
                      <option value="float">float</option>
                      <option value="boolean">boolean</option>
                    </select>
                    <input
                      type="text"
                      placeholder="默认值"
                      value={p.default_value === undefined ? '' : String(p.default_value)}
                      onChange={(e) => {
                        const next = [...form.params];
                        next[idx] = { ...p, default_value: e.target.value };
                        setForm({ ...form, params: next });
                      }}
                      className="col-span-3 rounded border border-slate-300 px-2 py-1.5 text-xs"
                    />
                    <button
                      type="button"
                      onClick={() => setForm({ ...form, params: form.params.filter((_, i) => i !== idx) })}
                      className="col-span-1 text-slate-400 hover:text-rose-600"
                    >
                      <X className="mx-auto h-4 w-4" />
                    </button>
                  </div>
                ))}
              </div>

              <div className="flex justify-end gap-2.5 border-t border-slate-100 pt-4">
                <button
                  type="button"
                  onClick={() => setDrawerOpen(false)}
                  className="rounded-lg border border-slate-300 bg-white px-4 py-2 text-sm font-medium text-slate-700 hover:bg-slate-50"
                >
                  取消
                </button>
                <button
                  type="submit"
                  disabled={saving}
                  className="rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-700 disabled:opacity-50"
                >
                  {saving ? '保存中...' : editingName ? '保存更新' : '确认注册'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </div>
  );
}
