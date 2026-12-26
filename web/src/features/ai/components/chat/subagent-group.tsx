import { useContext, useRef, useState } from 'react'
import { CheckCircle2, ChevronRight, CircleSlash, LoaderCircle, Monitor, XCircle } from 'lucide-react'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { cn } from '@/lib/utils'
import { describeWorkspaceTool } from '@/shared/tool-summary'
import type { SubagentRunRecord } from '../../types'
import { Elapsed, ScrollHoldContext, formatDuration } from '../message-parts'

function extractSubagentMachines(run: SubagentRunRecord): string[] {
  const seen = new Set<string>()
  for (const blk of run.blocks || []) {
    if (blk.kind === 'tool') {
      const s = describeWorkspaceTool(blk.name, blk.args)
      if (s.machineCode) seen.add(s.machineCode)
    }
  }
  return Array.from(seen).slice(0, 3)
}

function SubagentStatusIcon({ status }: { status: string }) {
  switch (status) {
    case 'running':
      return <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
    case 'failed':
      return <XCircle aria-hidden="true" className="size-3.5 shrink-0 text-destructive" />
    case 'aborted':
      return <CircleSlash aria-hidden="true" className="size-3.5 shrink-0 text-warning" />
    default:
      return <CheckCircle2 aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground/75" />
  }
}

export function SubagentGroupCard({
  runs,
  activeSubagentId,
  clockOffsetMs = 0,
  onSelect,
  onOpenMachine,
}: {
  runs: SubagentRunRecord[]
  activeSubagentId?: string | null
  clockOffsetMs?: number
  onSelect?: (toolCallId: string) => void
  onOpenMachine?: (machineCode: string) => void
}) {
  const [expanded, setExpanded] = useState(true)
  const hold = useContext(ScrollHoldContext)
  const rootRef = useRef<HTMLDivElement>(null)

  if (runs.length === 0) return null

  const runningRuns = runs.filter((r) => r.status === 'running')
  const isRunning = runningRuns.length > 0
  const earliestStart = runs.reduce<number | undefined>((acc, r) => {
    if (typeof r.started_at !== 'number' || r.started_at <= 0) return acc
    return acc === undefined ? r.started_at : Math.min(acc, r.started_at)
  }, undefined)

  const headerTitle = isRunning
    ? runs.length === 1
      ? '正在运行子 Agent'
      : `正在运行 ${runningRuns.length}/${runs.length} 个子 Agent`
    : runs.length === 1
      ? '已启动 1 个子 Agent'
      : `已启动 ${runs.length} 个子 Agent`

  const handleToggle = (next: boolean) => {
    if (rootRef.current) hold(rootRef.current)
    setExpanded(next)
  }

  return (
    <Collapsible
      ref={rootRef}
      open={expanded}
      onOpenChange={handleToggle}
      data-testid="subagent-group"
      className="min-w-0 max-w-full"
    >
      <CollapsibleTrigger className="group inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-sm py-0.5 text-left text-[13.5px] font-normal leading-[1.55] text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <span className={cn('min-w-0 truncate', isRunning && 'ws-shimmer')}>{headerTitle}</span>
        {isRunning && earliestStart ? (
          <Elapsed startedAt={earliestStart} clockOffsetMs={clockOffsetMs} />
        ) : null}
        <ChevronRight
          aria-hidden="true"
          className="pointer-events-none size-3.5 shrink-0 opacity-60 transition duration-200 group-data-[state=open]:rotate-90 group-data-[state=open]:opacity-100"
        />
      </CollapsibleTrigger>

      <CollapsibleContent forceMount className="ws-collapse" aria-hidden={!expanded}>
        <div>
          <div className="mt-1.5 flex flex-col gap-0.5 pl-1">
            {runs.map((run) => {
              const selected = activeSubagentId === run.tool_call_id
              const running = run.status === 'running'
              const machines = onOpenMachine ? extractSubagentMachines(run) : []
              return (
                <div key={run.tool_call_id} className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    data-testid="subagent-item"
                    data-subagent-id={run.tool_call_id}
                    data-active={selected ? 'true' : undefined}
                    onClick={() => onSelect?.(run.tool_call_id)}
                    className={cn(
                      'group/sub flex w-fit max-w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[13.5px] font-normal leading-[1.45] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                      selected
                        ? 'bg-muted text-foreground ring-1 ring-border'
                        : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground',
                    )}
                  >
                    <SubagentStatusIcon status={run.status} />
                    <span
                      className={cn(
                        'min-w-0 truncate',
                        selected ? 'font-medium text-foreground' : 'text-foreground/80 group-hover/sub:text-foreground',
                      )}
                      title={run.task || run.role}
                    >
                      {run.role}
                    </span>
                    {run.mode === 'full' && (
                      <span className="shrink-0 rounded border border-border/80 bg-background/70 px-1 py-0 text-[10px] text-muted-foreground">
                        全权限
                      </span>
                    )}
                    {running ? (
                      <Elapsed startedAt={run.started_at} clockOffsetMs={clockOffsetMs} />
                    ) : typeof run.duration_ms === 'number' && run.duration_ms >= 0 ? (
                      <span className="shrink-0 font-mono text-[11px] font-normal tabular-nums text-muted-foreground/65">
                        {formatDuration(run.duration_ms)}
                      </span>
                    ) : null}
                    <ChevronRight
                      aria-hidden="true"
                      className={cn(
                        'size-3.5 shrink-0 text-muted-foreground/60 transition-all',
                        selected
                          ? 'translate-x-0 opacity-100 text-foreground/70'
                          : '-translate-x-0.5 opacity-0 group-hover/sub:translate-x-0 group-hover/sub:opacity-80',
                      )}
                    />
                  </button>
                  {machines.map((code) => (
                    <button
                      key={`${run.tool_call_id}-${code}`}
                      type="button"
                      onClick={() => onOpenMachine?.(code)}
                      title={`点击在右侧分栏预览测试机 ${code}`}
                      className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border/80 bg-muted/55 px-1.5 font-mono text-[11px] text-foreground/80 transition-colors hover:border-primary/45 hover:bg-primary/10 hover:text-primary"
                    >
                      <Monitor className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                      <span>{code}</span>
                    </button>
                  ))}
                </div>
              )
            })}
          </div>
        </div>
      </CollapsibleContent>
    </Collapsible>
  )
}
