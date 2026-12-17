import { useCallback, useEffect, useRef, useState, type SyntheticEvent } from 'react'
import { useParams } from 'react-router-dom'
import { useMutation, useQuery } from '@tanstack/react-query'
import {
  Eye,
  FolderOpen,
  Lock,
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
import { api, streamMachineDebugCommand } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { cn } from '@/lib/utils'
import type { MachineConsoleSession } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { ShellSelect, defaultShellForScope, inferShellScopeFromOS, type ShellMode } from '@/shared/shell-select'
import { StatusBadge } from '@/shared/status-badge'
import { AnsiLog } from '@/features/execution/ansi-log'
import { MachineFilesPanel } from './machine-files-panel'
import { machineDisplayName, machinePrimaryStatusKey } from './machine-utils'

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

export default function MachineConsolePage() {
  const { machineCode = '' } = useParams()
  const { can } = useAuth()
  const canPowerOn = can('post/api/v1/machines/{machine_code}/power-on')
  const canPowerOff = can('post/api/v1/machines/{machine_code}/power-off')
  const canReboot = can('post/api/v1/machines/{machine_code}/reboot')
  const canFiles = can('get/api/v1/machines/{machine_code}/files/list')
  const canDebug = can('post/api/v1/machines/{machine_code}/debug/commands')

  const [session, setSession] = useState<MachineConsoleSession | null>(null)
  const [readOnly, setReadOnly] = useState(false)
  const [errorMsg, setErrorMsg] = useState('')
  const [connecting, setConnecting] = useState(true)
  const [refreshingDisplay, setRefreshingDisplay] = useState(false)
  const [sidebarOpen, setSidebarOpen] = useState(false)
  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const sessionIdRef = useRef<string>('')
  const readOnlyRef = useRef<boolean>(false)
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
        } catch {
          // ignore
        }
      })
    }
  }, [])

  // 左侧快捷调试状态
  const [cmdInput, setCmdInput] = useState('')
  const [cmdCwd, setCmdCwd] = useState('')
  const [cmdShell, setCmdShell] = useState<ShellMode>('auto')
  const [cmdOut, setCmdOut] = useState('')
  const [cmdRunning, setCmdRunning] = useState(false)

  const { data: machine } = useQuery({
    queryKey: ['machine-detail-console', machineCode],
    queryFn: () => api.getMachine(machineCode),
    enabled: Boolean(machineCode),
    refetchInterval: 5000,
  })

  useEffect(() => {
    if (machine?.os_type) {
      setCmdShell(defaultShellForScope(inferShellScopeFromOS(machine.os_type)))
    }
  }, [machine?.os_type])

  const openConsole = useCallback(async () => {
    if (!machineCode) return
    setConnecting(true)
    setErrorMsg('')
    try {
      const res = await api.openMachineConsole(machineCode, { auto_wake: true })
      if (sessionIdRef.current && sessionIdRef.current !== res.session_id) {
        setSharedConsoleReadOnly(sessionIdRef.current, null)
      }
      if (res.session_id) {
        setSharedConsoleReadOnly(res.session_id, res.read_only)
      }
      sessionIdRef.current = res.session_id || ''
      readOnlyRef.current = res.read_only
      blankDetectedRef.current = false
      autoWakeDoneRef.current = false
      passiveRefreshDoneRef.current = false
      setReadOnly(res.read_only)
      setSession(res)
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '打开控制台失败')
    } finally {
      setConnecting(false)
    }
  }, [machineCode])

  useEffect(() => {
    void openConsole()
  }, [openConsole])

  // 若处于 waking（自动拉起关机 VM），每 4 秒轮询直到 ready
  useEffect(() => {
    if (session?.status !== 'waking') return
    const timer = window.setInterval(() => {
      void openConsole()
    }, 4000)
    return () => window.clearInterval(timer)
  }, [session?.status, openConsole])

  // 每 45 秒续约 120s 活跃保护锁，关闭页面时主动释放
  useEffect(() => {
    if (!session?.session_id || session.status !== 'ready') return
    const sid = session.session_id
    const timer = window.setInterval(() => {
      void api.heartbeatMachineConsole(machineCode, sid, readOnly).catch(() => {})
    }, 45000)
    return () => {
      window.clearInterval(timer)
    }
  }, [machineCode, session?.session_id, session?.status, readOnly])

  useEffect(() => {
    if (!session?.session_id) return
    syncIframeReadOnly(readOnly, session.session_id)
  }, [session?.session_id, readOnly, syncIframeReadOnly])

  // 监听代理页黑屏检测通知：交互模式自动轻触唤醒休眠显示器，观摩只读模式仅执行被动全帧刷新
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

  const runQuickCmd = async () => {
    if (!cmdInput.trim()) return
    setCmdRunning(true)
    setCmdOut((prev) => `${prev}$ ${cmdInput}\n`)
    try {
      await streamMachineDebugCommand(
        machineCode,
        { command: cmdInput, cwd: cmdCwd.trim() || undefined, shell: cmdShell, timeout_seconds: 120 },
        (ev) => {
          if (ev.type === 'stdout' || ev.type === 'stderr') setCmdOut((p) => p + String(ev.data || ''))
          else if (ev.type === 'error') setCmdOut((p) => p + `[ERROR] ${String(ev.message || '')}\n`)
          else if (ev.type === 'exit') setCmdOut((p) => p + `[EXIT ${String(ev.return_code)}]\n`)
        },
      )
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '执行失败')
    } finally {
      setCmdRunning(false)
    }
  }

  const online = machine?.agent_status === 'online'
  const displayName = machine ? machineDisplayName(machine) : session?.machine_name || machineCode

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-zinc-950 text-zinc-100">
      {/* 顶部控制栏 */}
      <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-zinc-800 bg-zinc-900 px-3 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          {(canFiles || canDebug) && (
            <Button
              size="icon"
              variant="ghost"
              className="size-8 text-zinc-300 hover:bg-zinc-800 hover:text-white"
              onClick={() => setSidebarOpen((v) => !v)}
              title={sidebarOpen ? '收起工具栏' : '展开文件与调试工具栏'}
            >
              {sidebarOpen ? <PanelLeftClose className="size-4" /> : <PanelLeftOpen className="size-4" />}
            </Button>
          )}
          <span className="truncate font-semibold">{displayName}</span>
          <span className="hidden font-mono text-[11px] text-zinc-400 sm:inline">{machineCode}</span>
          {machine && <StatusBadge value={machinePrimaryStatusKey(machine)} />}
          {readOnly ? (
            <Badge className="gap-1 bg-amber-600/20 text-amber-300 hover:bg-amber-600/30">
              <Eye className="size-3" /> 观摩只读
            </Badge>
          ) : (
            <Badge className="gap-1 bg-emerald-600/20 text-emerald-300 hover:bg-emerald-600/30">
              <Unlock className="size-3" /> 交互控制
            </Badge>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          {readOnly ? (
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
          )}

          {canPowerOn && (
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
          {canReboot && (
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
          {canPowerOff && (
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
          {session?.session_id && session.status === 'ready' && (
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
          <Button
            size="icon"
            variant="ghost"
            className="size-7 text-zinc-300 hover:bg-zinc-800"
            title="重新连接控制台"
            onClick={() => void openConsole()}
          >
            <RefreshCw className={`size-3.5 ${connecting ? 'animate-spin' : ''}`} />
          </Button>
        </div>
      </header>

      {/* 主体：左侧可折叠工具栏 + 右侧全屏 noVNC iframe */}
      <div className="flex flex-1 overflow-hidden">
        {sidebarOpen && (
          <aside className="flex w-96 shrink-0 flex-col border-r border-zinc-800 bg-background text-foreground">
            <Tabs defaultValue={canFiles ? 'files' : 'debug'} className="flex h-full flex-col">
              <TabsList className="m-2 grid grid-cols-2">
                {canFiles && (
                  <TabsTrigger value="files" className="gap-1 text-xs">
                    <FolderOpen className="size-3.5" /> 文件管理
                  </TabsTrigger>
                )}
                {canDebug && (
                  <TabsTrigger value="debug" className="gap-1 text-xs">
                    <Terminal className="size-3.5" /> 快捷调试
                  </TabsTrigger>
                )}
              </TabsList>

              {canFiles && (
                <TabsContent value="files" className="mt-0 flex-1 overflow-hidden px-2.5 pb-2.5">
                  {online ? (
                    <MachineFilesPanel machineCode={machineCode} compact />
                  ) : (
                    <div className="py-12 text-center text-xs text-muted-foreground">等待 PZAgent 上线后可使用文件管理</div>
                  )}
                </TabsContent>
              )}

              {canDebug && (
                <TabsContent value="debug" className="mt-0 flex flex-1 flex-col gap-2 overflow-hidden px-2.5 pb-2.5">
                  {online ? (
                    <>
                      <div className="flex items-center gap-1.5">
                        <ShellSelect
                          scope={inferShellScopeFromOS(machine?.os_type)}
                          value={cmdShell}
                          onChange={setCmdShell}
                          className="h-8"
                        />
                        <Input
                          value={cmdCwd}
                          onChange={(e) => setCmdCwd(e.target.value)}
                          placeholder="工作目录"
                          className="h-8 flex-1 font-mono text-xs"
                        />
                        <Button size="sm" className="h-8" onClick={() => void runQuickCmd()} disabled={cmdRunning}>
                          执行
                        </Button>
                      </div>
                      <Textarea
                        rows={2}
                        value={cmdInput}
                        onChange={(e) => setCmdInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                            e.preventDefault()
                            void runQuickCmd()
                          }
                        }}
                        placeholder="输入调试命令..."
                        className="min-h-[52px] font-mono text-xs"
                      />
                      <div className="flex-1 overflow-auto rounded-md border bg-zinc-950 p-2 font-mono text-[11px] text-zinc-100">
                        {cmdOut ? <AnsiLog content={cmdOut} /> : <span className="text-zinc-500">等待输入命令...</span>}
                      </div>
                    </>
                  ) : (
                    <div className="py-12 text-center text-xs text-muted-foreground">等待 PZAgent 上线后可执行命令</div>
                  )}
                </TabsContent>
              )}
            </Tabs>
          </aside>
        )}

        <div className="relative flex flex-1 items-center justify-center bg-black">
          {errorMsg ? (
            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-900 p-6 text-center text-sm">
              <div className="text-red-400">{errorMsg}</div>
              <Button size="sm" onClick={() => void openConsole()}>
                重试连接
              </Button>
            </div>
          ) : session?.status === 'waking' ? (
            <div className="space-y-2 rounded-lg border border-zinc-800 bg-zinc-900 px-8 py-6 text-center text-sm">
              <RefreshCw className="mx-auto size-6 animate-spin text-sky-400" />
              <div className="font-medium">{session.message || '正在自动唤醒虚拟机...'}</div>
              <div className="text-xs text-zinc-400">开机就绪后将自动加载 noVNC 远程桌面</div>
            </div>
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
              {/* 观摩只读双保险遮罩（配合代理页 JS 拦截） */}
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
