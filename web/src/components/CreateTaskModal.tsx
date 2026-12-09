import { useEffect, useMemo, useState } from 'react';
import { Lock, Play, X } from 'lucide-react';
import { api } from '../api/client';
import { supportsDistributed, type Framework, type ParamSpec, type Project, type Task } from '../api/types';
import { CapabilityBadges } from './Badges';

interface CreateTaskModalProps {
  open: boolean;
  projects: Project[];
  frameworks: Framework[];
  initialProjectId?: string;
  onClose: () => void;
  onCreated: (task: Task) => void;
}

export function CreateTaskModal({
  open,
  projects,
  frameworks,
  initialProjectId,
  onClose,
  onCreated,
}: CreateTaskModalProps) {
  const [projectId, setProjectId] = useState(initialProjectId || projects[0]?.id || '');
  const [name, setName] = useState('');
  const [parallelism, setParallelism] = useState(1);
  const [branch, setBranch] = useState('');
  const [timeoutSeconds, setTimeoutSeconds] = useState(1800);
  const [targetOS, setTargetOS] = useState<string[]>([]);
  const [paramValues, setParamValues] = useState<Record<string, unknown>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) return;
    const nextProjId = initialProjectId || projects[0]?.id || '';
    setProjectId(nextProjId);
    const p = projects.find((item) => item.id === nextProjId);
    setName(p ? `${p.name} 执行` : '');
    setParallelism(1);
    setBranch('');
    setTargetOS([]);
    setError('');
  }, [open, initialProjectId, projects]);

  const selectedProject = useMemo(
    () => projects.find((p) => p.id === projectId),
    [projects, projectId],
  );
  const selectedFramework = useMemo(
    () => frameworks.find((f) => f.name === selectedProject?.framework_name),
    [frameworks, selectedProject],
  );

  const canDistribute = Boolean(
    selectedProject?.support_distributed && supportsDistributed(selectedFramework?.capabilities),
  );

  useEffect(() => {
    if (!canDistribute && parallelism > 1) {
      setParallelism(1);
    }
  }, [canDistribute, parallelism]);

  useEffect(() => {
    const defaults: Record<string, unknown> = {};
    for (const spec of selectedFramework?.params || []) {
      if (spec.default_value !== undefined) {
        defaults[spec.key] = spec.default_value;
      } else if (spec.field_type === 'boolean') {
        defaults[spec.key] = false;
      } else if (spec.field_type === 'multi_select') {
        defaults[spec.key] = [];
      } else {
        defaults[spec.key] = '';
      }
    }
    setParamValues(defaults);
  }, [selectedFramework]);

  if (!open) return null;

  const toggleOS = (os: string) => {
    setTargetOS((prev) => (prev.includes(os) ? prev.filter((x) => x !== os) : [...prev, os]));
  };

  const renderParamInput = (spec: ParamSpec) => {
    const val = paramValues[spec.key];
    if (spec.field_type === 'boolean') {
      return (
        <label className="inline-flex items-center gap-2 text-sm text-slate-700">
          <input
            type="checkbox"
            checked={Boolean(val)}
            onChange={(e) => setParamValues((prev) => ({ ...prev, [spec.key]: e.target.checked }))}
            className="h-4 w-4 rounded border-slate-300 text-indigo-600 focus:ring-indigo-500"
          />
          <span>{spec.description || '启用该选项'}</span>
        </label>
      );
    }
    if (spec.field_type === 'int' || spec.field_type === 'float') {
      return (
        <input
          type="number"
          step={spec.field_type === 'float' ? '0.1' : '1'}
          value={val === undefined || val === null ? '' : String(val)}
          onChange={(e) => {
            const raw = e.target.value;
            setParamValues((prev) => ({
              ...prev,
              [spec.key]: raw === '' ? '' : spec.field_type === 'int' ? Number.parseInt(raw, 10) : Number(raw),
            }));
          }}
          className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
        />
      );
    }
    if (spec.field_type === 'multi_select' && spec.options?.length) {
      const selected = Array.isArray(val) ? val.map(String) : [];
      return (
        <div className="flex flex-wrap gap-2">
          {spec.options.map((opt) => {
            const s = String(opt);
            const active = selected.includes(s);
            return (
              <button
                type="button"
                key={s}
                onClick={() => {
                  const next = active ? selected.filter((x) => x !== s) : [...selected, s];
                  setParamValues((prev) => ({ ...prev, [spec.key]: next }));
                }}
                className={`rounded-md px-2.5 py-1 text-xs font-medium ring-1 ring-inset ${
                  active
                    ? 'bg-indigo-600 text-white ring-indigo-600'
                    : 'bg-white text-slate-700 ring-slate-300 hover:bg-slate-50'
                }`}
              >
                {s}
              </button>
            );
          })}
        </div>
      );
    }
    return (
      <input
        type="text"
        name={`param-${spec.key}`}
        value={val === undefined || val === null ? '' : String(val)}
        placeholder={spec.description || `请输入 ${spec.label}`}
        onChange={(e) => setParamValues((prev) => ({ ...prev, [spec.key]: e.target.value }))}
        className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
      />
    );
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!projectId) {
      setError('请先选择一个项目');
      return;
    }
    setSubmitting(true);
    setError('');
    try {
      const cleanedParams: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(paramValues)) {
        if (v !== '' && v !== undefined && v !== null) {
          cleanedParams[k] = v;
        }
      }
      const created = await api.createTask({
        name: name.trim() || `${selectedProject?.name || '测试'} 执行`,
        project_id: projectId,
        parallelism: canDistribute ? Math.max(1, parallelism) : 1,
        target_os_types: targetOS.length > 0 ? targetOS : undefined,
        branch: branch.trim() || undefined,
        params: Object.keys(cleanedParams).length > 0 ? cleanedParams : undefined,
        timeout_seconds: Math.max(30, timeoutSeconds),
      });
      onCreated(created);
    } catch (err) {
      setError(err instanceof Error ? err.message : '创建任务失败');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/50 p-4 backdrop-blur-xs">
      <div className="max-h-[90vh] w-full max-w-xl overflow-y-auto rounded-2xl bg-white shadow-xl ring-1 ring-slate-200">
        <div className="flex items-center justify-between border-b border-slate-100 px-6 py-4">
          <div className="flex items-center gap-2">
            <Play className="h-5 w-5 text-indigo-600" />
            <h2 className="text-base font-semibold text-slate-900">创建并触发测试任务</h2>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-600"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="space-y-4 px-6 py-5">
          {error && (
            <div className="rounded-lg bg-rose-50 px-3.5 py-2.5 text-sm text-rose-700 ring-1 ring-rose-200">
              {error}
            </div>
          )}

          <div>
            <label className="mb-1.5 block text-xs font-medium text-slate-700">目标项目</label>
            <select
              value={projectId}
              onChange={(e) => {
                const next = e.target.value;
                setProjectId(next);
                const p = projects.find((item) => item.id === next);
                if (p) setName(`${p.name} 执行`);
              }}
              className="w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
            >
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}（框架: {p.framework_name}）
                </option>
              ))}
            </select>
          </div>

          {selectedFramework && (
            <div className="rounded-xl bg-slate-50 p-3 ring-1 ring-slate-200/80">
              <div className="mb-1.5 flex items-center justify-between text-xs text-slate-500">
                <span>
                  绑定框架：<strong className="text-slate-800">{selectedFramework.display_name}</strong>
                </span>
                <span>创建后冻结能力快照</span>
              </div>
              <CapabilityBadges capabilities={selectedFramework.capabilities} compact />
            </div>
          )}

          <div>
            <label className="mb-1.5 block text-xs font-medium text-slate-700">任务名称</label>
            <input
              type="text"
              required
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="例如：Playwright 回归验证"
              className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
            />
          </div>

          <div className="grid grid-cols-2 gap-4">
            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-xs font-medium text-slate-700">
                执行并行数（机器数）
                {!canDistribute && <Lock className="h-3.5 w-3.5 text-slate-400" />}
              </label>
              {canDistribute ? (
                <input
                  type="number"
                  min={1}
                  max={32}
                  value={parallelism}
                  onChange={(e) => setParallelism(Math.max(1, Number.parseInt(e.target.value || '1', 10)))}
                  className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
                />
              ) : (
                <div className="rounded-lg border border-slate-200 bg-slate-100 px-3 py-2 text-xs text-slate-500">
                  锁定为 1（当前项目或框架未开启分布式能力）
                </div>
              )}
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-700">任务总超时（秒）</label>
              <input
                type="number"
                min={30}
                max={86400}
                value={timeoutSeconds}
                onChange={(e) => setTimeoutSeconds(Number.parseInt(e.target.value || '1800', 10))}
                className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
              />
            </div>
          </div>

          <div className="grid grid-cols-2 gap-4">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-700">代码分支（可选）</label>
              <input
                type="text"
                value={branch}
                onChange={(e) => setBranch(e.target.value)}
                placeholder="如 main / release"
                className="w-full rounded-lg border border-slate-300 px-3 py-2 text-sm focus:border-indigo-500 focus:outline-none"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-700">目标 OS（可选过滤）</label>
              <div className="flex gap-2 pt-1">
                {['windows', 'linux'].map((os) => (
                  <button
                    key={os}
                    type="button"
                    onClick={() => toggleOS(os)}
                    className={`rounded-lg px-3 py-1.5 text-xs font-medium ring-1 ring-inset ${
                      targetOS.includes(os)
                        ? 'bg-indigo-600 text-white ring-indigo-600'
                        : 'bg-white text-slate-600 ring-slate-300 hover:bg-slate-50'
                    }`}
                  >
                    {os}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {selectedFramework?.params && selectedFramework.params.length > 0 && (
            <div className="space-y-3 rounded-xl border border-slate-200 p-4">
              <div className="text-xs font-semibold uppercase tracking-wide text-slate-500">
                框架动态参数（由 {selectedFramework.name} Schema 驱动）
              </div>
              {selectedFramework.params.map((spec) => (
                <div key={spec.key}>
                  <label className="mb-1 block text-xs font-medium text-slate-700">
                    {spec.label}
                    <span className="ml-1.5 font-mono text-[11px] text-slate-400">
                      {`{{params.${spec.key}}}`}
                    </span>
                    {spec.required && <span className="ml-1 text-rose-500">*</span>}
                  </label>
                  {renderParamInput(spec)}
                </div>
              ))}
            </div>
          )}

          <div className="flex justify-end gap-2.5 border-t border-slate-100 pt-4">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-slate-300 bg-white px-4 py-2 text-sm font-medium text-slate-700 hover:bg-slate-50"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={submitting || !projectId}
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white shadow-xs hover:bg-indigo-700 disabled:opacity-50"
            >
              <Play className="h-4 w-4" />
              {submitting ? '派发中...' : '立即执行'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
