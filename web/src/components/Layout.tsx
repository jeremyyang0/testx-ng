import { useEffect, useState } from 'react';
import { NavLink, Outlet } from 'react-router-dom';
import {
  Activity,
  Blocks,
  Cpu,
  ExternalLink,
  FolderGit2,
  ListChecks,
  Server,
} from 'lucide-react';
import { api } from '../api/client';
import { isTerminalTaskStatus } from '../api/types';

interface NavCounts {
  frameworks: number;
  projects: number;
  onlineMachines: number;
  totalMachines: number;
  runningTasks: number;
  totalTasks: number;
}

export function Layout() {
  const [counts, setCounts] = useState<NavCounts>({
    frameworks: 0,
    projects: 0,
    onlineMachines: 0,
    totalMachines: 0,
    runningTasks: 0,
    totalTasks: 0,
  });
  const [backendOk, setBackendOk] = useState<boolean>(true);

  useEffect(() => {
    let alive = true;
    const poll = async () => {
      try {
        const [fws, projs, machines, tasks] = await Promise.all([
          api.listFrameworks(),
          api.listProjects(),
          api.listMachines(),
          api.listTasks(),
        ]);
        if (!alive) return;
        setBackendOk(true);
        setCounts({
          frameworks: fws.length,
          projects: projs.length,
          onlineMachines: machines.filter((m) => m.agent_status === 'online').length,
          totalMachines: machines.length,
          runningTasks: tasks.filter((t) => !isTerminalTaskStatus(t.status)).length,
          totalTasks: tasks.length,
        });
      } catch {
        if (alive) setBackendOk(false);
      }
    };
    poll();
    const timer = window.setInterval(poll, 4000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  const navItems = [
    {
      to: '/tasks',
      label: '执行任务',
      icon: ListChecks,
      badge: counts.runningTasks > 0 ? `${counts.runningTasks} 运行` : String(counts.totalTasks),
      pulse: counts.runningTasks > 0,
    },
    {
      to: '/frameworks',
      label: '框架中心',
      icon: Blocks,
      badge: String(counts.frameworks),
    },
    {
      to: '/projects',
      label: '项目管理',
      icon: FolderGit2,
      badge: String(counts.projects),
    },
    {
      to: '/machines',
      label: '机器资源池',
      icon: Server,
      badge: `${counts.onlineMachines}/${counts.totalMachines}`,
    },
  ];

  return (
    <div className="flex min-h-screen bg-slate-50 text-slate-900">
      <aside className="flex w-64 shrink-0 flex-col border-r border-slate-800 bg-slate-900 text-slate-200">
        <div className="flex items-center gap-3 border-b border-slate-800 px-5 py-4">
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-indigo-500 text-white shadow-sm">
            <Cpu className="h-5 w-5" />
          </div>
          <div>
            <div className="flex items-center gap-2 text-sm font-semibold tracking-tight text-white">
              TestX NG
              <span className="rounded bg-indigo-500/20 px-1.5 py-0.5 text-[10px] font-medium text-indigo-300">
                v1.2
              </span>
            </div>
            <div className="text-[11px] text-slate-400">Open Run 能力驱动执行内核</div>
          </div>
        </div>

        <nav className="flex-1 space-y-1 px-3 py-4">
          {navItems.map((item) => {
            const Icon = item.icon;
            return (
              <NavLink
                key={item.to}
                to={item.to}
                className={({ isActive }) =>
                  `group flex items-center justify-between rounded-lg px-3 py-2.5 text-sm font-medium transition-colors ${
                    isActive
                      ? 'bg-indigo-600 text-white shadow-sm'
                      : 'text-slate-300 hover:bg-slate-800 hover:text-white'
                  }`
                }
              >
                <span className="flex items-center gap-2.5">
                  <Icon className="h-4 w-4 opacity-90" />
                  {item.label}
                </span>
                <span
                  className={`rounded-full px-2 py-0.5 text-[11px] font-medium tabular-nums ${
                    item.pulse
                      ? 'bg-emerald-500/20 text-emerald-300'
                      : 'bg-slate-800/80 text-slate-400 group-hover:text-slate-200'
                  }`}
                >
                  {item.badge}
                </span>
              </NavLink>
            );
          })}
        </nav>

        <div className="space-y-2 border-t border-slate-800 p-4 text-xs">
          <div className="flex items-center justify-between text-slate-400">
            <span className="flex items-center gap-1.5">
              <Activity className="h-3.5 w-3.5" />
              Go 执行内核
            </span>
            <span className={backendOk ? 'text-emerald-400' : 'text-rose-400'}>
              {backendOk ? '已连接' : '离线'}
            </span>
          </div>
          <a
            href="/docs"
            target="_blank"
            rel="noreferrer"
            className="flex items-center justify-between rounded-md bg-slate-800 px-3 py-2 text-slate-300 transition hover:bg-slate-700 hover:text-white"
          >
            <span>OpenAPI 3.1 实时文档</span>
            <ExternalLink className="h-3.5 w-3.5" />
          </a>
        </div>
      </aside>

      <main className="flex-1 overflow-x-hidden">
        <div className="mx-auto max-w-7xl px-6 py-6">
          <Outlet />
        </div>
      </main>
    </div>
  );
}
