import { CircleCheck } from 'lucide-react'
import { cn } from '@/lib/utils'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'

type CaseCounts = {
  total_cases?: number
  passed_cases?: number
  failed_cases?: number
  error_cases?: number
  skipped_cases?: number
}

// 结果分布独立于执行进度；未返回结果的用例保留灰色，取消任务也不误算为失败。
export function CaseSummary({ task }: { task: CaseCounts }) {
  const total = task.total_cases || 0
  const passed = task.passed_cases || 0
  const failed = task.failed_cases || 0
  const errors = task.error_cases || 0
  const skipped = task.skipped_cases || 0
  const reported = passed + failed + errors + skipped
  const remaining = Math.max(0, total - reported)
  const scale = Math.max(total, reported, 1)
  // 非全通过时最多显示 99.9%，避免大批量用例四舍五入后被误读为全部通过。
  const eligible = Math.max(0, total - skipped)
  const rate =
    eligible > 0 ? `${Math.min(passed < eligible ? 99.9 : 100, Math.round((passed / eligible) * 1000) / 10)}%` : '-'
  const summary = `通过 ${passed} / 总数 ${total}，通过占比 ${rate}，失败 ${failed}，错误 ${errors}，跳过 ${skipped}，未出结果 ${remaining}`
  const segments = [
    { label: '通过', count: passed, color: 'bg-success' },
    { label: '失败或错误', count: failed + errors, color: 'bg-destructive' },
    { label: '跳过', count: skipped, color: 'bg-warning' },
  ]

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          role="img"
          tabIndex={0}
          aria-label={summary}
          className="flex w-40 flex-col gap-2 rounded-sm outline-offset-4 focus-visible:outline-2 focus-visible:outline-ring"
        >
          <span aria-hidden="true" className="flex items-center justify-between gap-3 text-xs tabular-nums">
            <span className="flex items-center gap-1.5">
              <CircleCheck className={cn('size-3.5 shrink-0', passed ? 'text-success' : 'text-muted-foreground')} />
              <span className={cn('text-sm font-semibold', passed ? 'text-success' : 'text-muted-foreground')}>
                {passed.toLocaleString()}
              </span>
              <span className="text-muted-foreground">/ {total.toLocaleString()}</span>
            </span>
            <span className="text-muted-foreground">{rate}</span>
          </span>
          <span aria-hidden="true" className="flex h-1.5 overflow-hidden rounded-full bg-muted">
            {segments.map(({ label, count, color }) => (
              <span
                key={label}
                className={cn('h-full shrink-0', color)}
                style={{ width: `${(count / scale) * 100}%` }}
              />
            ))}
          </span>
        </span>
      </TooltipTrigger>
      <TooltipContent>
        <dl className="grid min-w-32 grid-cols-2 gap-x-6 gap-y-1 tabular-nums">
          {[
            ['总数', total],
            ['通过', passed],
            ['失败', failed],
            ['错误', errors],
            ['跳过', skipped],
            ['未出结果', remaining],
            ['通过率（排除跳过）', rate],
          ].map(([label, value]) => (
            <div key={label} className="contents">
              <dt>{label}</dt>
              <dd className="text-right">{typeof value === 'number' ? value.toLocaleString() : value}</dd>
            </div>
          ))}
        </dl>
      </TooltipContent>
    </Tooltip>
  )
}
