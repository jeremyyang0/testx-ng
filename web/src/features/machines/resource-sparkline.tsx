import type { MachineResources, ResourceSample } from '@/lib/types'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'

function toneClass(v?: number): string {
  if (v === undefined || Number.isNaN(v)) return 'text-muted-foreground'
  if (v >= 90) return 'text-destructive'
  if (v >= 75) return 'text-amber-600 dark:text-amber-400'
  return 'text-emerald-600 dark:text-emerald-400'
}

function strokeColor(v?: number): string {
  if (v === undefined || Number.isNaN(v)) return '#94a3b8'
  if (v >= 90) return '#ef4444'
  if (v >= 75) return '#d97706'
  return '#10b981'
}

function MiniSpark({ values, current, label }: { values: number[]; current?: number; label: string }) {
  const width = 56
  const height = 18
  const pts = values.length > 0 ? values : current !== undefined ? [current] : []
  const polyline =
    pts.length > 1
      ? pts
          .map((v, i) => {
            const x = (i / (pts.length - 1)) * (width - 2) + 1
            const y = height - 2 - (Math.max(0, Math.min(100, v)) / 100) * (height - 4)
            return `${x.toFixed(1)},${y.toFixed(1)}`
          })
          .join(' ')
      : pts.length === 1
        ? `1,${(height - 2 - (Math.max(0, Math.min(100, pts[0])) / 100) * (height - 4)).toFixed(1)} ${width - 1},${(height - 2 - (Math.max(0, Math.min(100, pts[0])) / 100) * (height - 4)).toFixed(1)}`
        : ''

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <div className="flex items-center gap-1.5 text-[11px] tabular-nums">
          <span className="w-7 text-muted-foreground">{label}</span>
          <svg width={width} height={height} className="overflow-visible rounded bg-muted/40">
            {polyline && (
              <polyline
                fill="none"
                stroke={strokeColor(current)}
                strokeWidth="1.5"
                strokeLinecap="round"
                strokeLinejoin="round"
                points={polyline}
              />
            )}
          </svg>
          <span className={`w-8 text-right font-mono ${toneClass(current)}`}>
            {current !== undefined ? `${current.toFixed(0)}%` : '-'}
          </span>
        </div>
      </TooltipTrigger>
      <TooltipContent side="top" className="text-xs">
        {label}: {current !== undefined ? `${current.toFixed(1)}%` : '暂无采样'}（近 {pts.length} 次心跳）
      </TooltipContent>
    </Tooltip>
  )
}

export function ResourceSparklines({
  resources,
  history,
}: {
  resources?: MachineResources
  history?: ResourceSample[]
}) {
  const list = history || []
  const cpuSeries = list.map((s) => s.cpu_percent).filter((v): v is number => typeof v === 'number')
  const memSeries = list.map((s) => s.memory_percent).filter((v): v is number => typeof v === 'number')
  const dskSeries = list.map((s) => s.disk_percent).filter((v): v is number => typeof v === 'number')

  return (
    <div className="space-y-1">
      <MiniSpark label="CPU" values={cpuSeries} current={resources?.cpu_percent} />
      <MiniSpark label="MEM" values={memSeries} current={resources?.memory_percent} />
      <MiniSpark label="DSK" values={dskSeries} current={resources?.disk_percent} />
    </div>
  )
}
