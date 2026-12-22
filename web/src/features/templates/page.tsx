import { useEffect, useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { History, Pencil, Play, Plus, RotateCcw, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import type { TaskTemplate } from '@/lib/types'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog, Editor, EmptyTableRow, IconButton, Page, TablePagination } from '@/shared/legacy-ui'
import { StatusBadge } from '@/shared/status-badge'
import { RunnerForm, type RunnerFormSubmitPayload } from '@/features/execution/runner-form'

function TemplateHistory({ template, onNavigate }: { template: TaskTemplate; onNavigate: () => void }) {
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(10)
  const { data: tasks = [] } = useQuery({
    queryKey: ['template-tasks', template.id],
    queryFn: () => api.listTemplateTasks(template.id),
    refetchInterval: 10000,
  })
  const totalPages = Math.max(1, Math.ceil(tasks.length / pageSize))
  const currentPage = Math.min(page, totalPages)
  const paged = tasks.slice((currentPage - 1) * pageSize, currentPage * pageSize)

  return (
    <div className="data-table">
      <div className="table-scroll">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>任务</TableHead>
              <TableHead>状态</TableHead>
              <TableHead>创建时间</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {paged.map((row) => (
              <TableRow key={row.id}>
                <TableCell>
                  <Link className="text-link font-medium" to={`/test/execution/${row.id}`} onClick={onNavigate}>
                    {row.name}
                  </Link>
                </TableCell>
                <TableCell>
                  <StatusBadge value={row.status} />
                </TableCell>
                <TableCell className="text-xs text-muted-foreground">{formatTime(row.created_at)}</TableCell>
              </TableRow>
            ))}
            {paged.length === 0 && <EmptyTableRow colSpan={3} description="该模板尚未触发过任务" />}
          </TableBody>
        </Table>
      </div>
      {tasks.length > 0 && (
        <TablePagination
          total={tasks.length}
          page={currentPage}
          pageSize={pageSize}
          onPageChange={setPage}
          onPageSizeChange={(size) => {
            setPageSize(size)
            setPage(1)
          }}
        />
      )}
    </div>
  )
}

export function TemplatesPanel({
  embedded = false,
  createSignal = 0,
  onViewTasks,
}: {
  embedded?: boolean
  createSignal?: number
  onViewTasks?: (template: TaskTemplate) => void
}) {
  const qc = useQueryClient()
  const navigate = useNavigate()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/templates')
  const canUpdate = can('put/api/v1/templates/{id}')
  const canRun = can('post/api/v1/templates/{id}/run')
  const canDelete = can('delete/api/v1/templates/{id}')

  // 顶部筛选栏（对齐老版 TestX：模板名称 / 全部项目 / 定时状态）
  const [searchName, setSearchName] = useState('')
  const [filterProject, setFilterProject] = useState('__all__')
  const [filterEnabled, setFilterEnabled] = useState<'__all__' | 'enabled' | 'disabled'>('__all__')
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(10)

  // 弹窗与抽屉状态（对齐老版 TestX）
  const [editing, setEditing] = useState<TaskTemplate | null | undefined>(undefined)
  const [deleting, setDeleting] = useState<TaskTemplate | null>(null)
  const [runningTpl, setRunningTpl] = useState<TaskTemplate | null>(null)
  const [runName, setRunName] = useState('')
  const [runDesc, setRunDesc] = useState('')
  const [historyTpl, setHistoryTpl] = useState<TaskTemplate | null>(null)

  useEffect(() => {
    if (createSignal > 0 && canCreate) {
      setEditing(null)
    }
  }, [createSignal, canCreate])

  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines })

  const frameworkDisplayMap = useMemo(
    () =>
      new Map(frameworks.map((f) => [f.name.toLowerCase(), f.display_name || f.name])),
    [frameworks],
  )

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
        template_pre_clone_script: payload.template_pre_clone_script || undefined,
        template_pre_clone_shell: payload.template_pre_clone_shell || undefined,
        setup_script: payload.setup_script || undefined,
        setup_shell: payload.setup_shell || undefined,
        setup_env: payload.setup_env,
        teardown_script: payload.teardown_script || undefined,
        teardown_shell: payload.teardown_shell || undefined,
        teardown_env: payload.teardown_env,
        schedule_type: payload.schedule_type,
        interval_minutes: payload.interval_minutes,
        cron_expr: payload.cron_expr,
        cron_enabled: payload.cron_enabled,
      }
      return editing ? api.updateTemplate(editing.id, body) : api.createTemplate(body)
    },
    onSuccess: () => {
      toast.success('模板已保存')
      setEditing(undefined)
      void qc.invalidateQueries({ queryKey: ['templates'] })
      void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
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
        template_pre_clone_script: tpl.template_pre_clone_script,
        template_pre_clone_shell: tpl.template_pre_clone_shell,
        setup_script: tpl.setup_script,
        setup_shell: tpl.setup_shell,
        setup_env: tpl.setup_env,
        teardown_script: tpl.teardown_script,
        teardown_shell: tpl.teardown_shell,
        teardown_env: tpl.teardown_env,
        schedule_type: tpl.schedule_type || (tpl.cron_expr ? 'cron' : tpl.interval_minutes ? 'interval' : 'none'),
        interval_minutes: tpl.interval_minutes,
        cron_expr: tpl.cron_expr,
        cron_enabled: !tpl.cron_enabled,
      }),
    onSuccess: () => {
      toast.success('定时状态已更新')
      void qc.invalidateQueries({ queryKey: ['templates'] })
      void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const runMutation = useMutation({
    mutationFn: ({ id, name, description }: { id: string; name?: string; description?: string }) =>
      api.runTemplate(id, { name, description }),
    onSuccess: (task) => {
      toast.success('执行请求已受理')
      setRunningTpl(null)
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      void qc.invalidateQueries({ queryKey: ['tasks-page'] })
      void qc.invalidateQueries({ queryKey: ['templates'] })
      void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
      if (task?.id) navigate(`/test/execution/${task.id}`)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const filteredTemplates = useMemo(() => {
    const q = searchName.trim().toLowerCase()
    return templates.filter((tpl) => {
      if (q && !tpl.name.toLowerCase().includes(q) && !(tpl.description || '').toLowerCase().includes(q)) {
        return false
      }
      if (filterProject !== '__all__' && tpl.project_id !== filterProject) return false
      if (filterEnabled === 'enabled' && !tpl.cron_enabled) return false
      if (filterEnabled === 'disabled' && tpl.cron_enabled) return false
      return true
    })
  }, [templates, searchName, filterProject, filterEnabled])

  const hasFilters = Boolean(searchName.trim() || filterProject !== '__all__' || filterEnabled !== '__all__')
  const totalPages = Math.max(1, Math.ceil(filteredTemplates.length / pageSize))
  const currentPage = Math.min(page, totalPages)
  const pagedRows = filteredTemplates.slice((currentPage - 1) * pageSize, currentPage * pageSize)

  const getProject = (id: string) => projects.find((p) => p.id === id)

  const body = (
    <>
      <div className="filters">
        <Input
          className="filter-control"
          placeholder="模板名称"
          value={searchName}
          onChange={(e) => {
            setSearchName(e.target.value)
            setPage(1)
          }}
        />
        <div className="filter-control">
          <Select
            value={filterProject}
            onValueChange={(v) => {
              setFilterProject(v)
              setPage(1)
            }}
          >
            <SelectTrigger className="w-full">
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
        </div>
        <div className="filter-control">
          <Select
            value={filterEnabled}
            onValueChange={(v) => {
              setFilterEnabled(v as '__all__' | 'enabled' | 'disabled')
              setPage(1)
            }}
          >
            <SelectTrigger className="w-full">
              <SelectValue placeholder="定时状态" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__all__">全部定时状态</SelectItem>
              <SelectItem value="enabled">已启用</SelectItem>
              <SelectItem value="disabled">已停用</SelectItem>
            </SelectContent>
          </Select>
        </div>
        {hasFilters && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => {
              setSearchName('')
              setFilterProject('__all__')
              setFilterEnabled('__all__')
              setPage(1)
            }}
          >
            <RotateCcw className="size-3.5" data-icon="inline-start" />
            重置
          </Button>
        )}
      </div>

      <div className="data-table">
        <div className="table-scroll">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>模板名称</TableHead>
                <TableHead>项目</TableHead>
                <TableHead>执行配置</TableHead>
                <TableHead>定时触发</TableHead>
                <TableHead>启用</TableHead>
                <TableHead>更新时间</TableHead>
                <TableHead className="w-[160px]">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {pagedRows.map((row) => {
                const proj = getProject(row.project_id)
                const fwKey = String(proj?.framework_name || '').trim().toLowerCase()
                const frameworkLabel = frameworkDisplayMap.get(fwKey) || proj?.framework_name || '-'
                const parallelism = Math.max(1, Number(row.parallelism || 1))
                const osList = Array.isArray(row.target_os_types) ? row.target_os_types.filter(Boolean) : []
                const stype = row.schedule_type || (row.cron_expr ? 'cron' : row.interval_minutes ? 'interval' : 'none')
                return (
                  <TableRow key={row.id}>
                    <TableCell className="font-medium">{row.name}</TableCell>
                    <TableCell>{proj?.name || row.project_id}</TableCell>
                    <TableCell>
                      <div className="space-y-1 text-sm">
                        <div>
                          {frameworkLabel} · 并行 {parallelism}
                          {osList.length ? ` · ${osList.join('/')}` : ''}
                        </div>
                        <div className="text-xs text-muted-foreground">
                          {row.preferred_machine_code ? `指定 ${row.preferred_machine_code}` : '自动分配'} ·{' '}
                          {row.branch || '默认分支'}
                          {row.template_pre_clone_script ? ' · 含模板机执行' : ''}
                        </div>
                      </div>
                    </TableCell>
                    <TableCell>
                      <div className="space-y-1 text-sm">
                        <div>
                          {stype === 'cron'
                            ? row.cron_expr
                            : stype === 'interval'
                              ? `每 ${row.interval_minutes} 分钟`
                              : '手动触发'}
                        </div>
                        <div className="text-xs text-muted-foreground">下次 {formatTime(row.next_run_at)}</div>
                      </div>
                    </TableCell>
                    <TableCell>
                      <Switch
                        aria-label={`启用 ${row.name} 定时`}
                        checked={row.cron_enabled}
                        disabled={!canUpdate || stype === 'none'}
                        onCheckedChange={() => toggleScheduleMutation.mutate(row)}
                      />
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">
                      {formatTime(row.updated_at || row.created_at)}
                    </TableCell>
                    <TableCell>
                      <div className="flex items-center gap-1">
                        {canRun && (
                          <IconButton
                            label="立即执行"
                            onClick={() => {
                              setRunName('')
                              setRunDesc('')
                              setRunningTpl(row)
                            }}
                          >
                            <Play className="size-4" />
                          </IconButton>
                        )}
                        <IconButton
                          label={onViewTasks ? '筛选该模板任务' : '历史任务'}
                          onClick={() => (onViewTasks ? onViewTasks(row) : setHistoryTpl(row))}
                        >
                          <History className="size-4" />
                        </IconButton>
                        {canUpdate && (
                          <IconButton label="编辑" onClick={() => setEditing(row)}>
                            <Pencil className="size-4" />
                          </IconButton>
                        )}
                        {canDelete && (
                          <IconButton
                            label="删除"
                            className="text-destructive hover:text-destructive"
                            onClick={() => setDeleting(row)}
                          >
                            <Trash2 className="size-4" />
                          </IconButton>
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {pagedRows.length === 0 && <EmptyTableRow colSpan={7} />}
            </TableBody>
          </Table>
        </div>
        {filteredTemplates.length > 0 && (
          <TablePagination
            total={filteredTemplates.length}
            page={currentPage}
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(size) => {
              setPageSize(size)
              setPage(1)
            }}
          />
        )}
      </div>

      {/* 模板新建 / 编辑抽屉（对齐老版 Editor wide） */}
      <Editor
        open={editing !== undefined}
        onOpenChange={(open) => {
          if (!open) setEditing(undefined)
        }}
        title={editing ? '编辑模板' : '新建模板'}
        wide
      >
        {editing !== undefined && (
          <RunnerForm
            key={editing?.id || 'new'}
            mode="template"
            initial={editing}
            projects={projects}
            frameworks={frameworks}
            machines={machines}
            submitting={saveMutation.isPending}
            onCancel={() => setEditing(undefined)}
            onSubmit={async (payload) => {
              await saveMutation.mutateAsync(payload)
            }}
          />
        )}
      </Editor>

      {/* 历史任务抽屉（对齐老版 Editor wide） */}
      <Editor
        open={Boolean(historyTpl)}
        onOpenChange={(open) => {
          if (!open) setHistoryTpl(null)
        }}
        title={`${historyTpl?.name || ''} · 历史任务`}
        wide
      >
        {historyTpl && <TemplateHistory template={historyTpl} onNavigate={() => setHistoryTpl(null)} />}
      </Editor>

      {/* 立即执行对话框 */}
      <Editor
        open={Boolean(runningTpl)}
        onOpenChange={(open) => {
          if (!open) setRunningTpl(null)
        }}
        title="立即执行"
      >
        <div className="space-y-4 py-1">
          <div className="space-y-1.5">
            <Label>任务名称</Label>
            <Input
              value={runName}
              onChange={(e) => setRunName(e.target.value)}
              placeholder={runningTpl?.name || ''}
            />
          </div>
          <div className="space-y-1.5">
            <Label>任务描述</Label>
            <Textarea
              rows={3}
              value={runDesc}
              onChange={(e) => setRunDesc(e.target.value)}
              placeholder={runningTpl?.description || ''}
            />
          </div>
          <div className="flex justify-end gap-2 pt-2">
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
              {runMutation.isPending ? '提交中...' : '执行'}
            </Button>
          </div>
        </div>
      </Editor>

      <ConfirmDialog
        value={deleting ? { title: '删除模板', description: `确认删除“${deleting.name}”？历史任务将保留。` } : null}
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (!deleting) return
          await api.deleteTemplate(deleting.id)
          toast.success('模板已删除')
          void qc.invalidateQueries({ queryKey: ['templates'] })
          void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
        }}
      />
    </>
  )

  if (embedded) return body

  return (
    <Page
      title="任务模板"
      actions={
        canCreate && (
          <Button onClick={() => setEditing(null)}>
            <Plus data-icon="inline-start" />
            新建模板
          </Button>
        )
      }
    >
      {body}
    </Page>
  )
}

export default function TemplatesPage() {
  const navigate = useNavigate()
  return (
    <TemplatesPanel
      onViewTasks={(tpl) => navigate(`/test/execution?template_id=${encodeURIComponent(tpl.id)}`)}
    />
  )
}
