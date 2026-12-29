import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import { useLocation } from 'react-router-dom'

export interface PageContextInfo {
  route: string
  title: string
  kind?: string
  entity_id?: string
  summary?: string
}

export interface DockPromptRequest {
  text: string
  nonce: number
}

const DOCK_WIDTH_KEY = 'testx:dock:width'
const DEFAULT_DOCK_WIDTH = 420
const MIN_DOCK_WIDTH = 340
const MAX_DOCK_WIDTH = 680

function readDockWidth(): number {
  try {
    const raw = Number(localStorage.getItem(DOCK_WIDTH_KEY))
    if (Number.isFinite(raw) && raw >= MIN_DOCK_WIDTH && raw <= MAX_DOCK_WIDTH) return raw
  } catch {
    // ignore storage error
  }
  return DEFAULT_DOCK_WIDTH
}

export function isAgentPath(pathname: string): boolean {
  return pathname === '/agent' || pathname.startsWith('/agent/')
}

export function defaultPageContext(pathname: string): PageContextInfo | null {
  if (!pathname || pathname === '/' || isAgentPath(pathname)) return null
  if (pathname === '/workbench') {
    return {
      route: pathname,
      title: '测试工作台',
      kind: 'workbench',
      summary: '全局执行态势、待处理失败与测试机池状态',
    }
  }
  const execMatch = pathname.match(/^\/test\/execution\/([^/]+)$/)
  if (execMatch) {
    return {
      route: pathname,
      title: `执行任务 #${execMatch[1]}`,
      kind: 'execution',
      entity_id: execMatch[1],
    }
  }
  if (pathname.startsWith('/test/execution')) {
    return { route: pathname, title: '任务执行列表', kind: 'executions' }
  }
  if (pathname.startsWith('/test/templates')) {
    return { route: pathname, title: '任务模板与调度', kind: 'templates' }
  }
  if (pathname.startsWith('/test/machines')) {
    return { route: pathname, title: '测试机池管理', kind: 'machines' }
  }
  if (pathname.startsWith('/test/framework')) {
    return { route: pathname, title: '测试框架管理', kind: 'frameworks' }
  }
  if (pathname.startsWith('/project/management')) {
    return { route: pathname, title: '项目管理', kind: 'projects' }
  }
  if (pathname.startsWith('/system/hci-clusters')) {
    return { route: pathname, title: '超融合集群', kind: 'hci_clusters' }
  }
  if (pathname.startsWith('/system/agent-releases')) {
    return { route: pathname, title: 'Agent 版本管理', kind: 'agent_releases' }
  }
  if (pathname.startsWith('/system/ai-config')) {
    return { route: pathname, title: 'AI 配置', kind: 'ai_config' }
  }
  if (pathname.startsWith('/knowledge')) {
    return { route: pathname, title: '知识库', kind: 'knowledge' }
  }
  if (pathname.startsWith('/system/users')) {
    return { route: pathname, title: '用户管理', kind: 'users' }
  }
  if (pathname.startsWith('/system/roles')) {
    return { route: pathname, title: '角色与权限', kind: 'roles' }
  }
  if (pathname.startsWith('/system/settings')) {
    return { route: pathname, title: '凭据与通知', kind: 'settings' }
  }
  return { route: pathname, title: pathname, kind: 'page' }
}

type WorkspaceShellContextValue = {
  dockOpen: boolean
  dockSessionId: string | null
  dockWidth: number
  openDock: (options?: { sessionId?: string | null; prompt?: string }) => void
  closeDock: () => void
  setDockSessionId: (id: string | null) => void
  setDockWidth: (width: number) => void
  pendingDockPrompt: DockPromptRequest | null
  consumeDockPrompt: () => DockPromptRequest | null
  pageContext: PageContextInfo | null
  contextDismissed: boolean
  dismissPageContext: () => void
  restorePageContext: () => void
  registerPageContext: (ctx: PageContextInfo | null) => void
}

const noop = () => undefined

const FALLBACK: WorkspaceShellContextValue = {
  dockOpen: false,
  dockSessionId: null,
  dockWidth: DEFAULT_DOCK_WIDTH,
  openDock: noop,
  closeDock: noop,
  setDockSessionId: noop,
  setDockWidth: noop,
  pendingDockPrompt: null,
  consumeDockPrompt: () => null,
  pageContext: null,
  contextDismissed: false,
  dismissPageContext: noop,
  restorePageContext: noop,
  registerPageContext: noop,
}

const WorkspaceShellContext = createContext<WorkspaceShellContextValue>(FALLBACK)

export function WorkspaceShellProvider({ children }: { children: ReactNode }) {
  const location = useLocation()
  const [dockOpen, setDockOpen] = useState(false)
  const [dockSessionId, setDockSessionId] = useState<string | null>(null)
  const [dockWidth, setDockWidthState] = useState<number>(readDockWidth)
  const [pendingDockPrompt, setPendingDockPrompt] = useState<DockPromptRequest | null>(null)
  const [customContext, setCustomContext] = useState<PageContextInfo | null>(null)
  const [contextDismissed, setContextDismissed] = useState(false)
  const promptNonceRef = useRef(0)

  useEffect(() => {
    setCustomContext(null)
    setContextDismissed(false)
    if (isAgentPath(location.pathname)) {
      setDockOpen(false)
    }
  }, [location.pathname])

  const baseContext = useMemo(() => defaultPageContext(location.pathname), [location.pathname])
  const pageContext = useMemo(() => {
    if (customContext && customContext.route === location.pathname) return customContext
    return baseContext
  }, [baseContext, customContext, location.pathname])

  const setDockWidth = useCallback((width: number) => {
    const clamped = Math.round(Math.min(MAX_DOCK_WIDTH, Math.max(MIN_DOCK_WIDTH, width)))
    setDockWidthState(clamped)
    try {
      localStorage.setItem(DOCK_WIDTH_KEY, String(clamped))
    } catch {
      // ignore
    }
  }, [])

  const openDock = useCallback((options?: { sessionId?: string | null; prompt?: string }) => {
    if (options?.sessionId !== undefined) setDockSessionId(options.sessionId)
    if (options?.prompt?.trim()) {
      promptNonceRef.current += 1
      setPendingDockPrompt({ text: options.prompt.trim(), nonce: promptNonceRef.current })
    }
    setDockOpen(true)
  }, [])

  const closeDock = useCallback(() => setDockOpen(false), [])

  const consumeDockPrompt = useCallback(() => {
    let value: DockPromptRequest | null = null
    setPendingDockPrompt((cur) => {
      value = cur
      return null
    })
    return value
  }, [])

  const registerPageContext = useCallback((ctx: PageContextInfo | null) => {
    setCustomContext(ctx)
  }, [])

  const dismissPageContext = useCallback(() => setContextDismissed(true), [])
  const restorePageContext = useCallback(() => setContextDismissed(false), [])

  const value = useMemo<WorkspaceShellContextValue>(
    () => ({
      dockOpen,
      dockSessionId,
      dockWidth,
      openDock,
      closeDock,
      setDockSessionId,
      setDockWidth,
      pendingDockPrompt,
      consumeDockPrompt,
      pageContext,
      contextDismissed,
      dismissPageContext,
      restorePageContext,
      registerPageContext,
    }),
    [
      dockOpen,
      dockSessionId,
      dockWidth,
      openDock,
      closeDock,
      setDockWidth,
      pendingDockPrompt,
      consumeDockPrompt,
      pageContext,
      contextDismissed,
      dismissPageContext,
      restorePageContext,
      registerPageContext,
    ],
  )

  return <WorkspaceShellContext.Provider value={value}>{children}</WorkspaceShellContext.Provider>
}

export function useWorkspaceShell() {
  return useContext(WorkspaceShellContext)
}

export function usePageContext(context: Omit<PageContextInfo, 'route'> | null) {
  const location = useLocation()
  const { registerPageContext } = useWorkspaceShell()
  const title = context?.title ?? ''
  const kind = context?.kind
  const entityId = context?.entity_id
  const summary = context?.summary
  useEffect(() => {
    if (!title) return
    registerPageContext({
      route: location.pathname,
      title,
      ...(kind ? { kind } : {}),
      ...(entityId ? { entity_id: entityId } : {}),
      ...(summary ? { summary } : {}),
    })
  }, [location.pathname, title, kind, entityId, summary, registerPageContext])
}
