import { useMemo, useState } from 'react'
import { Link, useNavigate, useParams } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowLeft, Download, ExternalLink, RotateCcw, Square } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { FailureAnalysisForm } from '@/features/failures/analysis-form'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Progress } from '@/components/ui/progress'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { StatusBadge } from '@/shared/status-badge'
import { CaseSummary } from '@/features/execution/case-summary'
import { AnsiLog } from '@/features/execution/ansi-log'

export default function ExecutionDetailPage() {
  const { taskId = '' } = useParams()
  const navigate = useNavigate()
  const qc = useQueryClient()
  const { can } = useAuth()
  const canRetry = can('post/api/v1/tasks/{task_id}/retry')
  const canCancel = can('post/api/v1/tasks/{task_id}/cancel')
  const [selectedKeys, setSelectedKeys] = useState<string[]>([])
  const [logSearch, setLogSearch] = useState('')

  const { data: task } = useQuery({
    queryKey: ['task', taskId],
    queryFn: () => api.getTask(taskId),
    enabled: Boolean(taskId),
    refetchInterval: (q) => {
      const s = q.state.data?.status
      return s && ['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(s) ? false : 3000
    },
  })

  const isTerminal = Boolean(
    task && ['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(task.status),
  )
  const caps = task?.framework_snapshot?.capabilities

  const { data: cases = [] } = useQuery({
    queryKey: ['task-cases', taskId],
    queryFn: () => api.listTaskCases(taskId),
    enabled: Boolean(taskId && caps?.case_results),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: allocations = [] } = useQuery({
    queryKey: ['task-allocs', taskId],
    queryFn: () => api.listTaskAllocations(taskId),
    enabled: Boolean(taskId),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: logBatches = [] } = useQuery({
    queryKey: ['task-logs', taskId],
    queryFn: () => api.listTaskLogs(taskId),
    enabled: Boolean(taskId),
    refetchInterval: isTerminal ? false : 3000,
  })
  const { data: shards = [] } = useQuery({
    queryKey: ['task-shards', taskId],
    queryFn: () => api.listTaskShards(taskId),
    enabled: Boolean(taskId && caps?.shard_artifacts),
    refetchInterval: isTerminal ? false : 5000,
  })

  const cancelMutation = useMutation({
    mutationFn: () => api.cancelTask(taskId),
    onSuccess: () => {
      toast.success('已取消任务并吊销全部 run_token')
      void qc.invalidateQueries({ queryKey: ['task', taskId] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const retryMutation = useMutation({
    mutationFn: (keys: string[]) => api.retryTaskCases(taskId, keys),
    onSuccess: (next) => {
      toast.success('已创建选中用例重跑任务（免重新收集）')
      navigate(`/test/execution/${next.id}`)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const mergedLogs = useMemo(() => {
    const lines: string[] = []
    for (const batch of logBatches) {
      for (const item of batch.items || []) {
        lines.push(`[${batch.machine_code}][${item.stream}] ${item.content}`)
      }
    }
    return lines.join('')
  }, [logBatches])

  const failedKeys = useMemo(
    () => cases.filter((c) => c.status === 'failed' || c.status === 'error').map((c) => c.case_key),
    [cases],
  )

  if (!task) {
    return <div className="py-12 text-center text-sm text-muted-foreground">正在加载任务详情...</div>
  }

  const defaultTab = caps?.case_results ? 'cases' : 'logs'

  const toggleKey = (key: string, checked: boolean) => {
    setSelectedKeys((prev) => (checked ? Array.from(new Set([...prev, key])) : prev.filter((k) => k !== key)))
  }

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="space-y-1.5">
          <div className="flex items-center gap-2">
            <Button variant="ghost" size="sm" className="-ml-2" asChild>
              <Link to="/test/execution">
                <ArrowLeft className="mr-1 size-4" /> 返回列表
              </Link>
            </Button>
            <Badge variant="secondary">{task.framework_snapshot?.display_name || task.framework_name}</Badge>
            <StatusBadge value={task.status} />
            {task.parallelism > 1 && <Badge variant="outline">分布式 ×{task.parallelism}</Badge>}
          </div>
          <h1 className="text-2xl font-semibold tracking-tight">{task.name}</h1>
          <p className="text-xs text-muted-foreground">
            任务 ID：{task.id} · 创建于 {formatTime(task.created_at)}
            {task.completed_at ? ` · 完成于 ${formatTime(task.completed_at)}` : ''}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {caps?.report_link && task.result_url && (
            <Button asChild>
              <a href={task.result_url} target="_blank" rel="noreferrer">
                <ExternalLink className="mr-1.5 size-4" /> 查看测试报告
              </a>
            </Button>
          )}
          {caps?.case_retry && canRetry && failedKeys.length > 0 && (
            <Button
              variant="outline"
              onClick={() => retryMutation.mutate(failedKeys)}
              disabled={retryMutation.isPending}
            >
              <RotateCcw className="mr-1.5 size-4" /> 重跑失败/错误 ({failedKeys.length})
            </Button>
          )}
          {!isTerminal && canCancel && (
            <Button
              variant="destructive"
              onClick={() => cancelMutation.mutate()}
              disabled={cancelMutation.isPending}
            >
              <Square className="mr-1.5 size-4" /> 取消任务
            </Button>
          )}
        </div>
      </div>

      <Card>
        <CardContent className="grid gap-4 pt-6 md:grid-cols-3">
          <div className="space-y-2">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <span>整体进度</span>
              <span className="font-medium tabular-nums text-foreground">{task.progress}%</span>
            </div>
            <Progress value={task.progress} className="h-2" />
            <p className="text-xs text-muted-foreground">
              {task.summary ||
                task.error_message ||
                (isTerminal
                  ? task.status === 'completed'
                    ? '进程正常完成（退出码 0）'
                    : '任务已结束'
                  : '执行中...')}
            </p>
          </div>
          {caps?.case_results ? (
            <div className="flex items-center">
              <CaseSummary task={task} />
            </div>
          ) : (
            <div className="text-sm text-muted-foreground">
              当前框架未声明 <code className="font-mono text-xs">case_results</code>，按进程退出码与实时日志判定结果。
            </div>
          )}
          <div className="flex flex-wrap items-center gap-1.5 self-center">
            {caps?.case_results && <Badge variant="outline">case_results</Badge>}
            {caps?.case_retry && <Badge variant="outline">case_retry</Badge>}
            {caps?.case_queue_distributed && <Badge variant="outline">xrun_queue</Badge>}
            {caps?.shard_artifacts && <Badge variant="outline">shard_artifacts</Badge>}
            {caps?.report_link && <Badge variant="outline">report_link</Badge>}
            {!caps?.case_results &&
              !caps?.case_retry &&
              !caps?.case_queue_distributed &&
              !caps?.shard_artifacts &&
              !caps?.report_link && <Badge variant="secondary">基础进程模式</Badge>}
          </div>
        </CardContent>
      </Card>

      <Tabs key={task.id} defaultValue={defaultTab}>
        <TabsList>
          {caps?.case_results && <TabsTrigger value="cases">执行结果 ({cases.length})</TabsTrigger>}
          <TabsTrigger value="logs">实时日志 ({logBatches.length})</TabsTrigger>
          <TabsTrigger value="topology">
            {caps?.case_queue_distributed || caps?.custom_coordinator || task.parallelism > 1
              ? '多机拓扑'
              : '执行节点'}{' '}
            ({allocations.length})
          </TabsTrigger>
          {caps?.shard_artifacts && <TabsTrigger value="shards">分片产物 ({shards.length})</TabsTrigger>}
          <TabsTrigger value="failure">失败分析</TabsTrigger>
        </TabsList>

        {caps?.case_results && (
          <TabsContent value="cases" className="mt-4">
            <Card>
              <CardHeader className="flex flex-row items-center justify-between pb-3">
                <CardTitle className="flex items-center gap-1.5 text-base">
                  用例明细
                  {caps?.case_retry && canRetry && (
                    <HelpTip content="勾选任意用例即可跳过重新收集，直接针对所选条目发起精准重跑。" />
                  )}
                </CardTitle>
                {caps?.case_retry && canRetry && selectedKeys.length > 0 && (
                  <Button size="sm" onClick={() => retryMutation.mutate(selectedKeys)}>
                    <RotateCcw className="mr-1.5 size-3.5" /> 重跑所选 ({selectedKeys.length})
                  </Button>
                )}
              </CardHeader>
              <CardContent>
                <Table>
                  <TableHeader>
                    <TableRow>
                      {caps?.case_retry && canRetry && <TableHead className="w-10" />}
                      <TableHead>用例标识</TableHead>
                      <TableHead>状态</TableHead>
                      <TableHead>执行机</TableHead>
                      <TableHead>耗时</TableHead>
                      <TableHead>错误信息</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {cases.map((c) => (
                      <TableRow key={c.case_id}>
                        {caps?.case_retry && canRetry && (
                          <TableCell>
                            <Checkbox
                              checked={selectedKeys.includes(c.case_key)}
                              onCheckedChange={(v) => toggleKey(c.case_key, Boolean(v))}
                            />
                          </TableCell>
                        )}
                        <TableCell>
                          <div className="font-medium text-sm">{c.display_name || c.case_key}</div>
                          <div className="font-mono text-xs text-muted-foreground">{c.case_key}</div>
                        </TableCell>
                        <TableCell>
                          <StatusBadge value={c.status} />
                        </TableCell>
                        <TableCell className="text-xs text-muted-foreground">{c.machine_code || '-'}</TableCell>
                        <TableCell className="text-xs tabular-nums">
                          {c.execution_time ? `${c.execution_time.toFixed(2)}s` : '-'}
                        </TableCell>
                        <TableCell
                          className={`max-w-sm truncate font-mono text-xs ${
                            c.error_message ? 'text-destructive' : 'text-muted-foreground'
                          }`}
                        >
                          {c.error_message || '-'}
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </CardContent>
            </Card>
          </TabsContent>
        )}

        <TabsContent value="logs" className="mt-4">
          <Card>
            <CardHeader className="flex flex-row items-center justify-between pb-3">
              <CardTitle className="text-base">ANSI 实时执行日志</CardTitle>
              <Input
                placeholder="关键词搜索高亮..."
                value={logSearch}
                onChange={(e) => setLogSearch(e.target.value)}
                className="w-64"
              />
            </CardHeader>
            <CardContent>
              <div className="log-viewer max-h-[540px] overflow-auto rounded-lg border bg-zinc-950 p-4 font-mono text-xs leading-relaxed text-zinc-100">
                {mergedLogs ? (
                  <AnsiLog content={mergedLogs} search={logSearch} />
                ) : (
                  <span className="text-zinc-400">暂无日志输出...</span>
                )}
              </div>
            </CardContent>
          </Card>
        </TabsContent>

        <TabsContent value="topology" className="mt-4">
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">机器分配与角色拓扑</CardTitle>
            </CardHeader>
            <CardContent>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>机器码</TableHead>
                    <TableHead>角色</TableHead>
                    <TableHead>状态</TableHead>
                    <TableHead>完成批次</TableHead>
                    <TableHead>分配时间</TableHead>
                    <TableHead>备注</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {allocations.map((a) => (
                    <TableRow key={a.id}>
                      <TableCell className="font-mono text-xs">{a.machine_code}</TableCell>
                      <TableCell>
                        <Badge variant="outline">{a.role}</Badge>
                      </TableCell>
                      <TableCell>
                        <StatusBadge value={a.status} />
                      </TableCell>
                      <TableCell className="tabular-nums">{a.batches_completed}</TableCell>
                      <TableCell className="text-xs text-muted-foreground">{formatTime(a.allocated_at)}</TableCell>
                      <TableCell className="text-xs text-muted-foreground">{a.failure_reason || '-'}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </CardContent>
          </Card>
        </TabsContent>

        {caps?.shard_artifacts && (
          <TabsContent value="shards" className="mt-4">
            <Card>
              <CardHeader className="pb-3">
                <CardTitle className="text-base">多机分片产物</CardTitle>
              </CardHeader>
              <CardContent>
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>分片文件名</TableHead>
                      <TableHead>类型</TableHead>
                      <TableHead>来源机器</TableHead>
                      <TableHead>大小</TableHead>
                      <TableHead className="text-right">下载</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {shards.map((s) => (
                      <TableRow key={s.shard_id}>
                        <TableCell className="font-mono text-xs">{s.shard_name}</TableCell>
                        <TableCell>
                          <Badge variant="secondary">{s.kind}</Badge>
                        </TableCell>
                        <TableCell className="text-xs">{s.machine_code || '-'}</TableCell>
                        <TableCell className="text-xs tabular-nums">{formatBytes(s.size_bytes)}</TableCell>
                        <TableCell className="text-right">
                          <Button variant="ghost" size="sm" asChild>
                            <a href={api.shardDownloadUrl(task.id, s.shard_id)}>
                              <Download className="mr-1 size-3.5" /> 下载
                            </a>
                          </Button>
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </CardContent>
            </Card>
          </TabsContent>
        )}

        <TabsContent value="failure" className="mt-4">
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">失败归因与处理</CardTitle>
            </CardHeader>
            <CardContent>
              <FailureAnalysisForm taskId={task.id} />
            </CardContent>
          </Card>
        </TabsContent>
      </Tabs>
    </div>
  )
}
