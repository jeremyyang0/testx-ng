import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLink, Save } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { HelpTip } from '@/shared/help-tip'

export const FAILURE_CATEGORY_LABELS: Record<string, string> = {
  product_bug: '产品缺陷',
  test_script: '脚本问题',
  environment: '测试环境',
  flaky: '偶发抖动',
  infra: '基础设施',
  other: '其他原因',
}

export function FailureAnalysisForm({
  taskId,
  onSaved,
}: {
  taskId: string
  onSaved?: () => void
}) {
  const qc = useQueryClient()
  const { me, can } = useAuth()
  const canSave = can('put/api/v1/tasks/{id}/failure-analysis')
  const { data } = useQuery({
    queryKey: ['failure-analysis', taskId],
    queryFn: () => api.getTaskFailureAnalysis(taskId),
    enabled: Boolean(taskId),
  })

  const [status, setStatus] = useState('pending')
  const [category, setCategory] = useState('other')
  const [owner, setOwner] = useState('')
  const [rootCause, setRootCause] = useState('')
  const [resolution, setResolution] = useState('')
  const [issueUrl, setIssueUrl] = useState('')

  useEffect(() => {
    if (!data) return
    setStatus(data.status || 'pending')
    setCategory(data.category || 'other')
    setOwner(data.owner || '')
    setRootCause(data.root_cause || '')
    setResolution(data.resolution || '')
    setIssueUrl(data.issue_url || '')
  }, [data])

  const saveMutation = useMutation({
    mutationFn: () =>
      api.saveTaskFailureAnalysis(taskId, {
        status,
        category,
        owner,
        root_cause: rootCause,
        resolution,
        issue_url: issueUrl,
        updated_by: me.username,
      }),
    onSuccess: () => {
      toast.success('失败分析记录已保存')
      void qc.invalidateQueries({ queryKey: ['failure-analysis', taskId] })
      void qc.invalidateQueries({ queryKey: ['failure-analyses'] })
      void qc.invalidateQueries({ queryKey: ['analytics-overview'] })
      onSaved?.()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  return (
    <div className="space-y-4">
      <div className="grid gap-3 sm:grid-cols-3">
        <div className="space-y-1.5">
          <Label>处理状态</Label>
          <Select value={status} onValueChange={setStatus}>
            <SelectTrigger className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="pending">待处理</SelectItem>
              <SelectItem value="in_progress">处理中</SelectItem>
              <SelectItem value="resolved">已解决</SelectItem>
              <SelectItem value="ignored">已忽略</SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div className="space-y-1.5">
          <Label className="inline-flex items-center gap-1">
            失败归因
            <HelpTip content="按产品缺陷、脚本问题、测试环境、偶发抖动或基础设施分类，便于后续统计与复盘。" />
          </Label>
          <Select value={category} onValueChange={setCategory}>
            <SelectTrigger className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {Object.entries(FAILURE_CATEGORY_LABELS).map(([k, label]) => (
                <SelectItem key={k} value={k}>
                  {label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>

        <div className="space-y-1.5">
          <Label>责任人</Label>
          <Input value={owner} onChange={(e) => setOwner(e.target.value)} placeholder="如：zhangsan" />
        </div>
      </div>

      <div className="space-y-1.5">
        <Label>根因分析</Label>
        <Textarea
          rows={3}
          value={rootCause}
          onChange={(e) => setRootCause(e.target.value)}
          placeholder="记录失败堆栈、接口异常或环境根因..."
        />
      </div>

      <div className="space-y-1.5">
        <Label>处理结论</Label>
        <Textarea
          rows={2}
          value={resolution}
          onChange={(e) => setResolution(e.target.value)}
          placeholder="记录修复 PR、环境恢复动作或规避措施..."
        />
      </div>

      <div className="flex flex-wrap items-end gap-2">
        <div className="min-w-60 flex-1 space-y-1.5">
          <Label>关联缺陷单 URL</Label>
          <Input
            value={issueUrl}
            onChange={(e) => setIssueUrl(e.target.value)}
            placeholder="https://..."
          />
        </div>
        {issueUrl.startsWith('http') && (
          <Button variant="outline" asChild>
            <a href={issueUrl} target="_blank" rel="noreferrer">
              <ExternalLink className="mr-1.5 size-4" /> 打开缺陷单
            </a>
          </Button>
        )}
        {canSave && (
          <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
            <Save className="mr-1.5 size-4" /> {saveMutation.isPending ? '保存中...' : '保存归因'}
          </Button>
        )}
      </div>
    </div>
  )
}
