import { useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLink, Play, RefreshCw, Square } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { StatusBadge } from '@/shared/status-badge'
import { HelpTip } from '@/shared/help-tip'
import { CaseSummary } from '@/features/execution/case-summary'
import {
  countValidEnv,
  EnvPopupDialog,
  envEntriesToRecord,
  recordToEnvEntries,
  ScriptWithEnvField,
  type EnvEntry,
} from '@/features/frameworks/env-editor'
import {
  buildDefaultParamValues,
  compactFrameworkParams,
  FrameworkParamsForm,
  validateFrameworkParams,
} from '@/features/frameworks/params-form'

type HookEnvTarget = 'setup' | 'teardown'

export default function ExecutionListPage() {
  const qc = useQueryClient()
  const navigate = useNavigate()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/tasks')
  const canCancel = can('post/api/v1/tasks/{task_id}/cancel')
  const [search, setSearch] = useState('')
  const [open, setOpen] = useState(false)

  const { data: tasks = [], isFetching, refetch } = useQuery({
    queryKey: ['tasks'],
    queryFn: api.listTasks,
    refetchInterval: 4000,
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })

  const [name, setName] = useState('')
  const [projectId, setProjectId] = useState('')
  const [branch, setBranch] = useState('main')
  const [parallelism, setParallelism] = useState(1)
  const [targetOS, setTargetOS] = useState('')
  const [requireScreen, setRequireScreen] = useState(false)
  const [setupScript, setSetupScript] = useState('')
  const [setupEnv, setSetupEnv] = useState<EnvEntry[]>([])
  const [teardownScript, setTeardownScript] = useState('')
  const [teardownEnv, setTeardownEnv] = useState<EnvEntry[]>([])
  const [envTarget, setEnvTarget] = useState<HookEnvTarget | null>(null)
  const [fwParams, setFwParams] = useState<Record<string, unknown>>({})
  const [extraParams, setExtraParams] = useState('{}')

  const selectedProject = useMemo(() => projects.find((p) => p.id === projectId), [projects, projectId])
  const selectedFramework = useMemo(
    () => frameworks.find((f) => f.name === selectedProject?.framework_name),
    [frameworks, selectedProject],
  )
  const canDistributed = Boolean(
    selectedProject?.support_distributed &&
      (selectedFramework?.capabilities.case_queue_distributed || selectedFramework?.capabilities.custom_coordinator),
  )

  const handleProjectChange = (nextProjectId: string) => {
    setProjectId(nextProjectId)
    const proj = projects.find((p) => p.id === nextProjectId)
    const fw = frameworks.find((f) => f.name === proj?.framework_name)
    setFwParams(buildDefaultParamValues(fw?.params))
  }

  const applyTemplate = (tplId: string) => {
    const tpl = templates.find((t) => t.id === tplId)
    if (!tpl) return
    setName(`${tpl.name} (${new Date().toLocaleTimeString('zh-CN', { hour12: false })})`)
    setProjectId(tpl.project_id)
    setBranch(tpl.branch || 'main')
    setParallelism(tpl.parallelism || 1)
    setTargetOS((tpl.target_os_types || []).join(','))
    setSetupScript(tpl.setup_script || '')
    setSetupEnv(recordToEnvEntries(tpl.setup_env))
    setTeardownScript(tpl.teardown_script || '')
    setTeardownEnv(recordToEnvEntries(tpl.teardown_env))
    const proj = projects.find((p) => p.id === tpl.project_id)
    const fw = frameworks.find((f) => f.name === proj?.framework_name)
    const knownKeys = new Set((fw?.params || []).map((p) => p.key))
    const tplParams = tpl.params || {}
    const nextFw: Record<string, unknown> = { ...buildDefaultParamValues(fw?.params) }
    const rest: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(tplParams)) {
      if (knownKeys.has(k)) nextFw[k] = v
      else rest[k] = v
    }
    setFwParams(nextFw)
    setExtraParams(JSON.stringify(rest, null, 2))
  }

  const createMutation = useMutation({
    mutationFn: async () => {
      if (!name.trim() || !projectId) throw new Error('请填写任务名称并选择项目')
      const missingErr = validateFrameworkParams(selectedFramework?.params, fwParams)
      if (missingErr) throw new Error(missingErr)
      let parsedParams: Record<string, unknown> = {}
      if (extraParams.trim()) {
        parsedParams = JSON.parse(extraParams)
      }
      parsedParams = { ...parsedParams, ...compactFrameworkParams(selectedFramework?.params, fwParams) }
      if (requireScreen) {
        parsedParams.require_screen = true
      }
      return api.createTask({
        name: name.trim(),
        project_id: projectId,
        branch: branch.trim() || undefined,
        parallelism: canDistributed ? Math.max(1, parallelism) : 1,
        target_os_types: targetOS
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        params: parsedParams,
        setup_script: setupScript.trim() || undefined,
        setup_env: envEntriesToRecord(setupEnv),
        teardown_script: teardownScript.trim() || undefined,
        teardown_env: envEntriesToRecord(teardownEnv),
      })
    },
    onSuccess: (created) => {
      toast.success('任务已创建并进入调度队列')
      setOpen(false)
      setName('')
      setSetupScript('')
      setSetupEnv([])
      setTeardownScript('')
      setTeardownEnv([])
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      navigate(`/test/execution/${created.id}`)
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const cancelMutation = useMutation({
    mutationFn: (id: string) => api.cancelTask(id),
    onSuccess: () => {
      toast.success('已触发任务取消')
      void qc.invalidateQueries({ queryKey: ['tasks'] })
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return tasks
    return tasks.filter(
      (t) =>
        t.name.toLowerCase().includes(q) ||
        t.framework_name.toLowerCase().includes(q) ||
        t.status.toLowerCase().includes(q),
    )
  }, [tasks, search])

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">测试执行</h1>
        <div className="flex items-center gap-2">
          <Input
            placeholder="筛选任务名 / 框架 / 状态..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            className="w-60"
          />
          <Button variant="outline" size="icon" onClick={() => refetch()} disabled={isFetching}>
            <RefreshCw className={`size-4 ${isFetching ? 'animate-spin' : ''}`} />
          </Button>
          <Dialog open={open} onOpenChange={setOpen}>
            {canCreate && (
              <DialogTrigger asChild>
                <Button>
                  <Play className="mr-1.5 size-4" /> 创建执行任务
                </Button>
              </DialogTrigger>
            )}
            <DialogContent className="max-w-2xl">
              <DialogHeader>
                <DialogTitle>创建测试执行任务</DialogTitle>
              </DialogHeader>
              <div className="max-h-[72vh] space-y-4 overflow-y-auto py-2 pr-1">
                {templates.length > 0 && (
                  <div className="space-y-1.5">
                    <Label>快速载入模板（可选）</Label>
                    <Select onValueChange={applyTemplate}>
                      <SelectTrigger>
                        <SelectValue placeholder="选择一个已有执行模板自动填充..." />
                      </SelectTrigger>
                      <SelectContent>
                        {templates.map((tpl) => (
                          <SelectItem key={tpl.id} value={tpl.id}>
                            {tpl.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                )}

                <div className="space-y-1.5">
                  <Label>任务名称</Label>
                  <Input
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="例如：回归测试-主干"
                  />
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1.5">
                    <Label>所属项目</Label>
                    <Select value={projectId} onValueChange={handleProjectChange}>
                      <SelectTrigger>
                        <SelectValue placeholder="选择项目" />
                      </SelectTrigger>
                      <SelectContent>
                        {projects.map((p) => (
                          <SelectItem key={p.id} value={p.id}>
                            {p.name} ({p.framework_name})
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="space-y-1.5">
                    <Label>Git 分支</Label>
                    <Input value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="main" />
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1.5">
                    <Label className="inline-flex items-center gap-1">
                      并行机数
                      <HelpTip
                        content={
                          canDistributed
                            ? '当前项目已开启分布式，平台将按并行数自动分配多台在线空闲机器动态抢占分片。'
                            : '当前所选项目未开启分布式或对应框架未声明分布式能力，已锁定为单机执行。'
                        }
                      />
                    </Label>
                    <Input
                      type="number"
                      min={1}
                      max={32}
                      disabled={!canDistributed}
                      value={canDistributed ? parallelism : 1}
                      onChange={(e) => setParallelism(Number(e.target.value) || 1)}
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label className="inline-flex items-center gap-1">
                      目标 OS 过滤
                      <HelpTip content="多个操作系统用逗号分隔（如 Win7,Win10,Ubuntu），留空表示不限制系统类型。" />
                    </Label>
                    <Input
                      value={targetOS}
                      onChange={(e) => setTargetOS(e.target.value)}
                      placeholder="Win7,Win10,Ubuntu"
                    />
                  </div>
                </div>

                <div className="flex items-center justify-between rounded-lg border px-3 py-2">
                  <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                    要求交互桌面屏幕可用
                    <HelpTip content="开启后仅调度到已检测到可用交互桌面的测试机（screen_available = true），适用于 UI 自动化任务。" />
                  </span>
                  <Switch checked={requireScreen} onCheckedChange={setRequireScreen} />
                </div>

                <ScriptWithEnvField
                  label="任务前执行 (Setup)"
                  tip="每台执行机拉取代码后、执行框架前运行 1 次（支持多行脚本与 {{params.*}}，走 pzagent 脚本执行器，默认工作目录为 pzagent 的 workspace/<项目名>）。点击右侧 ... 配置本阶段环境变量。"
                  value={setupScript}
                  onChange={setSetupScript}
                  envCount={countValidEnv(setupEnv)}
                  onOpenEnv={() => setEnvTarget('setup')}
                  placeholder={'可选，支持多行命令，例如：\npip install -r requirements.txt'}
                />

                <FrameworkParamsForm
                  params={selectedFramework?.params}
                  values={fwParams}
                  onChange={setFwParams}
                />

                <ScriptWithEnvField
                  label="任务后执行 (Teardown)"
                  tip="每台执行机在任务完成、失败或取消后均会运行 1 次（支持多行脚本与 {{params.*}}，默认工作目录为 pzagent 的 workspace/<项目名>）。点击右侧 ... 配置本阶段环境变量。"
                  value={teardownScript}
                  onChange={setTeardownScript}
                  envCount={countValidEnv(teardownEnv)}
                  onOpenEnv={() => setEnvTarget('teardown')}
                  placeholder={'可选，支持多行命令，例如：\n清理临时文件或归档测试机日志'}
                />

                <div className="space-y-1.5">
                  <Label className="inline-flex items-center gap-1">
                    附加参数 JSON
                    <HelpTip content="可补充未在框架参数表中定义的临时键值；同名键以框架参数表单为准。" />
                  </Label>
                  <textarea
                    rows={2}
                    value={extraParams}
                    onChange={(e) => setExtraParams(e.target.value)}
                    className="w-full rounded-md border bg-background px-3 py-2 font-mono text-xs"
                  />
                </div>
              </div>
              <DialogFooter>
                <Button variant="outline" onClick={() => setOpen(false)}>
                  取消
                </Button>
                <Button onClick={() => createMutation.mutate()} disabled={createMutation.isPending}>
                  {createMutation.isPending ? '提交中...' : '立即执行'}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
        </div>
      </div>

      <EnvPopupDialog
        open={Boolean(envTarget)}
        title={envTarget === 'setup' ? '任务前执行 (Setup)' : '任务后执行 (Teardown)'}
        entries={envTarget === 'setup' ? setupEnv : teardownEnv}
        onChange={(next) => (envTarget === 'setup' ? setSetupEnv(next) : setTeardownEnv(next))}
        onClose={() => setEnvTarget(null)}
      />

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">任务列表（{filtered.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>任务名称</TableHead>
                <TableHead>框架 / 模式</TableHead>
                <TableHead>状态</TableHead>
                <TableHead>结果 / 用例概览</TableHead>
                <TableHead>创建时间</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filtered.map((task) => {
                const isRunning = !['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(task.status)
                const caps = task.framework_snapshot?.capabilities
                return (
                  <TableRow key={task.id}>
                    <TableCell>
                      <Link to={`/test/execution/${task.id}`} className="font-medium hover:underline">
                        {task.name}
                      </Link>
                      {task.branch && <div className="text-xs text-muted-foreground">分支：{task.branch}</div>}
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge variant="secondary">
                          {task.framework_snapshot?.display_name || task.framework_name}
                        </Badge>
                        {task.parallelism > 1 && <Badge variant="outline">分布式 ×{task.parallelism}</Badge>}
                      </div>
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={task.status} />
                    </TableCell>
                    <TableCell>
                      {caps?.case_results ? (
                        <CaseSummary task={task} />
                      ) : (
                        <span className="text-xs text-muted-foreground">{task.summary || task.result || '-'}</span>
                      )}
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(task.created_at)}</TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-1.5">
                        {task.result_url && (
                          <Button variant="ghost" size="sm" asChild>
                            <a href={task.result_url} target="_blank" rel="noreferrer">
                              报告 <ExternalLink className="ml-1 size-3" />
                            </a>
                          </Button>
                        )}
                        {isRunning && canCancel && (
                          <Button
                            variant="ghost"
                            size="sm"
                            className="text-destructive hover:text-destructive"
                            onClick={() => cancelMutation.mutate(task.id)}
                          >
                            <Square className="mr-1 size-3" /> 取消
                          </Button>
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {filtered.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    暂无匹配的测试任务
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
    </div>
  )
}
