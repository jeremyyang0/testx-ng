import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { Cpu, HardDrive, MemoryStick, Monitor, RefreshCw, Server } from 'lucide-react';
import { api } from '../api/client';
import type { Machine } from '../api/types';
import { StatusBadge, formatRelativeTime } from '../components/Badges';

function ResourceBar({ label, value, icon: Icon }: { label: string; value?: number; icon: typeof Cpu }) {
  const pct = value !== undefined && Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : null;
  const barColor =
    pct === null ? 'bg-slate-300' : pct > 85 ? 'bg-rose-500' : pct > 65 ? 'bg-amber-500' : 'bg-indigo-500';
  return (
    <div className="space-y-1">
      <div className="flex items-center justify-between text-[11px] text-slate-500">
        <span className="flex items-center gap-1">
          <Icon className="h-3 w-3" />
          {label}
        </span>
        <span className="font-mono font-medium text-slate-700">
          {pct !== null ? `${pct.toFixed(1)}%` : '-'}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-slate-100">
        <div className={`h-full transition-all ${barColor}`} style={{ width: `${pct ?? 0}%` }} />
      </div>
    </div>
  );
}

export function MachinesPage() {
  const [machines, setMachines] = useState<Machine[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');

  const load = async () => {
    try {
      const list = await api.listMachines();
      setMachines(list);
      setError('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载机器池失败');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 3000);
    return () => window.clearInterval(timer);
  }, []);

  const onlineCount = machines.filter((m) => m.agent_status === 'online').length;
  const idleCount = machines.filter((m) => m.agent_status === 'online' && m.execution_status === 'idle').length;
  const busyCount = machines.filter((m) => m.agent_status === 'online' && m.execution_status !== 'idle').length;

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-xl font-semibold text-slate-900">统一机器资源池</h1>
          <p className="mt-1 text-sm text-slate-500">
            Rust `pzagent` 纯单机桥接节点实时心跳与占用状态（无静态框架或主从角色绑定，每 3 秒自动刷新）
          </p>
        </div>
        <button
          type="button"
          onClick={load}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3.5 py-2 text-sm font-medium text-slate-700 hover:bg-slate-50"
        >
          <RefreshCw className="h-4 w-4" />
          刷新
        </button>
      </div>

      <div className="grid grid-cols-2 gap-4 sm:grid-cols-4">
        {[
          { label: '已注册机器', val: machines.length, tone: 'text-slate-900' },
          { label: '在线节点', val: onlineCount, tone: 'text-emerald-700' },
          { label: '当前空闲可派发', val: idleCount, tone: 'text-indigo-700' },
          { label: '正在执行任务', val: busyCount, tone: 'text-blue-700' },
        ].map((kpi) => (
          <div key={kpi.label} className="rounded-xl bg-white p-4 shadow-xs ring-1 ring-slate-200/80">
            <div className="text-xs font-medium text-slate-500">{kpi.label}</div>
            <div className={`mt-1 text-2xl font-bold tabular-nums ${kpi.tone}`}>{kpi.val}</div>
          </div>
        ))}
      </div>

      {error && (
        <div className="rounded-xl bg-rose-50 px-4 py-3 text-sm text-rose-700 ring-1 ring-rose-200">{error}</div>
      )}

      {loading ? (
        <div className="rounded-xl bg-white p-10 text-center text-sm text-slate-400 ring-1 ring-slate-200">
          正在加载机器资源池...
        </div>
      ) : machines.length === 0 ? (
        <div className="rounded-xl bg-white p-12 text-center ring-1 ring-slate-200">
          <Server className="mx-auto h-10 w-10 text-slate-300" />
          <div className="mt-3 text-sm font-medium text-slate-700">暂无已注册的 PZAgent 节点</div>
          <p className="mt-1 text-xs text-slate-500">
            启动 <code className="rounded bg-slate-100 px-1.5 py-0.5">pzagent run</code> 后将自动向平台注册上线
          </p>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {machines.map((m) => (
            <div
              key={m.machine_code}
              className="flex flex-col justify-between rounded-xl bg-white p-5 shadow-xs ring-1 ring-slate-200/90"
            >
              <div>
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <div className="font-mono text-sm font-semibold text-slate-900">{m.machine_code}</div>
                    <div className="mt-0.5 text-xs text-slate-500">
                      {m.hostname} · {m.advertise_host}:{m.api_port}
                    </div>
                  </div>
                  <div className="flex flex-col items-end gap-1">
                    <StatusBadge status={m.agent_status} />
                    <StatusBadge status={m.execution_status} />
                  </div>
                </div>

                <div className="mt-3 flex flex-wrap gap-1.5 text-[11px] text-slate-600">
                  <span className="rounded bg-slate-100 px-2 py-0.5 font-medium">
                    {m.os_type} / {m.arch}
                  </span>
                  <span className="rounded bg-slate-100 px-2 py-0.5 font-mono">agent {m.agent_version}</span>
                  <span
                    className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${
                      m.screen_available ? 'bg-emerald-50 text-emerald-700' : 'bg-amber-50 text-amber-700'
                    }`}
                    title={m.screen_reason || ''}
                  >
                    <Monitor className="h-3 w-3" />
                    {m.screen_available ? '桌面可用' : '无桌面'}
                  </span>
                </div>

                <div className="mt-4 space-y-2.5">
                  <ResourceBar label="CPU" value={m.resources?.cpu_percent} icon={Cpu} />
                  <ResourceBar label="内存" value={m.resources?.memory_percent} icon={MemoryStick} />
                  <ResourceBar label="磁盘" value={m.resources?.disk_percent} icon={HardDrive} />
                </div>
              </div>

              <div className="mt-4 flex items-center justify-between border-t border-slate-100 pt-3 text-xs text-slate-500">
                <span>心跳：{formatRelativeTime(m.last_heartbeat_at)}</span>
                {m.current_task_id ? (
                  <Link
                    to={`/tasks/${m.current_task_id}`}
                    className="font-medium text-indigo-600 hover:text-indigo-800 hover:underline"
                  >
                    查看当前任务 →
                  </Link>
                ) : (
                  <span className="text-slate-400">待命</span>
                )}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
