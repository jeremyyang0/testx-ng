import { cn } from '@/lib/utils'
import { FormattedScalar } from './generic-view'
import {
  fieldLabel,
  isEmptyDisplayValue,
  isPlainObject,
  type ParsedToolArgs,
} from './types'

const MULTILINE_ARG_KEYS = new Set([
  'command',
  'content',
  'old_text',
  'new_text',
  'script',
  'sql',
  'input',
  'message',
  'task',
  'context',
])

export function ToolArgsView({
  args,
  omitKeys,
  onOpenMachine,
}: {
  args: ParsedToolArgs
  omitKeys?: Set<string>
  onOpenMachine?: (code: string) => void
}) {
  const hasParams = Boolean(args.displayParams && Object.keys(args.displayParams).length > 0)
  const hasBatch = Boolean(args.batchItems && args.batchItems.length > 0)
  const hasSteps = Boolean(args.planSteps && args.planSteps.length > 0)

  if (!hasParams && !hasBatch && !hasSteps) {
    return null
  }

  const chipEntries: Array<[string, unknown]> = []
  const blockEntries: Array<[string, string]> = []

  if (args.displayParams) {
    for (const [k, v] of Object.entries(args.displayParams)) {
      if (omitKeys?.has(k) || isEmptyDisplayValue(v)) continue
      if (typeof v === 'string' && (MULTILINE_ARG_KEYS.has(k) || v.includes('\n') || v.length > 90)) {
        blockEntries.push([k, v])
      } else {
        chipEntries.push([k, v])
      }
    }
  }

  if (chipEntries.length === 0 && blockEntries.length === 0 && !hasBatch && !hasSteps) {
    return null
  }

  return (
    <div className="flex flex-col gap-2 border-b border-border/60 pb-2.5">
      {chipEntries.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          {chipEntries.map(([k, v]) => (
            <span
              key={k}
              className="inline-flex max-w-full items-center gap-1.5 rounded-md border border-border/75 bg-muted/40 px-2 py-0.5 text-[11.5px] leading-[1.5]"
            >
              <span className="shrink-0 text-muted-foreground">{fieldLabel(k)}</span>
              <span className="min-w-0 truncate text-foreground/90">
                <FormattedScalar fieldKey={k} value={v} compact onOpenMachine={onOpenMachine} />
              </span>
            </span>
          ))}
        </div>
      )}

      {blockEntries.map(([k, v]) => (
        <div key={k} className="flex flex-col gap-1">
          <div className="text-[11px] font-medium text-muted-foreground">{fieldLabel(k)}</div>
          <pre
            className={cn(
              'max-h-36 overflow-auto rounded-lg border border-border/70 bg-muted/45 px-2.5 py-1.5 text-[11.5px] leading-[1.55] whitespace-pre-wrap [overflow-wrap:anywhere]',
              k === 'command' || k === 'script' || k === 'content' || k === 'old_text' || k === 'new_text'
                ? 'font-mono text-foreground/90'
                : 'font-sans text-foreground/85',
            )}
          >
            {v}
          </pre>
        </div>
      ))}

      {hasBatch && args.batchItems && (
        <div className="flex flex-col gap-1">
          <div className="text-[11px] font-medium text-muted-foreground">
            批量目标（共 {args.batchItems.length} 项）
          </div>
          <div className="flex flex-wrap gap-1.5">
            {args.batchItems.slice(0, 10).map((item, i) => {
              const summary = isPlainObject(item)
                ? Object.entries(item)
                    .filter(([, v]) => !isEmptyDisplayValue(v))
                    .slice(0, 3)
                    .map(([k, v]) => `${fieldLabel(k)}: ${typeof v === 'object' ? JSON.stringify(v) : String(v)}`)
                    .join(' · ')
                : String(item)
              return (
                <span
                  key={i}
                  className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/70 bg-muted/35 px-2 py-0.5 text-[11px] text-foreground/85"
                >
                  <span className="font-mono text-[10px] text-muted-foreground">#{i + 1}</span>
                  <span className="truncate">{summary || '默认项'}</span>
                </span>
              )
            })}
            {args.batchItems.length > 10 && (
              <span className="self-center text-[11px] text-muted-foreground">
                +{args.batchItems.length - 10} 项
              </span>
            )}
          </div>
        </div>
      )}

      {hasSteps && args.planSteps && (
        <div className="flex flex-col gap-1">
          <div className="text-[11px] font-medium text-muted-foreground">
            执行步骤（共 {args.planSteps.length} 步）
          </div>
          <div className="flex flex-col gap-1">
            {args.planSteps.slice(0, 8).map((step, i) => (
              <div
                key={i}
                className="flex flex-wrap items-center gap-1.5 rounded-md border border-border/65 bg-muted/30 px-2 py-1 text-[11.5px]"
              >
                <span className="font-mono text-[10.5px] text-muted-foreground">{i + 1}.</span>
                {step.command_id && (
                  <span className="rounded bg-muted px-1.5 py-0 font-mono text-[11px] text-foreground/90">
                    {step.command_id}
                  </span>
                )}
                {isPlainObject(step.values) &&
                  Object.entries(step.values)
                    .filter(([, v]) => !isEmptyDisplayValue(v))
                    .slice(0, 3)
                    .map(([k, v]) => (
                      <span key={k} className="text-[11px] text-muted-foreground">
                        {fieldLabel(k)}={typeof v === 'object' ? JSON.stringify(v) : String(v)}
                      </span>
                    ))}
              </div>
            ))}
            {args.planSteps.length > 8 && (
              <span className="text-[11px] text-muted-foreground">
                还有 {args.planSteps.length - 8} 步…
              </span>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
