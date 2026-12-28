import { useState, type ReactNode } from 'react'
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Info,
  Monitor,
} from 'lucide-react'
import { cn } from '@/lib/utils'
import {
  COLUMN_PRIORITY,
  HIDDEN_META_KEYS,
  fieldLabel,
  formatBytes,
  formatMsDuration,
  formatShortDateTime,
  isEmptyDisplayValue,
  isGenericOkMessage,
  isIsoDateString,
  isPlainObject,
  isUuidString,
  resolveStatusMeta,
  shortUuid,
  tonePillClass,
  type ParsedToolOutput,
  type ToolVisualContext,
} from './types'

const INITIAL_TABLE_ROWS = 8
const MAX_AUTO_COLUMNS = 6

const LIST_CONTAINER_KEYS = [
  'items',
  'rows',
  'list',
  'records',
  'machines',
  'projects',
  'tasks',
  'executions',
  'templates',
  'cases',
  'frameworks',
  'alerts',
  'results',
  'entries',
  'files',
  'documents',
  'sessions',
  'groups',
  'buckets',
]

function isMachineKey(key: string): boolean {
  const k = key.toLowerCase()
  return k === 'machine_code' || k === 'target_machine_code'
}

function isSizeBytesKey(key: string): boolean {
  const k = key.toLowerCase()
  return k === 'size_bytes' || k === 'bytes' || k === 'compressed_bytes' || k === 'file_size'
}

function isDurationMsKey(key: string): boolean {
  const k = key.toLowerCase()
  return k === 'duration_ms' || k === 'elapsed_ms' || k === 'latency_ms'
}

function isPercentKey(key: string): boolean {
  const k = key.toLowerCase()
  return (
    k === 'pass_rate' ||
    k === 'coverage' ||
    k === 'auto_coverage' ||
    k === 'automation_coverage' ||
    k === 'rate'
  )
}

function isStatusKey(key: string): boolean {
  const k = key.toLowerCase()
  return (
    k === 'status' ||
    k === 'state' ||
    k.endsWith('_status') ||
    k.endsWith('_state') ||
    k === 'mode' ||
    k === 'phase' ||
    k === 'result' ||
    k === 'health'
  )
}

function isCodeLikeKey(key: string): boolean {
  const k = key.toLowerCase()
  return (
    k === 'id' ||
    k.endsWith('_id') ||
    k === 'code' ||
    k === 'command_id' ||
    k === 'command' ||
    k === 'path' ||
    k === 'relative_path' ||
    k === 'file_path' ||
    k === 'cwd' ||
    k === 'work_dir' ||
    k === 'ip' ||
    k === 'ip_address' ||
    k === 'branch' ||
    k === 'commit' ||
    k === 'ref' ||
    k === 'slug' ||
    k === 'shell' ||
    k === 'pattern' ||
    k === 'glob'
  )
}

export function StatusPill({
  label,
  tone,
  className,
}: {
  label: string
  tone: 'success' | 'danger' | 'warning' | 'info' | 'neutral'
  className?: string
}) {
  return (
    <span
      className={cn(
        'inline-flex items-center rounded-full border px-2 py-0 text-[11px] font-medium leading-[1.6] whitespace-nowrap',
        tonePillClass(tone),
        className,
      )}
    >
      {label}
    </span>
  )
}

export function MachineChip({
  machineCode,
  onOpenMachine,
}: {
  machineCode: string
  onOpenMachine?: (code: string) => void
}) {
  if (!onOpenMachine) {
    return (
      <span className="inline-flex items-center gap-1 rounded-md border border-border/75 bg-muted/55 px-1.5 py-0 font-mono text-[11.5px] text-foreground/85">
        <Monitor className="size-3 shrink-0 opacity-70" />
        <span>{machineCode}</span>
      </span>
    )
  }
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation()
        onOpenMachine(machineCode)
      }}
      title={`在右侧分栏打开测试机 ${machineCode}`}
      className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border/80 bg-muted/60 px-1.5 py-0 font-mono text-[11.5px] text-foreground/85 transition-colors hover:border-primary/45 hover:bg-primary/10 hover:text-primary"
    >
      <Monitor className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
      <span>{machineCode}</span>
    </button>
  )
}

export function FormattedScalar({
  fieldKey = '',
  value,
  compact = false,
  onOpenMachine,
}: {
  fieldKey?: string
  value: unknown
  compact?: boolean
  onOpenMachine?: (code: string) => void
}): ReactNode {
  if (value === null || value === undefined || value === '') {
    return <span className="text-muted-foreground/50">—</span>
  }

  if (typeof value === 'boolean') {
    const keyLower = fieldKey.toLowerCase()
    if (keyLower === 'online') {
      return <StatusPill label={value ? '在线' : '离线'} tone={value ? 'success' : 'neutral'} />
    }
    if (keyLower === 'danger') {
      return <StatusPill label={value ? '高危' : '常规'} tone={value ? 'danger' : 'neutral'} />
    }
    if (keyLower === 'ok' || keyLower === 'success') {
      return <StatusPill label={value ? '成功' : '失败'} tone={value ? 'success' : 'danger'} />
    }
    return (
      <span
        className={cn(
          'inline-flex items-center rounded-md border px-1.5 py-0 text-[11px] font-medium',
          value
            ? 'border-emerald-500/20 bg-emerald-500/8 text-emerald-700 dark:text-emerald-300'
            : 'border-border/75 bg-muted/50 text-muted-foreground',
        )}
      >
        {value ? '是' : '否'}
      </span>
    )
  }

  if (typeof value === 'number') {
    if (isSizeBytesKey(fieldKey)) {
      return <span className="font-mono text-[11.5px] tabular-nums text-foreground/85">{formatBytes(value)}</span>
    }
    if (isDurationMsKey(fieldKey)) {
      return <span className="font-mono text-[11.5px] tabular-nums text-foreground/85">{formatMsDuration(value)}</span>
    }
    if (isPercentKey(fieldKey)) {
      const pct = value <= 1 && value > 0 ? `${(value * 100).toFixed(1)}%` : `${Number(value.toFixed(1))}%`
      return <span className="font-mono text-[11.5px] tabular-nums text-foreground/90">{pct}</span>
    }
    return (
      <span className="font-mono text-[12px] tabular-nums text-foreground/90">
        {Number.isInteger(value) ? value.toLocaleString('zh-CN') : Number(value.toFixed(4))}
      </span>
    )
  }

  if (typeof value === 'string') {
    const trimmed = value.trim()
    if (!trimmed) return <span className="text-muted-foreground/50">—</span>

    if (isMachineKey(fieldKey)) {
      return <MachineChip machineCode={trimmed} onOpenMachine={onOpenMachine} />
    }

    if (isStatusKey(fieldKey)) {
      const st = resolveStatusMeta(trimmed)
      if (st) return <StatusPill label={st.label} tone={st.tone} />
    }

    if (isIsoDateString(trimmed)) {
      return (
        <span title={trimmed} className="font-mono text-[11.5px] tabular-nums text-muted-foreground">
          {formatShortDateTime(trimmed)}
        </span>
      )
    }

    if (isUuidString(trimmed)) {
      return (
        <span
          title={trimmed}
          className="rounded bg-muted/60 px-1.5 py-0.5 font-mono text-[11px] text-foreground/80"
        >
          {compact ? shortUuid(trimmed) : trimmed}
        </span>
      )
    }

    if (isCodeLikeKey(fieldKey) && !trimmed.includes('\n')) {
      return (
        <span
          title={trimmed}
          className={cn(
            'rounded bg-muted/55 px-1.5 py-0.5 font-mono text-[11.5px] text-foreground/85 [overflow-wrap:anywhere]',
            compact && 'inline-block max-w-[240px] truncate align-middle',
          )}
        >
          {trimmed}
        </span>
      )
    }

    if (compact && trimmed.length > 96) {
      return (
        <span title={trimmed} className="line-clamp-2 text-foreground/88 [overflow-wrap:anywhere]">
          {trimmed}
        </span>
      )
    }

    return <span className="text-foreground/90 [overflow-wrap:anywhere]">{trimmed}</span>
  }

  if (Array.isArray(value)) {
    if (value.length === 0) return <span className="text-muted-foreground/50">—</span>
    const allPrimitive = value.every(
      (x) => x === null || typeof x === 'string' || typeof x === 'number' || typeof x === 'boolean',
    )
    if (allPrimitive) {
      const shown = compact ? value.slice(0, 4) : value.slice(0, 12)
      return (
        <span className="inline-flex flex-wrap items-center gap-1">
          {shown.map((item, idx) => (
            <span
              key={idx}
              className="rounded-md border border-border/75 bg-muted/55 px-1.5 py-0 text-[11px] text-foreground/85"
            >
              {String(item)}
            </span>
          ))}
          {value.length > shown.length && (
            <span className="text-[11px] text-muted-foreground">+{value.length - shown.length}</span>
          )}
        </span>
      )
    }
    return (
      <span className="rounded-md bg-muted/60 px-1.5 py-0.5 text-[11px] text-muted-foreground">
        {value.length} 项
      </span>
    )
  }

  if (isPlainObject(value)) {
    const summaryLabel =
      (typeof value.name === 'string' && value.name) ||
      (typeof value.title === 'string' && value.title) ||
      (typeof value.label === 'string' && value.label) ||
      (typeof value.id === 'string' && shortUuid(value.id))
    if (compact && summaryLabel) {
      return <span className="text-foreground/85">{summaryLabel}</span>
    }
    const count = Object.keys(value).length
    return (
      <span className="rounded-md bg-muted/60 px-1.5 py-0.5 text-[11px] text-muted-foreground">
        {count} 个字段
      </span>
    )
  }

  return <span>{String(value)}</span>
}

export function UnifiedDiffBlock({ diff }: { diff: string }) {
  const lines = diff.replace(/\r\n/g, '\n').split('\n')
  return (
    <div className="max-h-72 overflow-auto rounded-lg border border-border/75 bg-muted/35 font-mono text-[11.5px] leading-[1.55]">
      {lines.map((line, i) => {
        const isAdd = line.startsWith('+') && !line.startsWith('+++')
        const isDel = line.startsWith('-') && !line.startsWith('---')
        const isHunk = line.startsWith('@@')
        const isHeader = line.startsWith('+++') || line.startsWith('---')
        return (
          <div
            key={i}
            className={cn(
              'px-3 py-0.5 whitespace-pre-wrap [overflow-wrap:anywhere]',
              isAdd && 'bg-emerald-500/12 text-emerald-800 dark:text-emerald-300',
              isDel && 'bg-destructive/12 text-destructive',
              isHunk && 'bg-blue-500/8 text-blue-700 dark:text-blue-300',
              isHeader && 'font-medium text-muted-foreground',
            )}
          >
            {line || ' '}
          </div>
        )
      })}
    </div>
  )
}

function selectAutoColumns(rows: Record<string, unknown>[]): {
  columns: string[]
  hasExtraFields: boolean
} {
  const keyStats = new Map<string, { nonEmpty: number; scalar: number }>()
  const sample = rows.slice(0, 30)
  for (const row of sample) {
    for (const [k, v] of Object.entries(row)) {
      if (HIDDEN_META_KEYS.has(k)) continue
      const stat = keyStats.get(k) ?? { nonEmpty: 0, scalar: 0 }
      if (!isEmptyDisplayValue(v)) {
        stat.nonEmpty += 1
        if (typeof v !== 'object' || (Array.isArray(v) && v.every((x) => typeof x !== 'object'))) {
          stat.scalar += 1
        }
      }
      keyStats.set(k, stat)
    }
  }

  const allKeys = Array.from(keyStats.entries())
    .filter(([, s]) => s.nonEmpty > 0)
    .sort(([ka, sa], [kb, sb]) => {
      const pa = (COLUMN_PRIORITY[ka] ?? 30) + (sa.scalar > 0 ? 15 : -20)
      const pb = (COLUMN_PRIORITY[kb] ?? 30) + (sb.scalar > 0 ? 15 : -20)
      if (pb !== pa) return pb - pa
      return sb.nonEmpty - sa.nonEmpty
    })
    .map(([k]) => k)

  const columns = allKeys.slice(0, MAX_AUTO_COLUMNS)
  return { columns, hasExtraFields: allKeys.length > columns.length }
}

export function CompactObjectTable({
  rows,
  columns: explicitColumns,
  columnLabels,
  onOpenMachine,
}: {
  rows: Record<string, unknown>[]
  columns?: string[]
  columnLabels?: Record<string, string>
  onOpenMachine?: (code: string) => void
}) {
  const [showAll, setShowAll] = useState(false)
  const [expandedRow, setExpandedRow] = useState<number | null>(null)

  if (rows.length === 0) {
    return <div className="py-2 text-xs text-muted-foreground">暂无数据</div>
  }

  const auto = explicitColumns
    ? { columns: explicitColumns, hasExtraFields: false }
    : selectAutoColumns(rows)
  const columns = auto.columns
  if (columns.length === 0) {
    return <div className="py-2 text-xs text-muted-foreground">共 {rows.length} 条空记录</div>
  }

  const visibleRows = showAll ? rows : rows.slice(0, INITIAL_TABLE_ROWS)
  const hasMore = rows.length > INITIAL_TABLE_ROWS

  return (
    <div className="flex flex-col gap-1.5">
      <div className="max-h-72 overflow-auto rounded-lg border border-border/75 bg-background/60">
        <table className="w-full border-collapse text-left text-[12px] leading-[1.5]">
          <thead className="sticky top-0 z-10 bg-muted/75 backdrop-blur-xs">
            <tr className="border-b border-border/75">
              {auto.hasExtraFields && <th className="w-6 px-1.5 py-1.5" />}
              {columns.map((col) => (
                <th
                  key={col}
                  className="px-2.5 py-1.5 text-[11px] font-medium whitespace-nowrap text-muted-foreground"
                >
                  {columnLabels?.[col] ?? fieldLabel(col)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-border/55">
            {visibleRows.map((row, idx) => {
              const isOpen = expandedRow === idx
              return (
                <RowWithDetail
                  key={idx}
                  row={row}
                  columns={columns}
                  expandable={auto.hasExtraFields}
                  expanded={isOpen}
                  onToggle={() => setExpandedRow(isOpen ? null : idx)}
                  onOpenMachine={onOpenMachine}
                />
              )
            })}
          </tbody>
        </table>
      </div>
      {hasMore && (
        <button
          type="button"
          onClick={() => setShowAll((v) => !v)}
          className="inline-flex cursor-pointer items-center gap-1 self-start rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-muted-foreground transition-colors hover:bg-muted/70 hover:text-foreground"
        >
          {showAll ? (
            <>
              <ChevronDown className="size-3.5" />
              <span>收起（仅显示前 {INITIAL_TABLE_ROWS} 条）</span>
            </>
          ) : (
            <>
              <ChevronRight className="size-3.5" />
              <span>展开全部 {rows.length} 条</span>
            </>
          )}
        </button>
      )}
    </div>
  )
}

function RowWithDetail({
  row,
  columns,
  expandable,
  expanded,
  onToggle,
  onOpenMachine,
}: {
  row: Record<string, unknown>
  columns: string[]
  expandable: boolean
  expanded: boolean
  onToggle: () => void
  onOpenMachine?: (code: string) => void
}) {
  return (
    <>
      <tr
        onClick={expandable ? onToggle : undefined}
        className={cn(
          'transition-colors hover:bg-muted/35',
          expandable && 'cursor-pointer',
          expanded && 'bg-muted/40',
        )}
      >
        {expandable && (
          <td className="px-1.5 py-1.5 text-muted-foreground/70">
            {expanded ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
          </td>
        )}
        {columns.map((col) => (
          <td key={col} className="max-w-[260px] px-2.5 py-1.5 align-top">
            <FormattedScalar fieldKey={col} value={row[col]} compact onOpenMachine={onOpenMachine} />
          </td>
        ))}
      </tr>
      {expandable && expanded && (
        <tr className="bg-muted/20">
          <td colSpan={columns.length + 1} className="px-3 py-2.5">
            <KeyValueGrid data={row} depth={1} onOpenMachine={onOpenMachine} />
          </td>
        </tr>
      )}
    </>
  )
}

function orderObjectEntries(
  obj: Record<string, unknown>,
  skipCommandId?: string,
): Array<[string, unknown]> {
  const entries = Object.entries(obj).filter(([k, v]) => {
    if (HIDDEN_META_KEYS.has(k) || isEmptyDisplayValue(v)) return false
    if (skipCommandId && k === 'command_id' && v === skipCommandId) return false
    return true
  })
  return entries.sort(([ka], [kb]) => {
    const pa = COLUMN_PRIORITY[ka] ?? 30
    const pb = COLUMN_PRIORITY[kb] ?? 30
    return pb - pa
  })
}

export function KeyValueGrid({
  data,
  depth = 0,
  skipCommandId,
  onOpenMachine,
}: {
  data: Record<string, unknown>
  depth?: number
  skipCommandId?: string
  onOpenMachine?: (code: string) => void
}) {
  const entries = orderObjectEntries(data, depth === 0 ? skipCommandId : undefined)
  if (entries.length === 0) {
    return <div className="text-xs text-muted-foreground">无更多详情字段</div>
  }

  const scalarEntries: Array<[string, unknown]> = []
  const blockEntries: Array<[string, unknown]> = []

  for (const [k, v] of entries) {
    const isLongStr = typeof v === 'string' && (v.includes('\n') || v.length > 120)
    const isObjArray = Array.isArray(v) && v.length > 0 && v.every(isPlainObject)
    const isNestedObj = isPlainObject(v)
    if (isLongStr || isObjArray || isNestedObj) {
      blockEntries.push([k, v])
    } else {
      scalarEntries.push([k, v])
    }
  }

  return (
    <div className="flex flex-col gap-2.5">
      {scalarEntries.length > 0 && (
        <dl className="grid grid-cols-[minmax(76px,auto)_1fr] items-baseline gap-x-4 gap-y-1.5 text-[12.5px] leading-[1.55]">
          {scalarEntries.map(([k, v]) => (
            <div key={k} className="contents">
              <dt className="truncate text-[11.5px] font-normal text-muted-foreground" title={k}>
                {fieldLabel(k)}
              </dt>
              <dd className="min-w-0">
                <FormattedScalar fieldKey={k} value={v} onOpenMachine={onOpenMachine} />
              </dd>
            </div>
          ))}
        </dl>
      )}

      {blockEntries.map(([k, v]) => {
        if (typeof v === 'string') {
          if (k === 'diff' || k === 'diff_preview') {
            return (
              <div key={k} className="flex flex-col gap-1">
                <div className="text-[11px] font-medium text-muted-foreground">{fieldLabel(k)}</div>
                <UnifiedDiffBlock diff={v} />
              </div>
            )
          }
          const isCode = k === 'stdout' || k === 'stderr' || k === 'content' || k === 'output' || k === 'command' || k === 'script'
          return (
            <div key={k} className="flex flex-col gap-1">
              <div className="text-[11px] font-medium text-muted-foreground">{fieldLabel(k)}</div>
              <pre
                className={cn(
                  'max-h-56 overflow-auto rounded-lg border border-border/70 px-3 py-2 text-[12px] leading-[1.6] whitespace-pre-wrap [overflow-wrap:anywhere]',
                  isCode ? 'bg-muted/50 font-mono text-foreground/90' : 'bg-muted/35 font-sans text-foreground/88',
                  k === 'stderr' && 'border-destructive/25 bg-destructive/[0.04] text-destructive',
                )}
              >
                {v}
              </pre>
            </div>
          )
        }

        if (Array.isArray(v) && v.every(isPlainObject)) {
          return (
            <div key={k} className="flex flex-col gap-1">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
                <span>{fieldLabel(k)}</span>
                <span className="font-mono text-[10.5px] opacity-75">({v.length})</span>
              </div>
              <CompactObjectTable rows={v} onOpenMachine={onOpenMachine} />
            </div>
          )
        }

        if (isPlainObject(v)) {
          return (
            <div key={k} className="flex flex-col gap-1">
              <div className="text-[11px] font-medium text-muted-foreground">{fieldLabel(k)}</div>
              <div className="rounded-lg border border-border/65 bg-muted/25 px-3 py-2">
                {depth < 2 ? (
                  <KeyValueGrid data={v} depth={depth + 1} onOpenMachine={onOpenMachine} />
                ) : (
                  <pre className="max-h-40 overflow-auto font-mono text-[11px] leading-[1.55] whitespace-pre-wrap text-muted-foreground">
                    {JSON.stringify(v, null, 2)}
                  </pre>
                )}
              </div>
            </div>
          )
        }

        return null
      })}
    </div>
  )
}

function findCollectionField(obj: Record<string, unknown>): {
  key: string
  rows: Record<string, unknown>[]
  meta: Record<string, unknown>
} | null {
  for (const key of LIST_CONTAINER_KEYS) {
    const val = obj[key]
    if (Array.isArray(val) && (val.length === 0 || val.every(isPlainObject))) {
      const meta: Record<string, unknown> = {}
      for (const [k, v] of Object.entries(obj)) {
        if (k === key || HIDDEN_META_KEYS.has(k) || isEmptyDisplayValue(v)) continue
        meta[k] = v
      }
      return { key, rows: val as Record<string, unknown>[], meta }
    }
  }
  return null
}

function MetaStrip({
  meta,
  onOpenMachine,
}: {
  meta: Record<string, unknown>
  onOpenMachine?: (code: string) => void
}) {
  const entries = Object.entries(meta).filter(([, v]) => typeof v !== 'object' && !isEmptyDisplayValue(v))
  if (entries.length === 0) return null
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {entries.map(([k, v]) => (
        <span
          key={k}
          className="inline-flex items-center gap-1 rounded-md border border-border/70 bg-muted/40 px-2 py-0.5 text-[11px]"
        >
          <span className="text-muted-foreground">{fieldLabel(k)}</span>
          <FormattedScalar fieldKey={k} value={v} compact onOpenMachine={onOpenMachine} />
        </span>
      ))}
    </div>
  )
}

export function GenericStructuredView({
  output,
  ctx,
  headerSummary,
}: {
  output: ParsedToolOutput
  ctx: ToolVisualContext
  headerSummary?: string
}) {
  const env = output.envelope
  const payload = env ? env.data : output.json
  const hasPayload =
    payload !== undefined &&
    payload !== null &&
    !(isPlainObject(payload) && orderObjectEntries(payload).length === 0)

  const isErr = Boolean(env?.ok === false || env?.error || ctx.isError)
  const rawBanner = env?.error || env?.message || ''
  const bannerText = isErr ? rawBanner : isGenericOkMessage(rawBanner) ? '' : rawBanner
  // 成功且已有主体详情、且顶部摘要栏已经完整展示该提示文案时，避免重复显示第二条提示条
  const showBanner = Boolean(
    bannerText && (isErr || !hasPayload || (headerSummary && bannerText !== headerSummary)),
  )
  const hasOverflow = Boolean(env?.overflowAttachmentId || env?.overflowHint)

  return (
    <div className="flex flex-col gap-2.5">
      {showBanner && (
        <div
          className={cn(
            'flex items-start gap-2 rounded-lg border px-2.5 py-1.5 text-[12.5px] leading-[1.55]',
            isErr
              ? 'border-destructive/25 bg-destructive/[0.05] text-destructive'
              : 'border-emerald-500/20 bg-emerald-500/[0.06] text-foreground/90',
          )}
        >
          {isErr ? (
            <AlertCircle className="mt-0.5 size-3.5 shrink-0 text-destructive" />
          ) : (
            <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
          )}
          <span className="min-w-0 [overflow-wrap:anywhere]">{bannerText}</span>
        </div>
      )}

      {hasPayload && (
        <GenericPayloadBody
          value={payload}
          skipCommandId={ctx.commandId}
          onOpenMachine={ctx.onOpenMachine}
        />
      )}

      {!showBanner && !hasPayload && !hasOverflow && (
        <div className="text-xs text-muted-foreground">操作已完成，无额外返回字段。</div>
      )}

      {hasOverflow && (
        <div className="flex items-start gap-1.5 rounded-lg border border-border/75 bg-muted/40 px-2.5 py-1.5 text-[11.5px] text-muted-foreground">
          <Info className="mt-0.5 size-3.5 shrink-0 opacity-75" />
          <span className="min-w-0 [overflow-wrap:anywhere]">
            {env?.overflowHint || '返回数据较长已精简显示'}
            {env?.overflowAttachmentId && (
              <span className="ml-1 font-mono text-[11px] text-foreground/75">
                (附件 {shortUuid(env.overflowAttachmentId)})
              </span>
            )}
          </span>
        </div>
      )}
    </div>
  )
}

export function GenericPayloadBody({
  value,
  skipCommandId,
  onOpenMachine,
}: {
  value: unknown
  skipCommandId?: string
  onOpenMachine?: (code: string) => void
}) {
  if (value === null || value === undefined) return null

  if (Array.isArray(value)) {
    if (value.length === 0) {
      return <div className="text-xs text-muted-foreground">返回列表为空（0 条）</div>
    }
    if (value.every(isPlainObject)) {
      return <CompactObjectTable rows={value} onOpenMachine={onOpenMachine} />
    }
    return (
      <div className="flex flex-wrap gap-1.5">
        {value.slice(0, 40).map((item, idx) => (
          <span
            key={idx}
            className="rounded-md border border-border/75 bg-muted/45 px-2 py-0.5 text-[12px] text-foreground/85"
          >
            {typeof item === 'object' ? JSON.stringify(item) : String(item)}
          </span>
        ))}
        {value.length > 40 && (
          <span className="self-center text-[11px] text-muted-foreground">
            等共 {value.length} 项
          </span>
        )}
      </div>
    )
  }

  if (isPlainObject(value)) {
    const col = findCollectionField(value)
    if (col) {
      return (
        <div className="flex flex-col gap-2">
          <MetaStrip meta={col.meta} onOpenMachine={onOpenMachine} />
          <CompactObjectTable rows={col.rows} onOpenMachine={onOpenMachine} />
        </div>
      )
    }
    return <KeyValueGrid data={value} skipCommandId={skipCommandId} onOpenMachine={onOpenMachine} />
  }

  if (typeof value === 'string') {
    return (
      <div className="max-h-64 overflow-auto whitespace-pre-wrap text-[12.5px] leading-[1.6] text-foreground/90 [overflow-wrap:anywhere]">
        {value}
      </div>
    )
  }

  return <FormattedScalar value={value} onOpenMachine={onOpenMachine} />
}
