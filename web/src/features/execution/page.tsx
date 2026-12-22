import { useEffect, useMemo, useState } from 'react'
import { Link, Navigate, useLocation, useNavigate, useSearchParams } from 'react-router-dom'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { FileClock, Plus, RefreshCw, RotateCcw } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import type { Project, Task, TaskTemplate } from '@/lib/types'
import { useAuth } from '@/app/auth'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { CircularProgress } from '@/shared/circular-progress'
import { Editor, EmptyTableRow, IconButton, Page, TablePagination } from '@/shared/legacy-ui'
import { StatusBadge, statusLabels } from '@/shared/status-badge'
import { CaseSummary } from '@/features/execution/case-summary'
import { RunnerForm, type RunnerFormSubmitPayload } from '@/features/execution/runner-form'
import { TaskActions, isTerminalTask, unhandledFailure } from '@/features/execution/actions'

const FILTER_STATUSES = [
  'queued',
  'preparing',
  'collecting',
  'running',
  'aggregating',
  'completed',
  'failed',
  'cancelled',
  'timeout',
  'error',
] as const

function TopologyCell({ task }: { task: Task }) {
  const parallelism = Math.max(1, Number(task.parallelism || 1))
  const isDistributed = task.execution_mode === 'distributed' || parallelism > 1
  const osList = Array.isArray(task.target_os_types) ? task.target_os_types.filter(Boolean) : []
  const hostText = task.preferred_machine_code || (task.status === 'queued' ? '待分配' : '自动分配')
  return (
    <div className="space-y-1 text-xs">
      <div className="flex flex-wrap items-center gap-1">
        <Badge variant="secondary" className="px-1.5 py-0 text-[11px] font-normal">
          {isDistributed ? `分布式 ×${parallelism}` : '独立'}
        </Badge>
        <span className="text-foreground">{hostText}</span>
      </div>
      {osList.length > 0 && (
        <div className="truncate text-muted-foreground" title={osList.join(' / ')}>
          {osList.join(' / ')}
        </div>
      )}
    </div>
  )
}

export default function ExecutionListPage() {
  const qc = useQueryClient()
  const location = useLocation()
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/tasks')
  const canCreateTemplate = can('post/api/v1/templates')
  const legacyTemplatesTab = searchParams.get('tab') === 'templates'

  const [filterKeyword, setFilterKeyword] = useState('')
  const [debouncedKeyword, setDebouncedKeyword] = useState('')
  useEffect(() => {
    const timer = setTimeout(() => setDebouncedKeyword(filterKeyword), 200)
    return () => clearTimeout(timer)
  }, [filterKeyword])
  const [filterProject, setFilterProject] = useState(() => searchParams.get('project_id') || '__all__')
  const [filterTemplate, setFilterTemplate] = useState(() => searchParams.get('template_id') || '__all__')
  const [filterStatus, setFilterStatus] = useState(() => searchParams.get('status') || '__all__')
  const [filterFailureStatus, setFilterFailureStatus] = useState(
    () => searchParams.get('failure_status') || '__all__',
  )
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(10)

  useEffect(() => {
    const pid = searchParams.get('project_id') || '__all__'
    const tid = searchParams.get('template_id') || '__all__'
    const st = searchParams.get('status') || '__all__'
    const fst = searchParams.get('failure_status') || '__all__'
    setFilterProject((prev) => (prev === pid ? prev : pid))
    setFilterTemplate((prev) => (prev === tid ? prev : tid))
    setFilterStatus((prev) => (prev === st ? prev : st))
    setFilterFailureStatus((prev) => (prev === fst ? prev : fst))
    setPage(1)
  }, [searchParams])

  const createOpen = searchParams.get('create') === 'true'
  const openCreate = () =>
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev)
        next.set('create', 'true')
        return next
      },
      { replace: true },
    )
  const closeCreate = () =>
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev)
        next.delete('create')
        return next
      },
      { replace: true },
    )

  const { data: tasksPage, isFetching, refetch } = useQuery({
    queryKey: [
      'tasks-page',
      page,
      pageSize,
      filterProject,
      filterTemplate,
      filterStatus,
      filterFailureStatus,
      debouncedKeyword,
    ],
    queryFn: () =>
      api.listTasksPage({
        page,
        page_size: pageSize,
        project_id: filterProject,
        template_id: filterTemplate,
        status: filterStatus,
        failure_status: filterFailureStatus,
        keyword: debouncedKeyword,
        compact: true,
      }),
    enabled: !legacyTemplatesTab,
    placeholderData: keepPreviousData,
    refetchInterval: (q) => ((q.state.data?.active_count ?? 0) > 0 ? 5000 : 15000),
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })
  // 框架与机器池仅在打开「新建执行」抽屉时按需加载
  const { data: frameworks = [] } = useQuery({
    queryKey: ['frameworks'],
    queryFn: api.listFrameworks,
    enabled: createOpen,
  })
  const { data: machines = [] } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    enabled: createOpen,
  })

  const projectMap = useMemo(() => {
    const map = new Map<string, Project>()
    for (const p of projects) map.set(p.id, p)
    return map
  }, [projects])

  const templateMap = useMemo(() => {
    const map = new Map<string, TaskTemplate>()
    for (const t of templates) map.set(t.id, t)
    return map
  }, [templates])

  const analysisByTask = tasksPage?.failure_analyses || {}

  const refreshAll = () => {
    void qc.invalidateQueries({ queryKey: ['tasks-page'] })
    void qc.invalidateQueries({ queryKey: ['tasks'] })
    void qc.invalidateQueries({ queryKey: ['failure-analyses'] })
    void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
  }

  const createMutation = useMutation({
    mutationFn: (payload: RunnerFormSubmitPayload) =>
      api.createTask({
        name: payload.name,
        description: payload.description || undefined,
        template_id: payload.template_id || undefined,
        project_id: payload.project_id,
        branch: payload.branch || undefined,
        parallelism: payload.parallelism,
        preferred_machine_code: payload.preferred_machine_code || undefined,
        target_os_types: payload.target_os_types,
        timeout_seconds: payload.timeout_seconds,
        priority: payload.priority,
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
      }),
    onSuccess: (created) => {
      toast.success('任务已创建')
      closeCreate()
      refreshAll()
      if (created?.id) navigate(`/test/execution/${created.id}`)
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const saveAsTemplateMutation = useMutation({
    mutationFn: (payload: RunnerFormSubmitPayload) =>
      api.createTemplate({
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
      }),
    onSuccess: (created) => {
      toast.success(`已保存为模板「${created.name}」，可继续创建任务`)
      void qc.invalidateQueries({ queryKey: ['templates'] })
      void qc.invalidateQueries({ queryKey: ['workbench-timeline'] })
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const hasFilters = Boolean(
    filterKeyword.trim() ||
      filterProject !== '__all__' ||
      filterTemplate !== '__all__' ||
      filterStatus !== '__all__' ||
      filterFailureStatus !== '__all__',
  )

  const pagedRows = tasksPage?.items || []
  const totalTasks = tasksPage?.total ?? 0
  const totalPages = Math.max(1, Math.ceil(totalTasks / pageSize))
  const currentPage = Math.min(page, totalPages)

  const syncQueryFilter = (key: string, val: string) => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev)
        if (!val || val === '__all__') next.delete(key)
        else next.set(key, val)
        return next
      },
      { replace: true },
    )
  }

  if (legacyTemplatesTab) {
    return <Navigate to="/test/templates" replace />
  }

  return (
    <Page
      title="任务执行"
      actions={
        <>
          <IconButton label="刷新列表" onClick={() => void refetch()} disabled={isFetching}>
            <RefreshCw className={`size-4 ${isFetching ? 'animate-spin' : ''}`} />
          </IconButton>
          {canCreate && (
            <Button data-testid="exec-new-task-btn" onClick={openCreate}>
              <Plus data-icon="inline-start" />
              新建执行
            </Button>
          )}
        </>
      }
    >
      <div className="filters">
            <div className="filter-control">
              <Select
                value={filterProject}
                onValueChange={(v) => {
                  setFilterProject(v)
                  syncQueryFilter('project_id', v)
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
                value={filterTemplate}
                onValueChange={(v) => {
                  setFilterTemplate(v)
                  syncQueryFilter('template_id', v)
                  setPage(1)
                }}
              >
                <SelectTrigger className="w-full" data-testid="filter-template-select">
                  <SelectValue placeholder="全部模板" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__all__">全部模板</SelectItem>
                  {templates.map((tpl) => (
                    <SelectItem key={tpl.id} value={tpl.id}>
                      {tpl.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="filter-control">
              <Select
                value={filterStatus}
                onValueChange={(v) => {
                  setFilterStatus(v)
                  syncQueryFilter('status', v)
                  setPage(1)
                }}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="任务状态" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__all__">全部状态</SelectItem>
                  {FILTER_STATUSES.map((value) => (
                    <SelectItem key={value} value={value}>
                      {statusLabels[value] || value}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="filter-control">
              <Select
                value={filterFailureStatus}
                onValueChange={(v) => {
                  setFilterFailureStatus(v)
                  syncQueryFilter('failure_status', v)
                  setPage(1)
                }}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="失败处理状态" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__all__">全部失败状态</SelectItem>
                  <SelectItem value="pending_handle">待处理</SelectItem>
                  <SelectItem value="handled">已处理</SelectItem>
                </SelectContent>
              </Select>
            </div>

            <Input
              className="filter-control"
              placeholder="任务名称 / 框架"
              value={filterKeyword}
              onChange={(e) => {
                setFilterKeyword(e.target.value)
                setPage(1)
              }}
            />

            {hasFilters && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setFilterKeyword('')
                  setFilterProject('__all__')
                  setFilterTemplate('__all__')
                  setFilterStatus('__all__')
                  setFilterFailureStatus('__all__')
                  setSearchParams({}, { replace: true })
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
                    <TableHead>任务名称</TableHead>
                    <TableHead>项目</TableHead>
                    <TableHead>状态</TableHead>
                    <TableHead className="w-[68px]">进度</TableHead>
                    <TableHead>通过 / 总数</TableHead>
                    <TableHead>执行拓扑 / 系统</TableHead>
                    <TableHead className="whitespace-nowrap">创建时间</TableHead>
                    <TableHead className="w-[132px]">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {pagedRows.map((row) => {
                    const project = projectMap.get(row.project_id)
                    const tpl = row.template_id ? templateMap.get(row.template_id) : undefined
                    const analysis = analysisByTask[row.id]
                    const caps = row.framework_snapshot?.capabilities
                    const pendingFailure = unhandledFailure(row, project, analysis)
                    return (
                      <TableRow key={row.id}>
                        <TableCell>
                          <div className="space-y-1">
                            <Link
                              className="text-link block max-w-[210px] truncate font-medium"
                              title={row.name}
                              state={{ from: location.pathname + location.search }}
                              to={`/test/execution/${row.id}`}
                            >
                              {row.name}
                            </Link>
                            {row.template_id && (
                              <button
                                type="button"
                                data-testid="task-template-badge"
                                title={`点击筛选模板「${tpl?.name || row.template_id}」的全部任务`}
                                onClick={() => {
                                  setFilterTemplate(row.template_id!)
                                  syncQueryFilter('template_id', row.template_id!)
                                  setPage(1)
                                }}
                                className="inline-flex max-w-[190px] items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                              >
                                <FileClock className="size-2.5 shrink-0" />
                                <span className="truncate">{tpl?.name || '关联模板'}</span>
                              </button>
                            )}
                          </div>
                        </TableCell>
                        <TableCell>
                          <span className="block max-w-[140px] truncate" title={project?.name || row.project_id}>
                            {project?.name || row.project_id}
                          </span>
                        </TableCell>
                        <TableCell>
                          <div className="flex flex-wrap gap-1">
                            <StatusBadge value={row.status} />
                            {pendingFailure && <StatusBadge value="pending_handle" />}
                          </div>
                        </TableCell>
                        <TableCell>
                          <CircularProgress value={Number(row.progress || 0)} label={`${row.name}执行进度`} />
                        </TableCell>
                        <TableCell>
                          {caps?.case_results ? (
                            <CaseSummary task={row} />
                          ) : (
                            <span className="text-xs text-muted-foreground">
                              {row.summary ||
                                (isTerminalTask(row)
                                  ? row.status === 'completed'
                                    ? '进程正常完成'
                                    : row.result || '任务已结束'
                                  : '-')}
                            </span>
                          )}
                        </TableCell>
                        <TableCell>
                          <TopologyCell task={row} />
                        </TableCell>
                        <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                          {formatTime(row.created_at)}
                        </TableCell>
                        <TableCell>
                          <TaskActions task={row} showReport refresh={refreshAll} />
                        </TableCell>
                      </TableRow>
                    )
                  })}
                  {pagedRows.length === 0 && <EmptyTableRow colSpan={8} />}
                </TableBody>
              </Table>
            </div>
            {totalTasks > 0 && (
              <TablePagination
                total={totalTasks}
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

      <Editor
        open={createOpen && canCreate}
        onOpenChange={(open) => {
          if (!open) closeCreate()
        }}
        title="新建执行"
        wide
      >
        {createOpen && (
          <RunnerForm
            mode="task"
            projects={projects}
            frameworks={frameworks}
            machines={machines}
            templates={templates}
            submitting={createMutation.isPending}
            canSaveTemplate={canCreateTemplate}
            onSaveAsTemplate={async (payload) => saveAsTemplateMutation.mutateAsync(payload)}
            onCancel={closeCreate}
            onSubmit={async (payload) => {
              await createMutation.mutateAsync(payload)
            }}
          />
        )}
      </Editor>
    </Page>
  )
}
