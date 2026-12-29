import { memo, useMemo, useState, type ReactNode } from 'react'
import { AlertCircle, Check, CheckCircle2, Code2, Copy, LayoutList, LoaderCircle } from 'lucide-react'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import type { FileViewerTarget } from '../../file-viewer-utils'
import { GenericStructuredView } from './generic-view'
import { formatPrettyJson, parseToolArgsData, parseToolOutputData } from './parse'
import { renderSpecializedToolView, summarizeToolResult } from './specialized-views'
import { CodexTerminalCard, isTerminalOutputData } from './terminal-card'
import { ToolArgsView } from './tool-args-view'
import type { ToolVisualContext } from './types'

export type ToolResultPanelProps = {
  toolName?: string
  rawArgs?: unknown
  argsText?: string
  rawOutput: string
  details?: Record<string, unknown>
  pending?: boolean
  isError?: boolean
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
}

/** 轻量安全的 JSON 语法着色（无 dangerouslySetInnerHTML），用于「JSON」调试视图 */
function HighlightedJson({ text }: { text: string }) {
  const lines = useMemo(() => text.split('\n').slice(0, 300), [text])
  const truncatedLines = text.split('\n').length > 300

  return (
    <pre className="max-h-72 overflow-auto rounded-lg border border-border/70 bg-muted/45 px-3 py-2 font-mono text-[11.5px] leading-[1.6] whitespace-pre-wrap [overflow-wrap:anywhere]">
      {lines.map((line, i) => (
        <span key={i} className="block">
          {colorizeJsonLine(line)}
        </span>
      ))}
      {truncatedLines && (
        <span className="mt-1 block text-[11px] text-muted-foreground">
          … JSON 较长，已截断前 300 行（点击右上角复制完整文本）
        </span>
      )}
    </pre>
  )
}

const JSON_TOKEN_RE = /("(?:\\.|[^"\\])*"(?=\s*:))|("(?:\\.|[^"\\])*")|(\b(?:true|false|null)\b)|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g

function colorizeJsonLine(line: string): ReactNode {
  const parts: ReactNode[] = []
  let lastIdx = 0
  let match: RegExpExecArray | null
  JSON_TOKEN_RE.lastIndex = 0
  let key = 0
  while ((match = JSON_TOKEN_RE.exec(line)) !== null) {
    if (match.index > lastIdx) {
      parts.push(line.slice(lastIdx, match.index))
    }
    const [full, propKey, strVal, kwVal, numVal] = match
    if (propKey) {
      parts.push(
        <span key={key++} className="text-sky-700 dark:text-sky-300">
          {propKey}
        </span>,
      )
    } else if (strVal) {
      parts.push(
        <span key={key++} className="text-emerald-700 dark:text-emerald-300">
          {strVal}
        </span>,
      )
    } else if (kwVal) {
      parts.push(
        <span key={key++} className="text-amber-700 dark:text-amber-300">
          {kwVal}
        </span>,
      )
    } else if (numVal) {
      parts.push(
        <span key={key++} className="text-violet-700 dark:text-violet-300">
          {numVal}
        </span>,
      )
    } else {
      parts.push(full)
    }
    lastIdx = match.index + full.length
  }
  if (lastIdx < line.length) {
    parts.push(line.slice(lastIdx))
  }
  return parts.length > 0 ? parts : line || ' '
}

export const ToolResultPanel = memo(function ToolResultPanel({
  toolName,
  rawArgs,
  argsText,
  rawOutput,
  details,
  pending = false,
  isError = false,
  onOpenMachine,
  onOpenFile,
}: ToolResultPanelProps) {
  const [viewMode, setViewMode] = useState<'formatted' | 'json'>('formatted')
  const [copied, setCopied] = useState(false)

  const parsedArgs = useMemo(
    () => parseToolArgsData(rawArgs, argsText, toolName),
    [rawArgs, argsText, toolName],
  )
  const parsedOutput = useMemo(
    () => parseToolOutputData(rawOutput, details, toolName),
    [rawOutput, details, toolName],
  )

  const commandInput = useMemo(() => {
    const p = parsedArgs.displayParams
    if (!p) return undefined
    if (typeof p.command === 'string' && p.command.trim()) return p.command
    if (typeof p.input === 'string' && p.input.trim()) return p.input
    if (typeof p.signal === 'string' && p.signal.trim()) return `[信号: ${p.signal}]`
    return undefined
  }, [parsedArgs.displayParams])

  const terminalPayload = parsedOutput.envelope ? parsedOutput.envelope.data : parsedOutput.json
  const isTerminalCard = isTerminalOutputData(terminalPayload, parsedArgs.commandId)

  const machineCode = useMemo(() => {
    const argMachine = parsedArgs.displayParams?.machine_code
    if (typeof argMachine === 'string' && argMachine.trim()) return argMachine.trim()
    const rootArgMachine = parsedArgs.parsed?.machine_code
    if (typeof rootArgMachine === 'string' && rootArgMachine.trim()) return rootArgMachine.trim()
    if (terminalPayload && typeof terminalPayload === 'object' && !Array.isArray(terminalPayload)) {
      const m = (terminalPayload as Record<string, unknown>).machine_code
      if (typeof m === 'string' && m.trim()) return m.trim()
    }
    if (details) {
      const dm = details.machine_code
      if (typeof dm === 'string' && dm.trim()) return dm.trim()
      const nested = details.data
      if (nested && typeof nested === 'object' && !Array.isArray(nested)) {
        const nm = (nested as Record<string, unknown>).machine_code
        if (typeof nm === 'string' && nm.trim()) return nm.trim()
      }
    }
    return undefined
  }, [parsedArgs.displayParams, parsedArgs.parsed, terminalPayload, details])

  const ctx: ToolVisualContext = useMemo(
    () => ({
      toolName,
      commandId: parsedArgs.commandId,
      commandInput,
      machineCode,
      isError: isError || parsedOutput.envelope?.ok === false,
      pending,
      onOpenMachine,
      onOpenFile,
    }),
    [
      toolName,
      parsedArgs.commandId,
      commandInput,
      machineCode,
      isError,
      parsedOutput.envelope?.ok,
      pending,
      onOpenMachine,
      onOpenFile,
    ],
  )

  const summary = useMemo(() => summarizeToolResult(parsedOutput, ctx), [parsedOutput, ctx])
  const canToggleJson = Boolean(parsedOutput.hasJson || parsedArgs.parsed)

  const prettyOutputJson = useMemo(() => {
    if (viewMode !== 'json') return ''
    if (parsedOutput.json !== null) {
      return formatPrettyJson(parsedOutput.json)
    }
    if (details && Object.keys(details).length > 0) {
      return formatPrettyJson(details)
    }
    return formatPrettyJson(null, parsedOutput.rawText)
  }, [viewMode, parsedOutput.json, parsedOutput.rawText, details])

  const handleCopy = async () => {
    const content =
      viewMode === 'json' || parsedOutput.json !== null
        ? formatPrettyJson(parsedOutput.json ?? details ?? null, parsedOutput.rawText || parsedArgs.rawText)
        : parsedOutput.rawText || parsedArgs.rawText
    if (!content) return
    try {
      await copyTextToClipboard(content)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1500)
    } catch {
      // ignore clipboard errors quietly
    }
  }

  const specializedView = useMemo(() => {
    if (viewMode !== 'formatted' || parsedOutput.json === null) return null
    return renderSpecializedToolView(parsedOutput, ctx)
  }, [viewMode, parsedOutput, ctx])

  if (isTerminalCard) {
    return (
      <CodexTerminalCard
        commandId={parsedArgs.commandId}
        commandInput={commandInput}
        parsedArgs={parsedArgs}
        parsedOutput={parsedOutput}
        details={details}
        pending={pending}
        isError={isError}
        onOpenMachine={onOpenMachine}
        renderJson={(text) => <HighlightedJson text={text} />}
      />
    )
  }

  const effectiveError = ctx.isError

  return (
    <div
      data-testid="tool-result-panel"
      className={cn(
        'mt-1.5 overflow-hidden rounded-xl border bg-card/75 shadow-[var(--shadow-card)]',
        effectiveError ? 'border-destructive/30' : 'border-border/80',
      )}
    >
      {/* 顶栏：自然语言状态摘要 + 视图切换（视图/JSON） + 复制 */}
      <div className="flex h-8 items-center justify-between gap-2 border-b border-border/60 bg-muted/30 px-2.5">
        <div className="flex min-w-0 items-center gap-1.5">
          {pending ? (
            <LoaderCircle className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
          ) : effectiveError ? (
            <AlertCircle className="size-3.5 shrink-0 text-destructive" />
          ) : (
            <CheckCircle2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
          )}
          <span
            title={summary}
            className={cn(
              'truncate text-[11.5px] font-medium',
              effectiveError ? 'text-destructive' : 'text-foreground/80',
            )}
          >
            {summary}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {canToggleJson && (
            <div
              role="tablist"
              aria-label="切换工具结果展示模式"
              className="inline-flex items-center rounded-md border border-border/70 bg-background/75 p-0.5 text-[10.5px]"
            >
              <button
                type="button"
                role="tab"
                aria-selected={viewMode === 'formatted'}
                data-testid="tool-view-formatted"
                onClick={() => setViewMode('formatted')}
                className={cn(
                  'inline-flex cursor-pointer items-center gap-1 rounded-xs px-1.5 py-0.5 transition-colors',
                  viewMode === 'formatted'
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <LayoutList className="size-3" />
                <span>视图</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={viewMode === 'json'}
                data-testid="tool-view-json"
                onClick={() => setViewMode('json')}
                className={cn(
                  'inline-flex cursor-pointer items-center gap-1 rounded-xs px-1.5 py-0.5 transition-colors',
                  viewMode === 'json'
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <Code2 className="size-3" />
                <span>JSON</span>
              </button>
            </div>
          )}

          {(parsedOutput.rawText || parsedArgs.rawText) && (
            <button
              type="button"
              onClick={() => void handleCopy()}
              title={copied ? '已复制' : '复制内容'}
              aria-label="复制工具内容"
              className="inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/80 hover:text-foreground"
            >
              {copied ? (
                <Check className="size-3.5 text-emerald-600 dark:text-emerald-400" />
              ) : (
                <Copy className="size-3.5" />
              )}
            </button>
          )}
        </div>
      </div>

      {/* 主体内容区 */}
      <div className="flex flex-col gap-2.5 p-3">
        {viewMode === 'json' ? (
          <>
            {parsedArgs.rawText && (
              <div className="flex flex-col gap-1">
                <div className="text-[11px] font-medium text-muted-foreground">调用参数</div>
                <HighlightedJson text={parsedArgs.rawText} />
              </div>
            )}
            {prettyOutputJson ? (
              <div className="flex flex-col gap-1">
                {parsedArgs.rawText && (
                  <div className="text-[11px] font-medium text-muted-foreground">输出结果</div>
                )}
                <HighlightedJson text={prettyOutputJson} />
              </div>
            ) : pending ? (
              <div className="text-xs text-muted-foreground">正在执行，等待工具返回结果…</div>
            ) : null}
          </>
        ) : (
          <>
            <ToolArgsView args={parsedArgs} onOpenMachine={onOpenMachine} />

            {parsedOutput.json !== null ? (
              specializedView ?? (
                <GenericStructuredView output={parsedOutput} ctx={ctx} headerSummary={summary} />
              )
            ) : parsedOutput.truncatedJson ? (
              <div className="flex flex-col gap-1.5">
                <HighlightedJson text={formatPrettyJson(null, parsedOutput.rawText)} />
                <p className="text-[11px] text-muted-foreground">
                  返回内容较长，预览已截取前部结构
                </p>
              </div>
            ) : parsedOutput.rawText ? (
              <div
                className={cn(
                  'max-h-64 overflow-auto whitespace-pre-wrap text-[12.5px] leading-[1.65] [overflow-wrap:anywhere]',
                  effectiveError
                    ? 'rounded-lg border border-destructive/25 bg-destructive/[0.04] px-3 py-2 text-destructive'
                    : 'text-foreground/88',
                )}
              >
                {parsedOutput.rawText}
              </div>
            ) : pending ? (
              <div className="text-xs text-muted-foreground">正在执行，等待工具返回结果…</div>
            ) : null}
          </>
        )}
      </div>
    </div>
  )
})
