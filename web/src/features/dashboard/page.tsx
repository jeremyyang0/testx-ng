import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, ArrowRight, CheckCircle2, ClipboardList, Monitor, Plus } from 'lucide-react'
import { Bar, BarChart, CartesianGrid, ResponsiveContainer, Tooltip as RechartsTooltip, XAxis, YAxis } from 'recharts'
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

  const trendData = (overview?.daily_trends || []).map((pt) => ({
    ...pt,
    shortDate: pt.date.slice(5),
  }))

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
            <CardTitle className="text-sm font-medium text-muted-foreground">近 14 天通过率</CardTitle>
            <CheckCircle2 className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">
              {overview ? `${overview.task_pass_rate.toFixed(1)}%` : '-'}
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              通过 {overview?.passed_tasks ?? 0} / 完结 {overview?.completed_tasks ?? 0}
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="inline-flex items-center gap-1 text-sm font-medium text-muted-foreground">
              待处理失败
              <HelpTip content="统计近 14 天内终态失败或含失败用例、且尚未标记为“已解决/已忽略”的任务数量。" />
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

      {/* 工作台重点项：类甘特图时间轴看板（最近执行测试任务 + 定时调度 + 机器运维按时间顺序展示） */}
      <WorkbenchGanttBoard machines={machines} />

      {/* 次级区：近 14 天趋势 + 测试机实时状态 + 不稳定用例 */}
      <div className="grid gap-5 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-1.5 text-base">
              近 14 天任务执行趋势
              <HelpTip content="按自然日统计终态任务的通过、失败与异常次数分布。" />
            </CardTitle>
          </CardHeader>
          <CardContent className="h-60">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={trendData} margin={{ top: 8, right: 8, left: -20, bottom: 0 }}>
                <CartesianGrid strokeDasharray="3 3" vertical={false} stroke="var(--border)" />
                <XAxis dataKey="shortDate" tick={{ fontSize: 11 }} tickLine={false} axisLine={false} />
                <YAxis allowDecimals={false} tick={{ fontSize: 11 }} tickLine={false} axisLine={false} />
                <RechartsTooltip
                  contentStyle={{
                    backgroundColor: 'var(--popover)',
                    borderColor: 'var(--border)',
                    borderRadius: '8px',
                    fontSize: '12px',
                  }}
                />
                <Bar dataKey="passed" name="通过" stackId="a" fill="#10b981" radius={[0, 0, 0, 0]} />
                <Bar dataKey="failed" name="失败" stackId="a" fill="#ef4444" />
                <Bar dataKey="errored" name="异常" stackId="a" fill="#f59e0b" radius={[4, 4, 0, 0]} />
              </BarChart>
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
