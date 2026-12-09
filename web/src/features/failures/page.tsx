import { useState } from 'react'
import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { ExternalLink, Wrench } from 'lucide-react'
import { api, formatTime } from '@/lib/api'
import type { FailureTriageItem } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { StatusBadge } from '@/shared/status-badge'
import { HelpTip } from '@/shared/help-tip'
import { CaseSummary } from '@/features/execution/case-summary'
import { FAILURE_CATEGORY_LABELS, FailureAnalysisForm } from './analysis-form'

export default function FailuresPage() {
  const [statusFilter, setStatusFilter] = useState('pending')
  const [activeItem, setActiveItem] = useState<FailureTriageItem | null>(null)

  const { data: items = [] } = useQuery({
    queryKey: ['failure-analyses', statusFilter],
    queryFn: () => api.listFailureAnalyses(statusFilter),
    refetchInterval: 8000,
  })

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <h1 className="text-2xl font-semibold tracking-tight">失败分析</h1>
          <HelpTip content="自动汇总所有失败、异常、超时或存在失败用例的终态任务，跟踪归因、责任人与缺陷单直到闭环解决。" />
        </div>
        <Tabs value={statusFilter} onValueChange={setStatusFilter}>
          <TabsList>
            <TabsTrigger value="pending">待处理</TabsTrigger>
            <TabsTrigger value="in_progress">处理中</TabsTrigger>
            <TabsTrigger value="resolved">已解决</TabsTrigger>
            <TabsTrigger value="all">全部</TabsTrigger>
          </TabsList>
        </Tabs>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">失败任务清单（{items.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>任务名称</TableHead>
                <TableHead>执行结果</TableHead>
                <TableHead>处理状态</TableHead>
                <TableHead>归因 / 责任人</TableHead>
                <TableHead>创建时间</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {items.map((item) => {
                const { task, analysis } = item
                const triageStatus = analysis?.status || 'pending'
                const catLabel = analysis?.category ? FAILURE_CATEGORY_LABELS[analysis.category] || analysis.category : '-'
                return (
                  <TableRow key={task.id}>
                    <TableCell>
                      <Link to={`/test/execution/${task.id}`} className="font-medium hover:underline">
                        {task.name}
                      </Link>
                      <div className="text-xs text-muted-foreground">
                        {task.framework_snapshot?.display_name || task.framework_name}
                        {task.error_message ? ` · ${task.error_message.slice(0, 60)}` : ''}
                      </div>
                    </TableCell>
                    <TableCell>
                      {task.framework_snapshot?.capabilities?.case_results ? (
                        <CaseSummary task={task} />
                      ) : (
                        <StatusBadge value={task.status} />
                      )}
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={triageStatus} />
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1.5 text-xs">
                        <Badge variant="outline">{catLabel}</Badge>
                        {analysis?.owner && <span className="text-muted-foreground">{analysis.owner}</span>}
                      </div>
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(task.created_at)}</TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-1">
                        {analysis?.issue_url && (
                          <Button size="icon" variant="ghost" asChild title="打开关联缺陷单">
                            <a href={analysis.issue_url} target="_blank" rel="noreferrer">
                              <ExternalLink className="size-4" />
                            </a>
                          </Button>
                        )}
                        <Button size="sm" variant="outline" onClick={() => setActiveItem(item)}>
                          <Wrench className="mr-1 size-3.5" /> 归因处理
                        </Button>
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {items.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    当前筛选条件下无失败任务
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <Sheet open={Boolean(activeItem)} onOpenChange={(v) => !v && setActiveItem(null)}>
        <SheetContent className="w-full sm:max-w-xl overflow-auto">
          <SheetHeader>
            <SheetTitle>失败归因 · {activeItem?.task.name}</SheetTitle>
          </SheetHeader>
          {activeItem && (
            <div className="mt-5 space-y-4">
              <div className="flex items-center justify-between rounded-lg border bg-muted/40 px-3 py-2 text-xs">
                <span className="font-mono text-muted-foreground">{activeItem.task.id}</span>
                <Link to={`/test/execution/${activeItem.task.id}`} className="font-medium underline">
                  查看日志与用例详情
                </Link>
              </div>
              <FailureAnalysisForm taskId={activeItem.task.id} onSaved={() => setActiveItem(null)} />
            </div>
          )}
        </SheetContent>
      </Sheet>
    </div>
  )
}
