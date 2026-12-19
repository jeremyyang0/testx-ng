import { useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { LoaderCircle } from 'lucide-react'
import { toast } from 'sonner'
import { useAuth } from '@/app/auth'
import { aiApi } from './api'
import { ChatSurface } from './components/chat-surface'
import { useWorkspaceShell } from './dock-context'

const LAST_KEY = 'testx:agent:last-session'

/**
 * 右侧推开式伴随智测面板：
 * - 点击页面宠物「小测」后从右侧平滑推开，挤压主业务内容区而非覆盖遮挡。
 * - 支持拖曳左边缘调整宽度，首次打开自动定位到最近会话或新建空白会话。
 */
export function CompanionDock({ enabled }: { enabled: boolean }) {
  const { me } = useAuth()
  const qc = useQueryClient()
  const {
    dockOpen,
    dockSessionId,
    dockWidth,
    setDockSessionId,
    setDockWidth,
    closeDock,
  } = useWorkspaceShell()

  const bootstrapQ = useQuery({
    queryKey: ['ai-bootstrap'],
    queryFn: aiApi.bootstrap,
    enabled: enabled && dockOpen,
  })

  const [initializing, setInitializing] = useState(false)
  const [resizing, setResizing] = useState(false)
  const creatingRef = useRef(false)
  const lastKey = `${LAST_KEY}:${me.username || 'anonymous'}`

  useEffect(() => {
    if (!enabled || !dockOpen || dockSessionId || bootstrapQ.isPending) return
    const list = (bootstrapQ.data?.sessions ?? []).filter((s) => !s.is_archived)
    let remembered: string | null = null
    try {
      remembered = localStorage.getItem(lastKey)
    } catch {
      // ignore
    }
    const target = list.find((item) => item.id === remembered) ?? list[0]
    if (target) {
      setDockSessionId(target.id)
      return
    }
    if (creatingRef.current) return
    creatingRef.current = true
    setInitializing(true)
    void aiApi
      .createSession({ title: '新对话' })
      .then((session) => {
        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        setDockSessionId(session.id)
      })
      .catch((error) => {
        toast.error((error as Error).message)
        closeDock()
      })
      .finally(() => {
        creatingRef.current = false
        setInitializing(false)
      })
  }, [enabled, dockOpen, dockSessionId, bootstrapQ.isPending, bootstrapQ.data, lastKey, setDockSessionId, qc, closeDock])

  useEffect(() => {
    if (dockSessionId) {
      try {
        localStorage.setItem(lastKey, dockSessionId)
      } catch {
        // ignore
      }
    }
  }, [dockSessionId, lastKey])

  if (!enabled) return null

  const startResize = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    event.preventDefault()
    const startX = event.clientX
    const startWidth = dockWidth
    setResizing(true)
    const onMove = (moveEvent: PointerEvent) => {
      setDockWidth(startWidth + (startX - moveEvent.clientX))
    }
    const onUp = () => {
      setResizing(false)
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }

  const boot = bootstrapQ.data
  const activeSessions = (boot?.sessions ?? []).filter((s) => !s.is_archived)

  const createNewDockSession = async () => {
    const existingEmpty = activeSessions.find((s) => s.message_count === 0)
    if (existingEmpty) {
      if (existingEmpty.id === dockSessionId) {
        toast.info('当前已是空白会话')
      } else {
        setDockSessionId(existingEmpty.id)
        toast.info('已跳转到现有的空白会话')
      }
      return
    }
    try {
      const created = await aiApi.createSession({ title: '新对话' })
      qc.setQueryData(['ai-bootstrap'], (prev: typeof boot) =>
        prev ? { ...prev, sessions: [created, ...prev.sessions.filter((s) => s.id !== created.id)] } : prev,
      )
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      setDockSessionId(created.id)
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  return (
    <aside
      aria-label="伴随智测"
      data-testid="companion-dock"
      data-open={dockOpen ? 'true' : 'false'}
      data-resizing={resizing ? 'true' : 'false'}
      className="tx-dock-aside relative flex h-full flex-col max-md:fixed max-md:inset-y-0 max-md:right-0 max-md:z-40 max-md:w-[min(92vw,420px)] max-md:shadow-2xl"
      style={{ width: dockWidth }}
    >
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="调整伴随智测宽度"
        data-active={resizing ? 'true' : 'false'}
        onPointerDown={startResize}
        className="tx-dock-resizer hidden md:block"
      />
      {dockOpen && (
        <div className="flex h-full min-h-0 flex-col">
          {dockSessionId ? (
            <ChatSurface
              key={dockSessionId}
              variant="dock"
              sessionId={dockSessionId}
              sessions={activeSessions}
              agentName={boot?.agent.name || '小测'}
              models={boot?.models || []}
              skills={boot?.skills || { global: [], user: [] }}
              mcpServers={boot?.mcp_servers || { global: [], user: [] }}
              prefs={boot?.prefs}
              allowUserSkills={boot?.agent.allow_user_skills ?? true}
              allowUserMcp={boot?.agent.allow_user_mcp ?? true}
              defaultModelId={boot?.prefs.preferred_model_id || boot?.agent.default_model_id}
              defaultThinking={boot?.agent.thinking_level || 'medium'}
              defaultPermissionMode={boot?.agent.default_permission_mode || 'request_review'}
              onSelectSession={setDockSessionId}
              onCreateNewSession={createNewDockSession}
              onEnsureSession={async () => {
                if (dockSessionId) return dockSessionId
                const created = await aiApi.createSession({ title: '新对话' })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
                setDockSessionId(created.id)
                return created.id
              }}
              onRefreshBootstrap={() => void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })}
            />
          ) : (
            <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
              <LoaderCircle className="size-4 animate-spin" />
              <span>{initializing ? '正在准备会话…' : '加载会话中…'}</span>
            </div>
          )}
        </div>
      )}
    </aside>
  )
}
