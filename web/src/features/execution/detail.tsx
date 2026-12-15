import { useMemo, useRef, useState } from 'react'
import { useLocation, useNavigate, useParams, useSearchParams } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowDown,
  Download,
  ExternalLink,
  LoaderCircle,
  MonitorPlay,
  RefreshCw,
  RotateCcw,
  X,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes, formatTime } from '@/lib/api'
import type { CaseResult } from '@/lib/types'
import { useAuth } from '@/app/auth'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Progress } from '@/components/ui/progress'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Editor, EmptyTableRow, IconButton, Page, TablePagination, safeHref } from '@/shared/legacy-ui'
import { shellBadgeLabel } from '@/shared/shell-select'
import { StatusBadge } from '@/shared/status-badge'
import { AnsiLog } from '@/features/execution/ansi-log'
import { TaskActions, isTerminalTask, unhandledFailure } from '@/features/execution/actions'
import { FailureAnalysisForm } from '@/features/failures/analysis-form'
import { isHCIManaged, machineDisplayName } from '@/features/machines/machine-utils'

export default function ExecutionDetailPage() {
  const { taskId = '' } = useParams()
  const location = useLocation()
  const navigate = useNavigate()
  const qc = useQueryClient()
  const [searchParams, setSearchParams] = useSearchParams()
  const { can } = useAuth()
  const canRetry = can('post/api/v1/tasks/{task_id}/retry')

  // 用例筛选与分页（对齐老版 TestX）
  const [selectedCase, setSelectedCase] = useState<CaseResult | null>(null)
  const [selectedKeys, setSelectedKeys] = useState<string[]>([])
  const [caseQuery, setCaseQuery] = useState('')
  const [caseMachine, setCaseMachine] = useState('__all__')
  const [caseStatus, setCaseStatus] = useState('__all__')
  const [casePage, setCasePage] = useState(1)
  const [casePageSize, setCasePageSize] = useState(10)

  // 日志筛选与机器切换
  const [logMachine, setLogMachine] = useState('__all__')
  const [logSearch, setLogSearch] = useState('')
  const logViewportRef = useRef<HTMLDivElement>(null)

  const { data: task, refetch: refetchTask } = useQuery({
    queryKey: ['task', taskId],
    queryFn: () => api.getTask(taskId),
    enabled: Boolean(taskId),
    refetchInterval: (q) => (isTerminalTask(q.state.data) ? false : 3000),
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines })
  const canConsole = can('post/api/v1/machines/{machine_code}/console')
  const machineMap = useMemo(() => {
    const map = new Map<string, (typeof machines)[number]>()
    for (const m of machines) map.set(m.machine_code, m)
    return map
  }, [machines])

  const isTerminal = isTerminalTask(task)
  const caps = task?.framework_snapshot?.capabilities
  const project = useMemo(() => projects.find((p) => p.id === task?.project_id), [projects, task?.project_id])

  const { data: cases = [], refetch: refetchCases } = useQuery({
    queryKey: ['task-cases', taskId],
    queryFn: () => api.listTaskCases(taskId),
    enabled: Boolean(taskId && caps?.case_results),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: allocations = [], refetch: refetchAllocs } = useQuery({
    queryKey: ['task-allocs', taskId],
    queryFn: () => api.listTaskAllocations(taskId),
    enabled: Boolean(taskId),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: logBatches = [], refetch: refetchLogs } = useQuery({
    queryKey: ['task-logs', taskId],
    queryFn: () => api.listTaskLogs(taskId),
    enabled: Boolean(taskId),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: shards = [], refetch: refetchShards } = useQuery({
    queryKey: ['task-shards', taskId],
    queryFn: () => api.listTaskShards(taskId),
    enabled: Boolean(taskId && caps?.shard_artifacts),
    refetchInterval: isTerminal ? false : 5000,
  })
  const { data: failureAnalysis, refetch: refetchFailure } = useQuery({
    queryKey: ['failure-analysis', taskId],
    queryFn: () => api.getTaskFailureAnalysis(taskId),
    enabled: Boolean(taskId),
  })

  const retryMutation = useMutation({
    mutationFn: (keys: string[]) => api.retryTaskCases(taskId, keys),
    onSuccess: (next) => {
      toast.success('重跑任务已创建')
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      navigate(`/test/execution/${next.id}`)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const caseMachineOptions = useMemo(() => {
    const set = new Set<string>()
    for (const c of cases) {
      if (c.machine_code) set.add(c.machine_code)
    }
    return [...set].sort()
  }, [cases])

  const filteredCases = useMemo(() => {
    const q = caseQuery.trim().toLowerCase()
    return cases.filter((c) => {
      if (q) {
        const hay = `${c.case_key} ${c.display_name || ''} ${c.case_id}`.toLowerCase()
        if (!hay.includes(q)) return false
      }
      if (caseMachine !== '__all__' && (c.machine_code || '') !== caseMachine) return false
      if (caseStatus !== '__all__' && c.status !== caseStatus) return false
      return true
    })
  }, [cases, caseQuery, caseMachine, caseStatus])

  const caseTotalPages = Math.max(1, Math.ceil(filteredCases.length / casePageSize))
  const currentCasePage = Math.min(casePage, caseTotalPages)
  const pagedCases = filteredCases.slice((currentCasePage - 1) * casePageSize, currentCasePage * casePageSize)

  const logMachineOptions = useMemo(() => {
    const set = new Set<string>()
    for (const b of logBatches) {
      if (b.machine_code) set.add(b.machine_code)
    }
    return [...set].sort()
  }, [logBatches])

  const mergedLogs = useMemo(() => {
    const out: string[] = []
    for (const batch of logBatches) {
      if (logMachine !== '__all__' && batch.machine_code !== logMachine) continue
      for (const item of batch.items || []) {
        const chunk = item.content || ''
        if (!chunk) continue
        if (out.length === 0 || out[out.length - 1].endsWith('\n')) {
          out.push(`[${batch.machine_code}][${item.stream}] ${chunk}`)
        } else {
          out.push(chunk)
        }
      }
    }
    return out.join('')
  }, [logBatches, logMachine])

  const failedCount = (task?.failed_cases || 0) + (task?.error_cases || 0)

  if (!task) {
    return <div className="py-12 text-center text-sm text-muted-foreground">正在加载任务详情...</div>
  }

  const back = (location.state as { from?: string } | null)?.from || '/test/execution'
  const reportHref = caps?.report_link ? safeHref(task.result_url) : undefined
  const parallelism = Math.max(1, Number(task.parallelism || 1))
  const isDistributed = task.execution_mode === 'distributed' || parallelism > 1
  const targetOsTypes = Array.isArray(task.target_os_types) ? task.target_os_types.filter(Boolean) : []
  const hasAnyCapability = Boolean(
    caps?.case_results ||
      caps?.case_retry ||
      caps?.case_queue_distributed ||
      caps?.shard_artifacts ||
      caps?.report_link ||
      caps?.custom_coordinator,
  )
  const activeWorkerCount = allocations.filter(
    (a) =>
      (a.role === 'worker' || a.role === 'standalone') &&
      ['allocated', 'preparing', 'running', 'releasing'].includes(a.status),
  ).length
  const uniqueMachineCount = new Set(allocations.map((a) => a.machine_code).filter(Boolean)).size

  const allowedTabs = [
    ...(caps?.case_results ? ['results'] : []),
    'details',
    ...(caps?.shard_artifacts ? ['shards'] : []),
    'failure',
    'logs',
  ]
  const defaultTab = caps?.case_results ? 'results' : 'logs'
  const requestedTab = searchParams.get('tab') || ''
  const activeTab = allowedTabs.includes(requestedTab) ? requestedTab : defaultTab

  const setActiveTab = (nextTab: string) => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev)
        next.set('tab', nextTab)
        return next
      },
      { replace: true },
    )
  }

  const refreshAll = () => {
    void refetchTask()
    if (caps?.case_results) void refetchCases()
    void refetchAllocs()
    void refetchLogs()
    if (caps?.shard_artifacts) void refetchShards()
    void refetchFailure()
  }

  const toggleKey = (key: string, checked: boolean) => {
    setSelectedKeys((prev) => (checked ? Array.from(new Set([...prev, key])) : prev.filter((k) => k !== key)))
  }

  const selectableVisibleKeys = pagedCases.map((c) => c.case_key).filter(Boolean)
  const allVisibleSelected =
    selectableVisibleKeys.length > 0 && selectableVisibleKeys.every((k) => selectedKeys.includes(k))
  const someVisibleSelected =
    !allVisibleSelected && selectableVisibleKeys.some((k) => selectedKeys.includes(k))

  const toggleAllVisible = (checked: boolean) => {
    if (checked) {
      setSelectedKeys((prev) => Array.from(new Set([...prev, ...selectableVisibleKeys])))
    } else {
      const visibleSet = new Set(selectableVisibleKeys)
      setSelectedKeys((prev) => prev.filter((k) => !visibleSet.has(k)))
    }
  }

  const downloadLogFile = () => {
    if (!mergedLogs) return
    const blob = new Blob([mergedLogs], { type: 'text/plain;charset=utf-8' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = `${task.id}-${logMachine === '__all__' ? 'all' : logMachine}.log`
    a.click()
    URL.revokeObjectURL(url)
  }

  const paramEntries = Object.entries(task.params || {})

  return (
    <Page
      title={task.name || '任务详情'}
      back={back}
      actions={
        <>
          <IconButton label="刷新" onClick={refreshAll}>
            <RefreshCw className="size-4" />
          </IconButton>
          <TaskActions task={task} refresh={refreshAll} deleted={() => navigate(back)} />
          {reportHref && (
            <Button asChild variant="outline">
              <a href={reportHref} target="_blank" rel="noreferrer">
                <ExternalLink data-icon="inline-start" />
                测试报告
              </a>
            </Button>
          )}
        </>
      }
    >
      {/* 状态与拓扑徽标栏（对齐老版 TestX） */}
      <div className="flex flex-wrap items-center gap-2">
        <StatusBadge value={task.status} />
        <StatusBadge value={isDistributed ? 'distributed' : 'standalone'} />
        {isDistributed && (
          <Badge variant="secondary">
            并行 {activeWorkerCount}/{parallelism}
          </Badge>
        )}
        <Badge variant="secondary">{task.framework_snapshot?.display_name || task.framework_name}</Badge>
        {!hasAnyCapability && <Badge variant="outline">基础进程模式</Badge>}
        {targetOsTypes.map((os) => (
          <Badge key={os} variant="outline">
            {os}
          </Badge>
        ))}
        {unhandledFailure(task, project, failureAnalysis) && <StatusBadge value="pending_handle" />}
        <span className="break-all text-xs text-muted-foreground">{task.id}</span>
      </div>

      {/* 进度条 */}
      <div className="space-y-2">
        <div className="flex justify-between text-sm">
          <span>执行进度</span>
          <span className="tabular-nums">{Number(task.progress || 0).toFixed(0)}%</span>
        </div>
        <Progress value={Number(task.progress || 0)} />
        {!caps?.case_results && (
          <p className="text-xs text-muted-foreground">
            {task.summary ||
              task.error_message ||
              (isTerminal
                ? task.status === 'completed'
                  ? '进程正常完成（退出码 0）'
                  : '任务已结束'
                : '执行中...')}
          </p>
        )}
      </div>

      {/* 四列统计指标条（仅当框架声明 case_results 时展示，对齐老版 metric-strip） */}
      {caps?.case_results && (
        <div className="metric-strip">
          {[
            ['总用例', task.total_cases || 0],
            ['通过', task.passed_cases || 0],
            ['失败 / 错误', `${task.failed_cases || 0} / ${task.error_cases || 0}`],
            ['跳过', task.skipped_cases || 0],
          ].map(([label, value]) => (
            <div className="metric" key={String(label)}>
              <span className="metric-label">{label}</span>
              <span className="metric-value">{value}</span>
            </div>
          ))}
        </div>
      )}

      {/* 主内容 Tabs（对齐老版 TestX：执行结果 / 任务信息 / 分片产物 / 失败分析 / 实时日志，按能力动态显隐） */}
      <Tabs key={task.id} value={activeTab} onValueChange={setActiveTab}>
        <TabsList className="max-w-full overflow-x-auto">
          {caps?.case_results && <TabsTrigger value="results">执行结果</TabsTrigger>}
          <TabsTrigger value="details">任务信息</TabsTrigger>
          {caps?.shard_artifacts && <TabsTrigger value="shards">分片产物 ({shards.length})</TabsTrigger>}
          <TabsTrigger value="failure">失败分析</TabsTrigger>
          <TabsTrigger value="logs">实时日志</TabsTrigger>
        </TabsList>

        {/* Tab 1: 执行结果（仅 case_results=true） */}
        {caps?.case_results && (
          <TabsContent value="results" className="space-y-4 pt-4">
            <div className="filters">
              <Input
                className="filter-control"
                placeholder="搜索 NodeID"
                value={caseQuery}
                onChange={(e) => {
                  setCaseQuery(e.target.value)
                  setCasePage(1)
                }}
              />
              <div className="filter-control">
                <Select
                  value={caseMachine}
                  onValueChange={(v) => {
                    setCaseMachine(v)
                    setCasePage(1)
                  }}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder="执行机" />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="__all__">全部执行机</SelectItem>
                    {caseMachineOptions.map((m) => (
                      <SelectItem key={m} value={m}>
                        {m}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="filter-control">
                <Select
                  value={caseStatus}
                  onValueChange={(v) => {
                    setCaseStatus(v)
                    setCasePage(1)
                  }}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder="用例状态" />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="__all__">全部状态</SelectItem>
                    <SelectItem value="passed">通过</SelectItem>
                    <SelectItem value="failed">失败</SelectItem>
                    <SelectItem value="error">错误</SelectItem>
                    <SelectItem value="skipped">跳过</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              {(caseQuery.trim() || caseMachine !== '__all__' || caseStatus !== '__all__') && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    setCaseQuery('')
                    setCaseMachine('__all__')
                    setCaseStatus('__all__')
                    setCasePage(1)
                  }}
                >
                  <RotateCcw className="size-3.5" data-icon="inline-start" />
                  重置
                </Button>
              )}
            </div>

            {caps?.case_retry && canRetry && (
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-sm text-muted-foreground">已选 {selectedKeys.length} 条</span>
                <div className="flex flex-wrap gap-2">
                  <Button
                    variant="outline"
                    disabled={!selectedKeys.length || retryMutation.isPending || !isTerminal}
                    onClick={() => retryMutation.mutate(selectedKeys)}
                  >
                    {retryMutation.isPending ? (
                      <LoaderCircle data-icon="inline-start" className="animate-spin" />
                    ) : (
                      <RotateCcw data-icon="inline-start" />
                    )}
                    重跑所选
                  </Button>
                  {failedCount > 0 && (
                    <Button
                      variant="outline"
                      disabled={retryMutation.isPending || !isTerminal}
                      onClick={() => retryMutation.mutate([])}
                    >
                      {retryMutation.isPending ? (
                        <LoaderCircle data-icon="inline-start" className="animate-spin" />
                      ) : (
                        <RotateCcw data-icon="inline-start" />
                      )}
                      重跑失败/错误
                    </Button>
                  )}
                </div>
              </div>
            )}

            <div className="data-table">
              <div className="table-scroll">
                <Table>
                  <TableHeader>
                    <TableRow>
                      {caps?.case_retry && canRetry && (
                        <TableHead className="w-10">
                          <Checkbox
                            aria-label="全选"
                            disabled={!selectableVisibleKeys.length}
                            checked={allVisibleSelected ? true : someVisibleSelected ? 'indeterminate' : false}
                            onCheckedChange={(v) => toggleAllVisible(Boolean(v))}
                          />
                        </TableHead>
                      )}
                      <TableHead className="min-w-[260px]">NodeID</TableHead>
                      <TableHead>执行机</TableHead>
                      <TableHead>状态</TableHead>
                      <TableHead>耗时</TableHead>
                      <TableHead>开始时间</TableHead>
                      <TableHead>结束时间</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {pagedCases.map((row) => (
                      <TableRow key={row.case_id}>
                        {caps?.case_retry && canRetry && (
                          <TableCell>
                            <Checkbox
                              aria-label={`选择 ${row.case_key}`}
                              checked={selectedKeys.includes(row.case_key)}
                              onCheckedChange={(v) => toggleKey(row.case_key, Boolean(v))}
                            />
                          </TableCell>
                        )}
                        <TableCell>
                          <button
                            type="button"
                            className="text-link text-left break-all"
                            onClick={() => setSelectedCase(row)}
                          >
                            {row.case_key || row.display_name || row.case_id}
                          </button>
                        </TableCell>
                        <TableCell className="font-mono text-xs text-muted-foreground">
                          {row.machine_code || '-'}
                        </TableCell>
                        <TableCell>
                          <StatusBadge value={row.status} />
                        </TableCell>
                        <TableCell className="tabular-nums text-xs">
                          {`${Number(row.execution_time || 0).toFixed(2)} s`}
                        </TableCell>
                        <TableCell className="text-xs text-muted-foreground">{formatTime(row.started_at)}</TableCell>
                        <TableCell className="text-xs text-muted-foreground">{formatTime(row.completed_at)}</TableCell>
                      </TableRow>
                    ))}
                    {pagedCases.length === 0 && (
                      <EmptyTableRow colSpan={caps?.case_retry && canRetry ? 7 : 6} />
                    )}
                  </TableBody>
                </Table>
              </div>
              {filteredCases.length > 0 && (
                <TablePagination
                  total={filteredCases.length}
                  page={currentCasePage}
                  pageSize={casePageSize}
                  onPageChange={setCasePage}
                  onPageSizeChange={(size) => {
                    setCasePageSize(size)
                    setCasePage(1)
                  }}
                />
              )}
            </div>
          </TabsContent>
        )}

        {/* Tab 2: 任务信息（对齐老版 TestX detail-grid + 执行拓扑 + 任务前/后命令 + 执行参数） */}
        <TabsContent value="details" className="space-y-6 pt-5">
          <div className="detail-grid">
            {[
              ['项目', project?.name || task.project_id],
              ['测试框架', task.framework_snapshot?.display_name || task.framework_name],
              ['执行模式', isDistributed ? `分布式（目标并行 ${parallelism}）` : '独立节点（并行 1）'],
              ['目标系统', targetOsTypes.length ? targetOsTypes.join('、') : '不限'],
              ...(task.preferred_machine_code ? [['指定机器', task.preferred_machine_code]] : []),
              ['代码分支', task.branch || '默认分支'],
              ['超时', `${task.timeout_seconds || 0} 秒`],
              ['优先级', task.priority || 1],
              ['创建时间', formatTime(task.created_at)],
              ['开始时间', formatTime(task.started_at)],
              ['完成时间', formatTime(task.completed_at)],
              ...(task.extra_cli_args ? [['附加参数', task.extra_cli_args]] : []),
            ].map(([label, value]) => (
              <div key={String(label)}>
                <div className="mb-2 text-xs text-muted-foreground">{label}</div>
                <div className="break-all text-sm">{value || '-'}</div>
              </div>
            ))}
          </div>

          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-base font-medium">
                {caps?.case_queue_distributed || caps?.custom_coordinator || isDistributed ? '执行拓扑' : '执行节点'}
              </h2>
              <span className="text-xs text-muted-foreground">
                {allocations.length > uniqueMachineCount
                  ? `共 ${uniqueMachineCount} 台机器 · ${allocations.length} 条记录`
                  : `共分配 ${uniqueMachineCount} 台机器`}
              </span>
            </div>
            {allocations.length > 0 ? (
              <div className="table-scroll">
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>角色</TableHead>
                      <TableHead>机器</TableHead>
                      <TableHead>租约状态</TableHead>
                      <TableHead>完成批次</TableHead>
                      <TableHead>分配时间</TableHead>
                      <TableHead>说明</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {allocations.map((a) => {
                      const m = machineMap.get(a.machine_code)
                      return (
                        <TableRow key={a.id}>
                          <TableCell>
                            <StatusBadge value={a.role} />
                          </TableCell>
                          <TableCell className="text-xs">
                            <div className="flex items-center gap-1.5">
                              <span className="font-mono">{m ? `${machineDisplayName(m)} (${a.machine_code})` : a.machine_code}</span>
                              {m && isHCIManaged(m) && canConsole && (
                                <Button size="icon" variant="ghost" className="size-6" asChild title="打开远程控制台（运行中默认观摩只读）">
                                  <a
                                    href={`/test/machines/${encodeURIComponent(a.machine_code)}/console`}
                                    target="_blank"
                                    rel="noreferrer"
                                  >
                                    <MonitorPlay className="size-3.5 text-primary" />
                                  </a>
                                </Button>
                              )}
                            </div>
                          </TableCell>
                          <TableCell>
                            <StatusBadge value={a.status} />
                          </TableCell>
                          <TableCell className="tabular-nums">{a.batches_completed}</TableCell>
                          <TableCell className="text-xs text-muted-foreground">{formatTime(a.allocated_at)}</TableCell>
                          <TableCell className="text-xs text-muted-foreground">{a.failure_reason || '-'}</TableCell>
                        </TableRow>
                      )
                    })}
                  </TableBody>
                </Table>
              </div>
            ) : (
              <div className="rounded-md border border-dashed p-4 text-sm text-muted-foreground">
                暂无拓扑分配记录
              </div>
            )}
          </div>

          {task.description && (
            <div className="space-y-2">
              <h2 className="text-base font-medium">任务描述</h2>
              <p className="whitespace-pre-wrap text-sm">{task.description}</p>
            </div>
          )}

          {task.setup_script && (
            <div className="space-y-2">
              <div className="flex items-center gap-2">
                <h2 className="text-base font-medium">任务前执行</h2>
                {task.setup_shell && (
                  <Badge variant="outline" className="font-mono text-xs">
                    {shellBadgeLabel(task.setup_shell)}
                  </Badge>
                )}
              </div>
              <pre className="whitespace-pre-wrap break-all rounded-md border bg-muted/40 p-3 font-mono text-xs">
                {task.setup_script}
              </pre>
            </div>
          )}

          <div className="space-y-2">
            <h2 className="text-base font-medium">执行参数</h2>
            <div className="table-scroll">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead className="w-60">参数</TableHead>
                    <TableHead>值</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {paramEntries.map(([k, v]) => (
                    <TableRow key={k}>
                      <TableCell className="font-mono text-xs">{k}</TableCell>
                      <TableCell className="font-mono text-xs break-all">
                        {typeof v === 'object' ? JSON.stringify(v) : String(v)}
                      </TableCell>
                    </TableRow>
                  ))}
                  {paramEntries.length === 0 && (
                    <TableRow>
                      <TableCell colSpan={2} className="py-6 text-center text-xs text-muted-foreground">
                        无额外执行参数
                      </TableCell>
                    </TableRow>
                  )}
                </TableBody>
              </Table>
            </div>
          </div>

          {task.teardown_script && (
            <div className="space-y-2">
              <div className="flex items-center gap-2">
                <h2 className="text-base font-medium">任务后执行</h2>
                {task.teardown_shell && (
                  <Badge variant="outline" className="font-mono text-xs">
                    {shellBadgeLabel(task.teardown_shell)}
                  </Badge>
                )}
              </div>
              <pre className="whitespace-pre-wrap break-all rounded-md border bg-muted/40 p-3 font-mono text-xs">
                {task.teardown_script}
              </pre>
            </div>
          )}

          {task.error_message && (
            <pre className="whitespace-pre-wrap break-all rounded-md border border-destructive/30 bg-destructive/5 p-3 font-mono text-xs text-destructive">
              {task.error_message}
            </pre>
          )}
        </TabsContent>

        {/* Tab 3: 分片产物（仅 shard_artifacts=true） */}
        {caps?.shard_artifacts && (
          <TabsContent value="shards" className="pt-4">
            <div className="table-scroll">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>分片文件名</TableHead>
                    <TableHead>类型</TableHead>
                    <TableHead>来源机器</TableHead>
                    <TableHead>大小</TableHead>
                    <TableHead className="w-28 text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {shards.map((s) => (
                    <TableRow key={s.shard_id}>
                      <TableCell className="font-mono text-xs">{s.shard_name}</TableCell>
                      <TableCell>
                        <Badge variant="secondary">{s.kind}</Badge>
                      </TableCell>
                      <TableCell className="font-mono text-xs">{s.machine_code || '-'}</TableCell>
                      <TableCell className="tabular-nums text-xs">{formatBytes(s.size_bytes)}</TableCell>
                      <TableCell className="text-right">
                        <Button variant="ghost" size="sm" asChild>
                          <a href={api.shardDownloadUrl(task.id, s.shard_id)}>
                            <Download className="mr-1 size-3.5" /> 下载
                          </a>
                        </Button>
                      </TableCell>
                    </TableRow>
                  ))}
                  {shards.length === 0 && <EmptyTableRow colSpan={5} />}
                </TableBody>
              </Table>
            </div>
          </TabsContent>
        )}

        {/* Tab 4: 失败分析 */}
        <TabsContent value="failure" className="pt-5">
          <div className="max-w-3xl">
            <FailureAnalysisForm taskId={task.id} onSaved={refreshAll} />
          </div>
        </TabsContent>

        {/* Tab 5: 实时日志（对齐老版 log-console 与顶部工具栏） */}
        <TabsContent value="logs" className="pt-4">
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              {logMachineOptions.length > 0 && (
                <div className="w-56">
                  <Select value={logMachine} onValueChange={setLogMachine}>
                    <SelectTrigger className="w-full" aria-label="日志来源机器">
                      <SelectValue placeholder="全部机器" />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="__all__">全部机器</SelectItem>
                      {logMachineOptions.map((m) => (
                        <SelectItem key={m} value={m}>
                          {m}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              )}
              <div className="flex min-w-0 flex-1 basis-64 gap-1 sm:max-w-md">
                <Input
                  aria-label="搜索日志"
                  placeholder="搜索日志关键词高亮..."
                  value={logSearch}
                  onChange={(e) => setLogSearch(e.target.value)}
                />
                {logSearch && (
                  <IconButton label="清除日志搜索" onClick={() => setLogSearch('')}>
                    <X className="size-4" />
                  </IconButton>
                )}
              </div>
              <IconButton label="刷新日志" onClick={() => void refetchLogs()}>
                <RefreshCw className="size-4" />
              </IconButton>
              <IconButton label="下载全量日志" disabled={!mergedLogs} onClick={downloadLogFile}>
                <Download className="size-4" />
              </IconButton>
              <IconButton
                label="滚动到底部"
                disabled={!mergedLogs}
                onClick={() => {
                  const el = logViewportRef.current
                  if (el) el.scrollTop = el.scrollHeight
                }}
              >
                <ArrowDown className="size-4" />
              </IconButton>
              <span className="text-xs text-muted-foreground">
                {isTerminal ? '执行已结束' : '实时刷新中'} · {logBatches.length} 批
              </span>
            </div>

            <div ref={logViewportRef} className="log-console" role="log" aria-label="执行日志">
              {mergedLogs ? (
                <AnsiLog content={mergedLogs} search={logSearch} />
              ) : (
                <span className="text-muted-foreground">暂无日志</span>
              )}
            </div>
          </div>
        </TabsContent>
      </Tabs>

      {/* 用例详情抽屉（对齐老版点击 NodeID 弹窗查看完整堆栈与输出） */}
      <Editor
        open={Boolean(selectedCase)}
        onOpenChange={(open) => {
          if (!open) setSelectedCase(null)
        }}
        title="执行用例详情"
        wide
      >
        {selectedCase && (
          <dl className="space-y-4 text-sm">
            {[
              ['NodeID / CaseKey', selectedCase.case_key],
              ['用例名称', selectedCase.display_name],
              ['状态', selectedCase.status],
              ['执行机', selectedCase.machine_code],
              ['耗时', selectedCase.execution_time != null ? `${selectedCase.execution_time.toFixed(2)} s` : ''],
              ['开始时间', selectedCase.started_at ? formatTime(selectedCase.started_at) : ''],
              ['结束时间', selectedCase.completed_at ? formatTime(selectedCase.completed_at) : ''],
              ['错误类型', selectedCase.error_type],
              ['错误信息', selectedCase.error_message],
              ['堆栈信息', selectedCase.stack_trace],
              ['标准输出', selectedCase.output],
            ]
              .filter(([, value]) => value != null && value !== '')
              .map(([label, value]) => (
                <div key={String(label)}>
                  <dt className="mb-1 text-xs text-muted-foreground">{label}</dt>
                  <dd className="whitespace-pre-wrap break-all font-mono text-xs">{String(value)}</dd>
                </div>
              ))}
          </dl>
        )}
      </Editor>
    </Page>
  )
}
