import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import type { DocumentViewerTarget } from '@/features/knowledge/viewer-dialog'

export type RightPaneTab =
  | { kind: 'subagent'; id: string }
  | { kind: 'machine'; code: string }
  | { kind: 'kb' }

const DEFAULT_TEXT_PANE_RATIO = 46
const DEFAULT_MACHINE_PANE_RATIO = 62

export function useSplitPane(sessionId: string | null) {
  const [kbViewerTarget, setKbViewerTarget] = useState<DocumentViewerTarget | null>(null)
  const [openSubagentIds, setOpenSubagentIds] = useState<string[]>([])
  const [openMachineCodes, setOpenMachineCodes] = useState<string[]>([])
  const [activePaneTab, setActivePaneTab] = useState<RightPaneTab | null>(null)
  // 机器画面/终端默认需要更宽的右侧区域（62%），与子 Agent/文档分栏（46%）分别记忆拖拽偏好
  const [textPaneRatio, setTextPaneRatio] = useState(DEFAULT_TEXT_PANE_RATIO)
  const [machinePaneRatio, setMachinePaneRatio] = useState(DEFAULT_MACHINE_PANE_RATIO)
  const [draggingSplit, setDraggingSplit] = useState(false)
  const splitContainerRef = useRef<HTMLDivElement>(null)
  const activeKindRef = useRef<RightPaneTab['kind'] | null>(null)

  useEffect(() => {
    activeKindRef.current = activePaneTab?.kind ?? null
  }, [activePaneTab])

  useEffect(() => {
    setKbViewerTarget(null)
    setOpenSubagentIds([])
    setOpenMachineCodes([])
    setActivePaneTab(null)
  }, [sessionId])

  const openKnowledgePreview = useCallback((next: Omit<DocumentViewerTarget, 'navigationSeq'>) => {
    setKbViewerTarget((prev) => ({
      ...next,
      initialTab: next.initialTab ?? 'preview',
      navigationSeq: (prev?.navigationSeq ?? 0) + 1,
    }))
    setActivePaneTab({ kind: 'kb' })
  }, [])

  const openSubagent = useCallback((toolCallId: string) => {
    if (!toolCallId) return
    setOpenSubagentIds((prev) => (prev.includes(toolCallId) ? prev : [...prev, toolCallId]))
    setActivePaneTab({ kind: 'subagent', id: toolCallId })
  }, [])

  const openMachine = useCallback((machineCode: string) => {
    const code = machineCode.trim()
    if (!code) return
    setOpenMachineCodes((prev) => (prev.includes(code) ? prev : [...prev, code]))
    setActivePaneTab({ kind: 'machine', code })
  }, [])

  const closeSubagent = useCallback(
    (toolCallId: string) => {
      setOpenSubagentIds((prev) => {
        const idx = prev.indexOf(toolCallId)
        if (idx === -1) return prev
        const next = [...prev.slice(0, idx), ...prev.slice(idx + 1)]
        setActivePaneTab((cur) => {
          if (cur?.kind !== 'subagent' || cur.id !== toolCallId) return cur
          if (next.length > 0) {
            return { kind: 'subagent', id: next[Math.min(idx, next.length - 1)] }
          }
          if (openMachineCodes.length > 0) {
            return { kind: 'machine', code: openMachineCodes[openMachineCodes.length - 1] }
          }
          return kbViewerTarget ? { kind: 'kb' } : null
        })
        return next
      })
    },
    [kbViewerTarget, openMachineCodes],
  )

  const closeMachine = useCallback(
    (machineCode: string) => {
      setOpenMachineCodes((prev) => {
        const idx = prev.indexOf(machineCode)
        if (idx === -1) return prev
        const next = [...prev.slice(0, idx), ...prev.slice(idx + 1)]
        setActivePaneTab((cur) => {
          if (cur?.kind !== 'machine' || cur.code !== machineCode) return cur
          if (next.length > 0) {
            return { kind: 'machine', code: next[Math.min(idx, next.length - 1)] }
          }
          if (openSubagentIds.length > 0) {
            return { kind: 'subagent', id: openSubagentIds[openSubagentIds.length - 1] }
          }
          return kbViewerTarget ? { kind: 'kb' } : null
        })
        return next
      })
    },
    [kbViewerTarget, openSubagentIds],
  )

  const closeKbTab = useCallback(() => {
    setKbViewerTarget(null)
    setActivePaneTab((cur) => {
      if (cur?.kind !== 'kb') return cur
      if (openSubagentIds.length > 0) {
        return { kind: 'subagent', id: openSubagentIds[openSubagentIds.length - 1] }
      }
      if (openMachineCodes.length > 0) {
        return { kind: 'machine', code: openMachineCodes[openMachineCodes.length - 1] }
      }
      return null
    })
  }, [openSubagentIds, openMachineCodes])

  const closeRightPane = useCallback(() => {
    setKbViewerTarget(null)
    setOpenSubagentIds([])
    setOpenMachineCodes([])
    setActivePaneTab(null)
  }, [])

  const selectSubagentTab = useCallback((toolCallId: string) => {
    setActivePaneTab({ kind: 'subagent', id: toolCallId })
  }, [])

  const selectMachineTab = useCallback((machineCode: string) => {
    setActivePaneTab({ kind: 'machine', code: machineCode })
  }, [])

  const selectKbTab = useCallback(() => {
    if (kbViewerTarget) setActivePaneTab({ kind: 'kb' })
  }, [kbViewerTarget])

  const startSplitResize = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault()
    const container = splitContainerRef.current
    if (!container) return
    const isMachine = activeKindRef.current === 'machine'
    setDraggingSplit(true)
    const onMove = (ev: PointerEvent) => {
      const rect = container.getBoundingClientRect()
      if (rect.width <= 0) return
      const rightPct = ((rect.right - ev.clientX) / rect.width) * 100
      if (isMachine) {
        setMachinePaneRatio(Math.min(78, Math.max(38, Math.round(rightPct * 10) / 10)))
      } else {
        setTextPaneRatio(Math.min(68, Math.max(28, Math.round(rightPct * 10) / 10)))
      }
    }
    const onUp = () => {
      setDraggingSplit(false)
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }, [])

  const activeSubagentId = activePaneTab?.kind === 'subagent' ? activePaneTab.id : null
  const activeMachineCode = activePaneTab?.kind === 'machine' ? activePaneTab.code : null
  const sidePaneRatio = activePaneTab?.kind === 'machine' ? machinePaneRatio : textPaneRatio
  const hasRightPane = Boolean(
    (activePaneTab?.kind === 'kb' && kbViewerTarget) ||
      (activePaneTab?.kind === 'subagent' && openSubagentIds.includes(activePaneTab.id)) ||
      (activePaneTab?.kind === 'machine' && openMachineCodes.includes(activePaneTab.code)),
  )

  return {
    kbViewerTarget,
    setKbViewerTarget,
    openSubagentIds,
    openMachineCodes,
    activePaneTab,
    activeSubagentId,
    activeMachineCode,
    hasRightPane,
    sidePaneRatio,
    draggingSplit,
    splitContainerRef,
    openKnowledgePreview,
    closeKbTab,
    openSubagent,
    closeSubagent,
    selectSubagentTab,
    openMachine,
    closeMachine,
    selectMachineTab,
    selectKbTab,
    closeRightPane,
    startSplitResize,
  }
}
