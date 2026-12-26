import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Terminal as XTerm } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import { Eraser, Plus, RefreshCw, Square, Terminal, X } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { cn } from '@/lib/utils'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { ConsoleTabStatus, TerminalBackendMode } from './console-tabs-context'
import { machineDisplayName } from './machine-utils'

export interface MachineTerminalViewProps {
  machineCode: string
  machineLabel?: string
  osType?: string
  initialShell?: string
  initialCwd?: string
  active?: boolean
  compact?: boolean
  onStatusChange?: (meta: {
    label?: string
    status: ConsoleTabStatus
    terminalMode?: TerminalBackendMode
    shell?: string
  }) => void
  onOpenNewTerminal?: () => void
  onClose?: () => void
}

type ConnState = 'connecting' | 'ready' | 'exited' | 'error'

interface ShellOption {
  value: string
  label: string
}

const WINDOWS_SHELLS: ShellOption[] = [
  { value: 'powershell', label: 'PowerShell' },
  { value: 'cmd', label: 'CMD' },
  { value: 'pwsh', label: 'PowerShell Core' },
]

const LINUX_SHELLS: ShellOption[] = [
  { value: 'bash', label: 'Bash' },
  { value: 'sh', label: 'sh' },
]

function isLinuxOs(osType?: string): boolean {
  return (osType || '').toLowerCase().includes('linux')
}

function resolveDefaultShell(osType?: string, initialShell?: string): string {
  const s = (initialShell || '').trim().toLowerCase()
  if (s && s !== 'auto') return s
  return isLinuxOs(osType) ? 'bash' : 'powershell'
}

function buildWsUrl(proxyPath: string): string {
  if (/^wss?:\/\//i.test(proxyPath)) return proxyPath
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
  const normalized = proxyPath.startsWith('/') ? proxyPath : `/${proxyPath}`
  return `${proto}//${window.location.host}${normalized}`
}

function modeBadgeLabel(mode?: TerminalBackendMode): string {
  switch (mode) {
    case 'conpty':
      return 'ConPTY'
    case 'pty':
      return 'POSIX PTY'
    case 'pipe':
      return 'Win7 兼容'
    default:
      return ''
  }
}

function copyTextWithFallback(text: string) {
  if (navigator.clipboard?.writeText) {
    void navigator.clipboard.writeText(text).catch(() => {})
    return
  }
  try {
    const ta = document.createElement('textarea')
    ta.value = text
    ta.style.position = 'fixed'
    ta.style.left = '-9999px'
    document.body.appendChild(ta)
    ta.select()
    document.execCommand('copy')
    document.body.removeChild(ta)
  } catch {
    // ignore fallback copy errors
  }
}

export function MachineTerminalView({
  machineCode,
  machineLabel,
  osType,
  initialShell,
  initialCwd,
  active = true,
  compact = false,
  onStatusChange,
  onOpenNewTerminal,
  onClose,
}: MachineTerminalViewProps) {
  const { data: machine } = useQuery({
    queryKey: ['machine-detail-terminal', machineCode],
    queryFn: () => api.getMachine(machineCode),
    enabled: Boolean(machineCode) && !compact,
    staleTime: 15_000,
  })

  const effectiveOs = machine?.os_type || osType
  const displayName = machine ? machineDisplayName(machine) : machineLabel || machineCode
  const shellOptions = useMemo(
    () => (isLinuxOs(effectiveOs) ? LINUX_SHELLS : WINDOWS_SHELLS),
    [effectiveOs],
  )

  const [selectedShell, setSelectedShell] = useState<string>(() =>
    resolveDefaultShell(effectiveOs, initialShell),
  )
  const [connState, setConnState] = useState<ConnState>('connecting')
  const [errorMsg, setErrorMsg] = useState('')
  const [backendMode, setBackendMode] = useState<TerminalBackendMode | undefined>(undefined)
  const [resolvedCwd, setResolvedCwd] = useState<string>(initialCwd || '')
  const [connectNonce, setConnectNonce] = useState(0)

  const containerRef = useRef<HTMLDivElement | null>(null)
  const termRef = useRef<XTerm | null>(null)
  const fitAddonRef = useRef<FitAddon | null>(null)
  const wsRef = useRef<WebSocket | null>(null)
  const sessionIdRef = useRef<string>('')
  const lastSizeRef = useRef<{ cols: number; rows: number }>({ cols: 0, rows: 0 })
  const activeRef = useRef<boolean>(active)
  const onStatusChangeRef = useRef(onStatusChange)

  useEffect(() => {
    activeRef.current = active
  }, [active])

  useEffect(() => {
    onStatusChangeRef.current = onStatusChange
  }, [onStatusChange])

  // 当异步拉回机器 OS 类型后，若用户尚未指定兼容 Shell，自动对齐 Linux/Windows 默认 Shell
  useEffect(() => {
    if (!effectiveOs) return
    const valid = shellOptions.some((o) => o.value === selectedShell)
    if (!valid) {
      setSelectedShell(shellOptions[0].value)
    }
  }, [effectiveOs, shellOptions, selectedShell])

  // 向上同步顶部标签状态（绿点 / 红点 / 名称 / 模式）
  useEffect(() => {
    if (!onStatusChangeRef.current) return
    const tabStatus: ConsoleTabStatus =
      connState === 'ready' ? 'ready' : connState === 'connecting' ? 'connecting' : 'error'
    onStatusChangeRef.current({
      label: displayName,
      status: tabStatus,
      terminalMode: backendMode,
      shell: selectedShell,
    })
  }, [displayName, connState, backendMode, selectedShell])

  const sendResizeIfChanged = useCallback((force = false) => {
    const term = termRef.current
    const fit = fitAddonRef.current
    const el = containerRef.current
    if (!term || !fit || !el) return
    if (el.clientWidth < 20 || el.clientHeight < 20) return
    try {
      fit.fit()
    } catch {
      return
    }
    const cols = Math.max(20, Math.min(500, term.cols))
    const rows = Math.max(5, Math.min(200, term.rows))
    if (!force && lastSizeRef.current.cols === cols && lastSizeRef.current.rows === rows) {
      return
    }
    lastSizeRef.current = { cols, rows }
    const ws = wsRef.current
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: 'resize', cols, rows }))
    }
  }, [])

  // 1. 初始化 xterm.js 实例与 ResizeObserver（整生命周期常驻，切换标签页保活不丢历史输出）
  useEffect(() => {
    const container = containerRef.current
    if (!container) return

    const term = new XTerm({
      cursorBlink: true,
      cursorStyle: 'block',
      fontSize: compact ? 12 : 13.5,
      lineHeight: 1.25,
      fontFamily:
        "'Google Sans Code Variable', 'Cascadia Code', 'JetBrains Mono', 'Fira Code', Consolas, 'Sarasa Mono SC', 'Microsoft YaHei Mono', monospace",
      scrollback: 5000,
      convertEol: false,
      allowProposedApi: false,
      theme: {
        background: '#0d1117',
        foreground: '#e6edf3',
        cursor: '#58a6ff',
        cursorAccent: '#0d1117',
        selectionBackground: 'rgba(88, 166, 255, 0.32)',
        black: '#484f58',
        red: '#ff7b72',
        green: '#3fb950',
        yellow: '#d29922',
        blue: '#58a6ff',
        magenta: '#bc8cff',
        cyan: '#39c5cf',
        white: '#b1bac4',
        brightBlack: '#6e7681',
        brightRed: '#ffa198',
        brightGreen: '#56d364',
        brightYellow: '#e3b341',
        brightBlue: '#79c0ff',
        brightMagenta: '#d2a8ff',
        brightCyan: '#56d4dd',
        brightWhite: '#f0f6fc',
      },
    })

    const fitAddon = new FitAddon()
    term.loadAddon(fitAddon)
    term.open(container)
    termRef.current = term
    fitAddonRef.current = fitAddon

    // 常见复制/粘贴快捷键（有选中文本时 Ctrl+C 复制，无选中时透传中断信号）
    term.attachCustomKeyEventHandler((ev) => {
      if (ev.type !== 'keydown') return true
      const mod = ev.ctrlKey || ev.metaKey
      if (mod && ev.key.toLowerCase() === 'c' && (ev.shiftKey || term.hasSelection())) {
        const sel = term.getSelection()
        if (sel) {
          copyTextWithFallback(sel)
          term.clearSelection()
          return false
        }
      }
      if (mod && ev.key.toLowerCase() === 'v') {
        if (navigator.clipboard?.readText) {
          ev.preventDefault()
          void navigator.clipboard
            .readText()
            .then((text) => {
              if (text) term.paste(text)
            })
            .catch(() => {})
          return false
        }
      }
      return true
    })

    const encoder = new TextEncoder()
    const dataDisposable = term.onData((data) => {
      const ws = wsRef.current
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(encoder.encode(data))
      }
    })

    let rafId = 0
    const scheduleFit = () => {
      if (rafId) window.cancelAnimationFrame(rafId)
      rafId = window.requestAnimationFrame(() => {
        rafId = 0
        sendResizeIfChanged(false)
      })
    }

    const observer = new ResizeObserver(scheduleFit)
    observer.observe(container)
    scheduleFit()

    return () => {
      if (rafId) window.cancelAnimationFrame(rafId)
      observer.disconnect()
      dataDisposable.dispose()
      term.dispose()
      termRef.current = null
      fitAddonRef.current = null
    }
  }, [compact, sendResizeIfChanged])

  // 2. 标签切回激活时立即重新 fit 并聚焦键盘
  useEffect(() => {
    if (!active) return
    const raf = window.requestAnimationFrame(() => {
      sendResizeIfChanged(false)
      termRef.current?.focus()
    })
    return () => window.cancelAnimationFrame(raf)
  }, [active, sendResizeIfChanged])

  // 3. 建立/重连后端交互式终端 WebSocket 会话
  useEffect(() => {
    let cancelled = false
    const term = termRef.current

    const closeCurrentConnection = () => {
      const existingWs = wsRef.current
      wsRef.current = null
      if (existingWs) {
        existingWs.onopen = null
        existingWs.onmessage = null
        existingWs.onerror = null
        existingWs.onclose = null
        if (
          existingWs.readyState === WebSocket.OPEN ||
          existingWs.readyState === WebSocket.CONNECTING
        ) {
          existingWs.close()
        }
      }
      const prevSid = sessionIdRef.current
      sessionIdRef.current = ''
      if (prevSid) {
        void api.closeMachineTerminal(machineCode, prevSid).catch(() => {})
      }
    }

    closeCurrentConnection()
    setConnState('connecting')
    setErrorMsg('')
    setBackendMode(undefined)
    lastSizeRef.current = { cols: 0, rows: 0 }

    if (term) {
      term.reset()
      term.write(`\x1b[90m正在连接 ${displayName} (${selectedShell})...\x1b[0m\r\n`)
    }

    const connect = async () => {
      try {
        try {
          fitAddonRef.current?.fit()
        } catch {
          // ignore initial fit if hidden
        }
        const cols = Math.max(20, Math.min(500, termRef.current?.cols || 120))
        const rows = Math.max(5, Math.min(200, termRef.current?.rows || 36))
        const sess = await api.openMachineTerminal(machineCode, {
          shell: selectedShell,
          cwd: initialCwd || undefined,
          cols,
          rows,
        })
        if (cancelled) {
          void api.closeMachineTerminal(machineCode, sess.session_id).catch(() => {})
          return
        }
        sessionIdRef.current = sess.session_id
        const ws = new WebSocket(buildWsUrl(sess.proxy_url))
        ws.binaryType = 'arraybuffer'
        wsRef.current = ws

        let receivedReady = false
        let exitedExplicitly = false

        ws.onopen = () => {
          if (cancelled || wsRef.current !== ws) return
          if (termRef.current) {
            // 清掉"正在连接..."提示，交给真实终端首帧渲染
            termRef.current.reset()
          }
          sendResizeIfChanged(true)
        }

        ws.onmessage = (ev) => {
          if (cancelled || wsRef.current !== ws) return
          const t = termRef.current
          if (!t) return
          if (ev.data instanceof ArrayBuffer) {
            t.write(new Uint8Array(ev.data))
            return
          }
          if (typeof ev.data === 'string') {
            try {
              const msg = JSON.parse(ev.data) as {
                type?: string
                mode?: TerminalBackendMode
                shell?: string
                cwd?: string
                reason?: string
                message?: string
              }
              if (msg.type === 'ready') {
                receivedReady = true
                setConnState('ready')
                if (msg.mode) setBackendMode(msg.mode)
                if (msg.cwd) setResolvedCwd(msg.cwd)
                sendResizeIfChanged(true)
                if (activeRef.current) {
                  t.focus()
                }
              } else if (msg.type === 'exit') {
                exitedExplicitly = true
                setConnState('exited')
                t.write(
                  `\r\n\x1b[90m[${msg.reason || '终端进程已退出'} · 点击右上角「重连」可重新开启]\x1b[0m\r\n`,
                )
              } else if (msg.type === 'error') {
                exitedExplicitly = true
                const errText = msg.message || '远程终端启动失败'
                setConnState('error')
                setErrorMsg(errText)
                t.write(`\r\n\x1b[31m[终端错误] ${errText}\x1b[0m\r\n`)
              }
            } catch {
              t.write(ev.data)
            }
          }
        }

        ws.onerror = () => {
          if (cancelled || wsRef.current !== ws) return
          setConnState('error')
          setErrorMsg('终端 WebSocket 通道异常断开')
        }

        ws.onclose = () => {
          if (cancelled || wsRef.current !== ws) return
          if (exitedExplicitly) return
          if (receivedReady) {
            setConnState('exited')
            termRef.current?.write(
              '\r\n\x1b[90m[连接已关闭 · 点击右上角「重连」可恢复终端]\x1b[0m\r\n',
            )
          } else {
            setConnState('error')
            setErrorMsg('无法与目标机 PZAgent 建立交互终端连接（请确认 PZAgent 版本 ≥ 1.3.0）')
            termRef.current?.write(
              '\r\n\x1b[31m[连接失败] 无法建立交互终端 WebSocket，请确认目标机 PZAgent 已更新至 1.3.0+。\x1b[0m\r\n',
            )
          }
        }
      } catch (err) {
        if (cancelled) return
        const msg = err instanceof Error ? err.message : '打开交互式终端失败'
        setConnState('error')
        setErrorMsg(msg)
        termRef.current?.write(`\r\n\x1b[31m[启动失败] ${msg}\x1b[0m\r\n`)
      }
    }

    void connect()

    return () => {
      cancelled = true
      closeCurrentConnection()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machineCode, selectedShell, initialCwd, connectNonce])

  const sendCtrlC = () => {
    const ws = wsRef.current
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      toast.info('当前终端未连接')
      return
    }
    ws.send(JSON.stringify({ type: 'signal', signal: 'ctrl_c' }))
    termRef.current?.focus()
  }

  const clearTerminal = () => {
    termRef.current?.clear()
    termRef.current?.focus()
  }

  const reconnect = () => {
    setConnectNonce((n) => n + 1)
  }

  const statusBadge =
    connState === 'ready'
      ? { text: '已连接', cls: 'border-emerald-500/30 bg-emerald-500/15 text-emerald-300' }
      : connState === 'connecting'
        ? { text: '连接中…', cls: 'border-sky-500/30 bg-sky-500/15 text-sky-300' }
        : connState === 'exited'
          ? { text: '已退出', cls: 'border-amber-500/30 bg-amber-500/15 text-amber-300' }
          : { text: '连接异常', cls: 'border-rose-500/30 bg-rose-500/15 text-rose-300' }

  const modeText = modeBadgeLabel(backendMode)

  return (
    <div
      data-testid={`machine-terminal-view-${machineCode}`}
      className={cn(
        'flex min-h-0 flex-1 flex-col overflow-hidden bg-[#0d1117] text-zinc-100',
        compact && 'rounded-md border border-zinc-800',
      )}
    >
      {/* 顶部控制栏 */}
      <header
        className={cn(
          'flex shrink-0 items-center justify-between gap-2 border-b border-zinc-800 bg-zinc-900/95 px-3',
          compact ? 'h-9 px-2' : 'h-11',
        )}
      >
        <div className="flex min-w-0 items-center gap-2">
          <Terminal className="size-3.5 shrink-0 text-emerald-400" />
          {!compact && <span className="truncate text-xs font-medium text-zinc-100">{displayName}</span>}
          <Badge
            variant="outline"
            data-testid="terminal-status-badge"
            className={cn('h-5 shrink-0 px-1.5 text-[10px] font-normal', statusBadge.cls)}
          >
            {statusBadge.text}
          </Badge>
          {modeText && (
            <Badge
              variant="outline"
              data-testid="terminal-mode-badge"
              className="h-5 shrink-0 border-zinc-700 bg-zinc-800/80 px-1.5 font-mono text-[10px] font-normal text-zinc-300"
            >
              {modeText}
            </Badge>
          )}
          {!compact && resolvedCwd && (
            <span
              title={resolvedCwd}
              className="hidden max-w-xs truncate font-mono text-[11px] text-zinc-400 xl:inline"
            >
              {resolvedCwd}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <Select value={selectedShell} onValueChange={setSelectedShell}>
            <SelectTrigger
              data-testid="terminal-shell-select"
              aria-label="选择终端 Shell"
              className={cn(
                'border-zinc-700 bg-zinc-800/90 font-mono text-xs text-zinc-100 focus:ring-zinc-600',
                compact ? 'h-6 w-28 px-2 text-[11px]' : 'h-7 w-32 px-2',
              )}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {shellOptions.map((opt) => (
                <SelectItem key={opt.value} value={opt.value} className="font-mono text-xs">
                  {opt.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-testid="terminal-ctrlc-btn"
            title="发送 Ctrl+C 中断信号"
            onClick={sendCtrlC}
            disabled={connState !== 'ready'}
            className={cn(
              'gap-1 text-zinc-300 hover:bg-zinc-800 hover:text-white',
              compact ? 'h-6 px-1.5 text-[11px]' : 'h-7 px-2 text-xs',
            )}
          >
            <Square className="size-3 text-amber-400" />
            {!compact && 'Ctrl+C'}
          </Button>

          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-testid="terminal-clear-btn"
            title="清空屏幕缓冲"
            onClick={clearTerminal}
            className={cn(
              'gap-1 text-zinc-300 hover:bg-zinc-800 hover:text-white',
              compact ? 'h-6 px-1.5 text-[11px]' : 'h-7 px-2 text-xs',
            )}
          >
            <Eraser className="size-3" />
            {!compact && '清屏'}
          </Button>

          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-testid="terminal-reconnect-btn"
            title="重新建立终端会话"
            onClick={reconnect}
            className={cn(
              'gap-1 text-zinc-300 hover:bg-zinc-800 hover:text-white',
              compact ? 'h-6 px-1.5 text-[11px]' : 'h-7 px-2 text-xs',
            )}
          >
            <RefreshCw className={cn('size-3', connState === 'connecting' && 'animate-spin')} />
            {!compact && '重连'}
          </Button>

          {!compact && onOpenNewTerminal && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-testid="terminal-new-btn"
              title="在同一台机器新开一个独立终端标签页"
              onClick={onOpenNewTerminal}
              className="h-7 gap-1 px-2 text-xs text-zinc-300 hover:bg-zinc-800 hover:text-white"
            >
              <Plus className="size-3.5" />
              新开终端
            </Button>
          )}

          {!compact && onClose && (
            <Button
              type="button"
              size="icon"
              variant="ghost"
              title="关闭终端标签页"
              onClick={onClose}
              className="size-7 text-zinc-400 hover:bg-zinc-800 hover:text-white"
            >
              <X className="size-3.5" />
            </Button>
          )}
        </div>
      </header>

      {/* 错误提示条 */}
      {errorMsg && connState === 'error' && (
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-rose-500/25 bg-rose-950/50 px-3 py-1.5 text-xs text-rose-200">
          <span className="truncate">{errorMsg}</span>
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={reconnect}
            className="h-6 shrink-0 border-rose-500/40 bg-rose-950/60 px-2 text-[11px] text-rose-100 hover:bg-rose-900"
          >
            重试
          </Button>
        </div>
      )}

      {/* xterm.js 画布容器 */}
      <div
        className="relative min-h-0 flex-1 overflow-hidden px-2.5 py-2"
        onClick={() => {
          if (!termRef.current?.hasSelection()) {
            termRef.current?.focus()
          }
        }}
      >
        <div ref={containerRef} className="h-full w-full" />
      </div>
    </div>
  )
}
