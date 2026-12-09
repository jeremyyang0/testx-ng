import type { FrameworkCapabilities, Task } from '../api/types';

export interface CapabilityDef {
  key: keyof FrameworkCapabilities;
  label: string;
  short: string;
  desc: string;
  color: string;
}

export const CAPABILITY_DEFS: CapabilityDef[] = [
  {
    key: 'case_results',
    label: '用例级明细',
    short: '用例明细',
    desc: '上报单条用例状态与耗时，驱动计数条与结果表',
    color: 'bg-sky-50 text-sky-700 ring-sky-200',
  },
  {
    key: 'case_retry',
    label: '选中/失败重跑',
    short: '用例重跑',
    desc: '开启多选重跑与失败用例免收集重跑（依赖用例明细）',
    color: 'bg-violet-50 text-violet-700 ring-violet-200',
  },
  {
    key: 'report_link',
    label: '外部报告外链',
    short: '报告外链',
    desc: '展示框架上报的外部 HTML 报告链接按钮',
    color: 'bg-amber-50 text-amber-700 ring-amber-200',
  },
  {
    key: 'case_queue_distributed',
    label: '平台原生 xrun 分布式',
    short: '原生 xrun',
    desc: '由平台统一管理用例队列、动态抢占、看门狗与抗崩溃续跑',
    color: 'bg-emerald-50 text-emerald-700 ring-emerald-200',
  },
  {
    key: 'shard_artifacts',
    label: '多机分片产物',
    short: '分片产物',
    desc: '支持多机上传 Playwright blob / Allure / 覆盖率分片并下载聚合',
    color: 'bg-indigo-50 text-indigo-700 ring-indigo-200',
  },
  {
    key: 'custom_coordinator',
    label: '自定义协调分布式',
    short: '自协调',
    desc: '预留给自建 Master/Worker 通信的非队列型分布式框架',
    color: 'bg-slate-100 text-slate-700 ring-slate-200',
  },
];

export function CapabilityBadges({
  capabilities,
  compact = false,
}: {
  capabilities?: Partial<FrameworkCapabilities>;
  compact?: boolean;
}) {
  const enabled = CAPABILITY_DEFS.filter((d) => Boolean(capabilities?.[d.key]));
  if (enabled.length === 0) {
    return (
      <span className="inline-flex items-center rounded-md bg-slate-100 px-2 py-0.5 text-xs font-medium text-slate-600 ring-1 ring-inset ring-slate-200">
        Core 零插件（仅日志 + 退出码）
      </span>
    );
  }
  return (
    <div className="flex flex-wrap gap-1.5">
      {enabled.map((def) => (
        <span
          key={def.key}
          title={def.desc}
          className={`inline-flex items-center rounded-md px-2 py-0.5 text-xs font-medium ring-1 ring-inset ${def.color}`}
        >
          {compact ? def.short : def.label}
        </span>
      ))}
    </div>
  );
}

const STATUS_STYLES: Record<string, { label: string; cls: string; dot: string }> = {
  queued: { label: '排队中', cls: 'bg-slate-100 text-slate-700 ring-slate-200', dot: 'bg-slate-400' },
  preparing: { label: '准备中', cls: 'bg-sky-50 text-sky-700 ring-sky-200', dot: 'bg-sky-500 animate-pulse' },
  collecting: { label: '收集用例', cls: 'bg-indigo-50 text-indigo-700 ring-indigo-200', dot: 'bg-indigo-500 animate-pulse' },
  running: { label: '执行中', cls: 'bg-blue-50 text-blue-700 ring-blue-200', dot: 'bg-blue-500 animate-pulse' },
  aggregating: { label: '聚合报告', cls: 'bg-violet-50 text-violet-700 ring-violet-200', dot: 'bg-violet-500 animate-pulse' },
  completed: { label: '已完成', cls: 'bg-emerald-50 text-emerald-700 ring-emerald-200', dot: 'bg-emerald-500' },
  passed: { label: '通过', cls: 'bg-emerald-50 text-emerald-700 ring-emerald-200', dot: 'bg-emerald-500' },
  failed: { label: '失败', cls: 'bg-rose-50 text-rose-700 ring-rose-200', dot: 'bg-rose-500' },
  error: { label: '异常', cls: 'bg-red-50 text-red-700 ring-red-200', dot: 'bg-red-600' },
  skipped: { label: '跳过', cls: 'bg-amber-50 text-amber-700 ring-amber-200', dot: 'bg-amber-400' },
  pending: { label: '待执行', cls: 'bg-slate-100 text-slate-600 ring-slate-200', dot: 'bg-slate-400' },
  cancelled: { label: '已取消', cls: 'bg-zinc-100 text-zinc-600 ring-zinc-300', dot: 'bg-zinc-400' },
  timeout: { label: '超时', cls: 'bg-orange-50 text-orange-700 ring-orange-200', dot: 'bg-orange-500' },
  online: { label: '在线', cls: 'bg-emerald-50 text-emerald-700 ring-emerald-200', dot: 'bg-emerald-500' },
  offline: { label: '离线', cls: 'bg-slate-100 text-slate-500 ring-slate-200', dot: 'bg-slate-400' },
  idle: { label: '空闲', cls: 'bg-emerald-50 text-emerald-700 ring-emerald-200', dot: 'bg-emerald-500' },
  allocated: { label: '已分配', cls: 'bg-sky-50 text-sky-700 ring-sky-200', dot: 'bg-sky-500' },
  releasing: { label: '释放中', cls: 'bg-amber-50 text-amber-700 ring-amber-200', dot: 'bg-amber-500' },
  released: { label: '已释放', cls: 'bg-slate-100 text-slate-600 ring-slate-200', dot: 'bg-slate-400' },
};

export function StatusBadge({ status, text }: { status: string; text?: string }) {
  const s = STATUS_STYLES[status] || {
    label: status || '未知',
    cls: 'bg-slate-100 text-slate-600 ring-slate-200',
    dot: 'bg-slate-400',
  };
  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium ring-1 ring-inset ${s.cls}`}>
      <span className={`h-1.5 w-1.5 rounded-full ${s.dot}`} />
      {text || s.label}
    </span>
  );
}

export function CaseSummaryBar({ task }: { task: Task }) {
  const total = task.total_cases || 0;
  if (total <= 0) {
    return <span className="text-xs text-slate-400">等待收集/上报</span>;
  }
  const pPass = (task.passed_cases / total) * 100;
  const pFail = (task.failed_cases / total) * 100;
  const pErr = (task.error_cases / total) * 100;
  const pSkip = (task.skipped_cases / total) * 100;

  return (
    <div className="min-w-[170px] space-y-1">
      <div className="flex h-2 w-full overflow-hidden rounded-full bg-slate-200">
        {pPass > 0 && <div style={{ width: `${pPass}%` }} className="bg-emerald-500" />}
        {pFail > 0 && <div style={{ width: `${pFail}%` }} className="bg-rose-500" />}
        {pErr > 0 && <div style={{ width: `${pErr}%` }} className="bg-red-600" />}
        {pSkip > 0 && <div style={{ width: `${pSkip}%` }} className="bg-amber-400" />}
      </div>
      <div className="flex flex-wrap items-center gap-x-2 text-[11px] font-medium tabular-nums">
        <span className="text-slate-600">总 {total}</span>
        <span className="text-emerald-700">通 {task.passed_cases}</span>
        {task.failed_cases > 0 && <span className="text-rose-700">败 {task.failed_cases}</span>}
        {task.error_cases > 0 && <span className="text-red-700">错 {task.error_cases}</span>}
        {task.skipped_cases > 0 && <span className="text-amber-700">跳 {task.skipped_cases}</span>}
      </div>
    </div>
  );
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function formatDurationSecs(secs?: number): string {
  if (secs === undefined || secs === null || Number.isNaN(secs)) return '-';
  if (secs < 1) return `${Math.round(secs * 1000)}ms`;
  if (secs < 60) return `${secs.toFixed(2)}s`;
  const m = Math.floor(secs / 60);
  const s = (secs % 60).toFixed(1);
  return `${m}m ${s}s`;
}

export function formatTime(iso?: string): string {
  if (!iso) return '-';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', { hour12: false });
}

export function formatRelativeTime(iso?: string): string {
  if (!iso) return '-';
  const ms = Date.now() - new Date(iso).getTime();
  if (Number.isNaN(ms)) return iso;
  const secs = Math.max(0, Math.floor(ms / 1000));
  if (secs < 5) return '刚刚';
  if (secs < 60) return `${secs}秒前`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}分钟前`;
  return `${Math.floor(mins / 60)}小时前`;
}
