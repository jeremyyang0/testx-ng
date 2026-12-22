import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from 'react'
import RFB from '@novnc/novnc'
import { RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'

export interface AgentVncCanvasHandle {
  sendCtrlAltDel: () => void
  sendKey: (keysym: number, code?: string | null, down?: boolean) => void
  sendClipboard: (text: string) => void
  focus: () => void
}

interface AgentVncCanvasProps {
  wsPath: string
  readOnly: boolean
  scaleViewport: boolean
  onReconnect: () => void
  onStatusChange?: (status: 'connecting' | 'connected' | 'disconnected', detail?: string) => void
}

function buildSameOriginWsUrl(path: string): string {
  if (path.startsWith('ws://') || path.startsWith('wss://')) {
    return path
  }
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
  const normalized = path.startsWith('/') ? path : `/${path}`
  return `${proto}//${window.location.host}${normalized}`
}

export const AgentVncCanvas = forwardRef<AgentVncCanvasHandle, AgentVncCanvasProps>(function AgentVncCanvas(
  { wsPath, readOnly, scaleViewport, onReconnect, onStatusChange },
  ref,
) {
  const containerRef = useRef<HTMLDivElement | null>(null)
  const rfbRef = useRef<RFB | null>(null)
  const connectedRef = useRef(false)
  const [connState, setConnState] = useState<'connecting' | 'connected' | 'disconnected'>('connecting')
  const [disconnectMsg, setDisconnectMsg] = useState('')

  const readOnlyRef = useRef(readOnly)
  const scaleRef = useRef(scaleViewport)
  const onStatusRef = useRef(onStatusChange)

  useEffect(() => {
    readOnlyRef.current = readOnly
    if (rfbRef.current && connectedRef.current) {
      try {
        rfbRef.current.viewOnly = readOnly
        if (readOnly) {
          rfbRef.current.blur()
        } else {
          rfbRef.current.focus()
        }
      } catch {
        // ignore if disconnected mid-transition
      }
    }
  }, [readOnly])

  useEffect(() => {
    scaleRef.current = scaleViewport
    if (rfbRef.current && connectedRef.current) {
      try {
        rfbRef.current.scaleViewport = scaleViewport
        rfbRef.current.clipViewport = !scaleViewport
        rfbRef.current.dragViewport = false
      } catch {
        // ignore if disconnected mid-transition
      }
    }
  }, [scaleViewport])

  useEffect(() => {
    onStatusRef.current = onStatusChange
  }, [onStatusChange])

  useImperativeHandle(
    ref,
    () => ({
      sendCtrlAltDel: () => {
        if (!readOnlyRef.current && connectedRef.current) {
          rfbRef.current?.sendCtrlAltDel()
        }
      },
      sendKey: (keysym: number, code?: string | null, down?: boolean) => {
        if (!readOnlyRef.current && connectedRef.current) {
          rfbRef.current?.sendKey(keysym, code ?? null, down)
        }
      },
      sendClipboard: (text: string) => {
        if (!readOnlyRef.current && connectedRef.current && text) {
          rfbRef.current?.clipboardPasteFrom(text)
        }
      },
      focus: () => {
        if (!readOnlyRef.current && connectedRef.current) {
          rfbRef.current?.focus()
        }
      },
    }),
    [],
  )

  useEffect(() => {
    const target = containerRef.current
    if (!target || typeof ResizeObserver === 'undefined') return
    let raf = 0
    const observer = new ResizeObserver(() => {
      if (!rfbRef.current || !connectedRef.current || !scaleRef.current) return
      window.cancelAnimationFrame(raf)
      raf = window.requestAnimationFrame(() => {
        // noVNC 仅监听 window resize；容器因侧栏展开/收起或 Tab 切换变宽变窄时主动触发一次适配
        window.dispatchEvent(new Event('resize'))
      })
    })
    observer.observe(target)
    return () => {
      window.cancelAnimationFrame(raf)
      observer.disconnect()
    }
  }, [])

  useEffect(() => {
    const target = containerRef.current
    if (!target || !wsPath) return

    connectedRef.current = false
    setConnState('connecting')
    setDisconnectMsg('')
    onStatusRef.current?.('connecting')

    const url = buildSameOriginWsUrl(wsPath)
    let disposed = false
    let rfb: RFB | null = null

    try {
      rfb = new RFB(target, url, { wsProtocols: ['binary'] })
      rfb.background = '#09090b'
      rfb.viewOnly = readOnlyRef.current
      rfb.scaleViewport = scaleRef.current
      rfb.clipViewport = !scaleRef.current
      rfb.dragViewport = false
      rfb.focusOnClick = true
      rfb.showDotCursor = false
      rfb.qualityLevel = 6
      rfb.compressionLevel = 1
      rfbRef.current = rfb

      // 若拖拽中途浏览器失焦/切换窗口，主动结束 noVNC 全局鼠标捕获遮罩防止拖拽状态卡死
      const releaseStuckCapture = () => {
        const proxy = document.getElementById('noVNC_mouse_capture_elem')
        if (proxy && proxy.style.display !== 'none') {
          window.dispatchEvent(new MouseEvent('mouseup', { bubbles: true, buttons: 0 }))
        }
      }
      window.addEventListener('blur', releaseStuckCapture)

      const onConnect = () => {
        if (disposed) return
        connectedRef.current = true
        setConnState('connected')
        setDisconnectMsg('')
        onStatusRef.current?.('connected')
        if (!readOnlyRef.current) {
          rfb?.focus()
        }
      }

      const onDisconnect = (ev: Event) => {
        if (disposed) return
        connectedRef.current = false
        if (rfbRef.current === rfb) {
          rfbRef.current = null
        }
        const clean = Boolean((ev as CustomEvent<{ clean?: boolean }>).detail?.clean)
        const msg = clean ? '远程桌面连接已关闭' : '与目标机 PZAgent 远程桌面连接中断（可能已锁屏或网络断开）'
        setConnState('disconnected')
        setDisconnectMsg(msg)
        onStatusRef.current?.('disconnected', msg)
      }

      const onSecurityFailure = (ev: Event) => {
        if (disposed) return
        connectedRef.current = false
        if (rfbRef.current === rfb) {
          rfbRef.current = null
        }
        const reason = (ev as CustomEvent<{ reason?: string }>).detail?.reason || '安全握手失败'
        setConnState('disconnected')
        setDisconnectMsg(reason)
        onStatusRef.current?.('disconnected', reason)
      }

      rfb.addEventListener('connect', onConnect)
      rfb.addEventListener('disconnect', onDisconnect)
      rfb.addEventListener('securityfailure', onSecurityFailure)

      return () => {
        disposed = true
        connectedRef.current = false
        window.removeEventListener('blur', releaseStuckCapture)
        releaseStuckCapture()
        rfb?.removeEventListener('connect', onConnect)
        rfb?.removeEventListener('disconnect', onDisconnect)
        rfb?.removeEventListener('securityfailure', onSecurityFailure)
        try {
          rfb?.disconnect()
        } catch {
          // ignore cleanup error
        }
        if (rfbRef.current === rfb) {
          rfbRef.current = null
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : '初始化 noVNC 画布失败'
      setConnState('disconnected')
      setDisconnectMsg(msg)
      onStatusRef.current?.('disconnected', msg)
      return undefined
    }
  }, [wsPath])

  return (
    <div className="relative h-full w-full select-none touch-none overflow-hidden bg-zinc-950">
      <div ref={containerRef} className="h-full w-full" />

      {connState === 'connecting' && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-zinc-950/80">
          <div className="flex items-center gap-2 rounded-lg border border-zinc-800 bg-zinc-900 px-4 py-2.5 text-xs text-zinc-200">
            <RefreshCw className="size-3.5 animate-spin text-sky-400" />
            <span>正在通过 PZAgent 建立 RFB 远程桌面...</span>
          </div>
        </div>
      )}

      {connState === 'disconnected' && (
        <div className="absolute inset-0 z-20 flex items-center justify-center bg-zinc-950/85">
          <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-900 px-6 py-5 text-center text-xs">
            <div className="text-zinc-200">{disconnectMsg || '远程桌面连接已断开'}</div>
            <Button size="sm" onClick={onReconnect}>
              重新连接
            </Button>
          </div>
        </div>
      )}
    </div>
  )
})
