import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useLocation, useNavigate, useParams, useSearchParams } from 'react-router-dom'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AlertTriangle,
  ArrowDown,
  Copy,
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
import { copyTextToClipboard } from '@/lib/clipboard'
import type { CaseResult, LogBatch } from '@/lib/types'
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
import {
  VirtualAnsiLog,
  appendBatchesToLineState,
  buildLineStateFromBatches,
  createLogLineStreamState,
  type LogLineStreamState,
} from '@/features/execution/ansi-log'
import { TaskActions, isTerminalTask, unhandledFailure } from '@/features/execution/actions'
import { resolveCasePassRateLabel } from '@/features/execution/pass-rate'
import { FailureAnalysisForm } from '@/features/failures/analysis-form'
import { useConsoleTabs } from '@/features/machines/console-tabs-context'
import { canOpenMachineConsole, machineDisplayName } from '@/features/machines/machine-utils'

const INITIAL_LOG_TAIL_BATCHES = 200
const LOG_HISTORY_PAGE_BATCHES = 200

function resolveCaseDurationSecs(row: Pick<CaseResult, 'started_at' | 'completed_at' | 'execution_time'>): number | null {
  if (row.started_at && row.completed_at) {
    const startMs = Date.parse(row.started_at)
    const endMs = Date.parse(row.completed_at)
    if (Number.isFinite(startMs) && Number.isFinite(endMs) && endMs >= startMs) {
      return (endMs - startMs) / 1000
    }
  }
  if (typeof row.execution_time === 'number' && Number.isFinite(row.execution_time) && row.execution_time >= 0) {
    return row.execution_time
  }
  return null
}

function formatCaseDuration(secs: number | null, verbose = false): string {
  if (secs == null) return ''
  if (secs < 60) return `${secs.toFixed(2)} s`
  const totalSecs = Math.max(0, secs)
  const h = Math.floor(totalSecs / 3600)
  const m = Math.floor((totalSecs % 3600) / 60)
  const rem = totalSecs % 60
  const human = h > 0 ? `${h}h ${m}m ${rem.toFixed(2)}s` : `${m}m ${rem.toFixed(2)}s`
  return verbose ? `${human}（${totalSecs.toFixed(2)} s）` : human
}

function useDebouncedValue<T>(value: T, delayMs: number): T {
  const [debounced, setDebounced] = useState(value)
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delayMs)
    return () => clearTimeout(timer)
  }, [value, delayMs])
  return debounced
}

export default function ExecutionDetailPage() {
  const { taskId = '' } = useParams()
  const location = useLocation()
  const navigate = useNavigate()
  const qc = useQueryClient()
  const [searchParams, setSearchParams] = useSearchParams()
  const { can } = useAuth()
  const { openTab } = useConsoleTabs()
  const canRetry = can('post/api/v1/tasks/{task_id}/retry')
  const canConsole = can('post/api/v1/machines/{machine_code}/console')

  // 用例筛选与后端真 SQL 分页
  const [selectedCase, setSelectedCase] = useState<CaseResult | null>(null)
  const [selectedKeys, setSelectedKeys] = useState<string[]>([])
  const [caseQuery, setCaseQuery] = useState('')
  const debouncedCaseQuery = useDebouncedValue(caseQuery, 200)
  const [caseMachine, setCaseMachine] = useState('__all__')
  const [caseStatus, setCaseStatus] = useState('__all__')
  const [casePage, setCasePage] = useState(1)
  const [casePageSize, setCasePageSize] = useState(10)

  // 任务信息 · 执行拓扑分页与筛选
  const [allocQuery, setAllocQuery] = useState('')
  const [allocStatus, setAllocStatus] = useState('__all__')
  const [allocPage, setAllocPage] = useState(1)
  const [allocPageSize, setAllocPageSize] = useState(10)

  useEffect(() => {
    setAllocQuery('')
    setAllocStatus('__all__')
    setAllocPage(1)
  }, [taskId])

  // 实时日志（尾读秒开 + SSE 推送 + 降级增量游标 + 上滚翻页 + 虚拟滚动）
  const [logMachine, setLogMachine] = useState('__all__')
  const [logSearch, setLogSearch] = useState('')
  const debouncedLogSearch = useDebouncedValue(logSearch, 200)
  const [logReloadSeq, setLogReloadSeq] = useState(0)
  const [logLineState, setLogLineState] = useState<LogLineStreamState>(createLogLineStreamState)
  const [logMachineOptions, setLogMachineOptions] = useState<string[]>([])
  const [logTotalBatches, setLogTotalBatches] = useState(0)
  const [logLoadedBatches, setLogLoadedBatches] = useState(0)
  const [hasMoreBefore, setHasMoreBefore] = useState(false)
  const [loadingInitialLogs, setLoadingInitialLogs] = useState(false)
  const [loadingBeforeLogs, setLoadingBeforeLogs] = useState(false)
  const [backfillingForSearch, setBackfillingForSearch] = useState(false)
  const [streamMode, setStreamMode] = useState<'idle' | 'sse' | 'poll' | 'done'>('idle')
  const [prependAnchorVersion, setPrependAnchorVersion] = useState(0)

  const logViewportRef = useRef<HTMLDivElement>(null)
  const followTailRef = useRef(true)
  const loadedBatchesRef = useRef<LogBatch[]>([])
  const firstBatchIdRef = useRef<number | null>(null)
  const lastBatchIdRef = useRef<number>(0)
  const pendingSseBatchesRef = useRef<LogBatch[]>([])
  const sseFlushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const loadingBeforeRef = useRef(false)

  const { data: task, refetch: refetchTask } = useQuery({
    queryKey: ['task', taskId],
    queryFn: () => api.getTask(taskId),
    enabled: Boolean(taskId),
    refetchInterval: (q) => (isTerminalTask(q.state.data) ? false : 3000),
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })

  const isTerminal = isTerminalTask(task)
  const caps = task?.framework_snapshot?.capabilities
  const parallelism = Math.max(1, Number(task?.parallelism || 1))
  const isDistributed = task?.execution_mode === 'distributed' || parallelism > 1

  const allowedTabs = useMemo(
    () => [
      ...(caps?.case_results ? ['results'] : []),
      'details',
      ...(caps?.shard_artifacts ? ['shards'] : []),
      'failure',
      'logs',
    ],
    [caps?.case_results, caps?.shard_artifacts],
  )
  const defaultTab = caps?.case_results ? 'results' : 'logs'
  const requestedTab = searchParams.get('tab') || ''
  const activeTab = allowedTabs.includes(requestedTab) ? requestedTab : defaultTab

  // 仅在「任务信息」Tab 时加载机器池（用于展示机器名称与控制台按钮）
  const { data: machines = [] } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    enabled: activeTab === 'details',
  })
  const machineMap = useMemo(() => {
    const map = new Map<string, (typeof machines)[number]>()
    for (const m of machines) map.set(m.machine_code, m)
    return map
  }, [machines])

  const project = useMemo(() => projects.find((p) => p.id === task?.project_id), [projects, task?.project_id])

  // Tab 1: 用例明细（后端真 SQL 分页 + 条件过滤，仅在「执行结果」Tab 激活）
  const {
    data: casesPage,
    refetch: refetchCases,
  } = useQuery({
    queryKey: ['task-cases-page', taskId, casePage, casePageSize, caseMachine, caseStatus, debouncedCaseQuery],
    queryFn: () =>
      api.listTaskCasesPage(taskId, {
        page: casePage,
        page_size: casePageSize,
        machine_code: caseMachine,
        status: caseStatus,
        keyword: debouncedCaseQuery,
      }),
    enabled: Boolean(taskId && caps?.case_results && activeTab === 'results'),
    placeholderData: keepPreviousData,
    refetchInterval: isTerminal ? false : 3000,
  })

  // 仅在「任务信息」Tab 或分布式任务需展示顶部并行数徽标时加载租约
  const { data: allocations = [], refetch: refetchAllocs } = useQuery({
    queryKey: ['task-allocs', taskId],
    queryFn: () => api.listTaskAllocations(taskId),
    enabled: Boolean(taskId && (activeTab === 'details' || isDistributed)),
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

  // 合并增量到达的日志批次（去重并 O(新增行) 增量更新虚拟行缓冲）
  const appendIncomingBatches = useCallback(
    (incoming: LogBatch[]) => {
      if (!incoming.length) return
      const fresh: LogBatch[] = []
      let maxId = lastBatchIdRef.current
      const newMachines = new Set<string>()
      for (const b of incoming) {
        const bid = Number(b.id || 0)
        if (bid > 0 && bid <= maxId) continue
        if (bid > maxId) maxId = bid
        fresh.push(b)
        if (b.machine_code) newMachines.add(b.machine_code)
      }
      if (!fresh.length) return
      lastBatchIdRef.current = maxId
      if (firstBatchIdRef.current === null && fresh[0]?.id) {
        firstBatchIdRef.current = fresh[0].id
      }
      loadedBatchesRef.current = [...loadedBatchesRef.current, ...fresh]
      setLogLoadedBatches(loadedBatchesRef.current.length)
      setLogTotalBatches((prev) => Math.max(prev + fresh.length, loadedBatchesRef.current.length))
      setLogLineState((prev) => appendBatchesToLineState(prev, fresh, logMachine))
      if (newMachines.size > 0) {
        setLogMachineOptions((prev) => {
          let changed = false
          const next = new Set(prev)
          for (const m of newMachines) {
            if (!next.has(m)) {
              next.add(m)
              changed = true
            }
          }
          return changed ? Array.from(next).sort() : prev
        })
      }
    },
    [logMachine],
  )

  const flushPendingSse = useCallback(() => {
    sseFlushTimerRef.current = null
    if (!pendingSseBatchesRef.current.length) return
    const queued = pendingSseBatchesRef.current
    pendingSseBatchesRef.current = []
    appendIncomingBatches(queued)
  }, [appendIncomingBatches])

  const enqueueSseBatch = useCallback(
    (batch: LogBatch) => {
      pendingSseBatchesRef.current.push(batch)
      if (!sseFlushTimerRef.current) {
        sseFlushTimerRef.current = setTimeout(flushPendingSse, 50)
      }
    },
    [flushPendingSse],
  )

  // 加载更早历史批次（滚动触顶 / 点击加载 / 搜索补齐共用）
  const loadEarlierLogs = useCallback(
    async (limit = LOG_HISTORY_PAGE_BATCHES): Promise<boolean> => {
      const beforeId = firstBatchIdRef.current
      if (!taskId || !beforeId || loadingBeforeRef.current) return false
      loadingBeforeRef.current = true
      setLoadingBeforeLogs(true)
      try {
        const res = await api.queryTaskLogs(taskId, {
          before_id: beforeId,
          limit,
          machine_code: logMachine,
        })
        if (res.items.length > 0) {
          const existingFirst = firstBatchIdRef.current
          const older = res.items.filter((b) => !existingFirst || !b.id || b.id < existingFirst)
          if (older.length > 0) {
            const merged = [...older, ...loadedBatchesRef.current]
            loadedBatchesRef.current = merged
            firstBatchIdRef.current = older[0].id ?? firstBatchIdRef.current
            setLogLoadedBatches(merged.length)
            setLogLineState(buildLineStateFromBatches(merged, logMachine))
            setPrependAnchorVersion((v) => v + 1)
          }
        }
        setLogTotalBatches((prev) => Math.max(prev, res.total_batches))
        setHasMoreBefore(res.has_more_before)
        if (res.machine_codes.length > 0) {
          setLogMachineOptions(res.machine_codes)
        }
        return res.has_more_before
      } finally {
        loadingBeforeRef.current = false
        setLoadingBeforeLogs(false)
      }
    },
    [taskId, logMachine],
  )

  // Tab 5 主驱动：仅在切入「实时日志」Tab 时执行尾部秒开 + SSE 实时直推（断流自动无缝降级为增量游标轮询）
  useEffect(() => {
    if (!taskId || activeTab !== 'logs') return
    let cancelled = false
    let es: EventSource | null = null
    let fallbackTimer: ReturnType<typeof setInterval> | null = null

    loadedBatchesRef.current = []
    firstBatchIdRef.current = null
    lastBatchIdRef.current = 0
    pendingSseBatchesRef.current = []
    if (sseFlushTimerRef.current) {
      clearTimeout(sseFlushTimerRef.current)
      sseFlushTimerRef.current = null
    }
    followTailRef.current = true
    setLogLineState(createLogLineStreamState())
    setLogLoadedBatches(0)
    setLogTotalBatches(0)
    setHasMoreBefore(false)
    setLoadingInitialLogs(true)
    setStreamMode('idle')

    const startIncrementalPollFallback = () => {
      if (cancelled || fallbackTimer) return
      setStreamMode('poll')
      fallbackTimer = setInterval(() => {
        if (cancelled) return
        void api
          .queryTaskLogs(taskId, {
            after_id: lastBatchIdRef.current,
            limit: 200,
            machine_code: logMachine,
          })
          .then((res) => {
            if (cancelled) return
            if (res.items.length > 0) appendIncomingBatches(res.items)
            if (res.machine_codes.length > 0) setLogMachineOptions(res.machine_codes)
            setLogTotalBatches((prev) => Math.max(prev, res.total_batches))
          })
          .catch(() => {})
      }, 2000)
    }

    void api
      .queryTaskLogs(taskId, {
        tail: INITIAL_LOG_TAIL_BATCHES,
        machine_code: logMachine,
      })
      .then((res) => {
        if (cancelled) return
        loadedBatchesRef.current = res.items
        firstBatchIdRef.current = res.first_id ?? res.items[0]?.id ?? null
        lastBatchIdRef.current = res.last_id ?? res.items[res.items.length - 1]?.id ?? 0
        setLogLoadedBatches(res.items.length)
        setLogTotalBatches(res.total_batches)
        setHasMoreBefore(res.has_more_before)
        setLogMachineOptions(res.machine_codes)
        setLogLineState(buildLineStateFromBatches(res.items, logMachine))
        setLoadingInitialLogs(false)

        if (isTerminal) {
          setStreamMode('done')
          return
        }

        if (typeof EventSource === 'undefined') {
          startIncrementalPollFallback()
          return
        }

        const streamUrl = api.taskLogsStreamUrl(taskId, {
          after_id: lastBatchIdRef.current,
          machine_code: logMachine,
        })
        es = new EventSource(streamUrl)
        setStreamMode('sse')

        es.addEventListener('batch', (evt) => {
          if (cancelled) return
          try {
            const batch = JSON.parse((evt as MessageEvent).data) as LogBatch
            enqueueSseBatch(batch)
          } catch {
            // ignore malformed frame
          }
        })

        es.addEventListener('done', () => {
          if (cancelled) return
          flushPendingSse()
          setStreamMode('done')
          es?.close()
          es = null
          void refetchTask()
        })

        es.onerror = () => {
          if (cancelled) return
          es?.close()
          es = null
          startIncrementalPollFallback()
        }
      })
      .catch(() => {
        if (!cancelled) {
          setLoadingInitialLogs(false)
          if (!isTerminal) startIncrementalPollFallback()
        }
      })

    return () => {
      cancelled = true
      if (es) es.close()
      if (fallbackTimer) clearInterval(fallbackTimer)
      if (sseFlushTimerRef.current) {
        clearTimeout(sseFlushTimerRef.current)
        sseFlushTimerRef.current = null
      }
    }
  }, [taskId, activeTab, logMachine, isTerminal, logReloadSeq, appendIncomingBatches, enqueueSseBatch, flushPendingSse, refetchTask])

  // 当用户输入搜索词且尚有未加载的早期历史日志时，后台自动分批补齐以保证全量检索不漏行
  useEffect(() => {
    if (activeTab !== 'logs' || !debouncedLogSearch.trim() || !hasMoreBefore) {
      setBackfillingForSearch(false)
      return
    }
    let cancelled = false
    setBackfillingForSearch(true)
    const run = async () => {
      let more = true
      while (more && !cancelled) {
        more = await loadEarlierLogs(300)
      }
      if (!cancelled) setBackfillingForSearch(false)
    }
    void run()
    return () => {
      cancelled = true
      setBackfillingForSearch(false)
    }
  }, [activeTab, debouncedLogSearch, hasMoreBefore, loadEarlierLogs])

  const retryMutation = useMutation({
    mutationFn: ({ caseKeys, mode }: { caseKeys: string[]; mode: 'failed' | 'selected' }) =>
      api.retryTaskCases(taskId, caseKeys, mode),
    onSuccess: (next) => {
      toast.success('重跑任务已创建')
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      void qc.invalidateQueries({ queryKey: ['tasks-page'] })
      navigate(`/test/execution/${next.id}`)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const pagedCases = casesPage?.items || []
  const caseTotal = casesPage?.total ?? 0
  const caseMachineOptions = casesPage?.machine_codes || []
  const caseTotalPages = Math.max(1, Math.ceil(caseTotal / casePageSize))
  const currentCasePage = Math.min(casePage, caseTotalPages)

  const failedCount = (task?.failed_cases || 0) + (task?.error_cases || 0)

  if (!task) {
    return <div className="py-12 text-center text-sm text-muted-foreground">正在加载任务详情...</div>
  }

  const back = (location.state as { from?: string } | null)?.from || '/test/execution'
  const reportHref = caps?.report_link ? safeHref(task.result_url) : undefined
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

  const filteredAllocations = allocations.filter((a) => {
    if (allocStatus !== '__all__' && a.status !== allocStatus) return false
    const kw = allocQuery.trim().toLowerCase()
    if (!kw) return true
    const m = machineMap.get(a.machine_code)
    const label = m ? `${machineDisplayName(m)} ${a.machine_code}` : a.machine_code
    return (
      label.toLowerCase().includes(kw) ||
      (a.role || '').toLowerCase().includes(kw) ||
      (a.failure_reason || '').toLowerCase().includes(kw)
    )
  })
  const allocTotal = filteredAllocations.length
  const allocTotalPages = Math.max(1, Math.ceil(allocTotal / allocPageSize))
  const currentAllocPage = Math.min(allocPage, allocTotalPages)
  const pagedAllocations = filteredAllocations.slice(
    (currentAllocPage - 1) * allocPageSize,
    currentAllocPage * allocPageSize,
  )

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
    if (caps?.case_results && activeTab === 'results') void refetchCases()
    if (activeTab === 'details' || isDistributed) void refetchAllocs()
    if (activeTab === 'logs') setLogReloadSeq((n) => n + 1)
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
    const a = document.createElement('a')
    a.href = api.taskLogsDownloadUrl(task.id, logMachine)
    a.download = `${task.id}-${logMachine === '__all__' ? 'all' : logMachine}.log`
    a.click()
  }

  const paramEntries = Object.entries(task.params || {})
  const logStatusText = isTerminal
    ? '执行已结束'
    : streamMode === 'sse'
      ? '实时推送中'
      : streamMode === 'poll'
        ? '增量刷新中'
        : '连接中...'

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
      {/* 状态与拓扑徽标栏 */}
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
        {task.git_commit && (
          <Badge
            variant="outline"
            className="cursor-pointer gap-1 font-mono text-xs"
            title={`Git Commit: ${task.git_commit}（点击复制）`}
            onClick={() => {
              void copyTextToClipboard(task.git_commit!).then(
                () => toast.success('已复制完整 Git Commit'),
                () => toast.error('复制失败，请手动选中复制'),
              )
            }}
          >
            {task.git_commit.slice(0, 8)}
          </Badge>
        )}
        {unhandledFailure(task, project, failureAnalysis) && <StatusBadge value="pending_handle" />}
        <span className="break-all text-xs text-muted-foreground">{task.id}</span>
      </div>

      {/* 进度条与执行/报告摘要 */}
      <div className="space-y-2">
        <div className="flex justify-between text-sm">
          <span>执行进度</span>
          <span className="tabular-nums">{Number(task.progress || 0).toFixed(0)}%</span>
        </div>
        <Progress value={Number(task.progress || 0)} />
        {task.summary && /(报告合并失败|未生成报告|未收到 Allure 分片)/.test(task.summary) ? (
          <div className="flex items-start gap-2 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground">
            <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
            <span className="break-all leading-relaxed">{task.summary}</span>
          </div>
        ) : task.status === 'aggregating' && task.summary ? (
          <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
            <LoaderCircle className="size-3.5 shrink-0 animate-spin text-primary" />
            <span className="break-all">{task.summary}</span>
          </p>
        ) : task.summary ? (
          <p className="break-all text-xs text-muted-foreground">{task.summary}</p>
        ) : !caps?.case_results ? (
          <p className="text-xs text-muted-foreground">
            {task.error_message ||
              (isTerminal
                ? task.status === 'completed'
                  ? '进程正常完成（退出码 0）'
                  : '任务已结束'
                : '执行中...')}
          </p>
        ) : null}
      </div>

      {/* 五列统计指标条（纯用例通过率驱动） */}
      {caps?.case_results && (
        <div className="metric-strip metric-strip-5">
          {[
            ['通过率', resolveCasePassRateLabel(task)],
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

      {/* 主内容 Tabs */}
      <Tabs key={task.id} value={activeTab} onValueChange={setActiveTab}>
        <TabsList className="max-w-full overflow-x-auto">
          {caps?.case_results && <TabsTrigger value="results">执行结果</TabsTrigger>}
          <TabsTrigger value="details">任务信息</TabsTrigger>
          {caps?.shard_artifacts && <TabsTrigger value="shards">分片产物 ({shards.length})</TabsTrigger>}
          <TabsTrigger value="failure">失败分析</TabsTrigger>
          <TabsTrigger value="logs">实时日志</TabsTrigger>
        </TabsList>

        {/* Tab 1: 执行结果（后端真 SQL 分页） */}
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
                    <SelectItem value="running">运行中</SelectItem>
                    <SelectItem value="pending">待执行</SelectItem>
                    <SelectItem value="passed">通过</SelectItem>
                    <SelectItem value="failed">失败</SelectItem>
                    <SelectItem value="error">错误</SelectItem>
                    <SelectItem value="skipped">跳过</SelectItem>
                    <SelectItem value="cancelled">已取消</SelectItem>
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
                    onClick={() => retryMutation.mutate({ caseKeys: selectedKeys, mode: 'selected' })}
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
                      onClick={() => retryMutation.mutate({ caseKeys: [], mode: 'failed' })}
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
                        {(() => {
                          const dur = resolveCaseDurationSecs(row)
                          return (
                            <TableCell
                              className="tabular-nums text-xs"
                              title={dur != null && dur >= 60 ? `${dur.toFixed(2)} s` : undefined}
                            >
                              {dur != null ? formatCaseDuration(dur) : '-'}
                            </TableCell>
                          )
                        })()}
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
              {caseTotal > 0 && (
                <TablePagination
                  total={caseTotal}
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

        {/* Tab 2: 任务信息 */}
        <TabsContent value="details" className="space-y-6 pt-5">
          <div className="detail-grid">
            {[
              ['项目', project?.name || task.project_id],
              ['测试框架', task.framework_snapshot?.display_name || task.framework_name],
              ['执行模式', isDistributed ? `分布式（目标并行 ${parallelism}）` : '独立节点（并行 1）'],
              ['目标系统', targetOsTypes.length ? targetOsTypes.join('、') : '不限'],
              ...(task.preferred_machine_code ? [['指定机器', task.preferred_machine_code]] : []),
              ['代码分支', task.branch || '默认分支'],
              [
                'Git Commit',
                task.git_commit ? (
                  <span className="inline-flex items-center gap-1.5 font-mono text-xs">
                    <span title={task.git_commit}>{task.git_commit.slice(0, 12)}</span>
                    <button
                      type="button"
                      className="inline-flex items-center rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
                      title={`复制完整 Commit SHA: ${task.git_commit}`}
                      onClick={() => {
                        void copyTextToClipboard(task.git_commit!).then(
                          () => toast.success('已复制完整 Git Commit'),
                          () => toast.error('复制失败，请手动选中复制'),
                        )
                      }}
                    >
                      <Copy className="size-3.5" />
                    </button>
                  </span>
                ) : (
                  '-'
                ),
              ],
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
              <div className="space-y-3">
                {allocations.length > 10 && (
                  <div className="filters">
                    <Input
                      className="filter-control"
                      placeholder="搜索机器名称 / 编码 / 说明"
                      value={allocQuery}
                      onChange={(e) => {
                        setAllocQuery(e.target.value)
                        setAllocPage(1)
                      }}
                    />
                    <div className="filter-control">
                      <Select
                        value={allocStatus}
                        onValueChange={(v) => {
                          setAllocStatus(v)
                          setAllocPage(1)
                        }}
                      >
                        <SelectTrigger className="w-full" aria-label="租约状态">
                          <SelectValue placeholder="租约状态" />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="__all__">全部状态</SelectItem>
                          <SelectItem value="allocated">已分配</SelectItem>
                          <SelectItem value="preparing">准备中</SelectItem>
                          <SelectItem value="running">运行中</SelectItem>
                          <SelectItem value="releasing">释放中</SelectItem>
                          <SelectItem value="released">已释放</SelectItem>
                          <SelectItem value="failed">失败</SelectItem>
                        </SelectContent>
                      </Select>
                    </div>
                    {(allocQuery.trim() || allocStatus !== '__all__') && (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => {
                          setAllocQuery('')
                          setAllocStatus('__all__')
                          setAllocPage(1)
                        }}
                      >
                        <RotateCcw className="size-3.5" data-icon="inline-start" />
                        重置
                      </Button>
                    )}
                  </div>
                )}
                <div className="data-table">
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
                        {pagedAllocations.map((a) => {
                          const m = machineMap.get(a.machine_code)
                          return (
                            <TableRow key={a.id}>
                              <TableCell>
                                <StatusBadge value={a.role} />
                              </TableCell>
                              <TableCell className="text-xs">
                                <div className="flex items-center gap-1.5">
                                  <span className="font-mono">
                                    {m ? `${machineDisplayName(m)} (${a.machine_code})` : a.machine_code}
                                  </span>
                                  {m && canOpenMachineConsole(m) && canConsole && (
                                    <Button
                                      type="button"
                                      size="icon"
                                      variant="ghost"
                                      className="size-6"
                                      title="在顶部标签页打开远程控制台（运行中默认观摩只读）"
                                      onClick={() => openTab({ machineCode: a.machine_code, label: machineDisplayName(m) })}
                                    >
                                      <MonitorPlay className="size-3.5 text-primary" />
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
                        {pagedAllocations.length === 0 && <EmptyTableRow colSpan={6} />}
                      </TableBody>
                    </Table>
                  </div>
                  {allocTotal > 0 && (
                    <TablePagination
                      total={allocTotal}
                      page={currentAllocPage}
                      pageSize={allocPageSize}
                      onPageChange={setAllocPage}
                      onPageSizeChange={(size) => {
                        setAllocPageSize(size)
                        setAllocPage(1)
                      }}
                    />
                  )}
                </div>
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

          {task.template_pre_clone_script && (
            <div className="space-y-2" data-testid="task-detail-template-pre-clone">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="text-base font-medium">模板机执行</h2>
                {task.template_pre_clone_shell && (
                  <Badge variant="outline" className="font-mono text-xs">
                    {shellBadgeLabel(task.template_pre_clone_shell)}
                  </Badge>
                )}
                {task.template_pre_clone_status === 'succeeded' || task.template_pre_clone_done ? (
                  <StatusBadge value="succeeded" />
                ) : task.template_pre_clone_status === 'failed' ? (
                  <StatusBadge value="failed" />
                ) : task.template_pre_clone_status === 'running' ? (
                  <StatusBadge value="preparing_template" />
                ) : (
                  <Badge variant="secondary" className="text-xs font-normal">
                    {isTerminal ? '未触发（无需克隆）' : '待触发（仅克隆前执行 1 次）'}
                  </Badge>
                )}
                {task.template_pre_clone_executed_at && (
                  <span className="text-xs text-muted-foreground">
                    执行时间：{formatTime(task.template_pre_clone_executed_at)}
                  </span>
                )}
              </div>
              <pre className="whitespace-pre-wrap break-all rounded-md border bg-muted/40 p-3 font-mono text-xs">
                {task.template_pre_clone_script}
              </pre>
              {task.template_pre_clone_output && (
                <div className="space-y-1">
                  <div className="text-xs text-muted-foreground">模板机执行输出</div>
                  <pre className="max-h-56 overflow-auto whitespace-pre-wrap break-all rounded-md border bg-muted/20 p-3 font-mono text-xs">
                    {task.template_pre_clone_output}
                  </pre>
                </div>
              )}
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

          {task.summary && (
            <div className="space-y-2">
              <h2 className="text-base font-medium">执行摘要</h2>
              <pre
                className={
                  /(报告合并失败|未生成报告|未收到 Allure 分片)/.test(task.summary)
                    ? 'whitespace-pre-wrap break-all rounded-md border border-warning/40 bg-warning/10 p-3 font-mono text-xs text-foreground'
                    : 'whitespace-pre-wrap break-all rounded-md border bg-muted/40 p-3 font-mono text-xs'
                }
              >
                {task.summary}
              </pre>
            </div>
          )}

          {task.error_message && (
            <pre className="whitespace-pre-wrap break-all rounded-md border border-destructive/30 bg-destructive/5 p-3 font-mono text-xs text-destructive">
              {task.error_message}
            </pre>
          )}
        </TabsContent>

        {/* Tab 3: 分片产物 */}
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

        {/* Tab 5: 实时日志（虚拟滚动 + SSE 推送 + 尾读秒开 + 后端全量流式下载） */}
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
              <IconButton label="刷新日志" onClick={() => setLogReloadSeq((n) => n + 1)}>
                <RefreshCw className={`size-4 ${loadingInitialLogs ? 'animate-spin' : ''}`} />
              </IconButton>
              <IconButton label="下载全量日志" disabled={logTotalBatches === 0} onClick={downloadLogFile}>
                <Download className="size-4" />
              </IconButton>
              <IconButton
                label="滚动到底部"
                disabled={logLineState.lines.length === 0}
                onClick={() => {
                  followTailRef.current = true
                  const el = logViewportRef.current
                  if (el) el.scrollTop = el.scrollHeight
                }}
              >
                <ArrowDown className="size-4" />
              </IconButton>
              <span className="text-xs text-muted-foreground tabular-nums">
                {logStatusText}
                {backfillingForSearch
                  ? ` · 补齐历史检索中 (${logLoadedBatches}/${logTotalBatches} 批)`
                  : logTotalBatches > logLoadedBatches
                    ? ` · 已载 ${logLoadedBatches}/${logTotalBatches} 批`
                    : ` · ${logTotalBatches} 批`}
              </span>
            </div>

            <VirtualAnsiLog
              lines={logLineState.lines}
              search={debouncedLogSearch}
              viewportRef={logViewportRef}
              followTailRef={followTailRef}
              hasMoreBefore={hasMoreBefore}
              loadingBefore={loadingBeforeLogs}
              onLoadBefore={() => void loadEarlierLogs()}
              emptyText={loadingInitialLogs ? '正在加载日志...' : '暂无日志'}
              prependAnchorVersion={prependAnchorVersion}
            />
          </div>
        </TabsContent>
      </Tabs>

      {/* 用例详情抽屉 */}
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
              ['耗时', formatCaseDuration(resolveCaseDurationSecs(selectedCase), true)],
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
