import { useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Clock, Pencil, Play, Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { TaskTemplate } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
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

export default function TemplatesPage() {
  const qc = useQueryClient()
  const navigate = useNavigate()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/templates')
  const canUpdate = can('put/api/v1/templates/{id}')
  const canRun = can('post/api/v1/templates/{id}/run')
  const canDelete = can('delete/api/v1/templates/{id}')

  const [open, setOpen] = useState(false)
  const [editing, setEditing] = useState<TaskTemplate | null>(null)
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [projectId, setProjectId] = useState('')
  const [branch, setBranch] = useState('main')
  const [parallelism, setParallelism] = useState(1)
  const [cronExpr, setCronExpr] = useState('0 2 * * *')
  const [cronEnabled, setCronEnabled] = useState(false)
  const [setupScript, setSetupScript] = useState('')
  const [setupEnv, setSetupEnv] = useState<EnvEntry[]>([])
  const [teardownScript, setTeardownScript] = useState('')
  const [teardownEnv, setTeardownEnv] = useState<EnvEntry[]>([])
  const [envTarget, setEnvTarget] = useState<HookEnvTarget | null>(null)
  const [fwParams, setFwParams] = useState<Record<string, unknown>>({})
  const [paramsText, setParamsText] = useState('{}')

  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })

  const selectedProject = useMemo(() => projects.find((p) => p.id === projectId), [projects, projectId])
  const selectedFramework = useMemo(
    () => frameworks.find((f) => f.name === selectedProject?.framework_name),
    [frameworks, selectedProject],
  )

  const handleProjectChange = (nextProjectId: string) => {
    setProjectId(nextProjectId)
    const proj = projects.find((p) => p.id === nextProjectId)
    const fw = frameworks.find((f) => f.name === proj?.framework_name)
    setFwParams(buildDefaultParamValues(fw?.params))
  }

  const openCreate = () => {
    setEditing(null)
    setName('')
    setDescription('')
    setProjectId('')
    setBranch('main')
    setParallelism(1)
    setCronExpr('0 2 * * *')
    setCronEnabled(false)
    setSetupScript('')
    setSetupEnv([])
    setTeardownScript('')
    setTeardownEnv([])
    setFwParams({})
    setParamsText('{}')
    setOpen(true)
  }

  const openEdit = (tpl: TaskTemplate) => {
    setEditing(tpl)
    setName(tpl.name)
    setDescription(tpl.description || '')
    setProjectId(tpl.project_id)
    setBranch(tpl.branch || 'main')
    setParallelism(tpl.parallelism || 1)
    setCronExpr(tpl.cron_expr || '')
    setCronEnabled(Boolean(tpl.cron_enabled))
    setSetupScript(tpl.setup_script || '')
    setSetupEnv(recordToEnvEntries(tpl.setup_env))
    setTeardownScript(tpl.teardown_script || '')
    setTeardownEnv(recordToEnvEntries(tpl.teardown_env))

    const proj = projects.find((p) => p.id === tpl.project_id)
    const fw = frameworks.find((f) => f.name === proj?.framework_name)
    const knownKeys = new Set((fw?.params || []).map((p) => p.key))
    const nextFw: Record<string, unknown> = { ...buildDefaultParamValues(fw?.params) }
    const rest: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(tpl.params || {})) {
      if (knownKeys.has(k)) nextFw[k] = v
      else rest[k] = v
    }
    setFwParams(nextFw)
    setParamsText(Object.keys(rest).length > 0 ? JSON.stringify(rest, null, 2) : '{}')
    setOpen(true)
  }

  const saveMutation = useMutation({
    mutationFn: async () => {
      if (!name.trim() || !projectId) throw new Error('请填写模板名称并选择项目')
      const missingErr = validateFrameworkParams(selectedFramework?.params, fwParams)
      if (missingErr) throw new Error(missingErr)
      const extra = paramsText.trim() ? JSON.parse(paramsText) : {}
      const params = { ...extra, ...compactFrameworkParams(selectedFramework?.params, fwParams) }
      const payload: Omit<TaskTemplate, 'id'> = {
        name: name.trim(),
        description: description.trim(),
        project_id: projectId,
        branch: branch.trim() || 'main',
        parallelism: Math.max(1, parallelism),
        target_os_types: editing?.target_os_types,
        timeout_seconds: editing?.timeout_seconds || 3600,
        params,
        setup_script: setupScript.trim() || undefined,
        setup_env: envEntriesToRecord(setupEnv),
        teardown_script: teardownScript.trim() || undefined,
        teardown_env: envEntriesToRecord(teardownEnv),
        cron_expr: cronExpr.trim(),
        cron_enabled: cronEnabled,
      }
      return editing ? api.updateTemplate(editing.id, payload) : api.createTemplate(payload)
    },
    onSuccess: () => {
      toast.success(editing ? '执行模板已更新' : '执行模板已创建')
      setOpen(false)
      void qc.invalidateQueries({ queryKey: ['templates'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const toggleCronMutation = useMutation({
    mutationFn: (tpl: TaskTemplate) =>
      api.updateTemplate(tpl.id, {
        name: tpl.name,
        description: tpl.description,
        project_id: tpl.project_id,
        branch: tpl.branch,
        parallelism: tpl.parallelism,
        target_os_types: tpl.target_os_types,
        timeout_seconds: tpl.timeout_seconds,
        params: tpl.params,
        setup_script: tpl.setup_script,
        setup_env: tpl.setup_env,
        teardown_script: tpl.teardown_script,
        teardown_env: tpl.teardown_env,
        cron_expr: tpl.cron_expr,
        cron_enabled: !tpl.cron_enabled,
      }),
    onSuccess: () => {
      toast.success('已更新定时触发开关')
      void qc.invalidateQueries({ queryKey: ['templates'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const runMutation = useMutation({
    mutationFn: (id: string) => api.runTemplate(id),
    onSuccess: (task) => {
      toast.success(`已触发任务：${task.name}`)
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      navigate(`/test/execution/${task.id}`)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deleteTemplate(id),
    onSuccess: () => {
      toast.success('模板已删除')
      void qc.invalidateQueries({ queryKey: ['templates'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const projectName = (id: string) => projects.find((p) => p.id === id)?.name || id

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">执行模板与定时</h1>
        {canCreate && (
          <Button onClick={openCreate}>
            <Plus className="mr-1.5 size-4" /> 新建模板
          </Button>
        )}
      </div>

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑模板 · ${editing.name}` : '创建执行模板'}</DialogTitle>
          </DialogHeader>
          <div className="max-h-[72vh] space-y-4 overflow-y-auto py-2 pr-1">
            <div className="space-y-1.5">
              <Label>模板名称</Label>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="如：每日凌晨全量回归" />
            </div>
            <div className="space-y-1.5">
              <Label>描述（可选）</Label>
              <Input value={description} onChange={(e) => setDescription(e.target.value)} />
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
                        {p.name}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>分支 / 并行数</Label>
                <div className="flex gap-2">
                  <Input value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="main" />
                  <Input
                    type="number"
                    min={1}
                    max={32}
                    value={parallelism}
                    onChange={(e) => setParallelism(Number(e.target.value) || 1)}
                    className="w-20"
                  />
                </div>
              </div>
            </div>
            <div className="grid grid-cols-3 items-end gap-3">
              <div className="col-span-2 space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  Cron 表达式
                  <HelpTip content="标准 5 段表达式：分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-6)，支持 *、*/n、a-b、a,b。例如 0 2 * * * 表示每日 02:00 执行。" />
                </Label>
                <Input
                  value={cronExpr}
                  onChange={(e) => setCronExpr(e.target.value)}
                  placeholder="0 2 * * *"
                  className="font-mono"
                />
              </div>
              <div className="flex items-center justify-between rounded-md border px-3 py-2">
                <span className="text-xs">启用定时</span>
                <Switch checked={cronEnabled} onCheckedChange={setCronEnabled} />
              </div>
            </div>

            <ScriptWithEnvField
              label="任务前执行 (Setup)"
              tip="由该模板触发的任务在每台执行机拉取代码后、执行框架前运行 1 次（支持多行脚本与 {{params.*}}，走 pzagent 脚本执行器，默认工作目录为 workspace/<项目名>）。点击右侧 ... 配置环境变量。"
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
              tip="由该模板触发的任务在每台执行机完成、失败或取消后均会运行 1 次（支持多行脚本与 {{params.*}}，默认工作目录为 workspace/<项目名>）。点击右侧 ... 配置环境变量。"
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
                value={paramsText}
                onChange={(e) => setParamsText(e.target.value)}
                className="w-full rounded-md border bg-background px-3 py-2 font-mono text-xs"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : '保存模板'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <EnvPopupDialog
        open={Boolean(envTarget)}
        title={envTarget === 'setup' ? '任务前执行 (Setup)' : '任务后执行 (Teardown)'}
        entries={envTarget === 'setup' ? setupEnv : teardownEnv}
        onChange={(next) => (envTarget === 'setup' ? setSetupEnv(next) : setTeardownEnv(next))}
        onClose={() => setEnvTarget(null)}
      />

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-1.5 text-base">
            模板列表（{templates.length}）
            <HelpTip content="后台按分钟扫描已启用定时的模板并自动防重，也可随时点击“立即运行”手动触发。" />
          </CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>模板名称</TableHead>
                <TableHead>所属项目</TableHead>
                <TableHead>分支 / 并行</TableHead>
                <TableHead>Cron 定时</TableHead>
                <TableHead>上次触发</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {templates.map((tpl) => (
                <TableRow key={tpl.id}>
                  <TableCell>
                    <div className="flex items-center gap-1.5">
                      <span className="font-medium">{tpl.name}</span>
                      {tpl.setup_script && <Badge variant="outline" className="text-[10px]">setup</Badge>}
                      {tpl.teardown_script && <Badge variant="outline" className="text-[10px]">teardown</Badge>}
                    </div>
                    {tpl.description && <div className="text-xs text-muted-foreground">{tpl.description}</div>}
                  </TableCell>
                  <TableCell>{projectName(tpl.project_id)}</TableCell>
                  <TableCell>
                    <Badge variant="secondary">{tpl.branch || 'main'}</Badge>{' '}
                    <Badge variant="outline">×{tpl.parallelism}</Badge>
                  </TableCell>
                  <TableCell>
                    <div className="flex items-center gap-2">
                      <Switch
                        checked={tpl.cron_enabled}
                        disabled={!tpl.cron_expr || !canUpdate}
                        onCheckedChange={() => toggleCronMutation.mutate(tpl)}
                      />
                      <span className="inline-flex items-center gap-1 font-mono text-xs text-muted-foreground">
                        <Clock className="size-3" /> {tpl.cron_expr || '未设置'}
                      </span>
                    </div>
                  </TableCell>
                  <TableCell className="text-xs text-muted-foreground">{formatTime(tpl.last_triggered_at)}</TableCell>
                  <TableCell className="text-right">
                    <div className="flex items-center justify-end gap-1">
                      {canRun && (
                        <Button size="sm" variant="outline" onClick={() => runMutation.mutate(tpl.id)}>
                          <Play className="mr-1 size-3.5" /> 立即运行
                        </Button>
                      )}
                      {canUpdate && (
                        <Button size="icon" variant="ghost" title="编辑模板" onClick={() => openEdit(tpl)}>
                          <Pencil className="size-4" />
                        </Button>
                      )}
                      {canDelete && (
                        <Button
                          size="icon"
                          variant="ghost"
                          className="text-destructive hover:text-destructive"
                          onClick={() => deleteMutation.mutate(tpl.id)}
                        >
                          <Trash2 className="size-4" />
                        </Button>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))}
              {templates.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    暂无执行模板，点击右上角「新建模板」创建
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
