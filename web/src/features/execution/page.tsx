import { useMemo, useState } from 'react'
import { Link, useLocation, useNavigate, useSearchParams } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus, RefreshCw, RotateCcw } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import type { FailureAnalysis, Project, Task } from '@/lib/types'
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
import {
  TaskActions,
  isFailureHandled,
  isTerminalTask,
  taskHasFailure,
  unhandledFailure,
} from '@/features/execution/actions'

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

  const [filterKeyword, setFilterKeyword] = useState('')
  const [filterProject, setFilterProject] = useState(() => searchParams.get('project_id') || '__all__')
  const [filterStatus, setFilterStatus] = useState(() => searchParams.get('status') || '__all__')
  const [filterFailureStatus, setFilterFailureStatus] = useState(
    () => searchParams.get('failure_status') || '__all__',
  )
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(10)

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

  const { data: tasks = [], isFetching, refetch } = useQuery({
    queryKey: ['tasks'],
    queryFn: api.listTasks,
    refetchInterval: 5000,
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines })
  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })
  const { data: triageItems = [] } = useQuery({
    queryKey: ['failure-analyses', 'all'],
    queryFn: () => api.listFailureAnalyses('all'),
    refetchInterval: 8000,
  })

  const projectMap = useMemo(() => {
    const map = new Map<string, Project>()
    for (const p of projects) map.set(p.id, p)
    return map
  }, [projects])

  const analysisMap = useMemo(() => {
    const map = new Map<string, FailureAnalysis>()
    for (const item of triageItems) {
      if (item.analysis) map.set(item.task.id, item.analysis)
    }
    return map
  }, [triageItems])

  const refreshAll = () => {
    void qc.invalidateQueries({ queryKey: ['tasks'] })
    void qc.invalidateQueries({ queryKey: ['failure-analyses'] })
  }

  const createMutation = useMutation({
    mutationFn: (payload: RunnerFormSubmitPayload) =>
      api.createTask({
        name: payload.name,
        description: payload.description || undefined,
        project_id: payload.project_id,
        branch: payload.branch || undefined,
        parallelism: payload.parallelism,
        preferred_machine_code: payload.preferred_machine_code || undefined,
        target_os_types: payload.target_os_types,
        timeout_seconds: payload.timeout_seconds,
        priority: payload.priority,
        params: payload.params,
        extra_cli_args: payload.extra_cli_args || undefined,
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

  const filtered = useMemo(() => {
    const q = filterKeyword.trim().toLowerCase()
    return tasks.filter((t) => {
      if (q && !t.name.toLowerCase().includes(q) && !t.framework_name.toLowerCase().includes(q)) {
        return false
      }
      if (filterProject !== '__all__' && t.project_id !== filterProject) return false
      if (filterStatus !== '__all__' && t.status !== filterStatus) return false
      if (filterFailureStatus === 'pending_handle') {
        if (!unhandledFailure(t, projectMap.get(t.project_id), analysisMap.get(t.id))) return false
      } else if (filterFailureStatus === 'handled') {
        if (!taskHasFailure(t) || !isFailureHandled(analysisMap.get(t.id))) return false
      }
      return true
    })
  }, [tasks, filterKeyword, filterProject, filterStatus, filterFailureStatus, projectMap, analysisMap])

  const hasFilters = Boolean(
    filterKeyword.trim() ||
      filterProject !== '__all__' ||
      filterStatus !== '__all__' ||
      filterFailureStatus !== '__all__',
  )

  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize))
  const currentPage = Math.min(page, totalPages)
  const pagedRows = filtered.slice((currentPage - 1) * pageSize, currentPage * pageSize)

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

  return (
    <Page
      title="任务执行"
      actions={
        <>
          <IconButton label="刷新列表" onClick={() => void refetch()} disabled={isFetching}>
            <RefreshCw className={`size-4 ${isFetching ? 'animate-spin' : ''}`} />
          </IconButton>
          {canCreate && (
            <Button onClick={openCreate}>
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
                const analysis = analysisMap.get(row.id)
                const caps = row.framework_snapshot?.capabilities
                const pendingFailure = unhandledFailure(row, project, analysis)
                return (
                  <TableRow key={row.id}>
                    <TableCell>
                      <Link
                        className="text-link block max-w-[210px] truncate font-medium"
                        title={row.name}
                        state={{ from: location.pathname + location.search }}
                        to={`/test/execution/${row.id}`}
                      >
                        {row.name}
                      </Link>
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
        {filtered.length > 0 && (
          <TablePagination
            total={filtered.length}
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
