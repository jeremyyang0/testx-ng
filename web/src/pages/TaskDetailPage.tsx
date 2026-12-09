import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useNavigate, useParams } from 'react-router-dom';
import {
  ArrowLeft,
  Ban,
  ChevronDown,
  ChevronRight,
  Download,
  ExternalLink,
  FileArchive,
  Info,
  ListChecks,
  Network,
  RotateCcw,
  Search,
  Terminal,
} from 'lucide-react';
import { api } from '../api/client';
import {
  isTerminalTaskStatus,
  supportsDistributed,
  type Allocation,
  type CaseResult,
  type LogBatch,
  type ShardMeta,
  type Task,
} from '../api/types';
import {
  CapabilityBadges,
  StatusBadge,
  formatBytes,
  formatDurationSecs,
  formatTime,
} from '../components/Badges';

type DetailTab = 'cases' | 'logs' | 'topology' | 'shards' | 'info';

export function TaskDetailPage() {
  const { taskId = '' } = useParams();
  const navigate = useNavigate();

  const [task, setTask] = useState<Task | null>(null);
  const [cases, setCases] = useState<CaseResult[]>([]);
  const [allocations, setAllocations] = useState<Allocation[]>([]);
  const [logBatches, setLogBatches] = useState<LogBatch[]>([]);
  const [shards, setShards] = useState<ShardMeta[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');

  const [activeTab, setActiveTab] = useState<DetailTab | null>(null);
  const [caseStatusFilter, setCaseStatusFilter] = useState<string>('all');
  const [caseSearch, setCaseSearch] = useState('');
  const [selectedCaseKeys, setSelectedCaseKeys] = useState<string[]>([]);
  const [expandedCaseIds, setExpandedCaseIds] = useState<Record<string, boolean>>({});
  const [retrying, setRetrying] = useState(false);

  const [logMachineFilter, setLogMachineFilter] = useState<string>('all');
  const [logSearch, setLogSearch] = useState('');
  const logEndRef = useRef<HTMLDivElement | null>(null);

  const loadAll = async () => {
    if (!taskId) return;
    try {
      const t = await api.getTask(taskId);
      setTask(t);
      const caps = t.framework_snapshot?.capabilities;
      const [cList, aList, lList, sList] = await Promise.all([
        caps?.case_results ? api.listTaskCases(taskId) : Promise.resolve([]),
        api.listTaskAllocations(taskId),
        api.listTaskLogs(taskId),
        caps?.shard_artifacts ? api.listTaskShards(taskId) : Promise.resolve([]),
      ]);
      setCases(cList);
      setAllocations(aList);
      setLogBatches(lList);
      setShards(sList);
      setError('');

      // 根据冻结的框架能力决定默认首屏 Tab：有 case_results 进「执行结果」，否则直达「实时日志」
      setActiveTab((prev) => prev ?? (caps?.case_results ? 'cases' : 'logs'));
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载任务详情失败');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    setActiveTab(null);
    setSelectedCaseKeys([]);
    setExpandedCaseIds({});
    setLoading(true);
    loadAll();
  }, [taskId]);

  useEffect(() => {
    if (!task || isTerminalTaskStatus(task.status)) return;
    const timer = window.setInterval(loadAll, 1500);
    return () => window.clearInterval(timer);
  }, [task?.status, taskId]);

  const caps = task?.framework_snapshot?.capabilities;
  const isRunning = task ? !isTerminalTaskStatus(task.status) : false;

  const filteredCases = useMemo(() => {
    const kw = caseSearch.trim().toLowerCase();
    return cases.filter((c) => {
      if (caseStatusFilter !== 'all' && c.status !== caseStatusFilter) return false;
      if (kw) {
        const hay = `${c.display_name || ''} ${c.case_key} ${c.machine_code || ''} ${c.error_type || ''}`.toLowerCase();
        if (!hay.includes(kw)) return false;
      }
      return true;
    });
  }, [cases, caseStatusFilter, caseSearch]);

  const failedOrErrorCount = useMemo(
    () => cases.filter((c) => c.status === 'failed' || c.status === 'error').length,
    [cases],
  );

  const flatLogs = useMemo(() => {
    const rows: Array<{
      key: string;
      machine: string;
      stream: string;
      sequence: number;
      content: string;
      timestamp: string;
    }> = [];
    for (const batch of logBatches) {
      if (logMachineFilter !== 'all' && batch.machine_code !== logMachineFilter) continue;
      for (const item of batch.items || []) {
        rows.push({
          key: `${batch.session_id}-${item.sequence}`,
          machine: batch.machine_code,
          stream: item.stream,
          sequence: item.sequence,
          content: item.content,
          timestamp: item.timestamp,
        });
      }
    }
    const kw = logSearch.trim().toLowerCase();
    if (!kw) return rows;
    return rows.filter((r) => r.content.toLowerCase().includes(kw));
  }, [logBatches, logMachineFilter, logSearch]);

  const logMachines = useMemo(
    () => Array.from(new Set(logBatches.map((b) => b.machine_code).filter(Boolean))),
    [logBatches],
  );

  const handleCancel = async () => {
    if (!task) return;
    try {
      await api.cancelTask(task.id, '详情页人工取消');
      await loadAll();
    } catch (err) {
      setError(err instanceof Error ? err.message : '取消任务失败');
    }
  };

  const handleRetry = async (keys: string[]) => {
    if (!task) return;
    setRetrying(true);
    try {
      const retryTask = await api.retryTaskCases(task.id, keys);
      navigate(`/tasks/${retryTask.id}`);
    } catch (err) {
      setError(err instanceof Error ? err.message : '发起重跑失败');
    } finally {
      setRetrying(false);
    }
  };

  const toggleSelectCase = (caseKey: string) => {
    setSelectedCaseKeys((prev) =>
      prev.includes(caseKey) ? prev.filter((k) => k !== caseKey) : [...prev, caseKey],
    );
  };

  if (loading && !task) {
    return (
      <div className="rounded-xl bg-white p-12 text-center text-sm text-slate-400 ring-1 ring-slate-200">
        正在加载任务详情...
      </div>
    );
  }

  if (!task) {
    return (
      <div className="space-y-4">
        <Link to="/tasks" className="inline-flex items-center gap-1.5 text-sm text-indigo-600 hover:underline">
          <ArrowLeft className="h-4 w-4" /> 返回任务列表
        </Link>
        <div className="rounded-xl bg-rose-50 p-6 text-sm text-rose-700 ring-1 ring-rose-200">
          {error || '未找到对应任务'}
        </div>
      </div>
    );
  }

  const showCasesTab = Boolean(caps?.case_results);
  const showTopologyTab = Boolean(supportsDistributed(caps) || allocations.length > 0);
  const showShardsTab = Boolean(caps?.shard_artifacts || shards.length > 0);
  const currentTab: DetailTab = activeTab || (showCasesTab ? 'cases' : 'logs');

  const tabs: Array<{ id: DetailTab; label: string; icon: typeof ListChecks; count?: number }> = [];
  if (showCasesTab) tabs.push({ id: 'cases', label: '执行结果', icon: ListChecks, count: cases.length });
  tabs.push({ id: 'logs', label: '实时日志', icon: Terminal, count: flatLogs.length });
  if (showTopologyTab) tabs.push({ id: 'topology', label: '多机拓扑', icon: Network, count: allocations.length });
  if (showShardsTab) tabs.push({ id: 'shards', label: '分片产物', icon: FileArchive, count: shards.length });
  tabs.push({ id: 'info', label: '任务快照', icon: Info });

  return (
    <div className="space-y-5">
      <div className="flex items-center gap-2 text-xs text-slate-500">
        <Link to="/tasks" className="inline-flex items-center gap-1 hover:text-indigo-600">
          <ArrowLeft className="h-3.5 w-3.5" />
          执行任务列表
        </Link>
        <span>/</span>
        <span className="font-mono text-slate-400">{task.id}</span>
      </div>

      {error && (
        <div className="rounded-xl bg-rose-50 px-4 py-3 text-sm text-rose-700 ring-1 ring-rose-200">{error}</div>
      )}

      {/* 顶部任务概览卡（严格依据冻结的 framework_snapshot.capabilities 渲染） */}
      <div className="rounded-2xl bg-white p-6 shadow-xs ring-1 ring-slate-200/90">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-2.5">
              <h1 className="text-xl font-semibold text-slate-900">{task.name}</h1>
              <StatusBadge status={task.status} />
              {task.result && task.status === 'completed' && <StatusBadge status={task.result} />}
              <span className="rounded-md bg-slate-100 px-2 py-0.5 text-xs font-medium text-slate-700">
                {task.framework_snapshot?.display_name || task.framework_name}
              </span>
              {task.parallelism > 1 && (
                <span className="rounded-md bg-emerald-50 px-2 py-0.5 text-xs font-medium text-emerald-700 ring-1 ring-emerald-200">
                  分布式并行 ×{task.parallelism}
                </span>
              )}
              {task.queue_state && task.queue_state !== 'none' && (
                <span className="rounded-md bg-indigo-50 px-2 py-0.5 font-mono text-xs text-indigo-700">
                  queue: {task.queue_state}
                </span>
              )}
            </div>
            <CapabilityBadges capabilities={caps} compact />
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {caps?.report_link && task.result_url && (
              <a
                href={task.result_url}
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1.5 rounded-lg bg-amber-500 px-3.5 py-2 text-xs font-semibold text-white shadow-xs hover:bg-amber-600"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                查看外部测试报告
              </a>
            )}
            {caps?.case_retry && !isRunning && failedOrErrorCount > 0 && (
              <button
                type="button"
                disabled={retrying}
                onClick={() => handleRetry([])}
                className="inline-flex items-center gap-1.5 rounded-lg bg-violet-600 px-3.5 py-2 text-xs font-semibold text-white shadow-xs hover:bg-violet-700 disabled:opacity-50"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                重跑失败/错误 ({failedOrErrorCount})
              </button>
            )}
            {isRunning && (
              <button
                type="button"
                onClick={handleCancel}
                className="inline-flex items-center gap-1.5 rounded-lg bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white shadow-xs hover:bg-rose-700"
              >
                <Ban className="h-3.5 w-3.5" />
                取消任务
              </button>
            )}
          </div>
        </div>

        {/* 能力驱动区：有 case_results 显示 4 项用例计数卡；否则显示 Core 摘要卡 */}
        {caps?.case_results ? (
          <div className="mt-5 grid grid-cols-2 gap-3 sm:grid-cols-5">
            {[
              { label: '总用例数', val: task.total_cases, cls: 'bg-slate-50 text-slate-900' },
              { label: '通过', val: task.passed_cases, cls: 'bg-emerald-50 text-emerald-700' },
              { label: '失败', val: task.failed_cases, cls: 'bg-rose-50 text-rose-700' },
              { label: '异常 / 超时', val: task.error_cases, cls: 'bg-red-50 text-red-700' },
              { label: '跳过', val: task.skipped_cases, cls: 'bg-amber-50 text-amber-700' },
            ].map((item) => (
              <div key={item.label} className={`rounded-xl px-4 py-3 ${item.cls}`}>
                <div className="text-[11px] font-medium opacity-75">{item.label}</div>
                <div className="mt-0.5 text-2xl font-bold tabular-nums">{item.val}</div>
              </div>
            ))}
          </div>
        ) : (
          <div className="mt-5 rounded-xl bg-slate-50 p-4 ring-1 ring-slate-200/70">
            <div className="flex items-center justify-between text-xs text-slate-500">
              <span>Core 执行摘要（该框架未启用用例级明细上报，已自动隐藏用例表并默认展示实时日志）</span>
              <span className="font-mono font-semibold text-slate-700">进度 {task.progress}%</span>
            </div>
            <div className="mt-1.5 text-sm font-medium text-slate-800">
              {task.summary || task.error_message || (isRunning ? '命令正在受控进程树中执行...' : '已按进程退出码完成收敛')}
            </div>
          </div>
        )}

        {task.error_message && caps?.case_results && (
          <div className="mt-4 rounded-lg bg-rose-50 px-3.5 py-2.5 text-xs text-rose-700 ring-1 ring-rose-200">
            错误信息：{task.error_message}
          </div>
        )}
      </div>

      {/* 动态能力 Tab 栏 */}
      <div className="border-b border-slate-200">
        <div className="flex flex-wrap gap-1">
          {tabs.map((tab) => {
            const Icon = tab.icon;
            const active = currentTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                data-tab={tab.id}
                onClick={() => setActiveTab(tab.id)}
                className={`inline-flex items-center gap-2 border-b-2 px-4 py-2.5 text-sm font-medium transition ${
                  active
                    ? 'border-indigo-600 text-indigo-600'
                    : 'border-transparent text-slate-500 hover:border-slate-300 hover:text-slate-800'
                }`}
              >
                <Icon className="h-4 w-4" />
                {tab.label}
                {tab.count !== undefined && (
                  <span className="rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-semibold text-slate-600 tabular-nums">
                    {tab.count}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Tab 1: 用例执行结果（仅 case_results 能力开启时渲染） */}
      {currentTab === 'cases' && showCasesTab && (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-1.5">
              {['all', 'passed', 'failed', 'error', 'skipped', 'running', 'pending'].map((st) => (
                <button
                  key={st}
                  type="button"
                  onClick={() => setCaseStatusFilter(st)}
                  className={`rounded-full px-3 py-1 text-xs font-medium ${
                    caseStatusFilter === st
                      ? 'bg-slate-900 text-white'
                      : 'bg-white text-slate-600 ring-1 ring-slate-200 hover:bg-slate-100'
                  }`}
                >
                  {st === 'all' ? '全部' : st}
                </button>
              ))}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {caps?.case_retry && selectedCaseKeys.length > 0 && (
                <button
                  type="button"
                  disabled={retrying}
                  onClick={() => handleRetry(selectedCaseKeys)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-violet-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-violet-700"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  重跑所选 ({selectedCaseKeys.length})
                </button>
              )}
              <div className="relative">
                <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-slate-400" />
                <input
                  type="text"
                  value={caseSearch}
                  onChange={(e) => setCaseSearch(e.target.value)}
                  placeholder="搜索用例名 / case_key / 机器"
                  className="w-60 rounded-lg border border-slate-300 bg-white py-1.5 pl-8 pr-3 text-xs focus:border-indigo-500 focus:outline-none"
                />
              </div>
            </div>
          </div>

          <div className="overflow-hidden rounded-xl bg-white shadow-xs ring-1 ring-slate-200/90">
            <table className="min-w-full divide-y divide-slate-200 text-left text-xs">
              <thead className="bg-slate-50 font-semibold uppercase tracking-wide text-slate-500">
                <tr>
                  {caps?.case_retry && <th className="w-10 px-4 py-3" />}
                  <th className="w-8 px-2 py-3" />
                  <th className="px-4 py-3">用例标识 (display_name / case_key)</th>
                  <th className="px-4 py-3">状态</th>
                  <th className="px-4 py-3">执行机</th>
                  <th className="px-4 py-3">耗时</th>
                  <th className="px-4 py-3">尝试</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {filteredCases.length === 0 ? (
                  <tr>
                    <td colSpan={7} className="px-4 py-10 text-center text-slate-400">
                      暂无匹配的用例明细
                    </td>
                  </tr>
                ) : (
                  filteredCases.map((c) => {
                    const hasDetail = Boolean(c.error_message || c.stack_trace || c.output);
                    const expanded = Boolean(expandedCaseIds[c.case_id]);
                    const checked = selectedCaseKeys.includes(c.case_key);
                    return (
                      <Fragment key={c.case_id}>
                        <tr className="hover:bg-slate-50/80">
                          {caps?.case_retry && (
                            <td className="px-4 py-3">
                              <input
                                type="checkbox"
                                checked={checked}
                                onChange={() => toggleSelectCase(c.case_key)}
                                className="h-3.5 w-3.5 rounded border-slate-300 text-indigo-600"
                              />
                            </td>
                          )}
                          <td className="px-2 py-3">
                            {hasDetail && (
                              <button
                                type="button"
                                onClick={() =>
                                  setExpandedCaseIds((prev) => ({ ...prev, [c.case_id]: !prev[c.case_id] }))
                                }
                                className="text-slate-400 hover:text-slate-700"
                              >
                                {expanded ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
                              </button>
                            )}
                          </td>
                          <td className="px-4 py-3">
                            <div className="font-medium text-slate-900">{c.display_name || c.case_key}</div>
                            <div className="mt-0.5 font-mono text-[11px] text-slate-400">{c.case_key}</div>
                            {c.error_type && (
                              <span className="mt-1 inline-block rounded bg-rose-50 px-1.5 py-0.5 font-mono text-[10px] text-rose-700">
                                {c.error_type}
                              </span>
                            )}
                          </td>
                          <td className="px-4 py-3">
                            <StatusBadge status={c.status} />
                          </td>
                          <td className="px-4 py-3 font-mono text-slate-600">{c.machine_code || '-'}</td>
                          <td className="px-4 py-3 font-mono text-slate-600">{formatDurationSecs(c.execution_time)}</td>
                          <td className="px-4 py-3 font-mono text-slate-500">#{c.attempt || 1}</td>
                        </tr>
                        {expanded && hasDetail && (
                          <tr className="bg-slate-50/90">
                            <td colSpan={caps?.case_retry ? 7 : 6} className="px-6 py-3">
                              {c.error_message && (
                                <div className="mb-2 rounded-lg bg-rose-50 p-3 font-mono text-xs text-rose-800 whitespace-pre-wrap">
                                  {c.error_message}
                                </div>
                              )}
                              {c.stack_trace && (
                                <pre className="max-h-72 overflow-auto rounded-lg bg-slate-900 p-3 text-[11px] leading-relaxed text-slate-100">
                                  {c.stack_trace}
                                </pre>
                              )}
                            </td>
                          </tr>
                        )}
                      </Fragment>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {/* Tab 2: 实时日志（Core 必备能力） */}
      {currentTab === 'logs' && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2">
              <span className="text-xs font-medium text-slate-600">机器过滤：</span>
              <select
                value={logMachineFilter}
                onChange={(e) => setLogMachineFilter(e.target.value)}
                className="rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 font-mono text-xs"
              >
                <option value="all">全部机器 ({logMachines.length})</option>
                {logMachines.map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
            </div>
            <div className="relative">
              <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-slate-400" />
              <input
                type="text"
                value={logSearch}
                onChange={(e) => setLogSearch(e.target.value)}
                placeholder="筛选日志关键字"
                className="w-60 rounded-lg border border-slate-300 bg-white py-1.5 pl-8 pr-3 text-xs"
              />
            </div>
          </div>

          <div className="max-h-[560px] overflow-auto rounded-xl bg-slate-950 p-4 font-mono text-xs leading-relaxed text-slate-100 shadow-inner">
            {flatLogs.length === 0 ? (
              <div className="py-10 text-center text-slate-500">
                {isRunning ? '正在等待 PZAgent 上报实时日志流...' : '暂无日志输出'}
              </div>
            ) : (
              flatLogs.map((row) => (
                <div key={row.key} className="flex gap-3 whitespace-pre-wrap break-all hover:bg-slate-900/70">
                  <span className="shrink-0 select-none text-slate-600">[{row.machine}]</span>
                  <span className={row.stream === 'stderr' ? 'text-amber-300' : 'text-slate-100'}>
                    {row.content}
                  </span>
                </div>
              ))
            )}
            <div ref={logEndRef} />
          </div>
        </div>
      )}

      {/* Tab 3: 多机执行拓扑 */}
      {currentTab === 'topology' && showTopologyTab && (
        <div className="overflow-hidden rounded-xl bg-white shadow-xs ring-1 ring-slate-200/90">
          <table className="min-w-full divide-y divide-slate-200 text-left text-xs">
            <thead className="bg-slate-50 font-semibold uppercase tracking-wide text-slate-500">
              <tr>
                <th className="px-4 py-3">执行机</th>
                <th className="px-4 py-3">角色</th>
                <th className="px-4 py-3">租约状态</th>
                <th className="px-4 py-3">已完成批次数</th>
                <th className="px-4 py-3">分配时间</th>
                <th className="px-4 py-3">释放时间</th>
                <th className="px-4 py-3">备注 / 失败原因</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {allocations.length === 0 ? (
                <tr>
                  <td colSpan={7} className="px-4 py-10 text-center text-slate-400">
                    尚未分配执行机
                  </td>
                </tr>
              ) : (
                allocations.map((a) => (
                  <tr key={a.id} className="hover:bg-slate-50">
                    <td className="px-4 py-3 font-mono font-medium text-slate-900">{a.machine_code}</td>
                    <td className="px-4 py-3">
                      <span className="rounded bg-slate-100 px-2 py-0.5 font-mono text-[11px] text-slate-700">
                        {a.role}
                      </span>
                    </td>
                    <td className="px-4 py-3">
                      <StatusBadge status={a.status} />
                    </td>
                    <td className="px-4 py-3 font-mono font-semibold text-indigo-700">{a.batches_completed}</td>
                    <td className="px-4 py-3 text-slate-500 tabular-nums">{formatTime(a.allocated_at)}</td>
                    <td className="px-4 py-3 text-slate-500 tabular-nums">{formatTime(a.released_at)}</td>
                    <td className="px-4 py-3 text-rose-600">{a.failure_reason || '-'}</td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      )}

      {/* Tab 4: 分片产物（shard_artifacts） */}
      {currentTab === 'shards' && showShardsTab && (
        <div className="overflow-hidden rounded-xl bg-white shadow-xs ring-1 ring-slate-200/90">
          <table className="min-w-full divide-y divide-slate-200 text-left text-xs">
            <thead className="bg-slate-50 font-semibold uppercase tracking-wide text-slate-500">
              <tr>
                <th className="px-4 py-3">分片文件名</th>
                <th className="px-4 py-3">产物类型 (kind)</th>
                <th className="px-4 py-3">来源机器</th>
                <th className="px-4 py-3">大小</th>
                <th className="px-4 py-3">SHA-256</th>
                <th className="px-4 py-3 text-right">下载</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {shards.length === 0 ? (
                <tr>
                  <td colSpan={6} className="px-4 py-10 text-center text-slate-400">
                    暂无已上传的分片产物
                  </td>
                </tr>
              ) : (
                shards.map((sh) => (
                  <tr key={sh.shard_id} className="hover:bg-slate-50">
                    <td className="px-4 py-3 font-mono font-medium text-slate-900">{sh.shard_name}</td>
                    <td className="px-4 py-3">
                      <span className="rounded bg-indigo-50 px-2 py-0.5 font-mono text-[11px] text-indigo-700">
                        {sh.kind}
                      </span>
                    </td>
                    <td className="px-4 py-3 font-mono text-slate-600">{sh.machine_code || '-'}</td>
                    <td className="px-4 py-3 font-mono text-slate-600">{formatBytes(sh.size_bytes)}</td>
                    <td className="px-4 py-3 font-mono text-slate-400" title={sh.sha256 || ''}>
                      {sh.sha256 ? sh.sha256.slice(0, 12) : '-'}
                    </td>
                    <td className="px-4 py-3 text-right">
                      <a
                        href={api.shardDownloadURL(task.id, sh.shard_id)}
                        className="inline-flex items-center gap-1 rounded-md bg-indigo-50 px-2.5 py-1 font-medium text-indigo-700 hover:bg-indigo-100"
                      >
                        <Download className="h-3.5 w-3.5" />
                        下载
                      </a>
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      )}

      {/* Tab 5: 任务冻结快照 */}
      {currentTab === 'info' && (
        <div className="grid gap-4 md:grid-cols-2">
          <div className="rounded-xl bg-white p-5 shadow-xs ring-1 ring-slate-200/90">
            <h3 className="text-sm font-semibold text-slate-900">任务元数据</h3>
            <dl className="mt-3 space-y-2 text-xs">
              {[
                ['任务 ID', task.id],
                ['项目 ID', task.project_id],
                ['框架标识', `${task.framework_snapshot?.display_name} (${task.framework_name})`],
                ['执行模式', `${task.execution_mode} (parallelism=${task.parallelism})`],
                ['队列状态', task.queue_state],
                ['总超时限制', `${task.timeout_seconds}s`],
                ['创建时间', formatTime(task.created_at)],
                ['开始时间', formatTime(task.started_at)],
                ['完成时间', formatTime(task.completed_at)],
              ].map(([k, v]) => (
                <div key={k} className="flex justify-between gap-4 border-b border-slate-100 pb-1.5">
                  <dt className="text-slate-500">{k}</dt>
                  <dd className="font-mono text-slate-800">{v}</dd>
                </div>
              ))}
            </dl>
          </div>
          <div className="rounded-xl bg-white p-5 shadow-xs ring-1 ring-slate-200/90">
            <h3 className="text-sm font-semibold text-slate-900">冻结框架能力快照 & 运行参数</h3>
            <pre className="mt-3 max-h-72 overflow-auto rounded-lg bg-slate-900 p-3.5 text-[11px] text-slate-100">
              {JSON.stringify(
                {
                  framework_snapshot: task.framework_snapshot,
                  params: task.params || {},
                  retry_targets: task.retry_targets || [],
                },
                null,
                2,
              )}
            </pre>
          </div>
        </div>
      )}
    </div>
  );
}
