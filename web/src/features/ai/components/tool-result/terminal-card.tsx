import { useState, type ReactNode } from 'react'
import { Check, Code2, Copy, LoaderCircle, Monitor, Terminal, X } from 'lucide-react'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { formatPrettyJson } from './parse'
import { isPlainObject, type ParsedToolArgs, type ParsedToolOutput } from './types'

const TERMINAL_COMMAND_IDS = new Set([
  'machine.exec',
  'machine.terminal_exec',
  'machine.terminal_open',
  'machine.terminal_send',
  'machine.terminal_read',
])

export function isTerminalCommandId(commandId?: string): boolean {
  return Boolean(commandId && TERMINAL_COMMAND_IDS.has(commandId))
}

export function isTerminalOutputData(data: unknown, commandId?: string): boolean {
  if (isTerminalCommandId(commandId)) return true
  if (!isPlainObject(data)) return false
  return (
    'return_code' in data ||
    'exit_code' in data ||
    'stdout' in data ||
    'initial_output' in data ||
    ('output' in data && ('next_cursor' in data || 'session_id' in data))
  )
}

function formatShellTitle(shell?: string, commandId?: string): string {
  const s = (shell || '').trim().toLowerCase()
  if (s === 'powershell' || s === 'pwsh') return 'PowerShell'
  if (s === 'cmd') return 'CMD'
  if (s === 'bash') return 'Bash'
  if (s === 'zsh') return 'Zsh'
  if (s === 'sh') return 'sh'
  if (shell && shell.trim()) return shell.trim()
  if (commandId === 'machine.terminal_open') return 'Shell · 新建终端'
  return 'Shell'
}

export function CodexTerminalCard({
  commandId,
  commandInput,
  parsedArgs,
  parsedOutput,
  details,
  pending,
  isError,
  onOpenMachine,
  renderJson,
}: {
  commandId?: string
  commandInput?: string
  parsedArgs: ParsedToolArgs
  parsedOutput: ParsedToolOutput
  details?: Record<string, unknown>
  pending: boolean
  isError: boolean
  onOpenMachine?: (machineCode: string) => void
  renderJson: (text: string) => ReactNode
}) {
  const [showJson, setShowJson] = useState(false)
  const [copiedCmd, setCopiedCmd] = useState(false)
  const [copiedOutput, setCopiedOutput] = useState(false)

  const rawPayload = parsedOutput.envelope ? parsedOutput.envelope.data : parsedOutput.json
  const data = isPlainObject(rawPayload) ? rawPayload : {}

  const returnCode =
    typeof data.return_code === 'number'
      ? data.return_code
      : typeof data.exit_code === 'number'
        ? data.exit_code
        : undefined
  const completed = typeof data.completed === 'boolean' ? data.completed : undefined
  const timedOut = data.timed_out === true
  const killed = data.killed === true
  const exited = data.exited === true
  const truncated = data.truncated === true
  const shell =
    (typeof data.shell === 'string' && data.shell) ||
    (typeof parsedArgs.displayParams?.shell === 'string' && parsedArgs.displayParams.shell) ||
    ''
  const cwd =
    (typeof data.cwd === 'string' && data.cwd) ||
    (typeof parsedArgs.displayParams?.cwd === 'string' && parsedArgs.displayParams.cwd) ||
    ''
  const machineCode =
    (typeof data.machine_code === 'string' && data.machine_code) ||
    (typeof parsedArgs.displayParams?.machine_code === 'string' &&
      parsedArgs.displayParams.machine_code) ||
    ''

  const stdout =
    typeof data.stdout === 'string'
      ? data.stdout
      : typeof data.output === 'string'
        ? data.output
        : typeof data.initial_output === 'string'
          ? data.initial_output
          : !parsedOutput.hasJson && parsedOutput.rawText
            ? parsedOutput.rawText
            : ''
  const stderr = typeof data.stderr === 'string' ? data.stderr : ''
  const errors = Array.isArray(data.errors)
    ? data.errors.filter((x): x is string => typeof x === 'string' && Boolean(x.trim()))
    : []
  const envelopeErr = parsedOutput.envelope?.error || ''
  const hint = typeof data.hint === 'string' ? data.hint.trim() : ''

  const errorText = [stderr, ...errors, !stdout && envelopeErr ? envelopeErr : '']
    .map((s) => s.trim())
    .filter(Boolean)
    .join('\n')

  const promptText = commandInput?.trim() || ''
  const isInteractiveWait = !pending && completed === false && !exited
  const failed =
    !pending &&
    (isError ||
      killed ||
      (returnCode !== undefined && returnCode !== 0) ||
      (completed === true && data.succeeded === false) ||
      parsedOutput.envelope?.ok === false)

  const canToggleJson = Boolean(parsedOutput.hasJson || parsedArgs.parsed)

  const handleCopyCommand = async () => {
    if (!promptText) return
    try {
      await copyTextToClipboard(promptText)
      setCopiedCmd(true)
      window.setTimeout(() => setCopiedCmd(false), 1500)
    } catch {
      // ignore clipboard errors quietly
    }
  }

  const handleCopyOutput = async () => {
    const text = showJson
      ? formatPrettyJson(parsedOutput.json ?? details ?? null, parsedOutput.rawText || parsedArgs.rawText)
      : [stdout, errorText].filter(Boolean).join('\n\n') || promptText
    if (!text) return
    try {
      await copyTextToClipboard(text)
      setCopiedOutput(true)
      window.setTimeout(() => setCopiedOutput(false), 1500)
    } catch {
      // ignore clipboard errors quietly
    }
  }

  return (
    <div
      data-testid="tool-result-panel"
      data-tool-style="terminal"
      className={cn(
        'group/term mt-1.5 overflow-hidden rounded-xl border bg-muted/55 text-foreground shadow-[var(--shadow-card)] dark:bg-[#222220]',
        failed ? 'border-destructive/30' : 'border-border/85 dark:border-white/[0.09]',
      )}
    >
      {/* 极简顶栏：左侧 Shell 标识，右侧悬停显现机器快捷入口 / JSON 切换 / 复制 */}
      <div className="flex items-center justify-between gap-2 px-3.5 pt-2.5 pb-1">
        <span className="text-[12px] font-normal text-muted-foreground">
          {formatShellTitle(shell, commandId)}
        </span>

        <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground/75 opacity-60 transition-opacity group-hover/term:opacity-100 focus-within:opacity-100">
          {machineCode && onOpenMachine && (
            <button
              type="button"
              onClick={() => onOpenMachine(machineCode)}
              title={`在右侧分栏打开测试机 ${machineCode}`}
              className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground/80 transition-colors hover:bg-background/70 hover:text-foreground"
            >
              <Monitor className="size-3 opacity-75" />
              <span>{machineCode}</span>
            </button>
          )}
          {canToggleJson && (
            <button
              type="button"
              data-testid={showJson ? 'tool-view-formatted' : 'tool-view-json'}
              onClick={() => setShowJson((v) => !v)}
              title={showJson ? '切回终端视图' : '查看原始 JSON'}
              className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground/80 transition-colors hover:bg-background/70 hover:text-foreground"
            >
              {showJson ? <Terminal className="size-3" /> : <Code2 className="size-3" />}
              <span>{showJson ? '终端' : 'JSON'}</span>
            </button>
          )}
          {(stdout || errorText || parsedArgs.rawText) && (
            <button
              type="button"
              onClick={() => void handleCopyOutput()}
              title={copiedOutput ? '已复制' : showJson ? '复制 JSON' : '复制输出'}
              aria-label={showJson ? '复制 JSON' : '复制终端输出'}
              className="inline-flex size-6 cursor-pointer items-center justify-center rounded text-muted-foreground/75 transition-colors hover:bg-background/70 hover:text-foreground"
            >
              {copiedOutput ? (
                <Check className="size-3.5 text-emerald-600 dark:text-emerald-400" />
              ) : (
                <Copy className="size-3.5" />
              )}
            </button>
          )}
        </div>
      </div>

      {/* 主体：上下独立自适应高度滚动区（短内容贴合显示，超限后独立滚动；上方命令区可一键复制） */}
      {showJson ? (
        <div className="flex flex-col gap-2 px-3.5 pt-1 pb-3">
          {parsedArgs.rawText && (
            <div className="flex flex-col gap-1">
              <div className="text-[11px] font-medium text-muted-foreground">调用参数</div>
              {renderJson(parsedArgs.rawText)}
            </div>
          )}
          <div className="flex flex-col gap-1">
            {parsedArgs.rawText && (
              <div className="text-[11px] font-medium text-muted-foreground">输出结果</div>
            )}
            {renderJson(
              formatPrettyJson(
                parsedOutput.json ?? details ?? null,
                parsedOutput.rawText,
              ),
            )}
          </div>
        </div>
      ) : (
        <>
          {promptText && (
            <div className="flex items-start border-b border-border/55 dark:border-white/[0.07]">
              <div
                data-testid="terminal-command-scroll"
                className="max-h-[4.75rem] min-w-0 flex-1 overflow-y-auto py-2 pl-3.5 pr-2 font-mono text-[12.5px] leading-[1.6]"
              >
                <div className="flex items-start gap-2 text-foreground/95">
                  <span className="select-none text-muted-foreground/70">$</span>
                  <span className="min-w-0 flex-1 whitespace-pre-wrap font-medium [overflow-wrap:anywhere]">
                    {promptText}
                  </span>
                </div>
              </div>
              <div className="shrink-0 pt-1.5 pr-3.5 pl-1">
                <button
                  type="button"
                  data-testid="terminal-copy-command"
                  onClick={() => void handleCopyCommand()}
                  title={copiedCmd ? '已复制命令' : '复制命令'}
                  aria-label="复制命令"
                  className="inline-flex size-6 cursor-pointer items-center justify-center rounded text-muted-foreground/80 transition-colors hover:bg-background/80 hover:text-foreground"
                >
                  {copiedCmd ? (
                    <Check className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <Copy className="size-3.5" />
                  )}
                </button>
              </div>
            </div>
          )}

          <div
            data-testid="terminal-output-scroll"
            className="max-h-56 overflow-y-auto px-3.5 py-2.5 font-mono text-[12.5px] leading-[1.65]"
          >
            {stdout.length > 0 && (
              <pre className="whitespace-pre-wrap text-foreground/82 [overflow-wrap:anywhere]">
                {stdout}
              </pre>
            )}

            {errorText.length > 0 && (
              <pre
                className={cn(
                  'whitespace-pre-wrap text-destructive/90 [overflow-wrap:anywhere]',
                  stdout.length > 0 && 'mt-2.5',
                )}
              >
                {errorText}
              </pre>
            )}

            {!stdout && !errorText && !pending && (
              <div className="font-sans text-[12px] text-muted-foreground/75">
                {commandId === 'machine.terminal_open'
                  ? '交互终端已就绪'
                  : '（无输出）'}
              </div>
            )}

            {hint && (
              <div className="mt-2.5 font-sans text-[11.5px] text-muted-foreground/80 [overflow-wrap:anywhere]">
                {hint}
              </div>
            )}
          </div>

          {/* Codex 风格极简底栏：左下角静默目录/截断提示，右下角「✓ 成功 / ✕ 失败」状态 */}
          <div className="flex items-center justify-between gap-3 px-3.5 pt-1 pb-2.5 text-[12px]">
            <div className="flex min-w-0 items-center gap-2 text-[11px] text-muted-foreground/65">
              {cwd && (
                <span className="truncate font-mono" title={cwd}>
                  {cwd}
                </span>
              )}
              {truncated && <span className="shrink-0 text-amber-600/85 dark:text-amber-400/85">已截断</span>}
            </div>

            <div className="shrink-0">
              {pending ? (
                <span className="inline-flex items-center gap-1.5 text-muted-foreground/85">
                  <LoaderCircle className="size-3.5 animate-spin" />
                  <span>运行中</span>
                </span>
              ) : isInteractiveWait ? (
                <span className="inline-flex items-center gap-1 text-muted-foreground/85">
                  <span>{timedOut ? '等待超时 · 会话存活' : '等待交互'}</span>
                </span>
              ) : failed ? (
                <span className="inline-flex items-center gap-1 text-destructive">
                  <X className="size-3.5" />
                  <span>
                    {returnCode !== undefined && returnCode !== 0
                      ? `失败 (${returnCode})`
                      : '失败'}
                  </span>
                </span>
              ) : exited ? (
                <span className="inline-flex items-center gap-1 text-muted-foreground/80">
                  <Check className="size-3.5" />
                  <span>会话已退出</span>
                </span>
              ) : (
                <span className="inline-flex items-center gap-1 text-muted-foreground/85">
                  <Check className="size-3.5" />
                  <span>成功</span>
                </span>
              )}
            </div>
          </div>
        </>
      )}
    </div>
  )
}
