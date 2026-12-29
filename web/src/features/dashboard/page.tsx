import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, ArrowRight, CheckCircle2, ClipboardList, Monitor, Plus } from 'lucide-react'
import {
  Bar,
  CartesianGrid,
  ComposedChart,
  Line,
  ResponsiveContainer,
  Tooltip as RechartsTooltip,
  XAxis,
  YAxis,
} from 'recharts'
import { api } from '@/lib/api'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { StatusBadge } from '@/shared/status-badge'
import { HelpTip } from '@/shared/help-tip'
import { WorkbenchGanttBoard } from '@/features/dashboard/gantt-board'
import { MachineSystem } from '@/features/machines/system-icon'
import { isManagedStopped, machineDisplayName, machinePrimaryStatusKey } from '@/features/machines/machine-utils'

export default function DashboardPage() {
  const { data: tasksPage } = useQuery({
    queryKey: ['tasks-page', 'dashboard-summary'],
    queryFn: () => api.listTasksPage({ page: 1, page_size: 1, compact: true }),
    refetchInterval: (q) => ((q.state.data?.active_count ?? 0) > 0 ? 5000 : 15000),
  })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines, refetchInterval: 8000 })
  const { data: templates = [] } = useQuery({
    queryKey: ['templates'],
    queryFn: api.listTemplates,
    refetchInterval: 30000,
  })
  const { data: overview } = useQuery({
    queryKey: ['analytics-overview', 14],
    queryFn: () => api.getAnalyticsOverview(14),
    refetchInterval: 15000,
  })

  const totalTaskCount = tasksPage?.total ?? 0
  const activeTaskCount = tasksPage?.active_count ?? 0
  const enabledScheduledCount = templates.filter((t) => t.cron_enabled).length
  const onlineMachines = machines.filter((m) => m.agent_status === 'online')
  const idleMachines = onlineMachines.filter((m) => m.execution_status === 'idle')
  const maintenanceMachines = onlineMachines.filter((m) => m.execution_status === 'maintenance')
  const standbyWakeMachines = machines.filter(isManagedStopped)

  const totalCases = overview?.total_cases ?? 0
  const passedCases = overview?.passed_cases ?? 0
  const skippedCases = overview?.skipped_cases ?? 0
  const eligibleCases = Math.max(0, totalCases - skippedCases)
  const displayPassRate = overview
    ? eligibleCases > 0
      ? (overview.case_pass_rate ?? overview.task_pass_rate)
      : overview.task_pass_rate
    : null

  const trendData = (overview?.daily_trends || []).map((pt) => {
    const dayCaseTotal = pt.case_total ?? 0
    const dayCasePassed = pt.case_passed ?? 0
    const dayCaseFailed = pt.case_failed ?? 0
    const dayCaseSkipped = pt.case_skipped ?? 0
    const dayEligible = Math.max(0, dayCaseTotal - dayCaseSkipped)
    return {
      ...pt,
      shortDate: pt.date.slice(5),
      casePassed: dayCasePassed,
      caseFailed: dayCaseFailed,
      caseSkipped: dayCaseSkipped,
      dayEligible,
      displayRate: dayEligible > 0 ? (pt.case_pass_rate ?? pt.pass_rate) : pt.total > 0 ? pt.pass_rate : null,
    }
  })

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">工作台</h1>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" asChild>
            <Link to="/test/execution?create=true">
              <Plus className="mr-1 size-3.5" /> 新建执行
            </Link>
          </Button>
          <Button size="sm" asChild>
            <Link to="/test/execution">
              任务执行 <ArrowRight className="ml-1.5 size-3.5" />
            </Link>
          </Button>
        </div>
      </div>

      {/* 顶部核心指标条 */}
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-sm font-medium text-muted-foreground">测试机池</CardTitle>
            <Monitor className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">
              {onlineMachines.length} / {machines.length}
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              空闲 {idleMachines.length} · 维护 {maintenanceMachines.length} · 待唤醒 {standbyWakeMachines.length}
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="inline-flex items-center gap-1 text-sm font-medium text-muted-foreground">
              近 14 天用例通过率
              <HelpTip content="统计近 14 天终态非取消任务的累计用例通过率：通过用例数 / (总用例数 - 跳过用例数)；若窗口内仅有无用例任务则回退为任务完成率。" />
            </CardTitle>
            <CheckCircle2 className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">
              {displayPassRate !== null ? `${displayPassRate.toFixed(1)}%` : '-'}
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              {eligibleCases > 0
                ? `通过 ${passedCases.toLocaleString()} / 有效 ${eligibleCases.toLocaleString()} 用例 · 完结 ${overview?.completed_tasks ?? 0} 任务`
                : `正常完结 ${overview?.passed_tasks ?? 0} / 完结 ${overview?.completed_tasks ?? 0} 任务`}
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="inline-flex items-center gap-1 text-sm font-medium text-muted-foreground">
              待处理失败
              <HelpTip content="统计近 14 天内执行异常或存在失败/错误用例、且尚未标记为“已解决/已忽略”的任务数量。" />
            </CardTitle>
            <AlertTriangle className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">
              <Link to="/test/execution?failure_status=pending_handle" className="hover:underline">
                {overview?.pending_failures ?? 0}
              </Link>
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              不稳定用例 {overview?.flaky_cases?.length ?? 0} 条
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-sm font-medium text-muted-foreground">执行与定时</CardTitle>
            <ClipboardList className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">{totalTaskCount}</div>
            <p className="mt-1 text-xs text-muted-foreground">
              进行中 {activeTaskCount} 个 · 已启定时{' '}
              <Link to="/test/templates" className="text-foreground hover:underline">
                {enabledScheduledCount}
              </Link>{' '}
              个
            </p>
          </CardContent>
        </Card>
      </div>

      {/* 工作台重点项：类甘特图时间轴看板（最近执行测试任务 + 定时调度按时间顺序展示） */}
      <WorkbenchGanttBoard machines={machines} />

      {/* 次级区：近 14 天趋势 + 测试机实时状态 + 不稳定用例 */}
      <div className="grid gap-5 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-1.5 text-base">
              近 14 天用例通过率趋势
              <HelpTip content="按自然日展示通过与失败/错误用例分布（左轴柱状）及纯用例通过率趋势（右轴折线，排除跳过用例）。" />
            </CardTitle>
          </CardHeader>
          <CardContent className="h-60">
            <ResponsiveContainer width="100%" height="100%">
              <ComposedChart data={trendData} margin={{ top: 8, right: 8, left: -16, bottom: 0 }}>
                <CartesianGrid strokeDasharray="3 3" vertical={false} stroke="var(--border)" />
                <XAxis dataKey="shortDate" tick={{ fontSize: 11 }} tickLine={false} axisLine={false} />
                <YAxis yAxisId="cases" allowDecimals={false} tick={{ fontSize: 11 }} tickLine={false} axisLine={false} />
                <YAxis
                  yAxisId="rate"
                  orientation="right"
                  domain={[0, 100]}
                  tickFormatter={(v) => `${v}%`}
                  tick={{ fontSize: 11 }}
                  tickLine={false}
                  axisLine={false}
                  width={42}
                />
                <RechartsTooltip
                  content={({ active, payload }) => {
                    if (!active || !payload?.length) return null
                    const row = payload[0]?.payload as (typeof trendData)[number] | undefined
                    if (!row) return null
                    return (
                      <div className="rounded-lg border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-md">
                        <div className="mb-1 font-medium">{row.date}</div>
                        <div className="space-y-0.5 tabular-nums">
                          <div>
                            用例通过率：
                            <span className="font-semibold">
                              {row.displayRate !== null ? `${row.displayRate.toFixed(1)}%` : '-'}
                            </span>
                          </div>
                          <div className="text-emerald-600 dark:text-emerald-400">
                            通过用例：{row.casePassed.toLocaleString()}
                          </div>
                          <div className="text-rose-600 dark:text-rose-400">
                            失败/错误用例：{row.caseFailed.toLocaleString()}
                          </div>
                          {row.caseSkipped > 0 && (
                            <div className="text-muted-foreground">跳过用例：{row.caseSkipped.toLocaleString()}</div>
                          )}
                          <div className="border-t pt-1 text-muted-foreground">
                            完结任务：{row.total}（正常 {row.passed} / 异常 {row.failed + row.errored}）
                          </div>
                        </div>
                      </div>
                    )
                  }}
                />
                <Bar yAxisId="cases" dataKey="casePassed" name="通过用例" stackId="cases" fill="#10b981" />
                <Bar
                  yAxisId="cases"
                  dataKey="caseFailed"
                  name="失败用例"
                  stackId="cases"
                  fill="#ef4444"
                  radius={[4, 4, 0, 0]}
                />
                <Line
                  yAxisId="rate"
                  type="monotone"
                  dataKey="displayRate"
                  name="用例通过率"
                  stroke="#3b82f6"
                  strokeWidth={2}
                  dot={{ r: 2.5 }}
                  activeDot={{ r: 4 }}
                  connectNulls
                />
              </ComposedChart>
            </ResponsiveContainer>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-3">
            <CardTitle className="text-base">测试机状态</CardTitle>
            <Button variant="ghost" size="sm" asChild>
              <Link to="/test/machines">管理</Link>
            </Button>
          </CardHeader>
          <CardContent className="space-y-2.5">
            {machines.slice(0, 5).map((m) => (
              <div key={m.machine_code} className="flex items-center justify-between rounded-lg border p-2.5">
                <div className="min-w-0 space-y-1">
                  <div className="flex items-center gap-2">
                    <span className="truncate text-xs font-medium">{machineDisplayName(m)}</span>
                    <StatusBadge value={machinePrimaryStatusKey(m)} />
                  </div>
                  <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
                    <MachineSystem machine={m} />
                    <span>
                      {m.advertise_host}:{m.api_port}
                    </span>
                  </div>
                </div>
                <div className="text-right text-[11px] tabular-nums text-muted-foreground">
                  <div>CPU {m.resources?.cpu_percent?.toFixed(0) ?? '-'}%</div>
                  <div>MEM {m.resources?.memory_percent?.toFixed(0) ?? '-'}%</div>
                </div>
              </div>
            ))}
            {machines.length === 0 && (
              <p className="py-8 text-center text-xs text-muted-foreground">尚无测试机接入</p>
            )}
          </CardContent>
        </Card>
      </div>

      {(overview?.flaky_cases?.length ?? 0) > 0 && (
        <Card>
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-1.5 text-base">
              不稳定用例 Top 榜
              <HelpTip content="近 14 天内在多个任务中同时出现过“通过”与“失败/异常”的抖动用例（Flaky Cases），按失败次数降序排列。" />
            </CardTitle>
          </CardHeader>
          <CardContent className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
            {(overview?.flaky_cases || []).slice(0, 6).map((item) => (
              <div key={item.case_key} className="flex items-center justify-between gap-2 rounded-lg border px-3 py-2">
                <div className="min-w-0">
                  <div className="truncate text-xs font-medium">{item.display_name || item.case_key}</div>
                  <div className="truncate font-mono text-[11px] text-muted-foreground">{item.case_key}</div>
                </div>
                <div className="shrink-0 text-right text-xs tabular-nums">
                  <Badge variant="outline" className="border-destructive/30 text-destructive">
                    {item.failure_rate.toFixed(0)}% 失败
                  </Badge>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    {item.failed_runs}败 / {item.passed_runs}过
                  </div>
                </div>
              </div>
            ))}
          </CardContent>
        </Card>
      )}
    </div>
  )
}
