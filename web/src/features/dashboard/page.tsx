import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, ArrowRight, CheckCircle2, ClipboardList, Monitor } from 'lucide-react'
import { Bar, BarChart, CartesianGrid, ResponsiveContainer, Tooltip as RechartsTooltip, XAxis, YAxis } from 'recharts'
import { api, formatTime } from '@/lib/api'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Badge } from '@/components/ui/badge'
import { StatusBadge } from '@/shared/status-badge'
import { HelpTip } from '@/shared/help-tip'
import { CaseSummary } from '@/features/execution/case-summary'
import { MachineSystem } from '@/features/machines/system-icon'
import { isManagedStopped, machineDisplayName, machinePrimaryStatusKey } from '@/features/machines/machine-utils'

export default function DashboardPage() {
  const { data: tasksPage } = useQuery({
    queryKey: ['tasks-page', 'dashboard', 6],
    queryFn: () => api.listTasksPage({ page: 1, page_size: 6, compact: true }),
    refetchInterval: (q) => ((q.state.data?.active_count ?? 0) > 0 ? 5000 : 15000),
  })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines, refetchInterval: 8000 })
  const { data: overview } = useQuery({
    queryKey: ['analytics-overview', 14],
    queryFn: () => api.getAnalyticsOverview(14),
    refetchInterval: 15000,
  })

  const tasks = tasksPage?.items || []
  const totalTaskCount = tasksPage?.total ?? tasks.length
  const activeTaskCount = tasksPage?.active_count ?? 0
  const onlineMachines = machines.filter((m) => m.agent_status === 'online')
  const idleMachines = onlineMachines.filter((m) => m.execution_status === 'idle')
  const maintenanceMachines = onlineMachines.filter((m) => m.execution_status === 'maintenance')
  const standbyWakeMachines = machines.filter(isManagedStopped)

  const trendData = (overview?.daily_trends || []).map((pt) => ({
    ...pt,
    shortDate: pt.date.slice(5),
  }))

  return (
    <div className="mx-auto max-w-7xl space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">工作台</h1>
        <div className="flex items-center gap-2">
          <Button size="sm" asChild>
            <Link to="/test/execution">
              前往任务执行 <ArrowRight className="ml-1.5 size-3.5" />
            </Link>
          </Button>
        </div>
      </div>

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
            <CardTitle className="text-sm font-medium text-muted-foreground">执行任务</CardTitle>
            <ClipboardList className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">{totalTaskCount}</div>
            <p className="mt-1 text-xs text-muted-foreground">进行中 {activeTaskCount} 个</p>
          </CardContent>
        </Card>
      </div>

      <div className="grid gap-6 lg:grid-cols-3">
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
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-1.5 text-base">
              不稳定用例 Top 榜
              <HelpTip content="近 14 天内在多个任务中同时出现过“通过”与“失败/异常”的抖动用例（Flaky Cases），按失败次数降序排列。" />
            </CardTitle>
          </CardHeader>
          <CardContent className="space-y-2.5">
            {(overview?.flaky_cases || []).slice(0, 6).map((item) => (
              <div key={item.case_key} className="flex items-center justify-between gap-2 rounded-lg border px-3 py-2">
                <div className="min-w-0">
                  <div className="truncate text-xs font-medium">{item.display_name || item.case_key}</div>
                  <div className="truncate font-mono text-[11px] text-muted-foreground">{item.case_key}</div>
                </div>
                <div className="shrink-0 text-right text-xs tabular-nums">
                  <Badge variant="outline" className="text-destructive border-destructive/30">
                    {item.failure_rate.toFixed(0)}% 失败
                  </Badge>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    {item.failed_runs}败 / {item.passed_runs}过
                  </div>
                </div>
              </div>
            ))}
            {(!overview?.flaky_cases || overview.flaky_cases.length === 0) && (
              <p className="py-12 text-center text-xs text-muted-foreground">近 14 天暂无跨任务抖动用例</p>
            )}
          </CardContent>
        </Card>
      </div>

      <div className="grid gap-6 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardHeader className="flex flex-row items-center justify-between pb-3">
            <CardTitle className="text-base">最近执行任务</CardTitle>
            <Button variant="ghost" size="sm" asChild>
              <Link to="/test/execution">查看全部</Link>
            </Button>
          </CardHeader>
          <CardContent>
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>任务名称</TableHead>
                  <TableHead>框架</TableHead>
                  <TableHead>状态</TableHead>
                  <TableHead>结果</TableHead>
                  <TableHead>创建时间</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {tasks.slice(0, 6).map((task) => (
                  <TableRow key={task.id}>
                    <TableCell className="font-medium">
                      <Link to={`/test/execution/${task.id}`} className="hover:underline">
                        {task.name}
                      </Link>
                    </TableCell>
                    <TableCell>
                      <Badge variant="secondary">{task.framework_snapshot?.display_name || task.framework_name}</Badge>
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={task.status} />
                    </TableCell>
                    <TableCell>
                      {task.framework_snapshot?.capabilities?.case_results ? (
                        <CaseSummary task={task} />
                      ) : (
                        <span className="text-xs text-muted-foreground">{task.summary || task.result || '-'}</span>
                      )}
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(task.created_at)}</TableCell>
                  </TableRow>
                ))}
                {tasks.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={5} className="py-8 text-center text-sm text-muted-foreground">
                      暂无执行记录
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-3">
            <CardTitle className="text-base">测试机状态</CardTitle>
            <Button variant="ghost" size="sm" asChild>
              <Link to="/test/machines">管理</Link>
            </Button>
          </CardHeader>
          <CardContent className="space-y-3">
            {machines.slice(0, 5).map((m) => (
              <div key={m.machine_code} className="flex items-center justify-between rounded-lg border p-3">
                <div className="min-w-0 space-y-1">
                  <div className="flex items-center gap-2">
                    <span className="truncate text-sm font-medium">{machineDisplayName(m)}</span>
                    <StatusBadge value={machinePrimaryStatusKey(m)} />
                  </div>
                  <div className="flex items-center gap-2 text-xs text-muted-foreground">
                    <MachineSystem machine={m} />
                    <span>
                      {m.advertise_host}:{m.api_port}
                    </span>
                  </div>
                </div>
                <div className="text-right text-xs tabular-nums text-muted-foreground">
                  <div>CPU {m.resources?.cpu_percent?.toFixed(0) ?? '-'}%</div>
                  <div>MEM {m.resources?.memory_percent?.toFixed(0) ?? '-'}%</div>
                </div>
              </div>
            ))}
            {machines.length === 0 && (
              <p className="py-8 text-center text-sm text-muted-foreground">尚无测试机接入</p>
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  )
}
