import type { UsageDailyPoint, UsageUserStat } from './types.ts'

export type UsageHeatmapMetric = 'tokens' | 'requests' | 'cost' | 'users'
export type UsageMemberSortKey = 'tokens' | 'requests' | 'active_days' | 'cost'

export const WEEKDAY_LABELS_MON0 = ['周一', '周二', '周三', '周四', '周五', '周六', '周日'] as const

export function formatCompactTokens(n: number): string {
  const val = Number.isFinite(n) ? Math.max(0, n) : 0
  if (val >= 1_000_000_000) return `${(val / 1_000_000_000).toFixed(2)}B`
  if (val >= 1_000_000) return `${(val / 1_000_000).toFixed(val >= 10_000_000 ? 1 : 2)}M`
  if (val >= 10_000) return `${Math.round(val / 1_000)}K`
  if (val >= 1_000) return `${(val / 1_000).toFixed(1)}K`
  return Math.round(val).toLocaleString()
}

export function formatUsdCost(n: number): string {
  const val = Number.isFinite(n) ? Math.max(0, n) : 0
  if (val === 0) return '$0.00'
  if (val < 0.01) return `$${val.toFixed(4)}`
  if (val < 100) return `$${val.toFixed(2)}`
  return `$${val.toFixed(1)}`
}

export function getDailyMetricValue(day: UsageDailyPoint, metric: UsageHeatmapMetric): number {
  switch (metric) {
    case 'tokens':
      return day.total_tokens
    case 'requests':
      return day.requests
    case 'cost':
      return day.cost_usd
    case 'users':
      return day.active_users
  }
}

export function formatMetricValue(metric: UsageHeatmapMetric, val: number): string {
  switch (metric) {
    case 'tokens':
      return formatCompactTokens(val)
    case 'requests':
      return `${Math.round(val).toLocaleString()} 次`
    case 'cost':
      return formatUsdCost(val)
    case 'users':
      return `${Math.round(val)} 人`
  }
}

export function formatTileCompactValue(metric: UsageHeatmapMetric, val: number): string {
  if (!val || val <= 0) return '—'
  switch (metric) {
    case 'tokens':
      return formatCompactTokens(val)
    case 'requests':
      return `${Math.round(val)}次`
    case 'cost':
      return formatUsdCost(val)
    case 'users':
      return `${Math.round(val)}人`
  }
}

/**
 * 将非负指标值映射为 0..4 五级色阶；采用平滑平方根压缩，避免单日峰值把常规活跃日全部压扁到 1 级。
 */
export function quantizeHeatLevel(value: number, maxValue: number): 0 | 1 | 2 | 3 | 4 {
  if (!Number.isFinite(value) || value <= 0) return 0
  if (!Number.isFinite(maxValue) || maxValue <= 0) return 1
  const ratio = Math.min(1, Math.max(0, value / maxValue))
  const curved = Math.sqrt(ratio)
  if (curved <= 0.35) return 1
  if (curved <= 0.58) return 2
  if (curved <= 0.8) return 3
  return 4
}

export function heatLevelClass(metric: UsageHeatmapMetric, level: 0 | 1 | 2 | 3 | 4): string {
  if (level === 0) return 'usage-heat-0'
  return `usage-heat-${metric}-${level}`
}

export interface ParsedIsoDate {
  year: number
  month: number
  day: number
  /** 周一 = 0 .. 周日 = 6 */
  weekdayMon0: number
}

export function parseIsoDateParts(dateStr: string): ParsedIsoDate {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(dateStr.trim())
  if (!m) {
    return { year: 1970, month: 1, day: 1, weekdayMon0: 0 }
  }
  const year = Number(m[1])
  const month = Number(m[2])
  const day = Number(m[3])
  const dt = new Date(Date.UTC(year, month - 1, day))
  const sun0 = dt.getUTCDay()
  const weekdayMon0 = (sun0 + 6) % 7
  return { year, month, day, weekdayMon0 }
}

export function formatShortMonthDay(dateStr: string): string {
  const { month, day } = parseIsoDateParts(dateStr)
  return `${month}/${day}`
}

export interface CalendarWeeksResult {
  /** 每列代表一周，长度固定为 7（0=周一 .. 6=周日），空位补 null。 */
  weeks: Array<Array<UsageDailyPoint | null>>
  /** 每个月标签对应的周列下标。 */
  monthLabels: Array<{ col: number; label: string }>
}

/**
 * 将按自然日升序排列的 `daily` 数组按周一~周日对齐为矩阵周列（用于 90 天 / 180 天全宽热力图）。
 */
export function buildCalendarWeeks(daily: UsageDailyPoint[]): CalendarWeeksResult {
  if (!daily.length) {
    return { weeks: [], monthLabels: [] }
  }
  const first = parseIsoDateParts(daily[0].date)
  const cells: Array<UsageDailyPoint | null> = []
  for (let i = 0; i < first.weekdayMon0; i += 1) {
    cells.push(null)
  }
  for (const pt of daily) {
    cells.push(pt)
  }
  while (cells.length % 7 !== 0) {
    cells.push(null)
  }

  const weeks: Array<Array<UsageDailyPoint | null>> = []
  for (let i = 0; i < cells.length; i += 7) {
    weeks.push(cells.slice(i, i + 7))
  }

  const rawLabels: Array<{ col: number; label: string }> = []
  let lastMonth = -1
  for (let col = 0; col < weeks.length; col += 1) {
    const week = weeks[col]
    const firstOfMonth = week.find((c) => c && parseIsoDateParts(c.date).day === 1)
    if (firstOfMonth) {
      const { month } = parseIsoDateParts(firstOfMonth.date)
      rawLabels.push({ col, label: `${month}月` })
      lastMonth = month
    } else if (col === 0) {
      const firstNonNull = week.find((c) => c !== null)
      if (firstNonNull) {
        const { month } = parseIsoDateParts(firstNonNull.date)
        rawLabels.push({ col: 0, label: `${month}月` })
        lastMonth = month
      }
    } else {
      const firstNonNull = week.find((c) => c !== null)
      if (firstNonNull) {
        const { month } = parseIsoDateParts(firstNonNull.date)
        if (month !== lastMonth) {
          rawLabels.push({ col, label: `${month}月` })
          lastMonth = month
        }
      }
    }
  }

  // 若第 0 列与第 1 列都标了月份，移除第 0 列避免紧挨重影
  const monthLabels =
    rawLabels.length >= 2 && rawLabels[0].col === 0 && rawLabels[1].col === 1
      ? rawLabels.slice(1)
      : rawLabels

  return { weeks, monthLabels }
}

/**
 * 将近 30 天按周一~周日对齐为 7 列日历平铺格（首行前空位与末行后空位补 null）。
 */
export function buildMonthCalendar30(daily: UsageDailyPoint[]): Array<UsageDailyPoint | null> {
  if (!daily.length) return []
  const first = parseIsoDateParts(daily[0].date)
  const cells: Array<UsageDailyPoint | null> = []
  for (let i = 0; i < first.weekdayMon0; i += 1) {
    cells.push(null)
  }
  for (const pt of daily) {
    cells.push(pt)
  }
  while (cells.length % 7 !== 0) {
    cells.push(null)
  }
  return cells
}

export function computePeakDay(
  daily: UsageDailyPoint[],
  metric: UsageHeatmapMetric,
): UsageDailyPoint | null {
  let peak: UsageDailyPoint | null = null
  let best = 0
  for (const pt of daily) {
    const v = getDailyMetricValue(pt, metric)
    if (v > best) {
      best = v
      peak = pt
    }
  }
  return peak
}

export interface MemberActivityStatus {
  label: string
  isToday: boolean
  isRecent: boolean
}

export function classifyMemberActivity(
  lastActiveAt: string | null | undefined,
  nowMs: number = Date.now(),
): MemberActivityStatus {
  if (!lastActiveAt) {
    return { label: '暂无记录', isToday: false, isRecent: false }
  }
  const ts = Date.parse(lastActiveAt)
  if (!Number.isFinite(ts)) {
    return { label: '暂无记录', isToday: false, isRecent: false }
  }
  const diffMs = Math.max(0, nowMs - ts)
  const diffHours = diffMs / 3_600_000
  if (diffHours < 1) {
    return { label: '刚刚活跃', isToday: true, isRecent: true }
  }
  // 以东八区自然日对齐判断"今日/昨日"
  const shanghaiOffsetMs = 8 * 3_600_000
  const todayDay = Math.floor((nowMs + shanghaiOffsetMs) / 86_400_000)
  const activeDay = Math.floor((ts + shanghaiOffsetMs) / 86_400_000)
  const dayDiff = Math.max(0, todayDay - activeDay)
  if (dayDiff === 0) {
    return { label: '今日活跃', isToday: true, isRecent: true }
  }
  if (dayDiff === 1) {
    return { label: '昨日活跃', isToday: false, isRecent: true }
  }
  if (dayDiff <= 3) {
    return { label: `${dayDiff} 天前`, isToday: false, isRecent: true }
  }
  return { label: `${dayDiff} 天前`, isToday: false, isRecent: false }
}

export function sortMemberStats(
  users: UsageUserStat[],
  sortBy: UsageMemberSortKey,
): UsageUserStat[] {
  return [...users].sort((a, b) => {
    switch (sortBy) {
      case 'tokens':
        return b.total_tokens - a.total_tokens || b.requests - a.requests
      case 'requests':
        return b.requests - a.requests || b.total_tokens - a.total_tokens
      case 'active_days':
        return b.active_days - a.active_days || b.total_tokens - a.total_tokens
      case 'cost':
        return b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens
    }
  })
}

export function memberInitial(name: string): string {
  const s = name.trim()
  if (!s) return '?'
  return Array.from(s)[0].toUpperCase()
}
