import { useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Clock, History, Pencil, Play, Plus, RotateCcw, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { TaskTemplate } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { StatusBadge } from '@/shared/status-badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Textarea } from '@/components/ui/textarea'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { CaseSummary } from '@/features/execution/case-summary'
import { RunnerForm, type RunnerFormSubmitPayload } from '@/features/execution/runner-form'

function TemplateHistoryDialog({
  template,
  onClose,
}: {
  template: TaskTemplate | null
  onClose: () => void
}) {
  const { data: tasks = [], isLoading } = useQuery({
    queryKey: ['template-tasks', template?.id],
    queryFn: () => api.listTemplateTasks(template!.id),
    enabled: Boolean(template?.id),
    refetchInterval: template ? 8000 : false,
  })

  return (
    <Dialog open={Boolean(template)} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="flex max-h-[82vh] w-full flex-col sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{template?.name} · 历史任务</DialogTitle>
        </DialogHeader>
        <div className="flex-1 overflow-y-auto py-1">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>任务名称</TableHead>
                <TableHead>状态</TableHead>
                <TableHead>结果概览</TableHead>
                <TableHead>创建时间</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {tasks.map((task) => (
                <TableRow key={task.id}>
                  <TableCell>
                    <Link to={`/test/execution/${task.id}`} className="font-medium text-primary hover:underline" onClick={onClose}>
                      {task.name}
                    </Link>
                  </TableCell>
                  <TableCell>
                    <StatusBadge value={task.status} />
                  </TableCell>
                  <TableCell>
                    {task.framework_snapshot?.capabilities?.case_results ? (
                      <CaseSummary task={task} />
                    ) : (
                      <span className="text-xs text-muted-foreground">{task.summary || task.result || '-'}</span>
                    )}
                  </TableCell>
                  <TableCell className="text-xs text-muted-foreground">{formatTime(task.created_at)}</TableCell>
                </TableRow>
              ))}
              {!isLoading && tasks.length === 0 && (
                <TableRow>
                  <TableCell colSpan={4} className="py-10 text-center text-sm text-muted-foreground">
                    该模板尚未触发过任务
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            关闭
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function scheduleSummary(tpl: TaskTemplate): string {
  const stype = tpl.schedule_type || (tpl.cron_expr ? 'cron' : tpl.interval_minutes ? 'interval' : 'none')
  if (stype === 'cron') return tpl.cron_expr || 'Cron'
  if (stype === 'interval') return `每 ${tpl.interval_minutes || 1} 分钟`
  return '手动触发'
}

export default function TemplatesPage() {
  const qc = useQueryClient()
  const navigate = useNavigate()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/templates')
  const canUpdate = can('put/api/v1/templates/{id}')
  const canRun = can('post/api/v1/templates/{id}/run')
  const canDelete = can('delete/api/v1/templates/{id}')

  // 筛选栏
  const [searchName, setSearchName] = useState('')
  const [filterProject, setFilterProject] = useState('__all__')
  const [filterEnabled, setFilterEnabled] = useState<'__all__' | 'enabled' | 'disabled'>('__all__')

  // 弹窗状态
  const [editorOpen, setEditorOpen] = useState(false)
  const [editing, setEditing] = useState<TaskTemplate | null>(null)
  const [runningTpl, setRunningTpl] = useState<TaskTemplate | null>(null)
  const [runName, setRunName] = useState('')
  const [runDesc, setRunDesc] = useState('')
  const [historyTpl, setHistoryTpl] = useState<TaskTemplate | null>(null)

  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines })

  const saveMutation = useMutation({
    mutationFn: (payload: RunnerFormSubmitPayload) => {
      const body: Omit<TaskTemplate, 'id'> = {
        name: payload.name,
        description: payload.description,
        project_id: payload.project_id,
        branch: payload.branch,
        parallelism: payload.parallelism,
        preferred_machine_code: payload.preferred_machine_code || undefined,
        target_os_types: payload.target_os_types,
        require_screen: payload.require_screen,
        timeout_seconds: payload.timeout_seconds,
        params: payload.params,
        extra_cli_args: payload.extra_cli_args || undefined,
        setup_script: payload.setup_script || undefined,
        setup_env: payload.setup_env,
        teardown_script: payload.teardown_script || undefined,
        teardown_env: payload.teardown_env,
        schedule_type: payload.schedule_type,
        interval_minutes: payload.interval_minutes,
        cron_expr: payload.cron_expr,
        cron_enabled: payload.cron_enabled,
      }
      return editing ? api.updateTemplate(editing.id, body) : api.createTemplate(body)
    },
    onSuccess: () => {
      toast.success(editing ? '执行模板已更新' : '执行模板已创建')
      setEditorOpen(false)
      setEditing(null)
      void qc.invalidateQueries({ queryKey: ['templates'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const toggleScheduleMutation = useMutation({
    mutationFn: (tpl: TaskTemplate) =>
      api.updateTemplate(tpl.id, {
        name: tpl.name,
        description: tpl.description,
        project_id: tpl.project_id,
        branch: tpl.branch,
        parallelism: tpl.parallelism,
        preferred_machine_code: tpl.preferred_machine_code,
        target_os_types: tpl.target_os_types,
        require_screen: tpl.require_screen,
        timeout_seconds: tpl.timeout_seconds,
        params: tpl.params,
        extra_cli_args: tpl.extra_cli_args,
        setup_script: tpl.setup_script,
        setup_env: tpl.setup_env,
        teardown_script: tpl.teardown_script,
        teardown_env: tpl.teardown_env,
        schedule_type: tpl.schedule_type || (tpl.cron_expr ? 'cron' : tpl.interval_minutes ? 'interval' : 'none'),
        interval_minutes: tpl.interval_minutes,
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
    mutationFn: ({ id, name, description }: { id: string; name?: string; description?: string }) =>
      api.runTemplate(id, { name, description }),
    onSuccess: (task) => {
      toast.success(`已触发任务：${task.name}`)
      setRunningTpl(null)
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      void qc.invalidateQueries({ queryKey: ['templates'] })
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

  const filteredTemplates = useMemo(() => {
    const q = searchName.trim().toLowerCase()
    return templates.filter((tpl) => {
      if (q && !tpl.name.toLowerCase().includes(q) && !(tpl.description || '').toLowerCase().includes(q)) {
        return false
      }
      if (filterProject !== '__all__' && tpl.project_id !== filterProject) {
        return false
      }
      if (filterEnabled === 'enabled' && !tpl.cron_enabled) return false
      if (filterEnabled === 'disabled' && tpl.cron_enabled) return false
      return true
    })
  }, [templates, searchName, filterProject, filterEnabled])

  const hasFilters = Boolean(searchName.trim() || filterProject !== '__all__' || filterEnabled !== '__all__')

  const getProject = (id: string) => projects.find((p) => p.id === id)

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">任务模板</h1>
        {canCreate && (
          <Button
            onClick={() => {
              setEditing(null)
              setEditorOpen(true)
            }}
          >
            <Plus className="mr-1.5 size-4" /> 新建模板
          </Button>
        )}
      </div>

      {/* 顶部筛选栏（对齐老版 TestX） */}
      <div className="flex flex-wrap items-center gap-2">
        <Input
          value={searchName}
          onChange={(e) => setSearchName(e.target.value)}
          placeholder="搜索模板名称或描述..."
          className="w-56"
        />
        <Select value={filterProject} onValueChange={setFilterProject}>
          <SelectTrigger className="w-44">
            <SelectValue placeholder="全部项目" />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">全部项目</SelectItem>
            {projects.map((p) => (
              <SelectItem key={p.id} value={p.id}>
                {p.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select value={filterEnabled} onValueChange={(v) => setFilterEnabled(v as '__all__' | 'enabled' | 'disabled')}>
          <SelectTrigger className="w-36">
            <SelectValue placeholder="定时状态" />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">全部状态</SelectItem>
            <SelectItem value="enabled">已启用定时</SelectItem>
            <SelectItem value="disabled">未启用定时</SelectItem>
          </SelectContent>
        </Select>
        {hasFilters && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => {
              setSearchName('')
              setFilterProject('__all__')
              setFilterEnabled('__all__')
            }}
          >
            <RotateCcw className="mr-1 size-3.5" /> 重置
          </Button>
        )}
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-1.5 text-base">
            模板列表（{filteredTemplates.length}）
            <HelpTip content="支持手动触发、固定间隔（分钟）与 5 段 Cron 定时调度；可一键立即执行或查看历史触发记录。" />
          </CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>模板名称</TableHead>
                <TableHead>所属项目</TableHead>
                <TableHead>执行配置</TableHead>
                <TableHead>定时触发</TableHead>
                <TableHead>启用</TableHead>
                <TableHead>上次触发</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filteredTemplates.map((tpl) => {
                const proj = getProject(tpl.project_id)
                const stype = tpl.schedule_type || (tpl.cron_expr ? 'cron' : tpl.interval_minutes ? 'interval' : 'none')
                const osList = tpl.target_os_types || []
                return (
                  <TableRow key={tpl.id}>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-medium">{tpl.name}</span>
                        {tpl.setup_script && <Badge variant="outline" className="text-[10px]">setup</Badge>}
                        {tpl.teardown_script && <Badge variant="outline" className="text-[10px]">teardown</Badge>}
                      </div>
                      {tpl.description && <div className="text-xs text-muted-foreground">{tpl.description}</div>}
                    </TableCell>
                    <TableCell>{proj?.name || tpl.project_id}</TableCell>
                    <TableCell>
                      <div className="space-y-0.5 text-xs">
                        <div>
                          {proj?.framework_name || '-'} · 并行 {tpl.parallelism || 1}
                          {osList.length > 0 ? ` · ${osList.join('/')}` : ''}
                        </div>
                        <div className="text-muted-foreground">
                          {tpl.preferred_machine_code ? `指定 ${tpl.preferred_machine_code}` : '自动分配'} ·{' '}
                          {tpl.branch || 'main'}
                        </div>
                      </div>
                    </TableCell>
                    <TableCell>
                      <div className="space-y-0.5 text-xs">
                        <div className="inline-flex items-center gap-1 font-mono">
                          <Clock className="size-3 text-muted-foreground" />
                          {scheduleSummary(tpl)}
                        </div>
                        {tpl.next_run_at && (
                          <div className="text-muted-foreground">下次 {formatTime(tpl.next_run_at)}</div>
                        )}
                      </div>
                    </TableCell>
                    <TableCell>
                      <Switch
                        checked={tpl.cron_enabled}
                        disabled={stype === 'none' || !canUpdate}
                        onCheckedChange={() => toggleScheduleMutation.mutate(tpl)}
                        aria-label={`启用 ${tpl.name} 定时`}
                      />
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(tpl.last_triggered_at)}</TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-1">
                        {canRun && (
                          <Button
                            size="icon"
                            variant="ghost"
                            title="立即执行"
                            onClick={() => {
                              setRunName('')
                              setRunDesc('')
                              setRunningTpl(tpl)
                            }}
                          >
                            <Play className="size-4" />
                          </Button>
                        )}
                        <Button
                          size="icon"
                          variant="ghost"
                          title="历史任务"
                          onClick={() => setHistoryTpl(tpl)}
                        >
                          <History className="size-4" />
                        </Button>
                        {canUpdate && (
                          <Button
                            size="icon"
                            variant="ghost"
                            title="编辑模板"
                            onClick={() => {
                              setEditing(tpl)
                              setEditorOpen(true)
                            }}
                          >
                            <Pencil className="size-4" />
                          </Button>
                        )}
                        {canDelete && (
                          <Button
                            size="icon"
                            variant="ghost"
                            className="text-destructive hover:text-destructive"
                            title="删除模板"
                            onClick={() => deleteMutation.mutate(tpl.id)}
                          >
                            <Trash2 className="size-4" />
                          </Button>
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {filteredTemplates.length === 0 && (
                <TableRow>
                  <TableCell colSpan={7} className="py-10 text-center text-sm text-muted-foreground">
                    暂无匹配的任务模板
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      {/* 共用 3 Tab 模板新建 / 编辑弹窗 */}
      <Dialog
        open={editorOpen}
        onOpenChange={(o) => {
          setEditorOpen(o)
          if (!o) setEditing(null)
        }}
      >
        <DialogContent className="flex max-h-[88vh] w-full flex-col sm:max-w-3xl">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑模板 · ${editing.name}` : '新建任务模板'}</DialogTitle>
          </DialogHeader>
          {editorOpen && (
            <RunnerForm
              key={editing?.id || 'new-template'}
              mode="template"
              initial={editing}
              projects={projects}
              frameworks={frameworks}
              machines={machines}
              submitting={saveMutation.isPending}
              onCancel={() => {
                setEditorOpen(false)
                setEditing(null)
              }}
              onSubmit={async (payload) => {
                await saveMutation.mutateAsync(payload)
              }}
            />
          )}
        </DialogContent>
      </Dialog>

      {/* 立即执行弹窗（支持覆盖本次任务名称与描述） */}
      <Dialog open={Boolean(runningTpl)} onOpenChange={(o) => !o && setRunningTpl(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>立即执行 · {runningTpl?.name}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-1">
            <div className="space-y-1.5">
              <Label>任务名称（留空默认按模板名与时间生成）</Label>
              <Input
                value={runName}
                onChange={(e) => setRunName(e.target.value)}
                placeholder={runningTpl?.name || ''}
              />
            </div>
            <div className="space-y-1.5">
              <Label>任务描述（可选）</Label>
              <Textarea
                rows={2}
                value={runDesc}
                onChange={(e) => setRunDesc(e.target.value)}
                placeholder={runningTpl?.description || '补充本次执行说明'}
                className="text-xs"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setRunningTpl(null)}>
              取消
            </Button>
            <Button
              disabled={runMutation.isPending}
              onClick={() =>
                runningTpl &&
                runMutation.mutate({
                  id: runningTpl.id,
                  name: runName.trim() || undefined,
                  description: runDesc.trim() || undefined,
                })
              }
            >
              {runMutation.isPending ? '提交中...' : '确认执行'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 模板历史任务弹窗 */}
      <TemplateHistoryDialog template={historyTpl} onClose={() => setHistoryTpl(null)} />
    </div>
  )
}
