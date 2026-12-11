import { Progress as ProgressPrimitive } from 'radix-ui'

// 固定圆环和文字尺寸，轮询更新百分比时不改变表格行高（与老版 TestX 保持一致）。
export function CircularProgress({ value, label }: { value: number; label: string }) {
  const progress = Number.isFinite(value) ? Math.min(100, Math.max(0, Math.round(value))) : 0
  return (
    <ProgressPrimitive.Root
      value={progress}
      max={100}
      aria-label={label}
      className="relative grid size-11 shrink-0 place-items-center"
      data-slot="circular-progress"
    >
      <svg viewBox="0 0 44 44" className="absolute inset-0 size-full -rotate-90" aria-hidden="true">
        <circle cx="22" cy="22" r="19" fill="none" strokeWidth="3" className="stroke-muted" />
        <circle
          cx="22"
          cy="22"
          r="19"
          fill="none"
          strokeWidth="3"
          pathLength="100"
          strokeDasharray="100"
          strokeDashoffset={100 - progress}
          opacity={progress === 0 ? 0 : 1}
          className="stroke-primary transition-[stroke-dashoffset] duration-300 motion-reduce:transition-none"
        />
      </svg>
      <span className="text-[11px] font-medium tabular-nums">{progress}%</span>
    </ProgressPrimitive.Root>
  )
}
