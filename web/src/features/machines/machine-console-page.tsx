import { useCallback, useEffect, useRef, useState, type SyntheticEvent } from 'react'
import { useParams } from 'react-router-dom'
import { useMutation, useQuery } from '@tanstack/react-query'
import {
  ClipboardPaste,
  ExternalLink,
  Eye,
  FolderOpen,
  Keyboard,
  Lock,
  Maximize2,
  Minimize2,
  Monitor,
  PanelLeftClose,
  PanelLeftOpen,
  Power,
  PowerOff,
  RefreshCw,
  RotateCw,
  Terminal,
  Unlock,
} from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { cn } from '@/lib/utils'
import type { MachineConsoleSession } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { StatusBadge } from '@/shared/status-badge'
import { AgentVncCanvas, type AgentVncCanvasHandle } from './agent-vnc-canvas'
import { MachineFilesPanel } from './machine-files-panel'
import { MachineTerminalView } from './machine-terminal-view'
import type { ConsoleTabStatus } from './console-tabs-context'
import { isHCIManaged, machineDisplayName, machinePrimaryStatusKey } from './machine-utils'

type ConsoleRoWindow = Window & {
  __TESTX_CONSOLE_RO_MAP__?: Record<string, boolean>
}

function setSharedConsoleReadOnly(sessionId: string, value: boolean | null) {
  if (!sessionId || typeof window === 'undefined') return
  const w = window as ConsoleRoWindow
  if (value === null) {
    if (w.__TESTX_CONSOLE_RO_MAP__) {
      delete w.__TESTX_CONSOLE_RO_MAP__[sessionId]
    }
    return
  }
  if (!w.__TESTX_CONSOLE_RO_MAP__) {
    w.__TESTX_CONSOLE_RO_MAP__ = {}
  }
  w.__TESTX_CONSOLE_RO_MAP__[sessionId] = value
}

function blockConsoleEvent(event: SyntheticEvent) {
  event.preventDefault()
  event.stopPropagation()
}

export interface MachineConsoleViewProps {
  machineCode: string
  embedded?: boolean
  active?: boolean
  /** 默认以观摩只读模式打开远程桌面（如智测对话右侧预览场景），用户仍可手动点击「解锁接管」切换交互模式 */
  defaultReadOnly?: boolean
  /** 自动检测机器是否具备图形屏幕：无图形屏幕（screen_available === false）时直接展示交互终端与左侧文件面板 */
  autoDetectScreen?: boolean
  onStatusChange?: (meta: {
    label?: string
    status?: ConsoleTabStatus
    channel?: 'hci' | 'agent'
    readOnly?: boolean
  }) => void
  onPreviewFile?: (path: string, name: string, size?: number) => void
  onClose?: () => void
}

export function MachineConsoleView({
  machineCode,
  embedded = false,
  active = true,
  defaultReadOnly = false,
  autoDetectScreen = false,
  onStatusChange,
  onPreviewFile,
  onClose,
}: MachineConsoleViewProps) {
  const { can } = useAuth()
  const canPowerOn = can('post/api/v1/machines/{machine_code}/power-on')
  const canPowerOff = can('post/api/v1/machines/{machine_code}/power-off')
  const canReboot = can('post/api/v1/machines/{machine_code}/reboot')
  const canFiles = can('get/api/v1/machines/{machine_code}/files/list')
  const canDebug =
    can('post/api/v1/machines/{machine_code}/terminal') ||
    can('post/api/v1/machines/{machine_code}/debug/commands')

  const [session, setSession] = useState<MachineConsoleSession | null>(null)
  const [channelPref, setChannelPref] = useState<'auto' | 'hci' | 'agent'>('auto')
  const [readOnly, setReadOnly] = useState(() => Boolean(defaultReadOnly))
  const [scaleViewport, setScaleViewport] = useState(true)
  const [clipboardOpen, setClipboardOpen] = useState(false)
  const [clipboardText, setClipboardText] = useState('')
  const [errorMsg, setErrorMsg] = useState('')
  const [connecting, setConnecting] = useState(true)
  const [vncConnState, setVncConnState] = useState<'connecting' | 'connected' | 'disconnected'>('connecting')
  const [refreshingDisplay, setRefreshingDisplay] = useState(false)
  const [sidebarOpen, setSidebarOpen] = useState(false)

  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const vncRef = useRef<AgentVncCanvasHandle | null>(null)
  const sessionIdRef = useRef<string>('')
  const readOnlyRef = useRef<boolean>(Boolean(defaultReadOnly))
  const userOverrodeReadOnlyRef = useRef<boolean>(false)
  const blankDetectedRef = useRef<boolean>(false)
  const autoWakeDoneRef = useRef<boolean>(false)
  const passiveRefreshDoneRef = useRef<boolean>(false)

  useEffect(() => {
    readOnlyRef.current = readOnly
  }, [readOnly])

  const syncIframeReadOnly = useCallback((nextReadOnly: boolean, sid?: string) => {
    const activeSid = sid || sessionIdRef.current
    if (activeSid) {
      setSharedConsoleReadOnly(activeSid, nextReadOnly)
    }
    if (nextReadOnly && document.activeElement instanceof HTMLElement) {
      document.activeElement.blur()
    }
    try {
      iframeRef.current?.contentWindow?.postMessage(
        { type: 'testx_console_read_only', sessionId: activeSid || undefined, readOnly: nextReadOnly },
        window.location.origin,
      )
    } catch {
      // ignore
    }
    if (!nextReadOnly) {
      window.requestAnimationFrame(() => {
        try {
          iframeRef.current?.focus()
          iframeRef.current?.contentWindow?.focus()
          vncRef.current?.focus()
        } catch {
          // ignore
        }
      })
    }
  }, [])

  // 左侧抽屉标签状态（按需挂载交互式终端，避免仅看桌面时提前拉起 PTY）
  const [drawerTab, setDrawerTab] = useState<'files' | 'debug'>('files')
  const [drawerTerminalMounted, setDrawerTerminalMounted] = useState(false)

  const { data: machine, isLoading: machineLoading } = useQuery({
    queryKey: ['machine-detail-console', machineCode],
    queryFn: () => api.getMachine(machineCode),
    enabled: Boolean(machineCode),
    refetchInterval: 5000,
  })

  // 无图形屏幕机器（仅在启用 autoDetectScreen 时）跳过远程桌面，直接以交互终端 + 左侧文件面板模式运行
  const awaitingScreenCheck = autoDetectScreen && machineLoading && !machine
  const isHeadlessMode = autoDetectScreen && machine !== undefined && machine.screen_available === false

  const openConsole = useCallback(
    async (explicitChannel?: 'auto' | 'hci' | 'agent') => {
      if (!machineCode) return
      const targetChannel = explicitChannel ?? channelPref
      setConnecting(true)
      setVncConnState('connecting')
      setErrorMsg('')
      try {
        const prevSid = sessionIdRef.current
        const res = await api.openMachineConsole(machineCode, {
          auto_wake: true,
          channel: targetChannel,
        })
        if (prevSid && prevSid !== res.session_id) {
          setSharedConsoleReadOnly(prevSid, null)
          void api.closeMachineConsole(machineCode, prevSid).catch(() => {})
        }
        const effectiveReadOnly =
          defaultReadOnly && !userOverrodeReadOnlyRef.current
            ? true
            : userOverrodeReadOnlyRef.current
              ? readOnlyRef.current
              : res.read_only
        if (res.session_id) {
          setSharedConsoleReadOnly(res.session_id, effectiveReadOnly)
          if (effectiveReadOnly !== res.read_only) {
            void api.heartbeatMachineConsole(machineCode, res.session_id, effectiveReadOnly).catch(() => {})
          }
        }
        sessionIdRef.current = res.session_id || ''
        readOnlyRef.current = effectiveReadOnly
        blankDetectedRef.current = false
        autoWakeDoneRef.current = false
        passiveRefreshDoneRef.current = false
        setReadOnly(effectiveReadOnly)
        setSession(res)
      } catch (err) {
        setErrorMsg(err instanceof Error ? err.message : '打开控制台失败')
      } finally {
        setConnecting(false)
      }
    },
    [machineCode, channelPref, defaultReadOnly],
  )

  useEffect(() => {
    if (awaitingScreenCheck || isHeadlessMode) return
    void openConsole()
  }, [openConsole, awaitingScreenCheck, isHeadlessMode])

  // 若处于 waking（自动拉起关机 VM），每 4 秒轮询直到 ready
  useEffect(() => {
    if (isHeadlessMode || session?.status !== 'waking') return
    const timer = window.setInterval(() => {
      void openConsole()
    }, 4000)
    return () => window.clearInterval(timer)
  }, [isHeadlessMode, session?.status, openConsole])

  // 每 45 秒续约 120s 活跃保护锁，关闭页面时主动释放
  useEffect(() => {
    if (isHeadlessMode || !session?.session_id || session.status !== 'ready') return
    const sid = session.session_id
    const timer = window.setInterval(() => {
      void api.heartbeatMachineConsole(machineCode, sid, readOnly).catch(() => {})
    }, 45000)
    return () => {
      window.clearInterval(timer)
    }
  }, [isHeadlessMode, machineCode, session?.session_id, session?.status, readOnly])

  useEffect(() => {
    if (!session?.session_id) return
    syncIframeReadOnly(readOnly, session.session_id)
  }, [session?.session_id, readOnly, syncIframeReadOnly])

  // 监听超融合代理页黑屏检测通知：交互模式自动轻触唤醒休眠显示器，观摩只读模式仅执行被动全帧刷新
  useEffect(() => {
    const onMsg = (ev: MessageEvent) => {
      if (ev.origin !== window.location.origin || !ev.data || ev.data.type !== 'testx_console_blank_detected') {
        return
      }
      const sid = sessionIdRef.current
      if (!sid || (ev.data.sessionId && ev.data.sessionId !== sid)) return
      blankDetectedRef.current = true
      if (!readOnlyRef.current) {
        if (!autoWakeDoneRef.current) {
          autoWakeDoneRef.current = true
          void api.heartbeatMachineConsole(machineCode, sid, false, { wake_display: true }).catch(() => {})
        }
      } else if (!passiveRefreshDoneRef.current) {
        passiveRefreshDoneRef.current = true
        void api.heartbeatMachineConsole(machineCode, sid, true, { refresh_frame: true }).catch(() => {})
      }
    }
    window.addEventListener('message', onMsg)
    return () => window.removeEventListener('message', onMsg)
  }, [machineCode])

  useEffect(() => {
    const cleanup = () => {
      if (sessionIdRef.current && machineCode) {
        setSharedConsoleReadOnly(sessionIdRef.current, null)
        void api.closeMachineConsole(machineCode, sessionIdRef.current).catch(() => {})
      }
    }
    window.addEventListener('beforeunload', cleanup)
    return () => {
      window.removeEventListener('beforeunload', cleanup)
      cleanup()
    }
  }, [machineCode])

  const toggleReadOnly = async (next: boolean) => {
    if (!next && session?.auto_read_only) {
      if (!window.confirm('当前测试机正在执行自动化测试任务，解锁接管可能会抢占焦点干扰用例，确认切换为交互控制模式？')) {
        return
      }
    }
    userOverrodeReadOnlyRef.current = true
    readOnlyRef.current = next
    setReadOnly(next)
    syncIframeReadOnly(next, session?.session_id)
    if (session?.session_id) {
      const shouldWake = !next && blankDetectedRef.current
      if (!next) {
        blankDetectedRef.current = false
      }
      await api
        .heartbeatMachineConsole(
          machineCode,
          session.session_id,
          next,
          next ? undefined : { refresh_frame: true, wake_display: shouldWake },
        )
        .catch(() => {})
    }
  }

  const switchChannel = (nextChannel: 'hci' | 'agent') => {
    setChannelPref(nextChannel)
    void openConsole(nextChannel)
  }

  const refreshDisplay = async () => {
    if (!session?.session_id) return
    setRefreshingDisplay(true)
    try {
      await api.heartbeatMachineConsole(machineCode, session.session_id, readOnly, {
        refresh_frame: true,
        wake_display: !readOnly,
      })
      toast.success(readOnly ? '已请求刷新画面' : '已发送显示器唤醒与画面刷新指令')
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '刷新画面失败')
    } finally {
      setRefreshingDisplay(false)
    }
  }

  const sendComboKey = (kind: 'cad' | 'win' | 'alt_tab') => {
    if (readOnly) {
      toast.warning('当前处于观摩只读模式，请先解锁接管')
      return
    }
    if (kind === 'cad') {
      vncRef.current?.sendCtrlAltDel()
      toast.success('已发送 Ctrl+Alt+Del')
    } else if (kind === 'win') {
      vncRef.current?.sendKey(0xffeb, 'MetaLeft')
    } else if (kind === 'alt_tab') {
      vncRef.current?.sendKey(0xffe9, 'AltLeft', true)
      vncRef.current?.sendKey(0xff09, 'Tab', true)
      vncRef.current?.sendKey(0xff09, 'Tab', false)
      vncRef.current?.sendKey(0xffe9, 'AltLeft', false)
    }
    vncRef.current?.focus()
  }

  const sendClipboardToRemote = () => {
    if (!clipboardText) return
    vncRef.current?.sendClipboard(clipboardText)
    toast.success('已同步到目标机剪贴板')
    setClipboardOpen(false)
    setClipboardText('')
    vncRef.current?.focus()
  }

  const powerMutation = useMutation({
    mutationFn: (kind: 'on' | 'off' | 'force_off' | 'reboot' | 'force_reboot') => {
      if (kind === 'on') return api.powerOnMachine(machineCode)
      if (kind === 'off') return api.powerOffMachine(machineCode, false)
      if (kind === 'force_off') return api.powerOffMachine(machineCode, true)
      if (kind === 'reboot') return api.rebootMachine(machineCode, false)
      return api.rebootMachine(machineCode, true)
    },
    onSuccess: () => toast.success('电源指令已下发'),
    onError: (e: Error) => toast.error(e.message),
  })

  const online = machine?.agent_status === 'online'
  const isAgentRfb = session?.console_type === 'agent_rfb'
  const isHciManagedMachine = machine ? isHCIManaged(machine) : session?.channel === 'hci'
  const availableChannels = session?.available_channels || []
  const hasDualChannel = availableChannels.includes('hci') && availableChannels.includes('agent')
  const displayName = machine ? machineDisplayName(machine) : session?.machine_name || machineCode

  const onStatusChangeRef = useRef(onStatusChange)
  useEffect(() => {
    onStatusChangeRef.current = onStatusChange
  }, [onStatusChange])

  useEffect(() => {
    if (!onStatusChangeRef.current) return
    const nextStatus: ConsoleTabStatus = errorMsg
      ? 'error'
      : session?.status === 'waking'
        ? 'waking'
        : session?.status === 'ready'
          ? isAgentRfb
            ? vncConnState === 'connected'
              ? 'ready'
              : vncConnState === 'disconnected'
                ? 'error'
                : 'connecting'
            : 'ready'
          : 'connecting'
    onStatusChangeRef.current({
      label: displayName,
      status: nextStatus,
      channel: session?.channel === 'hci' || session?.channel === 'agent' ? session.channel : undefined,
      readOnly,
    })
  }, [displayName, errorMsg, session?.status, session?.channel, isAgentRfb, vncConnState, readOnly])

  useEffect(() => {
    if (!embedded || !active || readOnly || session?.status !== 'ready') return
    const raf = window.requestAnimationFrame(() => {
      try {
        vncRef.current?.focus()
        iframeRef.current?.focus()
        iframeRef.current?.contentWindow?.focus()
      } catch {
        // ignore
      }
    })
    return () => window.cancelAnimationFrame(raf)
  }, [embedded, active, readOnly, session?.status])

  return (
    <div
      className={cn(
        'flex flex-col overflow-hidden bg-zinc-950 text-zinc-100',
        embedded ? 'h-full w-full min-h-0' : 'h-screen w-screen',
      )}
    >
      {/* 顶部控制栏 */}
      <header className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-zinc-800 bg-zinc-900 px-3 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          {(isHeadlessMode ? canFiles : canFiles || canDebug) && (
            <Button
              size="icon"
              variant="ghost"
              className="size-8 text-zinc-300 hover:bg-zinc-800 hover:text-white"
              onClick={() => setSidebarOpen((v) => !v)}
              title={
                isHeadlessMode
                  ? sidebarOpen
                    ? '收起文件管理'
                    : '展开左侧文件管理'
                  : sidebarOpen
                    ? '收起工具栏'
                    : '展开文件与调试工具栏'
              }
            >
              {sidebarOpen ? <PanelLeftClose className="size-4" /> : <PanelLeftOpen className="size-4" />}
            </Button>
          )}
          <span className="truncate font-semibold">{displayName}</span>
          <span className="hidden font-mono text-[11px] text-zinc-400 sm:inline">{machineCode}</span>
          {machine && <StatusBadge value={machinePrimaryStatusKey(machine)} />}
          {isHeadlessMode ? (
            <Badge
              variant="outline"
              className="gap-1 border-zinc-700 bg-zinc-800/80 text-[10px] text-sky-300"
            >
              <Terminal className="size-3" /> 无屏 · 交互终端
            </Badge>
          ) : (
            <>
              {session?.status === 'ready' && (
                <Badge
                  variant="outline"
                  className="border-zinc-700 bg-zinc-800/80 text-[10px] text-zinc-200"
                >
                  {isAgentRfb ? 'Agent RFB' : '超融合'}
                </Badge>
              )}
              {readOnly ? (
                <Badge className="gap-1 bg-amber-600/20 text-amber-300 hover:bg-amber-600/30">
                  <Eye className="size-3" /> 观摩只读
                </Badge>
              ) : (
                <Badge className="gap-1 bg-emerald-600/20 text-emerald-300 hover:bg-emerald-600/30">
                  <Unlock className="size-3" /> 交互控制
                </Badge>
              )}
            </>
          )}
        </div>

        <div className="flex min-w-0 shrink-0 items-center gap-1.5 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          {!isHeadlessMode && hasDualChannel && (
            <div className="mr-1 flex items-center rounded-md border border-zinc-700 bg-zinc-950 p-0.5">
              <button
                type="button"
                className={cn(
                  'rounded px-2 py-0.5 text-[11px] transition-colors',
                  !isAgentRfb ? 'bg-zinc-700 text-white' : 'text-zinc-400 hover:text-zinc-200',
                )}
                onClick={() => switchChannel('hci')}
                disabled={connecting || !isAgentRfb}
              >
                超融合
              </button>
              <button
                type="button"
                className={cn(
                  'rounded px-2 py-0.5 text-[11px] transition-colors',
                  isAgentRfb ? 'bg-zinc-700 text-white' : 'text-zinc-400 hover:text-zinc-200',
                )}
                onClick={() => switchChannel('agent')}
                disabled={connecting || isAgentRfb}
              >
                Agent RFB
              </button>
            </div>
          )}

          {!isHeadlessMode &&
            (readOnly ? (
              <Button size="sm" variant="secondary" className="h-7 text-xs" onClick={() => void toggleReadOnly(false)}>
                <Unlock className="mr-1 size-3.5" /> 解锁接管
              </Button>
            ) : (
              <Button
                size="sm"
                variant="ghost"
                className="h-7 text-xs text-zinc-300 hover:bg-zinc-800 hover:text-white"
                onClick={() => void toggleReadOnly(true)}
              >
                <Lock className="mr-1 size-3.5" /> 切回只读
              </Button>
            ))}

          {!isHeadlessMode && isAgentRfb && session?.status === 'ready' && (
            <>
              <Button
                size="sm"
                variant="ghost"
                className="h-7 px-2 text-xs text-zinc-200 hover:bg-zinc-800 hover:text-white"
                title={scaleViewport ? '切换为 1:1 原始像素' : '切换为自适应窗口缩放'}
                onClick={() => setScaleViewport((v) => !v)}
              >
                {scaleViewport ? <Maximize2 className="mr-1 size-3.5" /> : <Minimize2 className="mr-1 size-3.5" />}
                {scaleViewport ? '适应窗口' : '1:1'}
              </Button>

              {!readOnly && (
                <>
                  <DropdownMenu>
                    <DropdownMenuTrigger asChild>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="h-7 px-2 text-xs text-zinc-200 hover:bg-zinc-800 hover:text-white"
                        title="发送常用组合键"
                      >
                        <Keyboard className="mr-1 size-3.5" /> 组合键
                      </Button>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent align="end">
                      <DropdownMenuItem onClick={() => sendComboKey('win')}>Win 键</DropdownMenuItem>
                      <DropdownMenuItem onClick={() => sendComboKey('alt_tab')}>Alt + Tab</DropdownMenuItem>
                      <DropdownMenuItem onClick={() => sendComboKey('cad')}>Ctrl + Alt + Del</DropdownMenuItem>
                    </DropdownMenuContent>
                  </DropdownMenu>

                  <Popover open={clipboardOpen} onOpenChange={setClipboardOpen}>
                    <PopoverTrigger asChild>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="h-7 px-2 text-xs text-zinc-200 hover:bg-zinc-800 hover:text-white"
                        title="发送文本到远端剪贴板"
                      >
                        <ClipboardPaste className="mr-1 size-3.5" /> 剪贴板
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent align="end" className="w-80 space-y-2 p-3">
                      <Textarea
                        rows={4}
                        value={clipboardText}
                        onChange={(e) => setClipboardText(e.target.value)}
                        placeholder="输入要发送到目标机剪贴板的文本..."
                        className="font-mono text-xs"
                      />
                      <div className="flex justify-end">
                        <Button size="sm" onClick={sendClipboardToRemote} disabled={!clipboardText}>
                          发送到远端
                        </Button>
                      </div>
                    </PopoverContent>
                  </Popover>
                </>
              )}
            </>
          )}

          {isHciManagedMachine && canPowerOn && (
            <Button
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs text-emerald-400 hover:bg-zinc-800"
              onClick={() => powerMutation.mutate('on')}
              disabled={powerMutation.isPending}
            >
              <Power className="mr-1 size-3.5" /> 开机
            </Button>
          )}
          {isHciManagedMachine && canReboot && (
            <Button
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs text-zinc-200 hover:bg-zinc-800"
              onClick={() => powerMutation.mutate('reboot')}
              disabled={powerMutation.isPending}
            >
              <RotateCw className="mr-1 size-3.5" /> 重启
            </Button>
          )}
          {isHciManagedMachine && canPowerOff && (
            <>
              <Button
                size="sm"
                variant="ghost"
                className="h-7 px-2 text-xs text-amber-400 hover:bg-zinc-800"
                onClick={() => powerMutation.mutate('off')}
                disabled={powerMutation.isPending}
              >
                <PowerOff className="mr-1 size-3.5" /> 关机
              </Button>
              <Button
                size="sm"
                variant="ghost"
                className="h-7 px-2 text-xs text-red-400 hover:bg-zinc-800"
                onClick={() => {
                  if (window.confirm('确认强制断电？')) powerMutation.mutate('force_off')
                }}
                disabled={powerMutation.isPending}
              >
                强断
              </Button>
            </>
          )}
          {!isHeadlessMode && session?.session_id && session.status === 'ready' && (
            <Button
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs text-zinc-200 hover:bg-zinc-800 hover:text-white"
              title={readOnly ? '强制拉取完整画面（只读安全）' : '唤醒休眠显示器并强制刷新画面'}
              disabled={refreshingDisplay}
              onClick={() => void refreshDisplay()}
            >
              <Monitor className="mr-1 size-3.5" /> {readOnly ? '刷新画面' : '唤醒画面'}
            </Button>
          )}
          {!isHeadlessMode && (
            <Button
              size="icon"
              variant="ghost"
              className="size-7 text-zinc-300 hover:bg-zinc-800"
              title="重新连接控制台"
              onClick={() => void openConsole()}
            >
              <RefreshCw className={`size-3.5 ${connecting ? 'animate-spin' : ''}`} />
            </Button>
          )}
          {embedded && (
            <Button
              size="icon"
              variant="ghost"
              className="size-7 text-zinc-300 hover:bg-zinc-800 hover:text-white"
              title="在新浏览器窗口打开"
              aria-label="在新浏览器窗口打开"
              onClick={() =>
                window.open(`/test/machines/${encodeURIComponent(machineCode)}/console`, '_blank', 'noopener,noreferrer')
              }
            >
              <ExternalLink className="size-3.5" />
            </Button>
          )}
        </div>
      </header>

      {/* 主体：左侧可折叠工具栏（文件/终端）+ 右侧远程桌面（无屏机器则直接展示交互终端） */}
      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
        {sidebarOpen && (
          <aside
            className={cn(
              'flex shrink-0 flex-col border-r border-zinc-800 bg-background text-foreground',
              embedded ? 'w-[min(360px,42%)] min-w-[260px]' : 'w-[420px]',
            )}
          >
            {isHeadlessMode ? (
              <div className="flex h-full flex-col overflow-hidden p-2.5">
                <div className="mb-2 flex items-center gap-1.5 px-1 text-xs font-medium text-foreground">
                  <FolderOpen className="size-3.5 text-muted-foreground" />
                  <span>文件管理</span>
                </div>
                <div className="min-h-0 flex-1 overflow-hidden">
                  {online ? (
                    <MachineFilesPanel machineCode={machineCode} compact onPreviewFile={onPreviewFile} />
                  ) : (
                    <div className="py-12 text-center text-xs text-muted-foreground">等待 PZAgent 上线后可使用文件管理</div>
                  )}
                </div>
              </div>
            ) : (
              <Tabs
                value={canFiles && drawerTab === 'files' ? 'files' : canDebug ? 'debug' : 'files'}
                onValueChange={(v) => {
                  const next = v === 'debug' ? 'debug' : 'files'
                  setDrawerTab(next)
                  if (next === 'debug') setDrawerTerminalMounted(true)
                }}
                className="flex h-full flex-col"
              >
                <TabsList className="m-2 grid grid-cols-2">
                  {canFiles && (
                    <TabsTrigger value="files" className="gap-1 text-xs">
                      <FolderOpen className="size-3.5" /> 文件管理
                    </TabsTrigger>
                  )}
                  {canDebug && (
                    <TabsTrigger value="debug" className="gap-1 text-xs">
                      <Terminal className="size-3.5" /> 交互终端
                    </TabsTrigger>
                  )}
                </TabsList>

                {canFiles && (
                  <TabsContent value="files" className="mt-0 flex-1 overflow-hidden px-2.5 pb-2.5">
                    {online ? (
                      <MachineFilesPanel machineCode={machineCode} compact onPreviewFile={onPreviewFile} />
                    ) : (
                      <div className="py-12 text-center text-xs text-muted-foreground">等待 PZAgent 上线后可使用文件管理</div>
                    )}
                  </TabsContent>
                )}

                {canDebug && (
                  <TabsContent
                    value="debug"
                    forceMount
                    className={cn(
                      'mt-0 flex-1 flex-col overflow-hidden px-2.5 pb-2.5',
                      (!canFiles || drawerTab === 'debug') ? 'flex' : 'hidden',
                    )}
                  >
                    {online ? (
                      drawerTerminalMounted || !canFiles ? (
                        <MachineTerminalView
                          machineCode={machineCode}
                          machineLabel={displayName}
                          osType={machine?.os_type}
                          compact
                          active={active && sidebarOpen && (!canFiles || drawerTab === 'debug')}
                        />
                      ) : null
                    ) : (
                      <div className="py-12 text-center text-xs text-muted-foreground">等待 PZAgent 上线后可打开交互终端</div>
                    )}
                  </TabsContent>
                )}
              </Tabs>
            )}
          </aside>
        )}

        <div
          className={cn(
            'relative flex min-h-0 min-w-0 flex-1 overflow-hidden',
            isHeadlessMode ? 'flex-col bg-zinc-950 p-2.5' : 'items-center justify-center bg-black',
          )}
        >
          {awaitingScreenCheck ? (
            <div className="flex items-center gap-2 text-xs text-zinc-400">
              <RefreshCw className="size-3.5 animate-spin" />
              <span>正在检测测试机显示模式…</span>
            </div>
          ) : isHeadlessMode ? (
            online && canDebug ? (
              <MachineTerminalView
                machineCode={machineCode}
                machineLabel={displayName}
                osType={machine?.os_type}
                compact={embedded}
                active={active}
              />
            ) : (
              <div className="flex flex-1 items-center justify-center p-6 text-center text-xs text-zinc-400">
                {!canDebug
                  ? '当前账号无权打开交互终端'
                  : '该测试机无图形屏幕且 PZAgent 当前离线，请等待上线或开机后再使用交互终端'}
              </div>
            )
          ) : errorMsg ? (
            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-900 p-6 text-center text-sm">
              <div className="text-red-400">{errorMsg}</div>
              <div className="flex items-center justify-center gap-2">
                <Button size="sm" onClick={() => void openConsole()}>
                  重试连接
                </Button>
                {embedded && onClose && (
                  <Button
                    size="sm"
                    variant="outline"
                    className="border-zinc-700 bg-zinc-800 text-zinc-200 hover:bg-zinc-700"
                    onClick={onClose}
                  >
                    关闭标签
                  </Button>
                )}
              </div>
            </div>
          ) : session?.status === 'waking' ? (
            <div className="space-y-2 rounded-lg border border-zinc-800 bg-zinc-900 px-8 py-6 text-center text-sm">
              <RefreshCw className="mx-auto size-6 animate-spin text-sky-400" />
              <div className="font-medium">{session.message || '正在自动唤醒虚拟机...'}</div>
              <div className="text-xs text-zinc-400">开机就绪后将自动加载 noVNC 远程桌面</div>
            </div>
          ) : session?.proxy_url && isAgentRfb ? (
            <AgentVncCanvas
              ref={vncRef}
              key={session.session_id}
              wsPath={session.proxy_url}
              readOnly={readOnly}
              scaleViewport={scaleViewport}
              onReconnect={() => void openConsole()}
              onStatusChange={setVncConnState}
            />
          ) : session?.proxy_url ? (
            <>
              <iframe
                ref={iframeRef}
                key={session.session_id}
                src={session.proxy_url}
                title={`远程控制台 - ${displayName}`}
                tabIndex={readOnly ? -1 : 0}
                aria-readonly={readOnly || undefined}
                onLoad={() => syncIframeReadOnly(readOnly, session.session_id)}
                className={cn('h-full w-full border-0', readOnly && 'pointer-events-none')}
                allow="clipboard-read; clipboard-write; fullscreen"
              />
              {/* 观摩只读双保险遮罩（配合代理页 JS 与服务端协议过滤） */}
              {readOnly && (
                <div
                  className="absolute inset-0 z-10 cursor-not-allowed select-none bg-transparent"
                  title="观摩只读模式：点击顶部「解锁接管」恢复交互控制"
                  onMouseDown={blockConsoleEvent}
                  onMouseUp={blockConsoleEvent}
                  onClick={blockConsoleEvent}
                  onDoubleClick={blockConsoleEvent}
                  onContextMenu={blockConsoleEvent}
                  onWheel={blockConsoleEvent}
                  onPointerDown={blockConsoleEvent}
                  onTouchStart={blockConsoleEvent}
                />
              )}
            </>
          ) : (
            <div className="text-xs text-zinc-400">正在建立同源控制台会话...</div>
          )}
        </div>
      </div>
    </div>
  )
}

export default function MachineConsolePage() {
  const { machineCode = '' } = useParams()
  return <MachineConsoleView machineCode={machineCode} />
}
