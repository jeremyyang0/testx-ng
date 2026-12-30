import { useMemo, useState, type MouseEvent } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Flame, Sparkles } from 'lucide-react'
import { Skeleton } from '@/components/ui/skeleton'
import { cn } from '@/lib/utils'
import { aiApi } from '../api'
import type { UsageDailyPoint, UsageMiniDay, UsageModelStat } from '../types'
import {
  WEEKDAY_LABELS_MON0,
  buildCalendarWeeks,
  buildMonthCalendar30,
  computePeakDay,
  formatCompactTokens,
  formatMetricValue,
  formatShortMonthDay,
  formatTileCompactValue,
  formatUsdCost,
  getDailyMetricValue,
  heatLevelClass,
  parseIsoDateParts,
  quantizeHeatLevel,
  type UsageHeatmapMetric,
} from '../usage-heatmap-utils'

const MATRIX_WEEKDAY_LABELS = ['一', '', '三', '', '五', '', '日'] as const

const MODEL_BAR_COLORS = [
  'var(--ai-accent)',
  '#10b981',
  '#3b82f6',
  '#f59e0b',
  '#8b5cf6',
  '#94a3b8',
] as const

interface TooltipState {
  x: number
  y: number
  day: UsageDailyPoint
}

function HeatmapFloatingTooltip({
  tip,
  mode,
}: {
  tip: TooltipState | null
  mode: 'team' | 'personal'
}) {
  if (!tip) return null
  const { day, x, y } = tip
  const { weekdayMon0 } = parseIsoDateParts(day.date)
  const weekday = WEEKDAY_LABELS_MON0[weekdayMon0]
  const clampedLeft =
    typeof window !== 'undefined'
      ? Math.min(Math.max(12, x + 14), window.innerWidth - 248)
      : x + 14
  const showAbove = typeof window !== 'undefined' && y > window.innerHeight - 190
  const top = showAbove ? Math.max(12, y - 168) : y + 14

  return (
    <div
      className="pointer-events-none fixed z-50 w-56 rounded-lg border border-border/80 bg-popover/98 p-2.5 text-xs text-popover-foreground shadow-lg backdrop-blur-sm"
      style={{ left: clampedLeft, top }}
    >
      <div className="mb-1.5 flex items-center justify-between border-b border-border/60 pb-1">
        <span className="font-mono font-semibold tabular-nums">{day.date}</span>
        <span className="text-[11px] text-muted-foreground">{weekday}</span>
      </div>
      {day.requests === 0 ? (
        <p className="text-[11px] text-muted-foreground">当日无 AI 调用记录</p>
      ) : (
        <div className="flex flex-col gap-1 text-[11px]">
          <div className="flex items-center justify-between">
            <span className="text-muted-foreground">总 Tokens</span>
            <span className="font-mono font-medium tabular-nums">
              {formatCompactTokens(day.total_tokens)}
            </span>
          </div>
          <div className="flex items-center justify-between text-[10px] text-muted-foreground">
            <span>输入 / 输出</span>
            <span className="font-mono tabular-nums">
              {formatCompactTokens(day.input_tokens)} / {formatCompactTokens(day.output_tokens)}
            </span>
          </div>
          {day.cached_tokens > 0 && (
            <div className="flex items-center justify-between text-[10px] text-muted-foreground">
              <span>缓存命中</span>
              <span className="font-mono tabular-nums">
                {formatCompactTokens(day.cached_tokens)}
              </span>
            </div>
          )}
          <div className="flex items-center justify-between">
            <span className="text-muted-foreground">请求次数</span>
            <span className="font-mono font-medium tabular-nums">
              {day.requests.toLocaleString()} 次
              {day.error_requests > 0 ? (
                <span className="ml-1 text-destructive">({day.error_requests} 异常)</span>
              ) : null}
            </span>
          </div>
          {mode === 'team' && (
            <div className="flex items-center justify-between">
              <span className="text-muted-foreground">活跃成员</span>
              <span className="font-mono font-medium tabular-nums">{day.active_users} 人</span>
            </div>
          )}
          <div className="flex items-center justify-between">
            <span className="text-muted-foreground">估算费用</span>
            <span className="font-mono font-medium tabular-nums">
              {formatUsdCost(day.cost_usd)}
            </span>
          </div>
          {day.top_model && (
            <div className="mt-0.5 flex items-center justify-between gap-2 border-t border-border/50 pt-1">
              <span className="shrink-0 text-muted-foreground">主力模型</span>
              <span className="truncate font-medium" title={day.top_model}>
                {day.top_model}
              </span>
            </div>
          )}
        </div>
      )}
    </div>
  )
}

export interface UsageHeatmapGridProps {
  daily: UsageDailyPoint[]
  days: number
  metric?: UsageHeatmapMetric
  mode?: 'team' | 'personal'
  compact?: boolean
  isDock?: boolean
  showFooter?: boolean
  className?: string
}

/**
 * 全宽自适应 AI 用量热力图：
 * - `days <= 30`：7 列（周一~周日）全宽日历平铺格，格内展示日期与核心指标；
 * - `days > 30`（90天 / 180天）：按周列 CSS Grid `repeat(weeks, minmax(0, 1fr))` 100% 占满容器宽度。
 */
export function UsageHeatmapGrid({
  daily,
  days,
  metric = 'tokens',
  mode = 'team',
  compact = false,
  isDock = false,
  showFooter = true,
  className,
}: UsageHeatmapGridProps) {
  const [tip, setTip] = useState<TooltipState | null>(null)

  const maxVal = useMemo(() => {
    let best = 0
    for (const pt of daily) {
      const v = getDailyMetricValue(pt, metric)
      if (v > best) best = v
    }
    return best
  }, [daily, metric])

  const peakDay = useMemo(() => computePeakDay(daily, metric), [daily, metric])
  const calendar30 = useMemo(
    () => (days <= 30 ? buildMonthCalendar30(daily) : []),
    [daily, days],
  )
  const matrix = useMemo(
    () => (days > 30 ? buildCalendarWeeks(daily) : { weeks: [], monthLabels: [] }),
    [daily, days],
  )

  const handleEnter = (day: UsageDailyPoint, e: MouseEvent) => {
    setTip({ x: e.clientX, y: e.clientY, day })
  }
  const handleMove = (day: UsageDailyPoint, e: MouseEvent) => {
    setTip({ x: e.clientX, y: e.clientY, day })
  }
  const handleLeave = () => setTip(null)

  if (!daily.length) {
    return (
      <div className={cn('rounded-lg border border-dashed py-8 text-center text-xs text-muted-foreground', className)}>
        暂无热力图数据
      </div>
    )
  }

  const is30Mode = days <= 30
  const is180Mode = days > 100

  return (
    <div className={cn('flex w-full flex-col gap-2.5', className)}>
      {is30Mode ? (
        /* 近 30 天：7 列周一~周日全宽平铺日历 */
        <div className="w-full">
          <div className="mb-1.5 grid grid-cols-7 gap-1.5">
            {WEEKDAY_LABELS_MON0.map((w) => (
              <div
                key={w}
                className={cn(
                  'text-center font-medium text-muted-foreground',
                  compact ? 'text-[10px]' : 'text-[11px]',
                )}
              >
                {compact ? w.replace('周', '') : w}
              </div>
            ))}
          </div>
          <div className={cn('grid grid-cols-7', compact ? 'gap-1' : 'gap-1.5')}>
            {calendar30.map((pt, idx) => {
              if (!pt) {
                return (
                  <div
                    key={`pad-${idx}`}
                    className={cn(
                      'rounded-md opacity-0',
                      compact ? (isDock ? 'h-9' : 'h-11') : 'h-14',
                    )}
                    aria-hidden="true"
                  />
                )
              }
              const val = getDailyMetricValue(pt, metric)
              const lvl = quantizeHeatLevel(val, maxVal)
              const highContrast = lvl >= 3
              return (
                <div
                  key={pt.date}
                  onMouseEnter={(e) => handleEnter(pt, e)}
                  onMouseMove={(e) => handleMove(pt, e)}
                  onMouseLeave={handleLeave}
                  className={cn(
                    'usage-heat-tile-30 flex cursor-default flex-col justify-between rounded-md px-2 py-1.5 select-none',
                    heatLevelClass(metric, lvl),
                    compact ? (isDock ? 'h-9 px-1.5 py-1' : 'h-11') : 'h-14',
                    highContrast ? 'text-white dark:text-[#151514]' : 'text-foreground',
                  )}
                >
                  <div className="flex items-center justify-between gap-1 leading-none">
                    <span
                      className={cn(
                        'font-mono tabular-nums',
                        compact ? 'text-[10px]' : 'text-[11px]',
                        highContrast ? 'opacity-90' : 'text-muted-foreground',
                      )}
                    >
                      {formatShortMonthDay(pt.date)}
                    </span>
                    {!compact && mode === 'team' && pt.active_users > 0 && (
                      <span
                        className={cn(
                          'text-[10px] tabular-nums',
                          highContrast ? 'opacity-85' : 'text-muted-foreground',
                        )}
                      >
                        {pt.active_users}人
                      </span>
                    )}
                  </div>
                  <div
                    className={cn(
                      'truncate font-mono leading-none font-semibold tabular-nums',
                      compact ? 'text-[11px]' : 'text-xs',
                      lvl === 0 && 'font-normal text-muted-foreground/60',
                    )}
                  >
                    {formatTileCompactValue(metric, val)}
                  </div>
                </div>
              )
            })}
          </div>
        </div>
      ) : (
        /* 近 90 天 / 近 180 天：全宽等分周列矩阵，100% 占满容器宽度 */
        <div className="w-full overflow-x-auto pb-0.5">
          <div
            className="w-full"
            style={{
              minWidth: is180Mode ? (isDock ? 320 : compact ? 420 : 520) : isDock ? 260 : 320,
            }}
          >
            {/* 月份标签行与下方周列严格共享相同 gridTemplateColumns */}
            <div className="mb-1 flex items-end gap-1.5">
              <div className={cn('shrink-0', compact ? 'w-3.5' : 'w-5')} aria-hidden="true" />
              <div
                className={cn('grid flex-1', is180Mode ? 'gap-[3px]' : 'gap-1')}
                style={{
                  gridTemplateColumns: `repeat(${matrix.weeks.length}, minmax(0, 1fr))`,
                }}
              >
                {matrix.weeks.map((_, colIdx) => {
                  const found = matrix.monthLabels.find((m) => m.col === colIdx)
                  return (
                    <div
                      key={`m-${colIdx}`}
                      className={cn(
                        'h-3.5 overflow-visible whitespace-nowrap leading-none text-muted-foreground',
                        compact ? 'text-[10px]' : 'text-[11px]',
                      )}
                    >
                      {found ? found.label : ''}
                    </div>
                  )
                })}
              </div>
            </div>

            {/* 7 行星期标签 + 周列热力矩阵 */}
            <div className="flex items-stretch gap-1.5">
              <div
                className={cn(
                  'grid shrink-0 grid-rows-7 text-right text-muted-foreground',
                  compact ? 'w-3.5 text-[9px]' : 'w-5 text-[10px]',
                  is180Mode ? 'gap-[3px]' : 'gap-1',
                )}
              >
                {MATRIX_WEEKDAY_LABELS.map((label, idx) => (
                  <div key={idx} className="flex items-center justify-end leading-none">
                    {label}
                  </div>
                ))}
              </div>
              <div
                className={cn('grid flex-1', is180Mode ? 'gap-[3px]' : 'gap-1')}
                style={{
                  gridTemplateColumns: `repeat(${matrix.weeks.length}, minmax(0, 1fr))`,
                }}
              >
                {matrix.weeks.map((week, colIdx) => (
                  <div
                    key={`w-${colIdx}`}
                    className={cn('grid grid-rows-7', is180Mode ? 'gap-[3px]' : 'gap-1')}
                  >
                    {week.map((pt, rowIdx) => {
                      const cellHeight = is180Mode
                        ? compact
                          ? isDock
                            ? 'h-2.5 rounded-[2px]'
                            : 'h-3 rounded-[2.5px]'
                          : 'h-4 sm:h-[18px] rounded-[3px]'
                        : compact
                          ? isDock
                            ? 'h-3 rounded-[2.5px]'
                            : 'h-4 rounded-[3px]'
                          : 'h-5 sm:h-6 rounded-[4px]'

                      if (!pt) {
                        return (
                          <div
                            key={`e-${colIdx}-${rowIdx}`}
                            className={cn('w-full opacity-0', cellHeight)}
                            aria-hidden="true"
                          />
                        )
                      }
                      const val = getDailyMetricValue(pt, metric)
                      const lvl = quantizeHeatLevel(val, maxVal)
                      return (
                        <div
                          key={pt.date}
                          onMouseEnter={(e) => handleEnter(pt, e)}
                          onMouseMove={(e) => handleMove(pt, e)}
                          onMouseLeave={handleLeave}
                          className={cn(
                            'usage-heat-cell w-full cursor-default',
                            cellHeight,
                            heatLevelClass(metric, lvl),
                          )}
                        />
                      )
                    })}
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      )}

      {showFooter && (
        <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
          <div className="flex items-center gap-1.5">
            {peakDay ? (
              <span>
                峰值：<strong className="font-mono text-foreground">{formatShortMonthDay(peakDay.date)}</strong>
                {' · '}
                <strong className="font-mono text-foreground">
                  {formatMetricValue(metric, getDailyMetricValue(peakDay, metric))}
                </strong>
              </span>
            ) : (
              <span>统计窗口内暂无调用记录</span>
            )}
          </div>
          <div className="flex items-center gap-1">
            <span>少</span>
            {([0, 1, 2, 3, 4] as const).map((lvl) => (
              <span
                key={lvl}
                className={cn('inline-block size-2.5 rounded-[2px]', heatLevelClass(metric, lvl))}
              />
            ))}
            <span>多</span>
          </div>
        </div>
      )}

      <HeatmapFloatingTooltip tip={tip} mode={mode} />
    </div>
  )
}

/**
 * 紧凑型横向堆叠模型消耗占比条（位于热力图下方）。
 */
export function UsageModelShareBar({ models }: { models: UsageModelStat[] }) {
  const { items, totalTokens } = useMemo(() => {
    const valid = models.filter((m) => m.total_tokens > 0 || m.requests > 0)
    const total = valid.reduce((acc, m) => acc + m.total_tokens, 0)
    if (valid.length <= 5) {
      return { items: valid, totalTokens: total }
    }
    const top5 = valid.slice(0, 5)
    const rest = valid.slice(5)
    const other: UsageModelStat = {
      model_name: `其他 ${rest.length} 个模型`,
      provider: '',
      requests: rest.reduce((s, m) => s + m.requests, 0),
      input_tokens: rest.reduce((s, m) => s + m.input_tokens, 0),
      output_tokens: rest.reduce((s, m) => s + m.output_tokens, 0),
      cached_tokens: rest.reduce((s, m) => s + m.cached_tokens, 0),
      total_tokens: rest.reduce((s, m) => s + m.total_tokens, 0),
      cost_usd: rest.reduce((s, m) => s + m.cost_usd, 0),
    }
    return { items: [...top5, other], totalTokens: total }
  }, [models])

  if (!items.length || totalTokens <= 0) return null

  return (
    <div className="flex flex-col gap-2 border-t border-border/70 pt-3">
      <div className="flex items-center justify-between text-xs">
        <span className="font-medium text-foreground">模型消耗占比</span>
        <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
          共 {models.length} 个模型 · {formatCompactTokens(totalTokens)} Tokens
        </span>
      </div>
      <div className="flex h-2 w-full overflow-hidden rounded-full bg-muted">
        {items.map((m, idx) => {
          const pct = Math.max(1, (m.total_tokens / totalTokens) * 100)
          return (
            <div
              key={`${m.model_name}-${idx}`}
              style={{
                width: `${pct}%`,
                backgroundColor: MODEL_BAR_COLORS[idx % MODEL_BAR_COLORS.length],
              }}
              className="h-full transition-all first:rounded-l-full last:rounded-r-full"
              title={`${m.model_name}：${formatCompactTokens(m.total_tokens)} Tokens (${((m.total_tokens / totalTokens) * 100).toFixed(1)}%) · ${m.requests} 次`}
            />
          )
        })}
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted-foreground">
        {items.map((m, idx) => {
          const share = ((m.total_tokens / totalTokens) * 100).toFixed(1)
          return (
            <div key={`${m.model_name}-${idx}`} className="flex items-center gap-1.5">
              <span
                className="inline-block size-2 shrink-0 rounded-full"
                style={{ backgroundColor: MODEL_BAR_COLORS[idx % MODEL_BAR_COLORS.length] }}
              />
              <span className="max-w-40 truncate font-medium text-foreground" title={m.model_name}>
                {m.model_name}
              </span>
              <span className="font-mono tabular-nums">{share}%</span>
              <span className="font-mono text-[10px] opacity-80 tabular-nums">
                ({formatCompactTokens(m.total_tokens)})
              </span>
            </div>
          )
        })}
      </div>
    </div>
  )
}

/**
 * 成员行内近 14 天微型热力条。
 */
export function MemberMiniHeatmap({ days }: { days: UsageMiniDay[] }) {
  const maxTok = useMemo(
    () => days.reduce((best, d) => Math.max(best, d.total_tokens), 0),
    [days],
  )
  if (!days.length) return null

  return (
    <div
      className="grid w-32 shrink-0 items-center gap-[3px]"
      style={{ gridTemplateColumns: `repeat(${days.length}, minmax(0, 1fr))` }}
      aria-label="近 14 天活跃节奏"
    >
      {days.map((d) => {
        const lvl = quantizeHeatLevel(d.total_tokens, maxTok)
        return (
          <span
            key={d.date}
            className={cn('h-4 w-full rounded-[2px]', heatLevelClass('tokens', lvl))}
            title={
              d.requests > 0
                ? `${d.date} · ${formatCompactTokens(d.total_tokens)} Tokens · ${d.requests} 次`
                : `${d.date} · 无调用`
            }
          />
        )
      })}
    </div>
  )
}

const PERSONAL_DAY_OPTIONS = [30, 90, 180] as const

/**
 * 新建空白对话正中央展示的个人 AI 使用热力图卡片；
 * 一旦发送消息开始对话，父级空白态卸载，该组件自动消失。
 */
export function PersonalUsageHeatmap({
  isDock = false,
  className,
}: {
  isDock?: boolean
  className?: string
}) {
  const [days, setDays] = useState<number>(isDock ? 30 : 90)
  const [metric, setMetric] = useState<'tokens' | 'requests'>('tokens')

  const myUsageQ = useQuery({
    queryKey: ['ai-my-usage', days],
    queryFn: () => aiApi.myUsage(days),
    staleTime: 60_000,
    retry: false,
  })

  if (myUsageQ.isError) {
    return null
  }

  if (myUsageQ.isPending) {
    return (
      <div className={cn('w-full', className)}>
        <Skeleton className={cn('w-full rounded-xl', isDock ? 'h-44' : 'h-48')} />
      </div>
    )
  }

  const data = myUsageQ.data
  if (!data) return null

  const daily = data.daily_heatmap || []
  const totalTokens = (data.total_input_tokens ?? 0) + (data.total_output_tokens ?? 0)
  const activeDays = data.active_days ?? 0
  const streak = data.current_streak_days ?? 0
  const totalReqs = data.total_requests ?? 0

  return (
    <div
      data-testid="personal-usage-heatmap"
      className={cn(
        'w-full rounded-xl border border-border/80 bg-card/85 text-left shadow-xs backdrop-blur-xs',
        isDock ? 'p-3' : 'p-4',
        className,
      )}
    >
      {/* 顶部标题 + 时间范围 & 指标切换 */}
      <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Sparkles className="size-3.5 text-[var(--ai-accent)]" />
          <span className="text-xs font-semibold text-foreground">我的 AI 使用热力图</span>
          {streak > 0 && (
            <span className="inline-flex items-center gap-0.5 rounded-full bg-[var(--ai-accent-soft)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--ai-accent)]">
              <Flame className="size-2.5" />
              连续 {streak} 天
            </span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          {!isDock && (
            <div className="inline-flex rounded-md border border-border/80 bg-muted/40 p-0.5 text-[10px]">
              {(
                [
                  ['tokens', 'Tokens'],
                  ['requests', '次数'],
                ] as const
              ).map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  onClick={() => setMetric(key)}
                  className={cn(
                    'rounded px-1.5 py-0.5 transition-colors',
                    metric === key
                      ? 'bg-background font-medium text-foreground shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {label}
                </button>
              ))}
            </div>
          )}
          <div className="inline-flex rounded-md border border-border/80 bg-muted/40 p-0.5 text-[10px]">
            {PERSONAL_DAY_OPTIONS.map((opt) => (
              <button
                key={opt}
                type="button"
                onClick={() => setDays(opt)}
                className={cn(
                  'rounded px-1.5 py-0.5 font-mono tabular-nums transition-colors',
                  days === opt
                    ? 'bg-background font-medium text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {opt}天
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* 紧凑个人核心指标条 */}
      <div
        className={cn(
          'mb-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted-foreground',
          isDock && 'gap-x-3',
        )}
      >
        <span>
          活跃 <strong className="font-mono text-foreground tabular-nums">{activeDays}</strong> / {days} 天
        </span>
        <span>
          请求 <strong className="font-mono text-foreground tabular-nums">{totalReqs.toLocaleString()}</strong> 次
        </span>
        <span>
          Tokens <strong className="font-mono text-foreground tabular-nums">{formatCompactTokens(totalTokens)}</strong>
        </span>
        {!isDock && data.total_cost_usd > 0 && (
          <span>
            估算 <strong className="font-mono text-foreground tabular-nums">{formatUsdCost(data.total_cost_usd)}</strong>
          </span>
        )}
      </div>

      {/* 全宽热力图主体 */}
      <UsageHeatmapGrid
        daily={daily}
        days={days}
        metric={metric}
        mode="personal"
        compact
        isDock={isDock}
        showFooter={totalReqs > 0}
      />

      {totalReqs === 0 && (
        <p className="mt-2 text-center text-[11px] text-muted-foreground">
          近 {days} 天还没有你的 AI 调用记录，发送第一条消息即可点亮今天的热力格。
        </p>
      )}
    </div>
  )
}
