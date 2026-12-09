import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { ArrowRight, Blocks, ClipboardList, FileClock, Monitor } from 'lucide-react'
import { api, formatTime } from '@/lib/api'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Badge } from '@/components/ui/badge'
import { StatusBadge } from '@/shared/status-badge'
import { CaseSummary } from '@/features/execution/case-summary'
import { MachineSystem } from '@/features/machines/system-icon'

export default function DashboardPage() {
  const { data: tasks = [] } = useQuery({ queryKey: ['tasks'], queryFn: api.listTasks, refetchInterval: 5000 })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines, refetchInterval: 5000 })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })

  const onlineMachines = machines.filter((m) => m.agent_status === 'online')
  const idleMachines = onlineMachines.filter((m) => m.execution_status === 'idle')
  const maintenanceMachines = onlineMachines.filter((m) => m.execution_status === 'maintenance')
  const activeTasks = tasks.filter((t) => !['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(t.status))
  const cronTemplates = templates.filter((t) => t.cron_enabled)

  return (
    <div className="mx-auto max-w-7xl space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">工作台</h1>
          <p className="text-sm text-muted-foreground">
            TestX NG 中心化框架管理、平台原生分布式调度与测试机运维总览
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" asChild>
            <Link to="/test/machines">测试机运维</Link>
          </Button>
          <Button size="sm" asChild>
            <Link to="/test/execution">
              前往测试执行 <ArrowRight className="ml-1.5 size-3.5" />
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
              空闲 {idleMachines.length} 台 · 维护 {maintenanceMachines.length} 台
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-sm font-medium text-muted-foreground">执行任务</CardTitle>
            <ClipboardList className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">{tasks.length}</div>
            <p className="mt-1 text-xs text-muted-foreground">运行/排队中 {activeTasks.length} 个</p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-sm font-medium text-muted-foreground">已注册框架</CardTitle>
            <Blocks className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">{frameworks.length}</div>
            <p className="mt-1 text-xs text-muted-foreground">
              支持原生分片 {frameworks.filter((f) => f.capabilities.case_queue_distributed).length} 个
            </p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between pb-2">
            <CardTitle className="text-sm font-medium text-muted-foreground">模板与定时</CardTitle>
            <FileClock className="size-4 text-muted-foreground" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold tabular-nums">{templates.length}</div>
            <p className="mt-1 text-xs text-muted-foreground">已启用 Cron 定时 {cronTemplates.length} 条</p>
          </CardContent>
        </Card>
      </div>

      <div className="grid gap-6 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardHeader className="flex flex-row items-center justify-between">
            <div>
              <CardTitle className="text-base">最近执行任务</CardTitle>
              <CardDescription>按框架声明能力动态展示用例统计或执行摘要</CardDescription>
            </div>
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
                {tasks.slice(0, 8).map((task) => (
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
                      暂无执行记录，前往「测试执行」创建首个任务
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between">
            <div>
              <CardTitle className="text-base">在线测试机</CardTitle>
              <CardDescription>Rust PZAgent 实时资源与屏幕状态</CardDescription>
            </div>
            <Button variant="ghost" size="sm" asChild>
              <Link to="/test/machines">管理</Link>
            </Button>
          </CardHeader>
          <CardContent className="space-y-3">
            {machines.slice(0, 6).map((m) => (
              <div key={m.machine_code} className="flex items-center justify-between rounded-lg border p-3">
                <div className="min-w-0 space-y-1">
                  <div className="flex items-center gap-2">
                    <span className="truncate text-sm font-medium">{m.hostname || m.machine_code}</span>
                    <StatusBadge value={m.agent_status === 'online' ? m.execution_status : 'offline'} />
                  </div>
                  <div className="flex items-center gap-2 text-xs text-muted-foreground">
                    <MachineSystem machine={m} />
                    <span>{m.advertise_host}:{m.api_port}</span>
                  </div>
                </div>
                <div className="text-right text-xs tabular-nums text-muted-foreground">
                  <div>CPU {m.resources?.cpu_percent?.toFixed(0) ?? '-'}%</div>
                  <div>MEM {m.resources?.memory_percent?.toFixed(0) ?? '-'}%</div>
                </div>
              </div>
            ))}
            {machines.length === 0 && (
              <p className="py-8 text-center text-sm text-muted-foreground">尚无测试机注册接入</p>
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  )
}
