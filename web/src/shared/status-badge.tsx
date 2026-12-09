import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'

const STATUS_STYLE: Record<string, { label: string; className: string }> = {
  queued: { label: '排队中', className: 'bg-muted text-muted-foreground' },
  pending: { label: '待执行', className: 'bg-muted text-muted-foreground' },
  preparing: { label: '准备中', className: 'bg-sky-500/15 text-sky-700 dark:text-sky-300 border-sky-500/20' },
  collecting: { label: '收集用例', className: 'bg-indigo-500/15 text-indigo-700 dark:text-indigo-300 border-indigo-500/20' },
  running: { label: '运行中', className: 'bg-blue-500/15 text-blue-700 dark:text-blue-300 border-blue-500/20' },
  aggregating: { label: '聚合报告', className: 'bg-purple-500/15 text-purple-700 dark:text-purple-300 border-purple-500/20' },
  completed: { label: '已完成', className: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border-emerald-500/20' },
  passed: { label: '通过', className: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border-emerald-500/20' },
  failed: { label: '失败', className: 'bg-red-500/15 text-red-700 dark:text-red-300 border-red-500/20' },
  error: { label: '异常', className: 'bg-rose-500/15 text-rose-700 dark:text-rose-300 border-rose-500/20' },
  skipped: { label: '跳过', className: 'bg-amber-500/15 text-amber-700 dark:text-amber-300 border-amber-500/20' },
  cancelled: { label: '已取消', className: 'bg-zinc-500/15 text-zinc-600 dark:text-zinc-300 border-zinc-500/20' },
  timeout: { label: '已超时', className: 'bg-orange-500/15 text-orange-700 dark:text-orange-300 border-orange-500/20' },
  online: { label: '在线', className: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border-emerald-500/20' },
  offline: { label: '离线', className: 'bg-zinc-500/15 text-zinc-600 dark:text-zinc-400 border-zinc-500/20' },
  idle: { label: '空闲', className: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border-emerald-500/20' },
  maintenance: { label: '维护中', className: 'bg-amber-500/15 text-amber-700 dark:text-amber-300 border-amber-500/20' },
  released: { label: '已释放', className: 'bg-muted text-muted-foreground' },
  allocated: { label: '已分配', className: 'bg-sky-500/15 text-sky-700 dark:text-sky-300 border-sky-500/20' },
  in_progress: { label: '处理中', className: 'bg-blue-500/15 text-blue-700 dark:text-blue-300 border-blue-500/20' },
  resolved: { label: '已解决', className: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border-emerald-500/20' },
  ignored: { label: '已忽略', className: 'bg-zinc-500/15 text-zinc-600 dark:text-zinc-400 border-zinc-500/20' },
}

export function StatusBadge({ value, className }: { value?: string; className?: string }) {
  const key = (value || 'unknown').toLowerCase()
  const item = STATUS_STYLE[key] || { label: value || '-', className: 'bg-muted text-muted-foreground' }
  return (
    <Badge variant="outline" className={cn('font-medium', item.className, className)}>
      {item.label}
    </Badge>
  )
}
