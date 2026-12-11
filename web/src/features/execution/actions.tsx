import { useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { CircleStop, ClipboardCheck, ExternalLink, RotateCcw, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type { FailureAnalysis, Project, Task } from '@/lib/types'
import { useAuth } from '@/app/auth'
import { ConfirmDialog, Editor, IconButton, safeHref } from '@/shared/legacy-ui'
import { FailureAnalysisForm } from '@/features/failures/analysis-form'

export const TERMINAL_STATUSES = ['completed', 'failed', 'cancelled', 'timeout', 'error']

export function isTerminalTask(task?: Pick<Task, 'status'> | null): boolean {
  return Boolean(task && TERMINAL_STATUSES.includes(task.status))
}

export function taskHasFailure(task: Task): boolean {
  if (!isTerminalTask(task) || task.status === 'cancelled') return false
  if (task.status === 'failed' || task.status === 'error' || task.status === 'timeout') return true
  if (task.result === 'failed' || task.result === 'error') return true
  return (task.failed_cases || 0) > 0 || (task.error_cases || 0) > 0
}

export function isFailureHandled(analysis?: FailureAnalysis | null): boolean {
  return Boolean(analysis && (analysis.status === 'resolved' || analysis.status === 'ignored'))
}

export function unhandledFailure(
  task: Task,
  project?: Project | null,
  analysis?: FailureAnalysis | null,
): boolean {
  if (project && project.require_failure_handling === false) return false
  return taskHasFailure(task) && !isFailureHandled(analysis)
}

export function TaskActions({
  task,
  showReport = false,
  refresh,
  deleted,
}: {
  task: Task
  showReport?: boolean
  refresh: () => void
  deleted?: () => void
}) {
  const { can } = useAuth()
  const navigate = useNavigate()
  const [action, setAction] = useState<'cancel' | 'retry' | 'delete' | null>(null)
  const [failureOpen, setFailureOpen] = useState(false)

  const terminal = isTerminalTask(task)
  const caps = task.framework_snapshot?.capabilities
  const canCancel = can('post/api/v1/tasks/{task_id}/cancel')
  const canRetry = can('post/api/v1/tasks/{task_id}/retry')
  const canDelete = can('delete/api/v1/tasks/{task_id}')
  const canSaveFailure = can('put/api/v1/tasks/{id}/failure-analysis')
  const hasFailedCases = (task.failed_cases || 0) + (task.error_cases || 0) > 0
  const reportHref = caps?.report_link ? safeHref(task.result_url) : undefined

  const labels = {
    cancel: '取消任务',
    retry: '重跑失败/错误用例',
    delete: '删除任务',
  }

  return (
    <>
      <div className="flex items-center gap-1">
        {!terminal && canCancel && (
          <IconButton label="取消任务" onClick={() => setAction('cancel')}>
            <CircleStop className="size-4" />
          </IconButton>
        )}
        {terminal && caps?.case_retry && canRetry && hasFailedCases && (
          <IconButton label="重跑失败/错误" onClick={() => setAction('retry')}>
            <RotateCcw className="size-4" />
          </IconButton>
        )}
        {taskHasFailure(task) && canSaveFailure && (
          <IconButton label="失败分析" onClick={() => setFailureOpen(true)}>
            <ClipboardCheck className="size-4" />
          </IconButton>
        )}
        {showReport && reportHref && (
          <IconButton label="测试报告" asChild>
            <a href={reportHref} target="_blank" rel="noreferrer">
              <ExternalLink className="size-4" />
            </a>
          </IconButton>
        )}
        {terminal && canDelete && (
          <IconButton
            label="删除任务"
            className="text-destructive hover:text-destructive"
            onClick={() => setAction('delete')}
          >
            <Trash2 className="size-4" />
          </IconButton>
        )}
      </div>

      <ConfirmDialog
        value={
          action
            ? {
                title: labels[action],
                description: `${labels[action]}“${task.name}”？${action === 'delete' ? '此操作无法撤销。' : ''}`,
              }
            : null
        }
        onClose={() => setAction(null)}
        onConfirm={async () => {
          if (!action) return
          if (action === 'cancel') {
            await api.cancelTask(task.id)
            toast.success('取消请求已受理')
            refresh()
            return
          }
          if (action === 'retry') {
            const next = await api.retryTaskCases(task.id, [])
            toast.success('重跑任务已创建')
            refresh()
            if (next?.id) navigate(`/test/execution/${next.id}`)
            return
          }
          if (action === 'delete') {
            await api.deleteTask(task.id)
            toast.success('任务已删除')
            refresh()
            deleted?.()
          }
        }}
      />

      <Editor open={failureOpen} onOpenChange={setFailureOpen} title="失败分析">
        {failureOpen && (
          <FailureAnalysisForm
            taskId={task.id}
            onSaved={() => {
              setFailureOpen(false)
              refresh()
            }}
          />
        )}
      </Editor>
    </>
  )
}
