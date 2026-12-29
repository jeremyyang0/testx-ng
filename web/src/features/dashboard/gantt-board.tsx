import { useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import {
  CalendarClock,
  ClipboardList,
  Clock,
  Cpu,
  ListOrdered,
  Monitor,
  Plus,
  RefreshCw,
} from 'lucide-react'
import { api } from '@/lib/api'
import type {
  Machine,
  WorkbenchTimelineItem,
  WorkbenchTimelineKind,
  WorkbenchTimelineWindow,
} from '@/lib/types'
import { cn } from '@/lib/utils'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { HelpTip } from '@/shared/help-tip'
import { computeCasePassRate, formatCasePassRate } from '@/features/execution/pass-rate'
import { machineDisplayName } from '@/features/machines/machine-utils'

type GanttViewMode = 'chronological' | 'machine'

const WINDOW_OPTIONS: Array<{ value: WorkbenchTimelineWindow; label: string }> = [
  { value: '6h', label: '近 6 小时' },
  { value: 'today', label: '今天' },
  { value: '24h', label: '近 24 小时' },
  { value: '7d', label: '近 7 天' },
]

const KIND_OPTIONS: Array<{ value: WorkbenchTimelineKind; label: string }> = [
  { value: 'all', label: '全部' },
  { value: 'task', label: '测试任务' },
  { value: 'scheduled', label: '定时任务' },
]

const STATE_LABEL: Record<string, string> = {
  running: '执行中',
  queued: '排队中',
  passed: '全部通过',
  partial: '已完成(含失败用例)',
  failed: '执行异常',
  cancelled: '已取消',
  planned: '计划触发',
  op_running: '调度中',
  op_ok: '调度完成',
  op_failed: '调度失败',
}

function pad2(n: number): string {
  return String(n).padStart(2, '0')
}

function formatClock(ms: number): string {
  const d = new Date(ms)
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

function formatShortDateTime(ms: number): string {
  const d = new Date(ms)
  return `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`
}

function formatDurationMs(ms: number): string {
  const sec = Math.max(0, Math.round(ms / 1000))
  if (sec < 60) return `${sec}s`
  const m = Math.floor(sec / 60)
  const s = sec % 60
  if (m < 60) return s > 0 ? `${m}m ${s}s` : `${m}m`
  const h = Math.floor(m / 60)
  const remM = m % 60
  return remM > 0 ? `${h}h ${remM}m` : `${h}h`
}

function buildAxisTicks(startMs: number, endMs: number, windowKey: WorkbenchTimelineWindow): Array<{ pct: number; label: string }> {
  const span = Math.max(1, endMs - startMs)
  const ticks: Array<{ pct: number; label: string }> = []
  if (windowKey === 'today') {
    for (let h = 0; h <= 24; h += 3) {
      ticks.push({ pct: (h / 24) * 100, label: `${pad2(h)}:00` })
    }
    return ticks
  }
  const steps = windowKey === '6h' ? 6 : windowKey === '24h' ? 8 : 7
  for (let i = 0; i <= steps; i += 1) {
    const t = startMs + (span * i) / steps
    const d = new Date(t)
    const label =
      windowKey === '7d'
        ? `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`
        : `${pad2(d.getHours())}:${pad2(d.getMinutes())}`
    ticks.push({ pct: (i / steps) * 100, label })
  }
  return ticks
}

function barClasses(state: string): string {
  switch (state) {
    case 'running':
      return 'bg-blue-500 text-white border border-blue-600/40 shadow-xs'
    case 'queued':
      return 'bg-sky-400/85 text-white border border-sky-500/30'
    case 'passed':
      return 'bg-emerald-500/90 text-white border border-emerald-600/30'
    case 'partial':
      return 'bg-amber-500/90 text-white border border-amber-600/30'
    case 'failed':
      return 'bg-rose-500/90 text-white border border-rose-600/30'
    case 'cancelled':
      return 'bg-zinc-400/85 text-white border border-zinc-500/30 dark:bg-zinc-600'
    case 'planned':
      return 'border border-dashed border-violet-500/80 bg-violet-500/12 text-violet-700 hover:bg-violet-500/22 dark:text-violet-300'
    case 'op_running':
      return 'bg-cyan-500 text-white border border-cyan-600/40'
    case 'op_ok':
      return 'bg-teal-500/85 text-white border border-teal-600/30'
    case 'op_failed':
      return 'bg-rose-500/85 text-white border border-rose-600/30'
    default:
      return 'bg-primary/80 text-primary-foreground border border-primary/30'
  }
}

function KindIcon({ kind, className }: { kind: string; className?: string }) {
  if (kind === 'scheduled') return <Clock className={cn('size-3.5 text-violet-600 dark:text-violet-400', className)} />
  return <ClipboardList className={cn('size-3.5 text-blue-600 dark:text-blue-400', className)} />
}

function computeBarGeometry(item: WorkbenchTimelineItem, startMs: number, endMs: number) {
  const span = Math.max(1, endMs - startMs)
  const rawStart = Date.parse(item.start_at)
  const rawEnd = Math.max(rawStart, Date.parse(item.end_at))
  const clampedStart = Math.max(startMs, Math.min(endMs, rawStart))
  const clampedEnd = Math.max(clampedStart, Math.min(endMs, rawEnd))
  const leftPct = Math.min(97.5, Math.max(0, ((clampedStart - startMs) / span) * 100))
  const naturalWidthPct = ((clampedEnd - clampedStart) / span) * 100
  const minWidthPct = item.kind === 'scheduled' ? 2.4 : 1.8
  const widthPct = Math.max(minWidthPct, Math.min(100 - leftPct, naturalWidthPct))
  return { leftPct, widthPct, rawStart, rawEnd }
}

interface MachineLane {
  key: string
  label: string
  sublabel: string
  online?: boolean
  tracks: WorkbenchTimelineItem[][]
  totalCount: number
}

function packItemsIntoTracks(items: WorkbenchTimelineItem[], startMs: number, endMs: number): WorkbenchTimelineItem[][] {
  const tracks: Array<{ lastEndPct: number; items: WorkbenchTimelineItem[] }> = []
  for (const item of items) {
    const geom = computeBarGeometry(item, startMs, endMs)
    const endPct = geom.leftPct + geom.widthPct
    let placed = false
    for (const track of tracks) {
      if (geom.leftPct >= track.lastEndPct + 0.6) {
        track.items.push(item)
        track.lastEndPct = endPct
        placed = true
        break
      }
    }
    if (!placed) {
      tracks.push({ lastEndPct: endPct, items: [item] })
    }
  }
  return tracks.map((t) => t.items)
}

export function WorkbenchGanttBoard({ machines = [] }: { machines?: Machine[] }) {
  const navigate = useNavigate()
  const [windowKey, setWindowKey] = useState<WorkbenchTimelineWindow>('today')
  const [viewMode, setViewMode] = useState<GanttViewMode>('chronological')
  const [kindFilter, setKindFilter] = useState<WorkbenchTimelineKind>('all')
  const [machineFilter, setMachineFilter] = useState<string>('__all__')

  const timelineQuery = useQuery({
    queryKey: ['workbench-timeline', windowKey, kindFilter, machineFilter],
    queryFn: () =>
      api.getWorkbenchTimeline({
        window: windowKey,
        kind: kindFilter,
        machine_code: machineFilter,
      }),
    refetchInterval: (q) => ((q.state.data?.counts?.running ?? 0) > 0 ? 5000 : 15000),
  })

  const data = timelineQuery.data
  const items = data?.items || []
  const counts = data?.counts

  const startMs = data ? Date.parse(data.window_start) : Date.now() - 12 * 3600_000
  const endMs = data ? Date.parse(data.window_end) : Date.now() + 12 * 3600_000
  const nowMs = data ? Date.parse(data.now) : Date.now()
  const spanMs = Math.max(1, endMs - startMs)
  const nowPct = ((nowMs - startMs) / spanMs) * 100
  const showNowLine = nowPct >= 0 && nowPct <= 100

  const ticks = useMemo(() => buildAxisTicks(startMs, endMs, windowKey), [startMs, endMs, windowKey])

  const machineMap = useMemo(() => {
    const map = new Map<string, Machine>()
    for (const m of machines) map.set(m.machine_code, m)
    return map
  }, [machines])

  const machineLanes = useMemo<MachineLane[]>(() => {
    if (viewMode !== 'machine') return []
    const grouped = new Map<string, WorkbenchTimelineItem[]>()
    const UNASSIGNED_KEY = '__auto_pool__'

    for (const item of items) {
      const codes = item.machine_codes?.length ? item.machine_codes : [UNASSIGNED_KEY]
      for (const code of codes) {
        const list = grouped.get(code) || []
        list.push(item)
        grouped.set(code, list)
      }
    }

    const lanes: MachineLane[] = []
    for (const [key, list] of grouped.entries()) {
      const sorted = [...list].sort((a, b) => Date.parse(a.start_at) - Date.parse(b.start_at))
      if (key === UNASSIGNED_KEY) {
        lanes.push({
          key,
          label: '自动分配 / 机器池',
          sublabel: '未固定机器的任务与定时计划',
          tracks: packItemsIntoTracks(sorted, startMs, endMs),
          totalCount: sorted.length,
        })
      } else {
        const m = machineMap.get(key)
        lanes.push({
          key,
          label: m ? machineDisplayName(m) : key,
          sublabel: m ? `${m.os_type || '-'} · ${m.advertise_host || m.machine_code}` : key,
          online: m ? m.agent_status === 'online' : undefined,
          tracks: packItemsIntoTracks(sorted, startMs, endMs),
          totalCount: sorted.length,
        })
      }
    }
    lanes.sort((a, b) => {
      if (a.key === UNASSIGNED_KEY) return 1
      if (b.key === UNASSIGNED_KEY) return -1
      return b.totalCount - a.totalCount || a.label.localeCompare(b.label, 'zh-CN')
    })
    return lanes
  }, [viewMode, items, machineMap, startMs, endMs])

  const handleBarClick = (item: WorkbenchTimelineItem) => {
    if (item.kind === 'task' && item.task_id) {
      navigate(`/test/execution/${item.task_id}`)
    } else if (item.kind === 'scheduled') {
      navigate('/test/templates')
    } else if (item.kind === 'machine_op') {
      if (item.task_id) navigate(`/test/execution/${item.task_id}`)
      else navigate('/test/machines')
    }
  }

  const renderBar = (item: WorkbenchTimelineItem, compact = false) => {
    const { leftPct, widthPct, rawStart, rawEnd } = computeBarGeometry(item, startMs, endMs)
    const durationText = item.kind === 'scheduled'
      ? `计划 ${formatClock(rawStart)}`
      : item.is_ongoing
        ? `已运行 ${formatDurationMs(nowMs - rawStart)}`
        : formatDurationMs(rawEnd - rawStart)
    const passRate =
      item.pass_rate !== undefined && item.pass_rate !== null
        ? item.pass_rate
        : computeCasePassRate(item)
    const inlineLabel =
      item.kind === 'scheduled'
        ? `${formatClock(rawStart)} ${item.title}`
        : item.total_cases > 0
          ? passRate !== null
            ? `${passRate.toFixed(1)}% · ${item.passed_cases}/${item.total_cases} · ${durationText}`
            : `${item.passed_cases}/${item.total_cases} · ${durationText}`
          : item.is_ongoing && item.progress > 0
            ? `${item.progress}% · ${durationText}`
            : durationText

    return (
      <Tooltip key={`${item.id}-${compact ? 'm' : 'c'}`}>
        <TooltipTrigger asChild>
          <button
            type="button"
            data-testid="gantt-bar"
            data-kind={item.kind}
            data-state={item.state}
            onClick={() => handleBarClick(item)}
            style={{
              left: `${leftPct}%`,
              width: `${widthPct}%`,
            }}
            className={cn(
              'group/bar absolute top-1/2 flex -translate-y-1/2 items-center gap-1 overflow-hidden rounded-md px-1.5 text-[11px] font-medium transition-all hover:z-10 hover:brightness-105 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
              compact ? 'h-6' : 'h-7',
              barClasses(item.state),
            )}
          >
            {item.is_ongoing && (
              <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-white" />
            )}
            {item.kind === 'scheduled' && <Clock className="size-3 shrink-0 opacity-85" />}
            {widthPct >= 6 && (
              <span className="truncate leading-none">
                {compact ? item.title : inlineLabel}
              </span>
            )}
          </button>
        </TooltipTrigger>
        <TooltipContent side="top" className="max-w-xs space-y-1 p-2.5 text-xs">
          <div className="flex items-center justify-between gap-2">
            <span className="font-semibold">{item.title}</span>
            <Badge variant="secondary" className="h-4 px-1.5 text-[10px]">
              {STATE_LABEL[item.state] || item.raw_status}
            </Badge>
          </div>
          {item.subtitle && <div className="text-[11px] opacity-85">{item.subtitle}</div>}
          <div className="space-y-0.5 border-t border-current/15 pt-1 text-[11px] tabular-nums opacity-90">
            <div>
              时间：{formatShortDateTime(rawStart)}
              {item.kind !== 'scheduled' && ` → ${item.is_ongoing ? '进行中' : formatClock(rawEnd)}`}
            </div>
            <div>
              {item.kind === 'scheduled' ? '触发规则：' : '来源 / 耗时：'}
              {item.trigger_label || '-'}
              {item.kind !== 'scheduled' ? ` · ${durationText}` : ''}
            </div>
            <div>目标机器：{item.machine_label || '自动分配'}</div>
            {item.total_cases > 0 && (
              <>
                <div>用例通过率：{formatCasePassRate(passRate)}</div>
                <div>
                  用例统计：通过 {item.passed_cases} / 失败 {item.failed_cases}
                  {(item.skipped_cases ?? 0) > 0 ? ` / 跳过 ${item.skipped_cases}` : ''} / 总计 {item.total_cases}
                </div>
              </>
            )}
          </div>
        </TooltipContent>
      </Tooltip>
    )
  }

  return (
    <TooltipProvider delayDuration={150}>
      <Card data-testid="workbench-gantt-board" className="overflow-hidden">
        <CardHeader className="space-y-3 border-b bg-muted/20 pb-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <CalendarClock className="size-4 text-primary" />
              <CardTitle className="text-base">任务与定时甘特图看板</CardTitle>
              <HelpTip content="按时间顺序集中展示窗口内最近执行的测试任务与启用定时的计划任务；支持切换「按时间顺序」与「按机器泳道」视角，点击任意时间条直达详情。" />
              {counts && (
                <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                  {counts.running > 0 && (
                    <Badge className="h-5 bg-blue-500/15 text-blue-700 hover:bg-blue-500/20 dark:text-blue-300">
                      进行中 {counts.running}
                    </Badge>
                  )}
                  <Badge variant="secondary" className="h-5 font-normal tabular-nums">
                    测试任务 {counts.tasks}
                  </Badge>
                  <Badge
                    variant="outline"
                    className="h-5 border-violet-500/40 font-normal tabular-nums text-violet-700 dark:text-violet-300"
                  >
                    待触发定时 {counts.scheduled_upcoming}
                  </Badge>
                </div>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              {/* 视角切换：按时间顺序 vs 按机器泳道 */}
              <div className="inline-flex items-center rounded-lg border bg-background p-0.5 text-xs">
                <button
                  type="button"
                  data-testid="gantt-view-chronological"
                  onClick={() => setViewMode('chronological')}
                  className={cn(
                    'inline-flex h-7 items-center gap-1 rounded-md px-2.5 transition-colors',
                    viewMode === 'chronological'
                      ? 'bg-primary text-primary-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <ListOrdered className="size-3.5" />
                  按时间顺序
                </button>
                <button
                  type="button"
                  data-testid="gantt-view-machine"
                  onClick={() => setViewMode('machine')}
                  className={cn(
                    'inline-flex h-7 items-center gap-1 rounded-md px-2.5 transition-colors',
                    viewMode === 'machine'
                      ? 'bg-primary text-primary-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <Cpu className="size-3.5" />
                  按机器泳道
                </button>
              </div>

              {/* 时间窗口切换 */}
              <div className="inline-flex items-center rounded-lg border bg-background p-0.5 text-xs">
                {WINDOW_OPTIONS.map((opt) => (
                  <button
                    key={opt.value}
                    type="button"
                    data-testid={`gantt-window-${opt.value}`}
                    onClick={() => setWindowKey(opt.value)}
                    className={cn(
                      'h-7 rounded-md px-2.5 transition-colors',
                      windowKey === opt.value
                        ? 'bg-muted font-medium text-foreground shadow-xs'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>

              <Button
                type="button"
                variant="outline"
                size="icon"
                className="size-8"
                aria-label="刷新甘特图"
                title="刷新甘特图"
                onClick={() => void timelineQuery.refetch()}
                disabled={timelineQuery.isFetching}
              >
                <RefreshCw className={cn('size-3.5', timelineQuery.isFetching && 'animate-spin')} />
              </Button>
            </div>
          </div>

          {/* 第二行：类型快捷过滤 + 机器筛选 */}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              {KIND_OPTIONS.map((opt) => {
                const count =
                  opt.value === 'all'
                    ? counts?.total
                    : opt.value === 'task'
                      ? counts?.tasks
                      : opt.value === 'scheduled'
                        ? counts?.scheduled_upcoming
                        : counts?.machine_ops
                return (
                  <button
                    key={opt.value}
                    type="button"
                    data-testid={`gantt-kind-${opt.value}`}
                    onClick={() => setKindFilter(opt.value)}
                    className={cn(
                      'inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs transition-colors',
                      kindFilter === opt.value
                        ? 'border-primary/40 bg-primary/10 font-medium text-primary'
                        : 'border-transparent bg-background text-muted-foreground hover:border-border hover:text-foreground',
                    )}
                  >
                    <span>{opt.label}</span>
                    {count !== undefined && (
                      <span className="font-mono text-[10px] tabular-nums opacity-75">{count}</span>
                    )}
                  </button>
                )
              })}
            </div>

            <div className="flex items-center gap-2">
              {machines.length > 0 && (
                <Select value={machineFilter} onValueChange={setMachineFilter}>
                  <SelectTrigger className="h-7 w-44 bg-background text-xs" data-testid="gantt-machine-filter">
                    <Monitor className="mr-1.5 size-3.5 text-muted-foreground" />
                    <SelectValue placeholder="全部机器" />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="__all__">全部测试机</SelectItem>
                    {machines.map((m) => (
                      <SelectItem key={m.machine_code} value={m.machine_code}>
                        {machineDisplayName(m)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
              <Button variant="ghost" size="sm" className="h-7 px-2 text-xs" asChild>
                <Link to="/test/templates">任务模板</Link>
              </Button>
            </div>
          </div>
        </CardHeader>

        <CardContent className="p-0">
          {timelineQuery.isLoading ? (
            <div className="py-16 text-center text-xs text-muted-foreground">正在加载时间轴数据…</div>
          ) : items.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-3 py-14 text-center">
              <CalendarClock className="size-9 text-muted-foreground/50" />
              <div className="space-y-1">
                <p className="text-sm font-medium text-foreground">当前时间窗口内暂无执行或定时记录</p>
                <p className="text-xs text-muted-foreground">
                  可切换至「近 7 天」查看历史执行轨迹，或前往「任务执行」新建测试任务 / 开启任务模板定时。
                </p>
              </div>
              <div className="flex items-center gap-2">
                {windowKey !== '7d' && (
                  <Button variant="outline" size="sm" onClick={() => setWindowKey('7d')}>
                    查看近 7 天
                  </Button>
                )}
                <Button size="sm" asChild>
                  <Link to="/test/execution?create=true">
                    <Plus className="mr-1 size-3.5" /> 新建执行
                  </Link>
                </Button>
              </div>
            </div>
          ) : (
            <div className="max-h-[460px] overflow-auto">
              <div className="min-w-[820px]">
                {/* 吸顶时间刻度尺 */}
                <div className="sticky top-0 z-20 flex border-b bg-background/95 backdrop-blur-xs">
                  <div className="flex w-60 shrink-0 items-center justify-between border-r px-3.5 py-2 text-[11px] font-medium text-muted-foreground">
                    <span>{viewMode === 'chronological' ? '任务 / 定时计划（按时间升序）' : '测试机泳道'}</span>
                    <span className="font-mono tabular-nums">{items.length} 条</span>
                  </div>
                  <div className="relative flex-1 py-1.5">
                    <div className="relative mx-4 h-8">
                      {ticks.map((tick, idx) => (
                        <span
                          key={`${tick.label}-${idx}`}
                          style={{ left: `${tick.pct}%` }}
                          className={cn(
                            'absolute bottom-0 font-mono text-[10px] tabular-nums text-muted-foreground',
                            idx === 0
                              ? 'translate-x-0'
                              : idx === ticks.length - 1
                                ? '-translate-x-full'
                                : '-translate-x-1/2',
                          )}
                        >
                          {tick.label}
                        </span>
                      ))}
                      {showNowLine && (
                        <span
                          style={{ left: `${nowPct}%` }}
                          className={cn(
                            'absolute top-0 z-10 rounded bg-rose-500 px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none text-white shadow-xs',
                            nowPct < 8
                              ? 'translate-x-0'
                              : nowPct > 92
                                ? '-translate-x-full'
                                : '-translate-x-1/2',
                          )}
                        >
                          现在 {formatClock(nowMs)}
                        </span>
                      )}
                    </div>
                  </div>
                </div>

                {/* 甘特图主体行 */}
                <div className="divide-y">
                  {viewMode === 'chronological'
                    ? items.map((item) => (
                        <div
                          key={item.id}
                          data-testid="gantt-row"
                          className="flex min-h-11 items-stretch transition-colors hover:bg-muted/25"
                        >
                          <button
                            type="button"
                            onClick={() => handleBarClick(item)}
                            className="flex w-60 shrink-0 items-center gap-2 border-r px-3.5 py-1.5 text-left hover:bg-muted/40"
                          >
                            <KindIcon kind={item.kind} className="shrink-0" />
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center justify-between gap-1.5">
                                <span className="truncate text-xs font-medium text-foreground" title={item.title}>
                                  {item.title}
                                </span>
                                <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
                                  {windowKey === '7d'
                                    ? `${pad2(new Date(item.start_at).getMonth() + 1)}-${pad2(new Date(item.start_at).getDate())} ${formatClock(new Date(item.start_at).getTime())}`
                                    : formatClock(new Date(item.start_at).getTime())}
                                </span>
                              </div>
                              <div
                                className="truncate text-[10px] text-muted-foreground"
                                title={`${item.machine_label || '自动分配'} · ${item.trigger_label || ''}`}
                              >
                                {item.machine_label || '自动分配'}
                                {item.trigger_label ? ` · ${item.trigger_label}` : ''}
                              </div>
                            </div>
                          </button>
                          <div className="relative flex-1">
                            <div className="relative mx-4 h-full min-h-11">
                              {ticks.map((tick, idx) => (
                                <span
                                  key={idx}
                                  style={{ left: `${tick.pct}%` }}
                                  className="pointer-events-none absolute inset-y-0 w-px border-l border-dashed border-border/60"
                                />
                              ))}
                              {showNowLine && (
                                <span
                                  style={{ left: `${nowPct}%` }}
                                  className="pointer-events-none absolute inset-y-0 z-10 w-[1.5px] bg-rose-500/75"
                                />
                              )}
                              {renderBar(item, false)}
                            </div>
                          </div>
                        </div>
                      ))
                    : machineLanes.map((lane) => {
                        const laneHeight = Math.max(48, lane.tracks.length * 32 + 12)
                        return (
                          <div
                            key={lane.key}
                            data-testid="gantt-machine-lane"
                            className="flex items-stretch transition-colors hover:bg-muted/20"
                            style={{ minHeight: `${laneHeight}px` }}
                          >
                            <div className="flex w-60 shrink-0 items-center gap-2 border-r px-3.5 py-2">
                              <span
                                className={cn(
                                  'size-2 shrink-0 rounded-full',
                                  lane.online === true
                                    ? 'bg-emerald-500'
                                    : lane.online === false
                                      ? 'bg-zinc-400'
                                      : 'bg-violet-500/70',
                                )}
                              />
                              <div className="min-w-0 flex-1">
                                <div className="truncate text-xs font-medium text-foreground" title={lane.label}>
                                  {lane.label}
                                </div>
                                <div className="truncate text-[10px] text-muted-foreground" title={lane.sublabel}>
                                  {lane.sublabel}
                                </div>
                              </div>
                              <Badge variant="secondary" className="h-4 px-1.5 font-mono text-[10px] font-normal">
                                {lane.totalCount}
                              </Badge>
                            </div>
                            <div className="relative flex-1">
                              <div className="relative mx-4 h-full py-1.5" style={{ minHeight: `${laneHeight}px` }}>
                                {ticks.map((tick, idx) => (
                                  <span
                                    key={idx}
                                    style={{ left: `${tick.pct}%` }}
                                    className="pointer-events-none absolute inset-y-0 w-px border-l border-dashed border-border/60"
                                  />
                                ))}
                                {showNowLine && (
                                  <span
                                    style={{ left: `${nowPct}%` }}
                                    className="pointer-events-none absolute inset-y-0 z-10 w-[1.5px] bg-rose-500/75"
                                  />
                                )}
                                {lane.tracks.map((track, tIdx) => (
                                  <div key={tIdx} className="relative h-8">
                                    {track.map((item) => renderBar(item, true))}
                                  </div>
                                ))}
                              </div>
                            </div>
                          </div>
                        )
                      })}
                </div>
              </div>
            </div>
          )}

          {/* 底部图例栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t bg-muted/20 px-4 py-2 text-[11px] text-muted-foreground">
            <div className="flex flex-wrap items-center gap-3">
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2.5 rounded-xs bg-blue-500" /> 执行中
              </span>
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2.5 rounded-xs bg-emerald-500" /> 通过
              </span>
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2.5 rounded-xs bg-rose-500" /> 失败/异常
              </span>
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2.5 rounded-xs bg-amber-500" /> 排队中
              </span>
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2.5 rounded-xs border border-dashed border-violet-500 bg-violet-500/20" /> 待触发定时
              </span>
              <span className="inline-flex items-center gap-1.5">
                <i className="h-3 w-0.5 bg-rose-500" /> 当前时间线
              </span>
            </div>
            <span className="text-[11px]">点击时间条可直达任务详情或任务模板</span>
          </div>
        </CardContent>
      </Card>
    </TooltipProvider>
  )
}
