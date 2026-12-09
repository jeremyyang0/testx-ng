import { useEffect, useMemo, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { FolderGit2, Lock, Play, Plus, Server, X } from 'lucide-react';
import { api } from '../api/client';
import { supportsDistributed, type Framework, type Machine, type Project } from '../api/types';
import { CapabilityBadges } from '../components/Badges';
import { CreateTaskModal } from '../components/CreateTaskModal';

export function ProjectsPage() {
  const navigate = useNavigate();
  const [projects, setProjects] = useState<Project[]>([]);
  const [frameworks, setFrameworks] = useState<Framework[]>([]);
  const [machines, setMachines] = useState<Machine[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');

  const [createOpen, setCreateOpen] = useState(false);
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [repository, setRepository] = useState('');
  const [frameworkName, setFrameworkName] = useState('');
  const [supportDistributed, setSupportDistributed] = useState(false);
  const [selectedMachines, setSelectedMachines] = useState<string[]>([]);
  const [overrideWorkdir, setOverrideWorkdir] = useState('');
  const [overrideRunCmd, setOverrideRunCmd] = useState('');
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState('');

  const [runProjectId, setRunProjectId] = useState<string | null>(null);

  const load = async () => {
    try {
      const [pList, fList, mList] = await Promise.all([
        api.listProjects(),
        api.listFrameworks(),
        api.listMachines(),
      ]);
      setProjects(pList);
      setFrameworks(fList);
      setMachines(mList);
      if (!frameworkName && fList.length > 0) {
        setFrameworkName(fList[0].name);
      }
      setError('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载项目列表失败');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, []);

  const fwByName = useMemo(
    () => Object.fromEntries(frameworks.map((f) => [f.name, f])),
    [frameworks],
  );

  const chosenFw = fwByName[frameworkName];
  const fwAllowsDistributed = supportsDistributed(chosenFw?.capabilities);

  useEffect(() => {
    if (!fwAllowsDistributed && supportDistributed) {
      setSupportDistributed(false);
    }
  }, [fwAllowsDistributed, supportDistributed]);

  const openCreate = () => {
    setName('');
    setDescription('');
    setRepository('');
    const firstFw = frameworks[0];
    setFrameworkName(firstFw?.name || '');
    setSupportDistributed(supportsDistributed(firstFw?.capabilities));
    setSelectedMachines([]);
    setOverrideWorkdir('');
    setOverrideRunCmd('');
    setFormError('');
    setCreateOpen(true);
  };

  const toggleMachine = (code: string) => {
    setSelectedMachines((prev) => (prev.includes(code) ? prev.filter((x) => x !== code) : [...prev, code]));
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setFormError('');
    try {
      const hasOverride = Boolean(overrideWorkdir.trim() || overrideRunCmd.trim());
      await api.createProject({
        name: name.trim(),
        description: description.trim() || undefined,
        repository: repository.trim() || undefined,
        framework_name: frameworkName,
        support_distributed: fwAllowsDistributed ? supportDistributed : false,
        machine_codes: selectedMachines.length > 0 ? selectedMachines : undefined,
        execution_spec_override: hasOverride
          ? {
              workdir: overrideWorkdir.trim() || undefined,
              commands: overrideRunCmd.trim() ? { run: { default: overrideRunCmd.trim() } } : {},
            }
          : undefined,
      });
      setCreateOpen(false);
      await load();
    } catch (err) {
      setFormError(err instanceof Error ? err.message : '创建项目失败');
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-xl font-semibold text-slate-900">测试项目管理</h1>
          <p className="mt-1 text-sm text-slate-500">
            将代码仓库与测试框架、执行机池绑定；分布式能力开关自动受所选框架的能力清单前置约束
          </p>
        </div>
        <button
          type="button"
          disabled={frameworks.length === 0}
          onClick={openCreate}
          className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white shadow-xs hover:bg-indigo-700 disabled:opacity-50"
        >
          <Plus className="h-4 w-4" />
          新建项目
        </button>
      </div>

      {error && (
        <div className="rounded-xl bg-rose-50 px-4 py-3 text-sm text-rose-700 ring-1 ring-rose-200">{error}</div>
      )}

      {loading ? (
        <div className="rounded-xl bg-white p-10 text-center text-sm text-slate-400 ring-1 ring-slate-200">
          正在加载项目列表...
        </div>
      ) : projects.length === 0 ? (
        <div className="rounded-xl bg-white p-12 text-center ring-1 ring-slate-200">
          <FolderGit2 className="mx-auto h-10 w-10 text-slate-300" />
          <div className="mt-3 text-sm font-medium text-slate-700">暂无测试项目</div>
          <p className="mt-1 text-xs text-slate-500">
            {frameworks.length === 0 ? '请先在「框架中心」注册至少一个测试框架' : '点击右上角「新建项目」绑定框架与机器'}
          </p>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {projects.map((p) => {
            const fw = fwByName[p.framework_name];
            return (
              <div
                key={p.id}
                className="flex flex-col justify-between rounded-xl bg-white p-5 shadow-xs ring-1 ring-slate-200/90"
              >
                <div>
                  <div className="flex items-start justify-between gap-2">
                    <div>
                      <h3 className="text-base font-semibold text-slate-900">{p.name}</h3>
                      {p.description && <p className="mt-0.5 text-xs text-slate-500">{p.description}</p>}
                    </div>
                    <button
                      type="button"
                      onClick={() => setRunProjectId(p.id)}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-600 px-3 py-1.5 text-xs font-medium text-white shadow-xs hover:bg-indigo-700"
                    >
                      <Play className="h-3.5 w-3.5" />
                      触发执行
                    </button>
                  </div>

                  <div className="mt-3 flex flex-wrap items-center gap-2 text-xs">
                    <span className="rounded-md bg-slate-100 px-2 py-0.5 font-medium text-slate-700">
                      框架：{fw?.display_name || p.framework_name}
                    </span>
                    <span
                      className={`rounded-md px-2 py-0.5 font-medium ${
                        p.support_distributed
                          ? 'bg-emerald-50 text-emerald-700 ring-1 ring-emerald-200'
                          : 'bg-slate-100 text-slate-500'
                      }`}
                    >
                      {p.support_distributed ? '已开启分布式' : '仅单机运行'}
                    </span>
                  </div>

                  {fw && (
                    <div className="mt-3">
                      <CapabilityBadges capabilities={fw.capabilities} compact />
                    </div>
                  )}

                  {p.repository && (
                    <div className="mt-3 truncate rounded bg-slate-50 px-2.5 py-1.5 font-mono text-[11px] text-slate-600">
                      Git: {p.repository}
                    </div>
                  )}
                </div>

                <div className="mt-4 flex items-center justify-between border-t border-slate-100 pt-3 text-xs text-slate-500">
                  <span className="flex items-center gap-1.5">
                    <Server className="h-3.5 w-3.5 text-slate-400" />
                    {p.machine_codes && p.machine_codes.length > 0
                      ? `限定机器：${p.machine_codes.join(', ')}`
                      : '可用全部在线机器池'}
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {createOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/50 p-4 backdrop-blur-xs">
          <div className="max-h-[90vh] w-full max-w-xl overflow-y-auto rounded-2xl bg-white shadow-xl ring-1 ring-slate-200">
            <div className="flex items-center justify-between border-b border-slate-100 px-6 py-4">
              <h2 className="text-base font-semibold text-slate-900">新建测试项目</h2>
              <button
                type="button"
                onClick={() => setCreateOpen(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-600"
              >
                <X className="h-5 w-5" />
              </button>
            </div>

            <form onSubmit={handleCreate} className="space-y-4 px-6 py-5">
              {formError && (
                <div className="rounded-lg bg-rose-50 px-3.5 py-2.5 text-sm text-rose-700 ring-1 ring-rose-200">
                  {formError}
                </div>
              )}

              <div>
                <label className="mb-1 block text-xs font-medium text-slate-700">项目名称 *</label>
                <input
                  type="text"
                  required
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="如 demo-playwright-e2e"
                  className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                />
              </div>

              <div>
                <label className="mb-1 block text-xs font-medium text-slate-700">绑定测试框架 *</label>
                <select
                  value={frameworkName}
                  onChange={(e) => {
                    const next = e.target.value;
                    setFrameworkName(next);
                    const fw = fwByName[next];
                    setSupportDistributed(supportsDistributed(fw?.capabilities));
                  }}
                  className="w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-sm"
                >
                  {frameworks.map((fw) => (
                    <option key={fw.name} value={fw.name}>
                      {fw.display_name} ({fw.name})
                    </option>
                  ))}
                </select>
                {chosenFw && (
                  <div className="mt-2">
                    <CapabilityBadges capabilities={chosenFw.capabilities} compact />
                  </div>
                )}
              </div>

              <div
                className={`rounded-xl border p-3.5 ${
                  fwAllowsDistributed ? 'border-emerald-200 bg-emerald-50/40' : 'border-slate-200 bg-slate-50'
                }`}
              >
                <label className="flex items-start gap-2.5">
                  <input
                    type="checkbox"
                    disabled={!fwAllowsDistributed}
                    checked={fwAllowsDistributed && supportDistributed}
                    onChange={(e) => setSupportDistributed(e.target.checked)}
                    className="mt-0.5 h-4 w-4 rounded border-slate-300 text-indigo-600 disabled:opacity-50"
                  />
                  <div>
                    <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800">
                      支持多机分布式执行
                      {!fwAllowsDistributed && <Lock className="h-3.5 w-3.5 text-slate-400" />}
                    </div>
                    <div className="mt-0.5 text-[11px] text-slate-500">
                      {fwAllowsDistributed
                        ? '所选框架已声明分布式能力，允许创建多机并行任务'
                        : '已禁用：所选框架未声明 case_queue_distributed 或 custom_coordinator 能力'}
                    </div>
                  </div>
                </label>
              </div>

              <div className="grid grid-cols-2 gap-4">
                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">项目描述（可选）</label>
                  <input
                    type="text"
                    value={description}
                    onChange={(e) => setDescription(e.target.value)}
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-xs font-medium text-slate-700">Git 仓库地址（可选）</label>
                  <input
                    type="text"
                    value={repository}
                    onChange={(e) => setRepository(e.target.value)}
                    placeholder="为空时直接使用本机工作目录"
                    className="w-full rounded-lg border border-slate-300 px-3 py-2 font-mono text-xs"
                  />
                </div>
              </div>

              {machines.length > 0 && (
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-slate-700">
                    绑定机器范围（不选表示不限制，可调度全部在线机器）
                  </label>
                  <div className="flex flex-wrap gap-2">
                    {machines.map((m) => {
                      const active = selectedMachines.includes(m.machine_code);
                      return (
                        <button
                          key={m.machine_code}
                          type="button"
                          onClick={() => toggleMachine(m.machine_code)}
                          className={`rounded-lg px-2.5 py-1 text-xs font-mono font-medium ring-1 ring-inset ${
                            active
                              ? 'bg-indigo-600 text-white ring-indigo-600'
                              : 'bg-white text-slate-700 ring-slate-300 hover:bg-slate-50'
                          }`}
                        >
                          {m.machine_code}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              <div className="grid grid-cols-2 gap-3 rounded-xl border border-slate-200 p-3.5">
                <div className="col-span-2 text-xs font-semibold text-slate-500">项目级执行配方覆写（可选）</div>
                <div>
                  <label className="mb-1 block text-[11px] font-medium text-slate-600">覆写工作目录</label>
                  <input
                    type="text"
                    value={overrideWorkdir}
                    onChange={(e) => setOverrideWorkdir(e.target.value)}
                    placeholder="留空继承框架默认"
                    className="w-full rounded border border-slate-300 px-2.5 py-1.5 font-mono text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[11px] font-medium text-slate-600">覆写 Run 命令</label>
                  <input
                    type="text"
                    value={overrideRunCmd}
                    onChange={(e) => setOverrideRunCmd(e.target.value)}
                    placeholder="留空继承框架默认"
                    className="w-full rounded border border-slate-300 px-2.5 py-1.5 font-mono text-xs"
                  />
                </div>
              </div>

              <div className="flex justify-end gap-2.5 border-t border-slate-100 pt-4">
                <button
                  type="button"
                  onClick={() => setCreateOpen(false)}
                  className="rounded-lg border border-slate-300 bg-white px-4 py-2 text-sm font-medium text-slate-700 hover:bg-slate-50"
                >
                  取消
                </button>
                <button
                  type="submit"
                  disabled={saving}
                  className="rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-700 disabled:opacity-50"
                >
                  {saving ? '创建中...' : '创建项目'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      <CreateTaskModal
        open={runProjectId !== null}
        projects={projects}
        frameworks={frameworks}
        initialProjectId={runProjectId || undefined}
        onClose={() => setRunProjectId(null)}
        onCreated={(task) => {
          setRunProjectId(null);
          navigate(`/tasks/${task.id}`);
        }}
      />
    </div>
  );
}
