import { useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLink, Play, RefreshCw, Square } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { StatusBadge } from '@/shared/status-badge'
import { CaseSummary } from '@/features/execution/case-summary'
import { RunnerForm, type RunnerFormSubmitPayload } from '@/features/execution/runner-form'

export default function ExecutionListPage() {
  const qc = useQueryClient()
  const navigate = useNavigate()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/tasks')
  const canCancel = can('post/api/v1/tasks/{task_id}/cancel')
  const [search, setSearch] = useState('')
  const [open, setOpen] = useState(false)

  const { data: tasks = [], isFetching, refetch } = useQuery({
    queryKey: ['tasks'],
    queryFn: api.listTasks,
    refetchInterval: 4000,
  })
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: machines = [] } = useQuery({ queryKey: ['machines'], queryFn: api.listMachines })
  const { data: templates = [] } = useQuery({ queryKey: ['templates'], queryFn: api.listTemplates })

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
        params: payload.params,
        extra_cli_args: payload.extra_cli_args || undefined,
        setup_script: payload.setup_script || undefined,
        setup_env: payload.setup_env,
        teardown_script: payload.teardown_script || undefined,
        teardown_env: payload.teardown_env,
      }),
    onSuccess: (created) => {
      toast.success('任务已创建并进入调度队列')
      setOpen(false)
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      navigate(`/test/execution/${created.id}`)
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const cancelMutation = useMutation({
    mutationFn: (id: string) => api.cancelTask(id),
    onSuccess: () => {
      toast.success('已触发任务取消')
      void qc.invalidateQueries({ queryKey: ['tasks'] })
    },
    onError: (err: Error) => toast.error(err.message),
  })

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return tasks
    return tasks.filter(
      (t) =>
        t.name.toLowerCase().includes(q) ||
        t.framework_name.toLowerCase().includes(q) ||
        t.status.toLowerCase().includes(q),
    )
  }, [tasks, search])

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">测试执行</h1>
        <div className="flex items-center gap-2">
          <Input
            placeholder="筛选任务名 / 框架 / 状态..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            className="w-60"
          />
          <Button variant="outline" size="icon" onClick={() => refetch()} disabled={isFetching}>
            <RefreshCw className={`size-4 ${isFetching ? 'animate-spin' : ''}`} />
          </Button>
          <Dialog open={open} onOpenChange={setOpen}>
            {canCreate && (
              <DialogTrigger asChild>
                <Button>
                  <Play className="mr-1.5 size-4" /> 创建执行任务
                </Button>
              </DialogTrigger>
            )}
            <DialogContent className="flex max-h-[88vh] w-full flex-col sm:max-w-3xl">
              <DialogHeader>
                <DialogTitle>创建测试执行任务</DialogTitle>
              </DialogHeader>
              {open && (
                <RunnerForm
                  mode="task"
                  projects={projects}
                  frameworks={frameworks}
                  machines={machines}
                  templates={templates}
                  submitting={createMutation.isPending}
                  onCancel={() => setOpen(false)}
                  onSubmit={async (payload) => {
                    await createMutation.mutateAsync(payload)
                  }}
                />
              )}
            </DialogContent>
          </Dialog>
        </div>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">任务列表（{filtered.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>任务名称</TableHead>
                <TableHead>框架 / 模式</TableHead>
                <TableHead>状态</TableHead>
                <TableHead>结果 / 用例概览</TableHead>
                <TableHead>创建时间</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filtered.map((task) => {
                const isRunning = !['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(task.status)
                const caps = task.framework_snapshot?.capabilities
                return (
                  <TableRow key={task.id}>
                    <TableCell>
                      <Link to={`/test/execution/${task.id}`} className="font-medium hover:underline">
                        {task.name}
                      </Link>
                      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                        {task.branch && <span>分支：{task.branch}</span>}
                        {task.preferred_machine_code && <span>指定：{task.preferred_machine_code}</span>}
                      </div>
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge variant="secondary">
                          {task.framework_snapshot?.display_name || task.framework_name}
                        </Badge>
                        {task.parallelism > 1 && <Badge variant="outline">分布式 ×{task.parallelism}</Badge>}
                      </div>
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={task.status} />
                    </TableCell>
                    <TableCell>
                      {caps?.case_results ? (
                        <CaseSummary task={task} />
                      ) : (
                        <span className="text-xs text-muted-foreground">{task.summary || task.result || '-'}</span>
                      )}
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(task.created_at)}</TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-1.5">
                        {caps?.report_link && task.result_url && (
                          <Button variant="ghost" size="sm" asChild>
                            <a href={task.result_url} target="_blank" rel="noreferrer">
                              报告 <ExternalLink className="ml-1 size-3" />
                            </a>
                          </Button>
                        )}
                        {isRunning && canCancel && (
                          <Button
                            variant="ghost"
                            size="sm"
                            className="text-destructive hover:text-destructive"
                            onClick={() => cancelMutation.mutate(task.id)}
                          >
                            <Square className="mr-1 size-3" /> 取消
                          </Button>
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {filtered.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    暂无匹配的测试任务
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
    </div>
  )
}
