import { useEffect, useMemo, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { Ban, ExternalLink, Layers, Play, RefreshCw } from 'lucide-react';
import { api } from '../api/client';
import { isTerminalTaskStatus, type Framework, type Project, type Task } from '../api/types';
import { CaseSummaryBar, StatusBadge, formatTime } from '../components/Badges';
import { CreateTaskModal } from '../components/CreateTaskModal';

type FilterKind = 'all' | 'active' | 'completed' | 'failed';

export function TasksPage() {
  const navigate = useNavigate();
  const [tasks, setTasks] = useState<Task[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [frameworks, setFrameworks] = useState<Framework[]>([]);
  const [filter, setFilter] = useState<FilterKind>('all');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [modalOpen, setModalOpen] = useState(false);

  const load = async () => {
    try {
      const [tList, pList, fList] = await Promise.all([
        api.listTasks(),
        api.listProjects(),
        api.listFrameworks(),
      ]);
      setTasks(tList);
      setProjects(pList);
      setFrameworks(fList);
      setError('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载任务列表失败');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 3000);
    return () => window.clearInterval(timer);
  }, []);

  const projectById = useMemo(
    () => Object.fromEntries(projects.map((p) => [p.id, p])),
    [projects],
  );

  const filtered = useMemo(() => {
    return tasks.filter((t) => {
      if (filter === 'active') return !isTerminalTaskStatus(t.status);
      if (filter === 'completed') return t.status === 'completed' && t.result === 'passed';
      if (filter === 'failed') {
        return ['failed', 'error', 'timeout'].includes(t.status) || t.result === 'failed' || t.result === 'error';
      }
      return true;
    });
  }, [tasks, filter]);

  const handleCancel = async (taskId: string) => {
    try {
      await api.cancelTask(taskId, '任务列表页人工取消');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '取消失败');
    }
  };

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-xl font-semibold text-slate-900">测试执行任务</h1>
          <p className="mt-1 text-sm text-slate-500">
            按任务冻结的框架能力快照动态展示结果：开启 <code className="text-xs">case_results</code> 显示用例进度条，无用例上报框架显示状态与摘要
          </p>
        </div>
        <div className="flex items-center gap-2.5">
          <button
            type="button"
            onClick={load}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3.5 py-2 text-sm font-medium text-slate-700 hover:bg-slate-50"
          >
            <RefreshCw className="h-4 w-4" />
            刷新
          </button>
          <button
            type="button"
            disabled={projects.length === 0}
            onClick={() => setModalOpen(true)}
            className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white shadow-xs hover:bg-indigo-700 disabled:opacity-50"
          >
            <Play className="h-4 w-4" />
            新建执行
          </button>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        {(
          [
            ['all', `全部 (${tasks.length})`],
            ['active', `进行中 (${tasks.filter((t) => !isTerminalTaskStatus(t.status)).length})`],
            ['completed', '通过'],
            ['failed', '失败 / 异常'],
          ] as [FilterKind, string][]
        ).map(([k, label]) => (
          <button
            key={k}
            type="button"
            onClick={() => setFilter(k)}
            className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
              filter === k
                ? 'bg-slate-900 text-white'
                : 'bg-white text-slate-600 ring-1 ring-slate-200 hover:bg-slate-100'
            }`}
          >
            {label}
          </button>
        ))}
      </div>

      {error && (
        <div className="rounded-xl bg-rose-50 px-4 py-3 text-sm text-rose-700 ring-1 ring-rose-200">{error}</div>
      )}

      {loading ? (
        <div className="rounded-xl bg-white p-10 text-center text-sm text-slate-400 ring-1 ring-slate-200">
          正在加载执行任务...
        </div>
      ) : filtered.length === 0 ? (
        <div className="rounded-xl bg-white p-12 text-center ring-1 ring-slate-200">
          <Layers className="mx-auto h-10 w-10 text-slate-300" />
          <div className="mt-3 text-sm font-medium text-slate-700">当前暂无匹配的执行任务</div>
          <p className="mt-1 text-xs text-slate-500">
            {projects.length === 0
              ? '请先在「框架中心」注册框架并在「项目管理」创建项目'
              : '点击右上角「新建执行」触发一次测试任务'}
          </p>
        </div>
      ) : (
        <div className="overflow-hidden rounded-xl bg-white shadow-xs ring-1 ring-slate-200/90">
          <div className="overflow-x-auto">
            <table className="min-w-full divide-y divide-slate-200 text-left text-sm">
              <thead className="bg-slate-50 text-xs font-semibold uppercase tracking-wide text-slate-500">
                <tr>
                  <th className="px-5 py-3">任务名称 / 项目</th>
                  <th className="px-4 py-3">框架与模式</th>
                  <th className="px-4 py-3">状态</th>
                  <th className="px-4 py-3">执行结果（能力驱动）</th>
                  <th className="px-4 py-3">创建时间</th>
                  <th className="px-5 py-3 text-right">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {filtered.map((task) => {
                  const caps = task.framework_snapshot?.capabilities;
                  const active = !isTerminalTaskStatus(task.status);
                  const proj = projectById[task.project_id];
                  return (
                    <tr key={task.id} className="hover:bg-slate-50/80">
                      <td className="px-5 py-3.5">
                        <Link
                          to={`/tasks/${task.id}`}
                          className="font-medium text-slate-900 hover:text-indigo-600 hover:underline"
                        >
                          {task.name}
                        </Link>
                        <div className="mt-0.5 flex items-center gap-2 text-xs text-slate-500">
                          <span>{proj?.name || task.project_id.slice(0, 8)}</span>
                          {task.retry_targets && task.retry_targets.length > 0 && (
                            <span className="rounded bg-violet-50 px-1.5 py-0.5 text-[10px] font-medium text-violet-700">
                              重跑 {task.retry_targets.length} 条
                            </span>
                          )}
                        </div>
                      </td>
                      <td className="px-4 py-3.5">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="rounded-md bg-slate-100 px-2 py-0.5 text-xs font-medium text-slate-700">
                            {task.framework_snapshot?.display_name || task.framework_name}
                          </span>
                          <span className="rounded-md bg-indigo-50 px-2 py-0.5 text-xs font-medium text-indigo-700">
                            {task.parallelism > 1 ? `分布式 ×${task.parallelism}` : '单机'}
                          </span>
                        </div>
                      </td>
                      <td className="px-4 py-3.5">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <StatusBadge status={task.status} />
                          {task.result && task.status === 'completed' && (
                            <StatusBadge status={task.result} />
                          )}
                        </div>
                      </td>
                      <td className="px-4 py-3.5">
                        {caps?.case_results ? (
                          <CaseSummaryBar task={task} />
                        ) : (
                          <div className="max-w-xs truncate text-xs text-slate-600" title={task.summary || task.error_message || ''}>
                            {task.summary || task.error_message || (active ? `进度 ${task.progress}%` : '退出码兜底收敛')}
                          </div>
                        )}
                      </td>
                      <td className="px-4 py-3.5 text-xs text-slate-500 tabular-nums">
                        {formatTime(task.created_at)}
                      </td>
                      <td className="px-5 py-3.5 text-right">
                        <div className="inline-flex items-center gap-2">
                          {caps?.report_link && task.result_url && (
                            <a
                              href={task.result_url}
                              target="_blank"
                              rel="noreferrer"
                              title="打开外部测试报告"
                              className="rounded-md p-1.5 text-amber-600 hover:bg-amber-50"
                            >
                              <ExternalLink className="h-4 w-4" />
                            </a>
                          )}
                          {active && (
                            <button
                              type="button"
                              onClick={() => handleCancel(task.id)}
                              className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-rose-600 hover:bg-rose-50"
                            >
                              <Ban className="h-3.5 w-3.5" />
                              取消
                            </button>
                          )}
                          <Link
                            to={`/tasks/${task.id}`}
                            className="rounded-md bg-slate-100 px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-indigo-50 hover:text-indigo-700"
                          >
                            详情
                          </Link>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}

      <CreateTaskModal
        open={modalOpen}
        projects={projects}
        frameworks={frameworks}
        onClose={() => setModalOpen(false)}
        onCreated={(task) => {
          setModalOpen(false);
          navigate(`/tasks/${task.id}`);
        }}
      />
    </div>
  );
}
