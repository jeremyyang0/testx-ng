import { useState, type ReactNode } from 'react'
import {
  AlertCircle,
  BookOpen,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Database,
  ExternalLink,
  FileCode2,
  FolderTree,
  Search,
} from 'lucide-react'
import { FileIcon, FolderIcon } from '@/features/knowledge/file-icon'
import { cn } from '@/lib/utils'
import {
  basenameFromPath,
  joinRemotePath,
  makeAttachmentFileTarget,
  makeRemoteFileTarget,
} from '../../file-viewer-utils'
import {
  CompactObjectTable,
  FormattedScalar,
  GenericPayloadBody,
  StatusPill,
  UnifiedDiffBlock,
} from './generic-view'
import {
  fieldLabel,
  formatBytes,
  formatShortDateTime,
  isGenericOkMessage,
  isPlainObject,
  resolveStatusMeta,
  shortUuid,
  type ParsedToolOutput,
  type ToolVisualContext,
} from './types'

const DOMAIN_LABELS: Record<string, string> = {
  execution: '任务执行',
  template: '任务模板',
  project: '项目管理',
  framework: '测试框架',
  machine: '测试机',
  analytics: '统计分析',
  knowledge: '知识库',
  alert: '告警',
}

function domainLabel(domain: string): string {
  return DOMAIN_LABELS[domain.toLowerCase()] ?? domain
}

function unwrapData(output: ParsedToolOutput): unknown {
  return output.envelope ? output.envelope.data : output.json
}

/* -------------------------------------------------------------------------- */
/* 1. capability_search                                                        */
/* -------------------------------------------------------------------------- */

function CapabilitySearchView({ data }: { data: Record<string, unknown> }) {
  const items = Array.isArray(data.items) ? data.items.filter(isPlainObject) : []
  const [showAll, setShowAll] = useState(false)
  if (items.length === 0) {
    return <div className="text-xs text-muted-foreground">未找到匹配的平台能力</div>
  }
  const visible = showAll ? items : items.slice(0, 8)
  return (
    <div className="flex flex-col gap-1.5">
      <div className="divide-y divide-border/60 rounded-lg border border-border/75 bg-background/60">
        {visible.map((it, i) => {
          const id = String(it.id ?? '')
          const label = String(it.label || id)
          const domain = typeof it.domain === 'string' ? it.domain : ''
          const mode = typeof it.mode === 'string' ? it.mode : ''
          const danger = it.danger === true
          const summary = typeof it.summary === 'string' ? it.summary : ''
          return (
            <div key={id || i} className="px-3 py-2">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[12.5px] font-medium text-foreground">{label}</span>
                {id && (
                  <span className="rounded bg-muted/70 px-1.5 py-0 font-mono text-[11px] text-muted-foreground">
                    {id}
                  </span>
                )}
                {mode === 'read' && <StatusPill label="只读" tone="info" />}
                {mode === 'write' && <StatusPill label="写操作" tone="warning" />}
                {danger && <StatusPill label="高危" tone="danger" />}
                {domain && (
                  <span className="ml-auto text-[11px] text-muted-foreground">
                    {domainLabel(domain)}
                  </span>
                )}
              </div>
              {summary && (
                <p className="mt-0.5 text-[12px] leading-[1.55] text-muted-foreground">{summary}</p>
              )}
            </div>
          )
        })}
      </div>
      {items.length > 8 && (
        <button
          type="button"
          onClick={() => setShowAll((v) => !v)}
          className="inline-flex cursor-pointer items-center gap-1 self-start rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-muted-foreground hover:bg-muted/70 hover:text-foreground"
        >
          {showAll ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          <span>{showAll ? '收起' : `展开全部 ${items.length} 项能力`}</span>
        </button>
      )}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 2. capability_describe                                                      */
/* -------------------------------------------------------------------------- */

function CapabilityDescribeView({ data }: { data: Record<string, unknown> }) {
  const cmd = isPlainObject(data.command) ? data.command : {}
  const id = String(cmd.id ?? '')
  const label = String(cmd.label || id || '能力说明')
  const mode = typeof cmd.mode === 'string' ? cmd.mode : ''
  const domain = typeof cmd.domain === 'string' ? cmd.domain : ''
  const summary = typeof cmd.summary === 'string' ? cmd.summary : ''
  const danger = cmd.danger === true
  const batchable = data.batchable === true || cmd.batchable === true

  const specObj = isPlainObject(data.spec) ? data.spec : null
  const fieldsArr = Array.isArray(data.fields)
    ? data.fields.filter(isPlainObject)
    : Array.isArray(specObj?.fields)
      ? specObj.fields.filter(isPlainObject)
      : []

  const schemaObj = isPlainObject(data.parameters)
    ? data.parameters
    : isPlainObject(cmd.input_schema)
      ? cmd.input_schema
      : null
  const schemaProps = isPlainObject(schemaObj?.properties)
    ? (schemaObj.properties as Record<string, unknown>)
    : null
  const requiredSet = new Set(
    Array.isArray(schemaObj?.required)
      ? schemaObj.required.filter((x): x is string => typeof x === 'string')
      : [],
  )

  const normalizedFields: Array<{
    key: string
    label: string
    required: boolean
    typeLabel: string
    description: string
    defaultVal?: unknown
    options: string[]
    optionsTotal?: number
  }> =
    fieldsArr.length > 0
      ? fieldsArr.map((f) => {
          const optsRaw = Array.isArray(f.options)
            ? f.options
            : Array.isArray(f.options_sample)
              ? f.options_sample
              : []
          const options = optsRaw.slice(0, 6).map((o) => {
            if (isPlainObject(o)) return String(o.label ?? o.value ?? '')
            return String(o)
          })
          return {
            key: String(f.key ?? ''),
            label: String(f.label || fieldLabel(String(f.key ?? ''))),
            required: f.required === true,
            typeLabel: String(f.widget || f.type || ''),
            description: typeof f.description === 'string' ? f.description : '',
            defaultVal: f.default,
            options,
            optionsTotal: typeof f.options_total === 'number' ? f.options_total : optsRaw.length,
          }
        })
      : schemaProps
        ? Object.entries(schemaProps).map(([k, rawDef]) => {
            const def = isPlainObject(rawDef) ? rawDef : {}
            const enumOpts = Array.isArray(def.enum) ? def.enum.map(String) : []
            return {
              key: k,
              label: fieldLabel(k),
              required: requiredSet.has(k),
              typeLabel: typeof def.type === 'string' ? def.type : '',
              description: typeof def.description === 'string' ? def.description : '',
              defaultVal: def.default,
              options: enumOpts.slice(0, 6),
              optionsTotal: enumOpts.length,
            }
          })
        : []

  const [showAll, setShowAll] = useState(false)
  const visibleFields = showAll ? normalizedFields : normalizedFields.slice(0, 8)

  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-[13px] font-medium text-foreground">{label}</span>
          {id && (
            <span className="rounded bg-muted/70 px-1.5 py-0 font-mono text-[11px] text-muted-foreground">
              {id}
            </span>
          )}
          {mode === 'read' && <StatusPill label="只读" tone="info" />}
          {mode === 'write' && <StatusPill label="写操作" tone="warning" />}
          {danger && <StatusPill label="高危" tone="danger" />}
          {batchable && <StatusPill label="支持批量" tone="neutral" />}
          {domain && <span className="ml-auto text-[11px] text-muted-foreground">{domainLabel(domain)}</span>}
        </div>
        {summary && <p className="text-[12px] leading-[1.55] text-muted-foreground">{summary}</p>}
      </div>

      {normalizedFields.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <div className="max-h-64 overflow-auto rounded-lg border border-border/75 bg-background/60">
            <table className="w-full border-collapse text-left text-[12px] leading-[1.5]">
              <thead className="sticky top-0 bg-muted/75">
                <tr className="border-b border-border/75 text-[11px] text-muted-foreground">
                  <th className="px-2.5 py-1.5 font-medium">参数</th>
                  <th className="px-2.5 py-1.5 font-medium">说明与可选值</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border/55">
                {visibleFields.map((f) => (
                  <tr key={f.key} className="align-top">
                    <td className="px-2.5 py-1.5 whitespace-nowrap">
                      <div className="flex items-center gap-1">
                        <span className="font-medium text-foreground/90">{f.label}</span>
                        {f.required && <span className="text-destructive">*</span>}
                      </div>
                      <div className="font-mono text-[10.5px] text-muted-foreground/80">
                        {f.key}
                        {f.typeLabel ? ` · ${f.typeLabel}` : ''}
                      </div>
                    </td>
                    <td className="px-2.5 py-1.5">
                      {f.description && (
                        <div className="text-[12px] text-foreground/80 [overflow-wrap:anywhere]">
                          {f.description}
                        </div>
                      )}
                      {f.options.length > 0 && (
                        <div className="mt-1 flex flex-wrap gap-1">
                          {f.options.map((opt, idx) => (
                            <span
                              key={idx}
                              className="rounded border border-border/75 bg-muted/50 px-1.5 py-0 text-[10.5px] text-foreground/80"
                            >
                              {opt}
                            </span>
                          ))}
                          {typeof f.optionsTotal === 'number' && f.optionsTotal > f.options.length && (
                            <span className="text-[10.5px] text-muted-foreground">
                              共 {f.optionsTotal} 项
                            </span>
                          )}
                        </div>
                      )}
                      {f.defaultVal !== undefined && f.defaultVal !== null && f.defaultVal !== '' && (
                        <div className="mt-0.5 text-[11px] text-muted-foreground">
                          默认：<span className="font-mono">{String(f.defaultVal)}</span>
                        </div>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {normalizedFields.length > 8 && (
            <button
              type="button"
              onClick={() => setShowAll((v) => !v)}
              className="inline-flex cursor-pointer items-center gap-1 self-start rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-muted-foreground hover:bg-muted/70 hover:text-foreground"
            >
              {showAll ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
              <span>{showAll ? '收起参数' : `展开全部 ${normalizedFields.length} 个参数`}</span>
            </button>
          )}
        </div>
      )}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 3. Batch / Plan Execution Results                                           */
/* -------------------------------------------------------------------------- */

function BatchOrPlanView({
  data,
  onOpenMachine,
}: {
  data: Record<string, unknown>
  onOpenMachine?: (code: string) => void
}) {
  const rows = (Array.isArray(data.items)
    ? data.items
    : Array.isArray(data.steps)
      ? data.steps
      : []
  ).filter(isPlainObject)
  const total = typeof data.total === 'number' ? data.total : rows.length
  const succeeded = typeof data.succeeded_count === 'number' ? data.succeeded_count : 0
  const failed = typeof data.failed_count === 'number' ? data.failed_count : 0
  const [expandedIdx, setExpandedIdx] = useState<number | null>(null)

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-1.5">
        <StatusPill label={`共 ${total} 项`} tone="neutral" />
        {succeeded > 0 && <StatusPill label={`成功 ${succeeded}`} tone="success" />}
        {failed > 0 && <StatusPill label={`失败 ${failed}`} tone="danger" />}
      </div>
      <div className="divide-y divide-border/60 rounded-lg border border-border/75 bg-background/60">
        {rows.map((row, idx) => {
          const ok = row.ok !== false && !row.error
          const cmdId = typeof row.command_id === 'string' ? row.command_id : ''
          const msg =
            (typeof row.error === 'string' && row.error) ||
            (typeof row.message === 'string' && row.message) ||
            (ok ? '执行成功' : '执行失败')
          const hasDetail = row.data !== undefined && row.data !== null
          const isOpen = expandedIdx === idx
          return (
            <div key={idx} className="px-2.5 py-1.5">
              <div
                onClick={hasDetail ? () => setExpandedIdx(isOpen ? null : idx) : undefined}
                className={cn(
                  'flex items-center gap-2 text-[12px]',
                  hasDetail && 'cursor-pointer',
                )}
              >
                {ok ? (
                  <CheckCircle2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                ) : (
                  <AlertCircle className="size-3.5 shrink-0 text-destructive" />
                )}
                <span className="font-mono text-[11px] text-muted-foreground">#{idx + 1}</span>
                {cmdId && (
                  <span className="rounded bg-muted/70 px-1.5 py-0 font-mono text-[11px] text-foreground/85">
                    {cmdId}
                  </span>
                )}
                <span
                  className={cn(
                    'min-w-0 flex-1 truncate',
                    ok ? 'text-foreground/85' : 'text-destructive',
                  )}
                >
                  {msg}
                </span>
                {hasDetail &&
                  (isOpen ? (
                    <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
                  ) : (
                    <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
                  ))}
              </div>
              {hasDetail && isOpen && (
                <div className="mt-2 border-t border-border/50 pt-2">
                  <GenericPayloadBody value={row.data} onOpenMachine={onOpenMachine} />
                </div>
              )}
            </div>
          )
        })}
      </div>
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 4. File List / Glob Explorer                                                */
/* -------------------------------------------------------------------------- */

function FileListView({
  data,
  ctx,
}: {
  data: Record<string, unknown>
  ctx: ToolVisualContext
}) {
  const dirPath = typeof data.path === 'string' ? data.path : typeof data.base_path === 'string' ? data.base_path : ''
  const rawEntries = Array.isArray(data.entries)
    ? data.entries
    : Array.isArray(data.files)
      ? data.files
      : Array.isArray(data.matches)
        ? data.matches
        : []
  const total = typeof data.total === 'number' ? data.total : rawEntries.length
  const [showAll, setShowAll] = useState(false)
  const visible = showAll ? rawEntries : rawEntries.slice(0, 14)
  const canOpenRemote = Boolean(ctx.onOpenFile && ctx.machineCode)

  const openRemoteEntry = (fullPath: string, size?: number) => {
    if (!ctx.onOpenFile || !ctx.machineCode || !fullPath) return
    ctx.onOpenFile(
      makeRemoteFileTarget({
        machineCode: ctx.machineCode,
        path: fullPath,
        filename: basenameFromPath(fullPath),
        sizeBytes: size,
      }),
    )
  }

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-muted-foreground">
        {dirPath ? (
          <span className="truncate font-mono text-foreground/80" title={dirPath}>
            {dirPath}
          </span>
        ) : (
          <span>文件列表</span>
        )}
        <span className="shrink-0 tabular-nums">
          共 {total} 项{data.truncated === true ? '（已截断）' : ''}
        </span>
      </div>
      {rawEntries.length === 0 ? (
        <div className="py-2 text-xs text-muted-foreground">目录为空或无匹配文件</div>
      ) : (
        <div className="max-h-72 divide-y divide-border/50 overflow-auto rounded-lg border border-border/75 bg-background/60">
          {visible.map((entry, idx) => {
            if (typeof entry === 'string') {
              const fullPath = joinRemotePath(dirPath, entry)
              return canOpenRemote ? (
                <button
                  key={idx}
                  type="button"
                  onClick={() => openRemoteEntry(fullPath)}
                  title={`点击在右侧预览 ${fullPath}`}
                  className="group flex w-full cursor-pointer items-center gap-2 px-2.5 py-1.5 text-left text-[12px] transition-colors hover:bg-muted/45"
                >
                  <FileIcon fileName={entry} className="size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1 truncate font-mono text-foreground/90 group-hover:text-primary">
                    {entry}
                  </span>
                  <ExternalLink className="size-3 shrink-0 text-muted-foreground/50 opacity-0 transition-opacity group-hover:opacity-100" />
                </button>
              ) : (
                <div key={idx} className="flex items-center gap-2 px-2.5 py-1.5 text-[12px]">
                  <FileIcon fileName={entry} className="size-3.5" />
                  <span className="min-w-0 flex-1 truncate font-mono text-foreground/90">{entry}</span>
                </div>
              )
            }
            if (!isPlainObject(entry)) return null
            const name = String(entry.relative_path || entry.name || entry.path || '')
            const rawEntryPath = typeof entry.path === 'string' && entry.path.trim() ? entry.path.trim() : name
            const fullPath = joinRemotePath(dirPath, rawEntryPath)
            const isDir = entry.is_dir === true || entry.type === 'dir' || entry.type === 'directory'
            const size =
              typeof entry.size_bytes === 'number'
                ? entry.size_bytes
                : typeof entry.size === 'number'
                  ? entry.size
                  : undefined
            const mtime =
              typeof entry.modified_at === 'string'
                ? entry.modified_at
                : typeof entry.mtime === 'string'
                  ? entry.mtime
                  : undefined
            const clickable = !isDir && canOpenRemote
            return (
              <div
                key={name || idx}
                onClick={clickable ? () => openRemoteEntry(fullPath, size) : undefined}
                title={clickable ? `点击在右侧预览 ${fullPath}` : name}
                className={cn(
                  'group flex items-center gap-2 px-2.5 py-1.5 text-[12px] hover:bg-muted/35',
                  clickable && 'cursor-pointer hover:bg-muted/50',
                )}
              >
                {isDir ? (
                  <FolderIcon name={name} className="size-3.5 shrink-0" />
                ) : (
                  <FileIcon fileName={name} className="size-3.5 shrink-0" />
                )}
                <span
                  className={cn(
                    'min-w-0 flex-1 truncate font-mono text-foreground/90',
                    clickable && 'group-hover:text-primary',
                  )}
                  title={name}
                >
                  {name}
                </span>
                {!isDir && size !== undefined && (
                  <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                    {formatBytes(size)}
                  </span>
                )}
                {mtime && (
                  <span className="hidden shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground/80 sm:inline">
                    {formatShortDateTime(mtime)}
                  </span>
                )}
                {clickable && (
                  <ExternalLink className="size-3 shrink-0 text-muted-foreground/50 opacity-0 transition-opacity group-hover:opacity-100" />
                )}
              </div>
            )
          })}
        </div>
      )}
      {rawEntries.length > 14 && (
        <button
          type="button"
          onClick={() => setShowAll((v) => !v)}
          className="inline-flex cursor-pointer items-center gap-1 self-start rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-muted-foreground hover:bg-muted/70 hover:text-foreground"
        >
          {showAll ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          <span>{showAll ? '收起' : `展开全部 ${rawEntries.length} 项`}</span>
        </button>
      )}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 6. File Read / Attachment Slice                                             */
/* -------------------------------------------------------------------------- */

function FileContentView({
  data,
  ctx,
}: {
  data: Record<string, unknown>
  ctx: ToolVisualContext
}) {
  const filePath = String(data.path || data.filename || data.file_name || '')
  const attachmentId = typeof data.attachment_id === 'string' ? data.attachment_id.trim() : ''
  const content =
    typeof data.content === 'string'
      ? data.content
      : Array.isArray(data.lines)
        ? data.lines.map(String).join('\n')
        : ''
  const startLine =
    typeof data.offset_line === 'number'
      ? data.offset_line
      : typeof data.start_line === 'number'
        ? data.start_line
        : 1
  const totalLines = typeof data.total_lines === 'number' ? data.total_lines : undefined
  const encoding = typeof data.encoding === 'string' ? data.encoding : ''
  const lines = content.replace(/\r\n/g, '\n').split('\n')

  const canOpen = Boolean(
    ctx.onOpenFile &&
      filePath &&
      (attachmentId || ctx.machineCode),
  )

  const handleOpen = () => {
    if (!ctx.onOpenFile || !filePath) return
    if (attachmentId) {
      ctx.onOpenFile(
        makeAttachmentFileTarget(
          { attachment_id: attachmentId, filename: basenameFromPath(filePath) },
          { lineStart: startLine > 1 ? startLine : undefined },
        ),
      )
    } else if (ctx.machineCode) {
      ctx.onOpenFile(
        makeRemoteFileTarget({
          machineCode: ctx.machineCode,
          path: filePath,
          filename: basenameFromPath(filePath),
          lineStart: startLine > 1 ? startLine : undefined,
        }),
      )
    }
  }

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-muted-foreground">
        {filePath &&
          (canOpen ? (
            <button
              type="button"
              onClick={handleOpen}
              title={`点击在右侧 Viewer 打开 ${filePath}`}
              className="group inline-flex min-w-0 cursor-pointer items-center gap-1.5 rounded px-1 py-0.5 font-mono text-foreground/90 transition-colors hover:bg-muted hover:text-primary"
            >
              <FileIcon fileName={filePath} className="size-3.5 shrink-0" />
              <span className="truncate">{filePath}</span>
              <ExternalLink className="size-3 shrink-0 opacity-60 group-hover:opacity-100" />
            </button>
          ) : (
            <span className="inline-flex min-w-0 items-center gap-1.5 font-mono text-foreground/85">
              <FileIcon fileName={filePath} className="size-3.5" />
              <span className="truncate" title={filePath}>
                {filePath}
              </span>
            </span>
          ))}
        <span className="ml-auto flex shrink-0 items-center gap-2 font-mono text-[11px] tabular-nums">
          <span>
            L{startLine}–L{startLine + Math.max(0, lines.length - 1)}
            {totalLines ? ` / 共 ${totalLines} 行` : ''}
          </span>
          {encoding && <span>{encoding}</span>}
          {data.truncated === true && <span className="text-amber-600 dark:text-amber-400">已截断</span>}
        </span>
      </div>
      <div className="max-h-72 overflow-auto rounded-lg border border-border/75 bg-muted/45 font-mono text-[11.5px] leading-[1.6]">
        <table className="w-full border-collapse">
          <tbody>
            {lines.map((line, i) => (
              <tr key={i} className="hover:bg-muted/50">
                <td className="w-10 select-none border-r border-border/50 px-2 py-0 text-right align-top text-[10.5px] tabular-nums text-muted-foreground/60">
                  {startLine + i}
                </td>
                <td className="px-2.5 py-0 whitespace-pre-wrap text-foreground/90 [overflow-wrap:anywhere]">
                  {line || ' '}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 7. Grep Matches View                                                        */
/* -------------------------------------------------------------------------- */

function highlightPattern(text: string, pattern: string): ReactNode {
  if (!pattern || pattern.length > 80) return text
  const lower = text.toLowerCase()
  const needle = pattern.toLowerCase()
  const idx = lower.indexOf(needle)
  if (idx < 0) return text
  return (
    <>
      {text.slice(0, idx)}
      <mark className="rounded-xs bg-amber-400/25 px-0.5 text-foreground">
        {text.slice(idx, idx + pattern.length)}
      </mark>
      {text.slice(idx + pattern.length)}
    </>
  )
}

function GrepResultView({
  data,
  ctx,
}: {
  data: Record<string, unknown>
  ctx: ToolVisualContext
}) {
  const pattern = typeof data.pattern === 'string' ? data.pattern : ''
  const totalMatches = typeof data.total_matches === 'number' ? data.total_matches : undefined
  const filesScanned = typeof data.files_scanned === 'number' ? data.files_scanned : undefined
  const basePath =
    typeof data.base_path === 'string'
      ? data.base_path
      : typeof data.root === 'string'
        ? data.root
        : ''
  const topAttachmentId = typeof data.attachment_id === 'string' ? data.attachment_id.trim() : ''

  const fileGroups: Array<{
    file: string
    fullPath: string
    attachmentId?: string
    matches: Record<string, unknown>[]
  }> = []
  if (Array.isArray(data.files)) {
    for (const f of data.files) {
      if (!isPlainObject(f)) continue
      const name = String(f.filename || f.path || f.relative_path || '未知文件')
      const rawPath = typeof f.path === 'string' && f.path.trim() ? f.path.trim() : name
      const attId = typeof f.attachment_id === 'string' ? f.attachment_id.trim() : topAttachmentId || undefined
      const matches = Array.isArray(f.matches) ? f.matches.filter(isPlainObject) : []
      fileGroups.push({
        file: name,
        fullPath: joinRemotePath(basePath, rawPath),
        attachmentId: attId,
        matches,
      })
    }
  } else if (Array.isArray(data.matches)) {
    const byFile = new Map<
      string,
      { fullPath: string; attachmentId?: string; matches: Record<string, unknown>[] }
    >()
    for (const m of data.matches) {
      if (!isPlainObject(m)) continue
      const f = String(m.path || m.relative_path || m.filename || data.path || data.filename || '匹配结果')
      const rawPath =
        typeof m.path === 'string' && m.path.trim()
          ? m.path.trim()
          : typeof data.path === 'string' && data.path.trim()
            ? data.path.trim()
            : f
      const attId =
        typeof m.attachment_id === 'string'
          ? m.attachment_id.trim()
          : topAttachmentId || undefined
      const existing = byFile.get(f) ?? {
        fullPath: joinRemotePath(basePath, rawPath),
        attachmentId: attId,
        matches: [],
      }
      existing.matches.push(m)
      byFile.set(f, existing)
    }
    for (const [file, info] of byFile.entries()) {
      fileGroups.push({ file, fullPath: info.fullPath, attachmentId: info.attachmentId, matches: info.matches })
    }
  }

  const openGrepTarget = (
    group: { file: string; fullPath: string; attachmentId?: string },
    lineNo?: number,
  ) => {
    if (!ctx.onOpenFile) return
    const validLine = typeof lineNo === 'number' && Number.isFinite(lineNo) && lineNo >= 1 ? lineNo : undefined
    if (group.attachmentId) {
      ctx.onOpenFile(
        makeAttachmentFileTarget(
          { attachment_id: group.attachmentId, filename: basenameFromPath(group.file) },
          { lineStart: validLine },
        ),
      )
    } else if (ctx.machineCode && group.fullPath) {
      ctx.onOpenFile(
        makeRemoteFileTarget({
          machineCode: ctx.machineCode,
          path: group.fullPath,
          filename: basenameFromPath(group.fullPath),
          lineStart: validLine,
        }),
      )
    }
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-muted-foreground">
        {pattern && (
          <span className="inline-flex items-center gap-1 rounded-md border border-border/70 bg-muted/50 px-2 py-0.5 font-mono text-[11px] text-foreground/85">
            <Search className="size-3 opacity-70" />
            {pattern}
          </span>
        )}
        {totalMatches !== undefined && <span className="tabular-nums">共命中 {totalMatches} 处</span>}
        {filesScanned !== undefined && <span className="tabular-nums">扫描 {filesScanned} 个文件</span>}
      </div>

      {fileGroups.length === 0 ? (
        <div className="text-xs text-muted-foreground">未命中任何内容</div>
      ) : (
        <div className="flex max-h-72 flex-col gap-2 overflow-auto">
          {fileGroups.map((g, gi) => {
            const clickable = Boolean(ctx.onOpenFile && (g.attachmentId || ctx.machineCode))
            return (
              <div key={gi} className="overflow-hidden rounded-lg border border-border/75 bg-background/60">
                {clickable ? (
                  <button
                    type="button"
                    onClick={() => openGrepTarget(g)}
                    title={`点击在右侧 Viewer 打开 ${g.fullPath}`}
                    className="group flex w-full cursor-pointer items-center gap-1.5 border-b border-border/60 bg-muted/45 px-2.5 py-1 text-left font-mono text-[11.5px] text-foreground/85 transition-colors hover:bg-muted/75 hover:text-primary"
                  >
                    <FileIcon fileName={g.file} className="size-3.5 shrink-0" />
                    <span className="truncate">{g.file}</span>
                    <ExternalLink className="size-3 shrink-0 opacity-0 transition-opacity group-hover:opacity-100" />
                    <span className="ml-auto text-[10.5px] text-muted-foreground">{g.matches.length} 处</span>
                  </button>
                ) : (
                  <div className="flex items-center gap-1.5 border-b border-border/60 bg-muted/45 px-2.5 py-1 font-mono text-[11.5px] text-foreground/85">
                    <FileIcon fileName={g.file} className="size-3.5" />
                    <span className="truncate">{g.file}</span>
                    <span className="ml-auto text-[10.5px] text-muted-foreground">{g.matches.length} 处</span>
                  </div>
                )}
                <div className="divide-y divide-border/45 font-mono text-[11.5px] leading-[1.55]">
                  {g.matches.slice(0, 20).map((m, mi) => {
                    const lineNoRaw = m.line_number ?? m.line ?? m.line_no
                    const lineNoNum =
                      typeof lineNoRaw === 'number'
                        ? lineNoRaw
                        : typeof lineNoRaw === 'string'
                          ? Number.parseInt(lineNoRaw, 10)
                          : undefined
                    const text = String(m.text ?? m.line_text ?? m.content ?? '')
                    return (
                      <div
                        key={mi}
                        onClick={clickable ? () => openGrepTarget(g, lineNoNum) : undefined}
                        title={
                          clickable && lineNoNum
                            ? `点击跳转到第 ${lineNoNum} 行`
                            : undefined
                        }
                        className={cn(
                          'flex gap-2 px-2.5 py-1',
                          clickable && 'cursor-pointer hover:bg-muted/45',
                        )}
                      >
                        {lineNoRaw !== undefined && (
                          <span className="w-9 shrink-0 select-none text-right text-[10.5px] tabular-nums text-muted-foreground/70">
                            {String(lineNoRaw)}
                          </span>
                        )}
                        <span className="min-w-0 flex-1 whitespace-pre-wrap text-foreground/90 [overflow-wrap:anywhere]">
                          {highlightPattern(text, pattern)}
                        </span>
                      </div>
                    )
                  })}
                </div>
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 8. Analytics Query & Meta                                                   */
/* -------------------------------------------------------------------------- */

function AnalyticsQueryView({ data }: { data: Record<string, unknown> }) {
  const rawCols = Array.isArray(data.columns) ? data.columns.filter(isPlainObject) : []
  const rows = Array.isArray(data.rows) ? data.rows.filter(isPlainObject) : []
  const columns = rawCols.map((c) => String(c.key ?? '')).filter(Boolean)
  const columnLabels: Record<string, string> = {}
  for (const c of rawCols) {
    const k = String(c.key ?? '')
    if (k) columnLabels[k] = String(c.label || fieldLabel(k))
  }
  const title = typeof data.title === 'string' ? data.title : ''
  const dataset = typeof data.dataset === 'string' ? data.dataset : ''

  return (
    <div className="flex flex-col gap-2">
      {(title || dataset) && (
        <div className="flex flex-wrap items-center gap-2 text-[12px]">
          {title && <span className="font-medium text-foreground">{title}</span>}
          {dataset && (
            <span className="inline-flex items-center gap-1 rounded bg-muted/70 px-1.5 py-0 font-mono text-[11px] text-muted-foreground">
              <Database className="size-3" />
              {dataset}
            </span>
          )}
          <span className="ml-auto text-[11px] text-muted-foreground tabular-nums">
            共 {rows.length} 行{data.truncated === true ? '（已截断）' : ''}
          </span>
        </div>
      )}
      <CompactObjectTable
        rows={rows}
        columns={columns.length > 0 ? columns : undefined}
        columnLabels={columnLabels}
      />
    </div>
  )
}

function AnalyticsMetaView({ data }: { data: Record<string, unknown> }) {
  const datasets = Array.isArray(data.datasets)
    ? data.datasets.filter(isPlainObject)
    : isPlainObject(data.dataset)
      ? [data.dataset]
      : [data]

  return (
    <div className="flex max-h-72 flex-col gap-2 overflow-auto">
      {datasets.map((ds, idx) => {
        const name = String(ds.label || ds.name || ds.dataset || `数据集 #${idx + 1}`)
        const id = String(ds.name || ds.dataset || '')
        const measures = Array.isArray(ds.measures) ? ds.measures : []
        const dims = Array.isArray(ds.dimensions) ? ds.dimensions : []
        return (
          <div key={id || idx} className="rounded-lg border border-border/75 bg-background/60 px-3 py-2">
            <div className="flex items-center gap-1.5">
              <Database className="size-3.5 text-muted-foreground" />
              <span className="text-[12.5px] font-medium text-foreground">{name}</span>
              {id && id !== name && (
                <span className="rounded bg-muted/70 px-1.5 py-0 font-mono text-[10.5px] text-muted-foreground">
                  {id}
                </span>
              )}
            </div>
            {measures.length > 0 && (
              <div className="mt-1.5 flex flex-wrap items-center gap-1">
                <span className="text-[11px] text-muted-foreground">指标：</span>
                {measures.slice(0, 10).map((m, mi) => {
                  const lbl = isPlainObject(m) ? String(m.label || m.name || m.key || '') : String(m)
                  return (
                    <span
                      key={mi}
                      className="rounded border border-border/75 bg-muted/45 px-1.5 py-0 text-[11px] text-foreground/85"
                    >
                      {lbl}
                    </span>
                  )
                })}
              </div>
            )}
            {dims.length > 0 && (
              <div className="mt-1 flex flex-wrap items-center gap-1">
                <span className="text-[11px] text-muted-foreground">维度：</span>
                {dims.slice(0, 10).map((d, di) => {
                  const lbl = isPlainObject(d) ? String(d.label || d.name || d.key || '') : String(d)
                  return (
                    <span
                      key={di}
                      className="rounded border border-border/65 bg-background px-1.5 py-0 text-[11px] text-muted-foreground"
                    >
                      {lbl}
                    </span>
                  )
                })}
              </div>
            )}
          </div>
        )
      })}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 9. Knowledge Catalog / Search / Read Document                               */
/* -------------------------------------------------------------------------- */

function KnowledgeCatalogView({ data }: { data: Record<string, unknown> }) {
  if (Array.isArray(data.documents)) {
    const kb = isPlainObject(data.kb) ? data.kb : null
    const docs = data.documents.filter(isPlainObject)
    return (
      <div className="flex flex-col gap-2">
        {kb && (
          <div className="flex flex-wrap items-center gap-1.5 text-[12px]">
            <BookOpen className="size-3.5 text-muted-foreground" />
            <span className="font-medium text-foreground">{String(kb.name || '知识库')}</span>
            {typeof kb.space_name === 'string' && kb.space_name && (
              <span className="text-muted-foreground">· {kb.space_name}</span>
            )}
            <span className="ml-auto text-[11px] text-muted-foreground tabular-nums">
              共 {typeof data.total === 'number' ? data.total : docs.length} 篇文档
            </span>
          </div>
        )}
        <div className="max-h-72 divide-y divide-border/55 overflow-auto rounded-lg border border-border/75 bg-background/60">
          {docs.length === 0 ? (
            <div className="px-3 py-2 text-xs text-muted-foreground">该知识库暂无文档</div>
          ) : (
            docs.map((d, i) => {
              const name = String(d.file_name || d.relative_path || '未命名文档')
              const rel = typeof d.relative_path === 'string' ? d.relative_path : ''
              const chunks = typeof d.chunk_count === 'number' ? d.chunk_count : 0
              const imgs = typeof d.image_count === 'number' ? d.image_count : 0
              const st = resolveStatusMeta(d.parse_status)
              const summary = typeof d.summary === 'string' ? d.summary : ''
              return (
                <div key={String(d.doc_id || i)} className="px-3 py-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <FileIcon fileName={name} className="size-3.5" />
                    <span className="text-[12.5px] font-medium text-foreground">{name}</span>
                    {rel && rel !== name && (
                      <span className="truncate font-mono text-[11px] text-muted-foreground">{rel}</span>
                    )}
                    {st && <StatusPill label={st.label} tone={st.tone} />}
                    <span className="ml-auto font-mono text-[11px] tabular-nums text-muted-foreground">
                      {chunks} 块{imgs > 0 ? ` · ${imgs} 图` : ''}
                    </span>
                  </div>
                  {summary && (
                    <p className="mt-0.5 line-clamp-2 text-[11.5px] leading-[1.5] text-muted-foreground">
                      {summary}
                    </p>
                  )}
                </div>
              )
            })
          )}
        </div>
      </div>
    )
  }

  const spaces = Array.isArray(data.spaces) ? data.spaces.filter(isPlainObject) : []
  return (
    <div className="flex max-h-72 flex-col gap-2 overflow-auto">
      {spaces.length === 0 ? (
        <div className="text-xs text-muted-foreground">暂无可访问的知识空间</div>
      ) : (
        spaces.map((sp, i) => {
          const bases = Array.isArray(sp.bases)
            ? sp.bases.filter(isPlainObject)
            : Array.isArray(sp.knowledge_bases)
              ? sp.knowledge_bases.filter(isPlainObject)
              : []
          return (
            <div key={String(sp.id || i)} className="rounded-lg border border-border/75 bg-background/60 px-3 py-2">
              <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-foreground">
                <FolderTree className="size-3.5 text-muted-foreground" />
                <span>{String(sp.name || '知识空间')}</span>
                <span className="ml-auto text-[11px] font-normal text-muted-foreground">
                  {bases.length} 个知识库
                </span>
              </div>
              {bases.length > 0 && (
                <div className="mt-1.5 flex flex-wrap gap-1.5">
                  {bases.map((b, bi) => (
                    <span
                      key={String(b.id || bi)}
                      className="inline-flex items-center gap-1.5 rounded-md border border-border/70 bg-muted/40 px-2 py-0.5 text-[11.5px] text-foreground/85"
                    >
                      <BookOpen className="size-3 text-muted-foreground" />
                      <span>{String(b.name || b.id)}</span>
                      {typeof b.doc_count === 'number' && (
                        <span className="font-mono text-[10.5px] text-muted-foreground">
                          {b.doc_count} 篇
                        </span>
                      )}
                    </span>
                  ))}
                </div>
              )}
            </div>
          )
        })
      )}
    </div>
  )
}

function cleanChunkSnippet(raw: string): string {
  return raw
    .replace(/!\[[^\]]*\]\([^)]+\)(?:\{[^}]*\})?/g, '[插图]')
    .replace(/\n{3,}/g, '\n\n')
    .trim()
}

function KnowledgeEvidencesView({
  data,
  isReadDoc,
}: {
  data: Record<string, unknown>
  isReadDoc: boolean
}) {
  const evidences = Array.isArray(data.evidences) ? data.evidences.filter(isPlainObject) : []
  const [showAll, setShowAll] = useState(false)
  const visible = showAll ? evidences : evidences.slice(0, 5)
  const modeUsed = typeof data.mode_used === 'string' ? data.mode_used : ''
  const totalCandidates = typeof data.total_candidates === 'number' ? data.total_candidates : undefined
  const fileName = typeof data.file_name === 'string' ? data.file_name : ''
  const totalChunks = typeof data.total_chunks === 'number' ? data.total_chunks : undefined

  const modeLabel =
    modeUsed === 'hybrid'
      ? '混合检索'
      : modeUsed === 'semantic'
        ? '语义检索'
        : modeUsed === 'keyword'
          ? '关键词检索'
          : modeUsed

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-muted-foreground">
        {isReadDoc ? (
          <>
            {fileName && (
              <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
                <FileIcon fileName={fileName} className="size-3.5" />
                <span>{fileName}</span>
              </span>
            )}
            <span className="ml-auto tabular-nums">
              已读 {evidences.length} 块{totalChunks ? ` / 共 ${totalChunks} 块` : ''}
            </span>
          </>
        ) : (
          <>
            {modeLabel && <StatusPill label={modeLabel} tone="info" />}
            <span className="tabular-nums">
              命中 {evidences.length} 条{totalCandidates !== undefined ? `（候选 ${totalCandidates}）` : ''}
            </span>
            {typeof data.degraded_reason === 'string' && data.degraded_reason && (
              <span className="text-amber-600 dark:text-amber-400">{data.degraded_reason}</span>
            )}
          </>
        )}
      </div>

      {evidences.length === 0 ? (
        <div className="text-xs text-muted-foreground">未命中匹配的知识片段</div>
      ) : (
        <div className="flex max-h-72 flex-col gap-1.5 overflow-auto">
          {visible.map((ev, i) => {
            const fname = String(ev.file_name || fileName || '文档片段')
            const heading = typeof ev.heading_path === 'string' ? ev.heading_path : ''
            const pageNo = typeof ev.page_no === 'number' ? ev.page_no : undefined
            const chunkIdx = typeof ev.chunk_index === 'number' ? ev.chunk_index : undefined
            const score = typeof ev.score === 'number' ? ev.score : undefined
            const snippet = cleanChunkSnippet(String(ev.snippet || ev.content || ''))
            return (
              <div
                key={String(ev.ref || ev.chunk_id || i)}
                className="rounded-lg border border-border/75 bg-background/60 px-3 py-2"
              >
                <div className="flex flex-wrap items-center gap-1.5 text-[11.5px]">
                  {!isReadDoc && <FileIcon fileName={fname} className="size-3.5" />}
                  {!isReadDoc && <span className="font-medium text-foreground">{fname}</span>}
                  {chunkIdx !== undefined && (
                    <span className="rounded bg-muted/70 px-1.5 py-0 font-mono text-[10.5px] text-muted-foreground">
                      分块 #{chunkIdx}
                    </span>
                  )}
                  {pageNo !== undefined && (
                    <span className="text-[11px] text-muted-foreground">第 {pageNo} 页</span>
                  )}
                  {heading && (
                    <span className="truncate text-[11px] text-muted-foreground" title={heading}>
                      {heading}
                    </span>
                  )}
                  {!isReadDoc && score !== undefined && (
                    <span className="ml-auto font-mono text-[10.5px] tabular-nums text-muted-foreground">
                      {(score * 100).toFixed(0)}%
                    </span>
                  )}
                </div>
                {snippet && (
                  <p className="mt-1 line-clamp-4 whitespace-pre-wrap text-[12px] leading-[1.55] text-foreground/85 [overflow-wrap:anywhere]">
                    {snippet}
                  </p>
                )}
              </div>
            )
          })}
        </div>
      )}

      {evidences.length > 5 && (
        <button
          type="button"
          onClick={() => setShowAll((v) => !v)}
          className="inline-flex cursor-pointer items-center gap-1 self-start rounded-md px-1.5 py-0.5 text-[11.5px] font-medium text-muted-foreground hover:bg-muted/70 hover:text-foreground"
        >
          {showAll ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          <span>{showAll ? '收起' : `展开全部 ${evidences.length} 条片段`}</span>
        </button>
      )}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 10. Attachment List & JSON Query Group Distribution                         */
/* -------------------------------------------------------------------------- */

function AttachmentListView({
  data,
  ctx,
}: {
  data: Record<string, unknown>
  ctx: ToolVisualContext
}) {
  const items = Array.isArray(data.items) ? data.items.filter(isPlainObject) : []
  if (items.length === 0) {
    return <div className="text-xs text-muted-foreground">当前会话暂无附件</div>
  }
  return (
    <div className="max-h-64 divide-y divide-border/55 overflow-auto rounded-lg border border-border/75 bg-background/60">
      {items.map((it, i) => {
        const attId = typeof it.attachment_id === 'string' ? it.attachment_id.trim() : ''
        const name = String(it.filename || attId || `附件 #${i + 1}`)
        const size = typeof it.size_bytes === 'number' ? it.size_bytes : undefined
        const lines = typeof it.total_lines === 'number' ? it.total_lines : undefined
        const mimeType = typeof it.mime_type === 'string' ? it.mime_type : undefined
        const preview = typeof it.preview === 'string' ? it.preview : ''
        const clickable = Boolean(ctx.onOpenFile && attId)
        return (
          <div
            key={attId || i}
            onClick={
              clickable
                ? () =>
                    ctx.onOpenFile?.(
                      makeAttachmentFileTarget({
                        attachment_id: attId,
                        filename: name,
                        size_bytes: size,
                        line_count: lines,
                        mime_type: mimeType,
                      }),
                    )
                : undefined
            }
            title={clickable ? `点击在右侧预览 ${name}` : undefined}
            className={cn('group px-3 py-2', clickable && 'cursor-pointer hover:bg-muted/45')}
          >
            <div className="flex items-center gap-2 text-[12px]">
              <FileIcon fileName={name} className="size-3.5 shrink-0" />
              <span
                className={cn(
                  'min-w-0 flex-1 truncate font-medium text-foreground',
                  clickable && 'group-hover:text-primary',
                )}
              >
                {name}
              </span>
              {size !== undefined && (
                <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                  {formatBytes(size)}
                </span>
              )}
              {lines !== undefined && (
                <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                  {lines} 行
                </span>
              )}
              {clickable && (
                <ExternalLink className="size-3 shrink-0 text-muted-foreground/60 opacity-0 transition-opacity group-hover:opacity-100" />
              )}
            </div>
            {preview && (
              <p className="mt-0.5 line-clamp-2 font-mono text-[11px] text-muted-foreground">{preview}</p>
            )}
          </div>
        )
      })}
    </div>
  )
}

function JsonGroupDistributionView({ data }: { data: Record<string, unknown> }) {
  const groups = (Array.isArray(data.groups) ? data.groups : Array.isArray(data.buckets) ? data.buckets : []).filter(
    isPlainObject,
  )
  const maxCount = groups.reduce((acc, g) => Math.max(acc, Number(g.count ?? 0)), 0) || 1
  return (
    <div className="flex flex-col gap-1.5">
      {typeof data.group_by === 'string' && (
        <div className="text-[11.5px] text-muted-foreground">
          按 <span className="font-mono text-foreground/85">{data.group_by}</span> 分组统计（共 {groups.length} 组）
        </div>
      )}
      <div className="flex max-h-64 flex-col gap-1.5 overflow-auto rounded-lg border border-border/75 bg-background/60 p-2.5">
        {groups.map((g, idx) => {
          const val = String(g.value ?? g.key ?? g.label ?? '(空)')
          const count = Number(g.count ?? 0)
          const pct = Math.max(4, Math.round((count / maxCount) * 100))
          return (
            <div key={idx} className="flex items-center gap-2.5 text-[12px]">
              <span className="w-36 shrink-0 truncate font-mono text-foreground/85" title={val}>
                {val}
              </span>
              <div className="h-2 flex-1 overflow-hidden rounded-full bg-muted/80">
                <div className="h-full rounded-full bg-foreground/65" style={{ width: `${pct}%` }} />
              </div>
              <span className="w-12 shrink-0 text-right font-mono text-[11.5px] tabular-nums text-muted-foreground">
                {count}
              </span>
            </div>
          )
        })}
      </div>
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 11. Ask User Reply View                                                     */
/* -------------------------------------------------------------------------- */

function AskUserReplyView({ data }: { data: Record<string, unknown> }) {
  const selected = Array.isArray(data.selected)
    ? data.selected.map(String)
    : typeof data.selected === 'string' && data.selected
      ? [data.selected]
      : typeof data.value === 'string' && data.value
        ? [data.value]
        : []
  const custom =
    (typeof data.custom_text === 'string' && data.custom_text.trim()) ||
    (typeof data.text === 'string' && data.text.trim()) ||
    ''

  return (
    <div className="flex flex-col gap-1.5 text-[12.5px]">
      {selected.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-[11.5px] text-muted-foreground">已选择：</span>
          {selected.map((s, i) => (
            <span
              key={i}
              className="rounded-md border border-primary/25 bg-primary/8 px-2 py-0.5 text-[12px] font-medium text-foreground"
            >
              {s}
            </span>
          ))}
        </div>
      )}
      {custom && (
        <div className="rounded-lg border border-border/70 bg-muted/40 px-2.5 py-1.5 text-foreground/90 whitespace-pre-wrap">
          {custom}
        </div>
      )}
      {selected.length === 0 && !custom && <FormattedScalar value={data} />}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* Dispatcher & Summary Builder                                                */
/* -------------------------------------------------------------------------- */

export function renderSpecializedToolView(
  output: ParsedToolOutput,
  ctx: ToolVisualContext,
): ReactNode | null {
  const payload = unwrapData(output)
  const tool = ctx.toolName || ''
  const cmd = ctx.commandId || ''

  // ask_user
  if (tool === 'ask_user' || tool === 'askUser' || output.prefixText === '用户已回复') {
    if (isPlainObject(payload)) {
      return <AskUserReplyView data={payload} />
    }
  }

  if (!isPlainObject(payload)) return null

  // capability_search
  if (
    tool === 'capability_search' ||
    (Array.isArray(payload.items) &&
      payload.items.length > 0 &&
      isPlainObject(payload.items[0]) &&
      typeof payload.items[0].id === 'string' &&
      typeof payload.items[0].domain === 'string' &&
      typeof payload.items[0].mode === 'string')
  ) {
    return <CapabilitySearchView data={payload} />
  }

  // capability_describe
  if (tool === 'capability_describe' || (isPlainObject(payload.command) && ('fields' in payload || 'parameters' in payload || 'spec' in payload))) {
    return <CapabilityDescribeView data={payload} />
  }

  // Batch / Plan execution
  if (
    (payload.mode === 'batch_read' ||
      payload.mode === 'batch_write' ||
      payload.mode === 'plan_read' ||
      payload.mode === 'plan_write') &&
    (Array.isArray(payload.items) || Array.isArray(payload.steps))
  ) {
    return <BatchOrPlanView data={payload} onOpenMachine={ctx.onOpenMachine} />
  }

  // Knowledge tools
  if (tool === 'knowledge_catalog' || Array.isArray(payload.spaces) || (isPlainObject(payload.kb) && Array.isArray(payload.documents))) {
    return <KnowledgeCatalogView data={payload} />
  }
  if ((tool === 'knowledge_search' || tool === 'knowledge_read_document') && Array.isArray(payload.evidences)) {
    return <KnowledgeEvidencesView data={payload} isReadDoc={tool === 'knowledge_read_document'} />
  }

  // Analytics tools
  if (tool === 'analytics_query' || (Array.isArray(payload.columns) && Array.isArray(payload.rows))) {
    return <AnalyticsQueryView data={payload} />
  }
  if (tool === 'analytics_meta' || Array.isArray(payload.datasets)) {
    return <AnalyticsMetaView data={payload} />
  }

  // File diff (machine.file_edit)
  if (typeof payload.diff === 'string' || typeof payload.diff_preview === 'string') {
    const diff = String(payload.diff || payload.diff_preview)
    const filePath = typeof payload.path === 'string' ? payload.path : ''
    const canOpenEdited = Boolean(filePath && ctx.onOpenFile && ctx.machineCode)
    return (
      <div className="flex flex-col gap-2">
        {filePath &&
          (canOpenEdited ? (
            <button
              type="button"
              onClick={() =>
                ctx.onOpenFile?.(
                  makeRemoteFileTarget({
                    machineCode: ctx.machineCode!,
                    path: filePath,
                    filename: basenameFromPath(filePath),
                  }),
                )
              }
              title={`点击在右侧预览 ${filePath}`}
              className="group inline-flex cursor-pointer items-center gap-1.5 self-start rounded px-1 py-0.5 font-mono text-[11.5px] text-foreground/90 transition-colors hover:bg-muted hover:text-primary"
            >
              <FileIcon fileName={filePath} className="size-3.5 shrink-0" />
              <span className="truncate">{filePath}</span>
              <ExternalLink className="size-3 shrink-0 opacity-60 group-hover:opacity-100" />
            </button>
          ) : (
            <div className="flex items-center gap-1.5 font-mono text-[11.5px] text-foreground/85">
              <FileCode2 className="size-3.5 text-muted-foreground" />
              <span className="truncate">{filePath}</span>
            </div>
          ))}
        <UnifiedDiffBlock diff={diff} />
      </div>
    )
  }

  // File write (machine.file_write)
  if (cmd === 'machine.file_write' && typeof payload.path === 'string' && payload.path.trim()) {
    const filePath = payload.path.trim()
    const bytes = typeof payload.bytes === 'number' ? payload.bytes : typeof payload.size === 'number' ? payload.size : undefined
    const canOpenWritten = Boolean(ctx.onOpenFile && ctx.machineCode)
    return (
      <div className="flex flex-wrap items-center gap-2 text-[12px]">
        {canOpenWritten ? (
          <button
            type="button"
            onClick={() =>
              ctx.onOpenFile?.(
                makeRemoteFileTarget({
                  machineCode: ctx.machineCode!,
                  path: filePath,
                  filename: basenameFromPath(filePath),
                  sizeBytes: bytes,
                }),
              )
            }
            title={`点击在右侧预览 ${filePath}`}
            className="group inline-flex min-w-0 cursor-pointer items-center gap-1.5 rounded-md border border-border/75 bg-muted/45 px-2 py-1 font-mono text-[11.5px] text-foreground/90 transition-colors hover:border-primary/40 hover:bg-muted hover:text-primary"
          >
            <FileIcon fileName={filePath} className="size-3.5 shrink-0" />
            <span className="truncate">{filePath}</span>
            <ExternalLink className="size-3 shrink-0 opacity-60 group-hover:opacity-100" />
          </button>
        ) : (
          <span className="inline-flex items-center gap-1.5 font-mono text-[11.5px] text-foreground/85">
            <FileIcon fileName={filePath} className="size-3.5 shrink-0" />
            <span className="truncate">{filePath}</span>
          </span>
        )}
        {bytes !== undefined && (
          <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
            {formatBytes(bytes)}
          </span>
        )}
      </div>
    )
  }

  // Grep results
  if (
    cmd === 'machine.file_grep' ||
    tool === 'grep_attachment' ||
    (typeof payload.pattern === 'string' && (Array.isArray(payload.matches) || Array.isArray(payload.files)))
  ) {
    return <GrepResultView data={payload} ctx={ctx} />
  }

  // File Read / Read Attachment
  if (
    cmd === 'machine.file_read' ||
    tool === 'read_attachment' ||
    (typeof payload.content === 'string' &&
      ('offset_line' in payload || 'start_line' in payload || 'total_lines' in payload || 'path' in payload || 'filename' in payload))
  ) {
    return <FileContentView data={payload} ctx={ctx} />
  }

  // File List / Glob
  if (
    cmd === 'machine.file_list' ||
    cmd === 'machine.file_glob' ||
    Array.isArray(payload.entries)
  ) {
    return <FileListView data={payload} ctx={ctx} />
  }

  // Attachments
  if (tool === 'list_attachments' && Array.isArray(payload.items)) {
    return <AttachmentListView data={payload} ctx={ctx} />
  }
  if (tool === 'query_attachment_json' && (Array.isArray(payload.groups) || Array.isArray(payload.buckets))) {
    return <JsonGroupDistributionView data={payload} />
  }

  return null
}

/** 生成展开卡片顶部栏的一句话中文摘要 */
export function summarizeToolResult(
  output: ParsedToolOutput,
  ctx: ToolVisualContext,
): string {
  if (ctx.pending) return '正在执行…'
  if (ctx.isError || output.envelope?.ok === false) {
    const err = output.envelope?.error || output.envelope?.message
    if (err) return err.slice(0, 80)
    return '执行失败'
  }
  const payload = unwrapData(output)
  if (output.envelope?.message && !isGenericOkMessage(output.envelope.message)) {
    return output.envelope.message.slice(0, 80)
  }

  if (isPlainObject(payload)) {
    if (ctx.toolName === 'capability_search' && Array.isArray(payload.items)) {
      return `找到 ${payload.items.length} 项平台能力`
    }
    if (ctx.toolName === 'capability_describe' && isPlainObject(payload.command)) {
      const lbl = String(payload.command.label || payload.command.id || '')
      return lbl ? `已获取「${lbl}」参数说明` : '已获取能力参数说明'
    }
    if (ctx.toolName === 'knowledge_search' && Array.isArray(payload.evidences)) {
      return `命中 ${payload.evidences.length} 条知识片段`
    }
    if (ctx.toolName === 'knowledge_read_document' && Array.isArray(payload.evidences)) {
      return `已读取 ${payload.evidences.length} 个文档分块`
    }
    if (ctx.toolName === 'knowledge_catalog') {
      if (Array.isArray(payload.documents)) {
        return `共 ${typeof payload.total === 'number' ? payload.total : payload.documents.length} 篇知识文档`
      }
      if (Array.isArray(payload.spaces)) {
        return `共 ${payload.spaces.length} 个知识空间`
      }
    }
    if (typeof payload.exit_code === 'number') {
      return payload.exit_code === 0 ? '命令执行成功（退出码 0）' : `命令异常退出（退出码 ${payload.exit_code}）`
    }
    if (typeof payload.succeeded_count === 'number' && typeof payload.total === 'number') {
      const failed = typeof payload.failed_count === 'number' ? payload.failed_count : 0
      return failed > 0
        ? `批量执行完成：成功 ${payload.succeeded_count} / 失败 ${failed}`
        : `批量执行完成：成功 ${payload.succeeded_count} / 共 ${payload.total} 项`
    }
    if (Array.isArray(payload.rows)) {
      return `查询返回 ${payload.rows.length} 行数据`
    }
    if (Array.isArray(payload.entries)) {
      const total = typeof payload.total === 'number' ? payload.total : payload.entries.length
      return `共 ${total} 个目录条目`
    }
    if (typeof payload.total_matches === 'number') {
      return `共命中 ${payload.total_matches} 处`
    }
    if (Array.isArray(payload.items)) {
      const total = typeof payload.total === 'number' ? payload.total : payload.items.length
      return `共返回 ${total} 条记录`
    }
    if (typeof payload.name === 'string' && payload.name) {
      return `已返回：${payload.name}`
    }
    if (typeof payload.id === 'string' && payload.id) {
      return `已返回记录 ${shortUuid(payload.id)}`
    }
  }

  if (Array.isArray(payload)) {
    return `共返回 ${payload.length} 条记录`
  }

  if (output.prefixText === '用户已回复') {
    return '用户已完成回复'
  }

  if (output.truncatedJson) {
    return '返回结果（预览已截断）'
  }

  return output.rawText ? '执行完成' : '已执行'
}
