import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

export type ConsoleTabKind = 'desktop' | 'terminal'
export type ConsoleTabStatus = 'connecting' | 'waking' | 'ready' | 'error'
export type TerminalBackendMode = 'conpty' | 'pipe' | 'pty'

export interface ConsoleTabItem {
  id: string
  kind: ConsoleTabKind
  machineCode: string
  label: string
  terminalIndex?: number
  osType?: string
  initialShell?: string
  initialCwd?: string
  status: ConsoleTabStatus
  channel?: 'hci' | 'agent'
  terminalMode?: TerminalBackendMode
  shell?: string
  readOnly?: boolean
}

export interface OpenConsoleTabInput {
  machineCode: string
  label?: string
  activate?: boolean
}

export interface OpenTerminalTabInput {
  machineCode: string
  label?: string
  osType?: string
  shell?: string
  cwd?: string
  activate?: boolean
  forceNew?: boolean
}

type TabMetaPatch = Partial<
  Pick<ConsoleTabItem, 'label' | 'status' | 'channel' | 'readOnly' | 'terminalMode' | 'shell'>
>

interface ConsoleTabsContextValue {
  tabs: ConsoleTabItem[]
  activeTabId: string | null
  openTab: (input: OpenConsoleTabInput) => string
  openTerminalTab: (input: OpenTerminalTabInput) => string
  activateTab: (tabId: string | null) => void
  closeTab: (tabId: string) => void
  closeAllTabs: () => void
  updateTabMeta: (tabId: string, patch: TabMetaPatch) => void
}

const ConsoleTabsContext = createContext<ConsoleTabsContextValue | null>(null)
const STORAGE_KEY_V2 = 'testx:console-tabs:v2'
const STORAGE_KEY_V1 = 'testx:console-tabs:v1'

interface StoredTabV2 {
  id: string
  kind: ConsoleTabKind
  machineCode: string
  label: string
  terminalIndex?: number
  osType?: string
  initialShell?: string
  initialCwd?: string
}

interface StoredConsoleStateV2 {
  tabs: StoredTabV2[]
  activeTabId: string | null
}

function desktopTabId(machineCode: string): string {
  return `desktop:${machineCode}`
}

function readStoredConsoleState(): { tabs: ConsoleTabItem[]; activeTabId: string | null } {
  try {
    const rawV2 = sessionStorage.getItem(STORAGE_KEY_V2)
    if (rawV2) {
      const parsed = JSON.parse(rawV2) as Partial<StoredConsoleStateV2>
      const seen = new Set<string>()
      const tabs: ConsoleTabItem[] = []
      for (const item of Array.isArray(parsed.tabs) ? parsed.tabs : []) {
        const code = typeof item?.machineCode === 'string' ? item.machineCode.trim() : ''
        const kind: ConsoleTabKind = item?.kind === 'terminal' ? 'terminal' : 'desktop'
        const id = typeof item?.id === 'string' && item.id.trim() ? item.id.trim() : desktopTabId(code)
        if (!code || !id || seen.has(id)) continue
        seen.add(id)
        tabs.push({
          id,
          kind,
          machineCode: code,
          label: typeof item?.label === 'string' && item.label.trim() ? item.label.trim() : code,
          terminalIndex: typeof item?.terminalIndex === 'number' ? item.terminalIndex : undefined,
          osType: typeof item?.osType === 'string' ? item.osType : undefined,
          initialShell: typeof item?.initialShell === 'string' ? item.initialShell : undefined,
          initialCwd: typeof item?.initialCwd === 'string' ? item.initialCwd : undefined,
          status: 'connecting',
        })
      }
      const activeTabId =
        typeof parsed.activeTabId === 'string' && seen.has(parsed.activeTabId) ? parsed.activeTabId : null
      return { tabs, activeTabId }
    }

    // 兼容旧版 v1 桌面标签缓存
    const rawV1 = sessionStorage.getItem(STORAGE_KEY_V1)
    if (!rawV1) return { tabs: [], activeTabId: null }
    const parsedV1 = JSON.parse(rawV1) as {
      tabs?: Array<{ machineCode?: string; label?: string }>
      activeCode?: string | null
    }
    const seen = new Set<string>()
    const tabs: ConsoleTabItem[] = []
    for (const item of Array.isArray(parsedV1.tabs) ? parsedV1.tabs : []) {
      const code = typeof item?.machineCode === 'string' ? item.machineCode.trim() : ''
      if (!code) continue
      const id = desktopTabId(code)
      if (seen.has(id)) continue
      seen.add(id)
      tabs.push({
        id,
        kind: 'desktop',
        machineCode: code,
        label: typeof item?.label === 'string' && item.label.trim() ? item.label.trim() : code,
        status: 'connecting',
      })
    }
    const activeTabId =
      typeof parsedV1.activeCode === 'string' && seen.has(desktopTabId(parsedV1.activeCode))
        ? desktopTabId(parsedV1.activeCode)
        : null
    return { tabs, activeTabId }
  } catch {
    return { tabs: [], activeTabId: null }
  }
}

export function ConsoleTabsProvider({ children }: { children: ReactNode }) {
  const initial = useMemo(() => readStoredConsoleState(), [])
  const [tabs, setTabs] = useState<ConsoleTabItem[]>(initial.tabs)
  const [activeTabId, setActiveTabId] = useState<string | null>(initial.activeTabId)

  useEffect(() => {
    try {
      sessionStorage.removeItem(STORAGE_KEY_V1)
      if (tabs.length === 0) {
        sessionStorage.removeItem(STORAGE_KEY_V2)
      } else {
        const payload: StoredConsoleStateV2 = {
          tabs: tabs.map((t) => ({
            id: t.id,
            kind: t.kind,
            machineCode: t.machineCode,
            label: t.label,
            ...(t.terminalIndex !== undefined ? { terminalIndex: t.terminalIndex } : {}),
            ...(t.osType ? { osType: t.osType } : {}),
            ...(t.shell || t.initialShell ? { initialShell: t.shell || t.initialShell } : {}),
            ...(t.initialCwd ? { initialCwd: t.initialCwd } : {}),
          })),
          activeTabId,
        }
        sessionStorage.setItem(STORAGE_KEY_V2, JSON.stringify(payload))
      }
    } catch {
      // ignore storage errors
    }
  }, [tabs, activeTabId])

  const openTab = useCallback(({ machineCode, label, activate = true }: OpenConsoleTabInput): string => {
    const code = machineCode.trim()
    if (!code) return ''
    const id = desktopTabId(code)
    setTabs((prev) => {
      const idx = prev.findIndex((t) => t.id === id)
      if (idx >= 0) {
        if (label && label !== prev[idx].label) {
          const next = [...prev]
          next[idx] = { ...next[idx], label }
          return next
        }
        return prev
      }
      return [
        ...prev,
        {
          id,
          kind: 'desktop',
          machineCode: code,
          label: label?.trim() || code,
          status: 'connecting',
        },
      ]
    })
    if (activate) {
      setActiveTabId(id)
    }
    return id
  }, [])

  const openTerminalTab = useCallback(
    ({
      machineCode,
      label,
      osType,
      shell,
      cwd,
      activate = true,
      forceNew = false,
    }: OpenTerminalTabInput): string => {
      const code = machineCode.trim()
      if (!code) return ''
      let resolvedId = ''
      setTabs((prev) => {
        if (!forceNew) {
          const existing = prev.find((t) => t.kind === 'terminal' && t.machineCode === code)
          if (existing) {
            resolvedId = existing.id
            if (label && label !== existing.label) {
              return prev.map((t) => (t.id === existing.id ? { ...t, label } : t))
            }
            return prev
          }
        }
        const usedIndexes = new Set(
          prev
            .filter((t) => t.kind === 'terminal' && t.machineCode === code)
            .map((t) => t.terminalIndex ?? 1),
        )
        let nextIndex = 1
        while (usedIndexes.has(nextIndex)) nextIndex++
        const id = `terminal:${code}:${nextIndex}:${Date.now().toString(36)}`
        resolvedId = id
        return [
          ...prev,
          {
            id,
            kind: 'terminal',
            machineCode: code,
            label: label?.trim() || code,
            terminalIndex: nextIndex,
            osType,
            initialShell: shell,
            initialCwd: cwd,
            status: 'connecting',
          },
        ]
      })
      if (activate && resolvedId) {
        setActiveTabId(resolvedId)
      }
      return resolvedId
    },
    [],
  )

  const activateTab = useCallback((tabId: string | null) => {
    setActiveTabId(tabId)
  }, [])

  const closeTab = useCallback((tabId: string) => {
    setTabs((prev) => {
      const idx = prev.findIndex((t) => t.id === tabId)
      if (idx < 0) return prev
      const next = prev.filter((t) => t.id !== tabId)
      setActiveTabId((curr) => {
        if (curr !== tabId) return curr
        if (next.length === 0) return null
        const neighbor = next[Math.min(idx, next.length - 1)]
        return neighbor ? neighbor.id : null
      })
      return next
    })
  }, [])

  const closeAllTabs = useCallback(() => {
    setTabs([])
    setActiveTabId(null)
  }, [])

  const updateTabMeta = useCallback((tabId: string, patch: TabMetaPatch) => {
    setTabs((prev) => {
      const idx = prev.findIndex((t) => t.id === tabId)
      if (idx < 0) return prev
      const curr = prev[idx]
      if (
        (patch.label === undefined || patch.label === curr.label) &&
        (patch.status === undefined || patch.status === curr.status) &&
        (patch.channel === undefined || patch.channel === curr.channel) &&
        (patch.readOnly === undefined || patch.readOnly === curr.readOnly) &&
        (patch.terminalMode === undefined || patch.terminalMode === curr.terminalMode) &&
        (patch.shell === undefined || patch.shell === curr.shell)
      ) {
        return prev
      }
      const next = [...prev]
      next[idx] = { ...curr, ...patch }
      return next
    })
  }, [])

  const value = useMemo<ConsoleTabsContextValue>(
    () => ({
      tabs,
      activeTabId,
      openTab,
      openTerminalTab,
      activateTab,
      closeTab,
      closeAllTabs,
      updateTabMeta,
    }),
    [tabs, activeTabId, openTab, openTerminalTab, activateTab, closeTab, closeAllTabs, updateTabMeta],
  )

  return <ConsoleTabsContext.Provider value={value}>{children}</ConsoleTabsContext.Provider>
}

export function useConsoleTabs(): ConsoleTabsContextValue {
  const ctx = useContext(ConsoleTabsContext)
  if (!ctx) {
    throw new Error('useConsoleTabs must be used within a ConsoleTabsProvider')
  }
  return ctx
}
