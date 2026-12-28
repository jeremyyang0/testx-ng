import { useCallback, useEffect, useMemo, useRef, useState, type MutableRefObject } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { describeWorkspaceTool, toolTitle } from '@/shared/tool-summary'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import { aiApi, subscribeSessionEvents } from '../../api'
import type {
  ActionCardPayload,
  AskUserRequestPayload,
  DataViewPayload,
  GeneratedFileCardPayload,
  ScreenshotCardPayload,
  SessionStateEventPayload,
  SubagentMessagePayload,
  SubagentRunRecord,
  ToolTimingRecord,
} from '../../types'
import {
  appendLiveDataView,
  appendLiveGeneratedFile,
  appendLiveScreenshot,
  appendLiveSkill,
  appendLiveSteerUser,
  appendLiveSubagentMessage,
  appendLiveText,
  appendLiveThinking,
  applySubagentStreamEvent,
  closeLiveTurn,
  finishLiveTool,
  mergeSubagentRun,
  startLiveTool,
  updateLiveTool,
  upsertLiveAction,
  upsertLiveSubagent,
  type LiveStreamBlock,
} from '../live-stream'
import {
  formatToolArgs,
  type OptimisticUserMessage,
  type PendingSteerItem,
} from './render-blocks'

function mergePendingSteers(
  prev: PendingSteerItem[],
  incoming: Array<{ entry_id?: string; text?: string }>,
): PendingSteerItem[] {
  const normalized = incoming
    .filter((s) => s && typeof s.text === 'string' && s.text.trim())
    .map((s) => ({ id: s.entry_id || s.text!, text: s.text! }))
  if (normalized.length === 0) return prev
  const seen = new Set(prev.map((x) => x.id))
  const merged = [...prev]
  for (const s of normalized) {
    if (!seen.has(s.id)) {
      seen.add(s.id)
      merged.push(s)
    }
  }
  return merged
}

function mergePendingUi(
  prev: AskUserRequestPayload[],
  incoming: AskUserRequestPayload[],
): AskUserRequestPayload[] {
  const valid = incoming.filter((x) => x && typeof x.request_id === 'string' && x.request_id)
  if (valid.length === 0) return prev
  const seen = new Set(prev.map((x) => x.request_id))
  const merged = [...prev]
  for (const req of valid) {
    if (!seen.has(req.request_id)) {
      seen.add(req.request_id)
      merged.push(req)
    }
  }
  return merged
}

export function useSessionStream({
  sessionId,
  sendingRef,
  onReclaimedSteers,
}: {
  sessionId: string | null
  sendingRef: MutableRefObject<boolean>
  onReclaimedSteers: (texts: string[]) => void
}) {
  const qc = useQueryClient()
  const [running, setRunning] = useState(false)
  const [optimisticUser, setOptimisticUser] = useState<OptimisticUserMessage | null>(null)
  const [liveBlocks, setLiveBlocks] = useState<LiveStreamBlock[]>([])
  const [liveActions, setLiveActions] = useState<ActionCardPayload[]>([])
  const [liveEvidences, setLiveEvidences] = useState<Record<string, KbEvidenceItem>>({})
  const [pendingAsks, setPendingAsks] = useState<AskUserRequestPayload[]>([])
  const [queuedSteers, setQueuedSteers] = useState<PendingSteerItem[]>([])
  const [liveContextTokens, setLiveContextTokens] = useState<number | null>(null)
  const [runStartedAt, setRunStartedAt] = useState<number | null>(null)
  const [streamResynced, setStreamResynced] = useState(false)
  const [clockOffsetMs, setClockOffsetMs] = useState(0)
  const [toolTimings, setToolTimings] = useState<Record<string, ToolTimingRecord>>({})
  const [subagentRuns, setSubagentRuns] = useState<Record<string, SubagentRunRecord>>({})
  const [streamError, setStreamError] = useState<string | null>(null)
  const [sendTick, setSendTick] = useState(0)

  const liveBlockSeqRef = useRef(0)
  const runningRef = useRef(running)
  const hasRunningSubagentRef = useRef(false)
  const onReclaimedSteersRef = useRef(onReclaimedSteers)
  useEffect(() => {
    runningRef.current = running
    hasRunningSubagentRef.current = Object.values(subagentRuns).some((r) => r.status === 'running')
    onReclaimedSteersRef.current = onReclaimedSteers
  })

  const clearLiveTurnState = useCallback(() => {
    setOptimisticUser(null)
    setLiveBlocks([])
    setQueuedSteers([])
    setPendingAsks([])
    setLiveContextTokens(null)
    setRunStartedAt(null)
    setStreamResynced(false)
  }, [])

  const mergeToolTimings = useCallback((incoming?: Record<string, ToolTimingRecord>) => {
    if (!incoming || typeof incoming !== 'object') return
    const entries = Object.entries(incoming)
    if (entries.length === 0) return
    setToolTimings((prev) => {
      let changed = false
      const next = { ...prev }
      for (const [id, rec] of entries) {
        if (!id || !rec || typeof rec.started_at !== 'number') continue
        const cur = next[id]
        if (
          !cur ||
          cur.started_at !== rec.started_at ||
          cur.ended_at !== rec.ended_at ||
          cur.duration_ms !== rec.duration_ms
        ) {
          next[id] = {
            started_at: rec.started_at,
            ended_at: rec.ended_at ?? cur?.ended_at,
            duration_ms: rec.duration_ms ?? cur?.duration_ms,
          }
          changed = true
        }
      }
      return changed ? next : prev
    })
  }, [])

  const mergeSubagentRuns = useCallback((incoming?: Record<string, SubagentRunRecord>) => {
    if (!incoming || typeof incoming !== 'object') return
    const entries = Object.entries(incoming)
    if (entries.length === 0) return
    setSubagentRuns((prev) => {
      const next = { ...prev }
      for (const [id, rec] of entries) {
        if (!id || !rec || typeof rec !== 'object') continue
        next[id] = mergeSubagentRun(next[id], { ...rec, tool_call_id: rec.tool_call_id || id })
      }
      return next
    })
  }, [])

  // 运行期间（含后台子 Agent 仍在运行）启用 8s 兜底状态对账，即使反代阻断或丢帧也绝不永久卡在「运行中」
  const detailQuery = useQuery({
    queryKey: ['ai-session-detail', sessionId],
    queryFn: () => aiApi.getSession(sessionId!),
    enabled: Boolean(sessionId),
    refetchInterval: (query) => {
      if (!sessionId) return false
      if (runningRef.current || hasRunningSubagentRef.current || query.state.data?.running) {
        return 8_000
      }
      return false
    },
  })

  // 从 detailQuery 同步真实运行态、待送达 steer、待答复 UI 提问与服务端计时，并在 run 结束时彻底清理瞬态
  useEffect(() => {
    const data = detailQuery.data
    if (!data) return
    if (typeof data.server_time_ms === 'number' && Number.isFinite(data.server_time_ms)) {
      setClockOffsetMs(data.server_time_ms - Date.now())
    }
    if (data.tool_timings) {
      mergeToolTimings(data.tool_timings)
    }
    if (data.subagent_runs) {
      mergeSubagentRuns(data.subagent_runs)
    }
    if (!sendingRef.current) {
      setRunning((prev) => {
        if (prev && !data.running) {
          clearLiveTurnState()
        }
        return data.running
      })
    }
    if (data.running) {
      if (typeof data.run_started_at === 'number' && data.run_started_at > 0) {
        setRunStartedAt(data.run_started_at)
      }
      if (Array.isArray(data.pending_steers) && data.pending_steers.length > 0) {
        setQueuedSteers((prev) => mergePendingSteers(prev, data.pending_steers!))
      }
      if (Array.isArray(data.pending_ui) && data.pending_ui.length > 0) {
        setPendingAsks((prev) => mergePendingUi(prev, data.pending_ui!))
      }
    } else if (!sendingRef.current) {
      clearLiveTurnState()
    }
  }, [detailQuery.data, sendingRef, clearLiveTurnState, mergeToolTimings, mergeSubagentRuns])

  // 页面切回前台或网络恢复时主动对账，防止笔记本休眠/切网后状态滞后
  useEffect(() => {
    if (!sessionId) return
    const resync = () => {
      if (runningRef.current) {
        void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      }
    }
    const onVisibility = () => {
      if (document.visibilityState === 'visible') resync()
    }
    window.addEventListener('online', resync)
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      window.removeEventListener('online', resync)
      document.removeEventListener('visibilitychange', onVisibility)
    }
  }, [sessionId, qc])

  // 切换会话时重置瞬态流式状态并订阅 SSE
  useEffect(() => {
    setRunning(false)
    clearLiveTurnState()
    setClockOffsetMs(0)
    setToolTimings({})
    setSubagentRuns({})
    setLiveActions([])
    setLiveEvidences({})
    setStreamError(null)
    if (!sessionId) return

    const nextLiveId = (prefix: string) => `__draft_${prefix}_${++liveBlockSeqRef.current}__`

    const unsub = subscribeSessionEvents(
      sessionId,
      0,
      (ev, data) => {
        const payload = (data && typeof data === 'object' ? data : {}) as Record<string, unknown>
        switch (ev) {
          case 'session_state': {
            const st = payload as unknown as SessionStateEventPayload
            if (typeof st.server_time_ms === 'number' && Number.isFinite(st.server_time_ms)) {
              setClockOffsetMs(st.server_time_ms - Date.now())
            }
            if (st.tool_timings) {
              mergeToolTimings(st.tool_timings)
            }
            if (st.subagent_runs) {
              mergeSubagentRuns(st.subagent_runs)
            }
            const serverRunning = Boolean(st.running)
            if (!sendingRef.current) {
              setRunning(serverRunning)
            }
            if (!serverRunning) {
              if (!sendingRef.current) {
                clearLiveTurnState()
                void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
              }
            } else {
              if (typeof st.run_started_at === 'number' && st.run_started_at > 0) {
                setRunStartedAt(st.run_started_at)
              }
              if (Array.isArray(st.pending_steers)) {
                setQueuedSteers((prev) => mergePendingSteers(prev, st.pending_steers!))
              }
              if (Array.isArray(st.pending_ui)) {
                setPendingAsks((prev) => mergePendingUi(prev, st.pending_ui!))
              }
              if (st.resync_required) {
                setStreamResynced(true)
                setLiveBlocks([])
                void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
              }
            }
            break
          }
          case 'agent_start': {
            setRunning(true)
            setStreamError(null)
            setStreamResynced(false)
            const ts = typeof payload.ts === 'number' && payload.ts > 0 ? payload.ts : undefined
            if (ts) setRunStartedAt(ts)
            setLiveBlocks((prev) => closeLiveTurn(prev))
            break
          }
          case 'turn_start': {
            setRunning(true)
            setStreamError(null)
            const ts = typeof payload.ts === 'number' && payload.ts > 0 ? payload.ts : Date.now()
            // 多轮工具循环里 turn_start 会重复触发，仅在尚未记录整轮起始时间时写入，防止总时长被重置
            setRunStartedAt((prev) => prev ?? ts)
            setLiveBlocks((prev) => closeLiveTurn(prev))
            break
          }
          case 'turn_end': {
            setLiveBlocks((prev) => closeLiveTurn(prev))
            const u = payload.usage as { context_tokens?: number; input?: number } | undefined
            const ctxTok =
              typeof u?.context_tokens === 'number' && u.context_tokens > 0
                ? u.context_tokens
                : typeof u?.input === 'number' && u.input > 0
                  ? u.input
                  : null
            if (ctxTok !== null) {
              setLiveContextTokens(ctxTok)
            }
            break
          }
          case 'thinking_delta': {
            const delta = String(payload.delta || '')
            if (delta) setLiveBlocks((prev) => appendLiveThinking(prev, delta, nextLiveId))
            break
          }
          case 'text_delta': {
            const delta = String(payload.delta || '')
            if (delta) setLiveBlocks((prev) => appendLiveText(prev, delta, nextLiveId))
            break
          }
          case 'tool_start': {
            const toolName = String(payload.tool_name || 'tool')
            const rawArgs = payload.args ?? payload.arguments
            const id = String(payload.tool_call_id || nextLiveId('tool'))
            const startedAt =
              typeof payload.started_at === 'number' && payload.started_at > 0
                ? payload.started_at
                : Date.now()
            if (payload.tool_call_id) {
              mergeToolTimings({ [id]: { started_at: startedAt } })
            }
            if (toolName === 'subagent') {
              const argsObj =
                rawArgs && typeof rawArgs === 'object' && !Array.isArray(rawArgs)
                  ? (rawArgs as Record<string, unknown>)
                  : {}
              setSubagentRuns((prev) => ({
                ...prev,
                [id]: mergeSubagentRun(prev[id], {
                  tool_call_id: id,
                  role:
                    typeof argsObj.role === 'string' && argsObj.role.trim()
                      ? argsObj.role.trim()
                      : '专项分析助手',
                  task: typeof argsObj.task === 'string' ? argsObj.task : '',
                  context: typeof argsObj.context === 'string' ? argsObj.context : undefined,
                  mode: typeof argsObj.mode === 'string' ? argsObj.mode : 'readonly',
                  status: 'running',
                  status_label: '运行中',
                  started_at: startedAt,
                }),
              }))
              setLiveBlocks((prev) => upsertLiveSubagent(prev, id, nextLiveId))
              break
            }
            const summary = describeWorkspaceTool(toolName, rawArgs)
            setLiveBlocks((prev) =>
              startLiveTool(
                prev,
                {
                  id,
                  role: 'tool',
                  title: toolTitle(summary, 'running'),
                  text: '',
                  args: formatToolArgs(rawArgs),
                  toolName,
                  rawArgs,
                  pending: true,
                  startedAt,
                  tool: { ...summary, state: 'running' },
                },
                nextLiveId,
              ),
            )
            break
          }
          case 'tool_update': {
            const toolName = String(payload.tool_name || '')
            if (toolName === 'subagent') break
            const callId = payload.tool_call_id ? String(payload.tool_call_id) : null
            const preview = typeof payload.preview === 'string' ? payload.preview : ''
            if (preview) {
              setLiveBlocks((prev) =>
                updateLiveTool(prev, callId, (cur) => ({
                  ...cur,
                  text: preview,
                })),
              )
            }
            break
          }
          case 'tool_end': {
            const toolName = String(payload.tool_name || 'tool')
            const callId = payload.tool_call_id ? String(payload.tool_call_id) : null
            const isErr = Boolean(payload.is_error)
            const endedAt =
              typeof payload.ended_at === 'number' && payload.ended_at > 0
                ? payload.ended_at
                : Date.now()
            const evStartedAt =
              typeof payload.started_at === 'number' && payload.started_at > 0
                ? payload.started_at
                : undefined
            const evDurationMs =
              typeof payload.duration_ms === 'number' && payload.duration_ms >= 0
                ? payload.duration_ms
                : undefined
            if (callId && evStartedAt !== undefined) {
              mergeToolTimings({
                [callId]: {
                  started_at: evStartedAt,
                  ended_at: endedAt,
                  duration_ms: evDurationMs ?? Math.max(0, endedAt - evStartedAt),
                },
              })
            }
            if (toolName === 'subagent') {
              // 异步 subagent 工具返回仅代表“后台已启动”，不应将仍在运行的子 Agent 强制标为 done
              if (callId && isErr) {
                const preview = typeof payload.preview === 'string' ? payload.preview : ''
                setSubagentRuns((prev) => {
                  const cur = prev[callId]
                  return {
                    ...prev,
                    [callId]: mergeSubagentRun(cur, {
                      tool_call_id: callId,
                      status: 'failed',
                      status_label: '启动失败',
                      started_at: evStartedAt ?? cur?.started_at,
                      ended_at: endedAt,
                      duration_ms:
                        evDurationMs ??
                        (evStartedAt ? Math.max(0, endedAt - evStartedAt) : cur?.duration_ms),
                      error: preview || cur?.error || '启动失败',
                    }),
                  }
                })
              }
              break
            }
            setLiveBlocks((prev) =>
              finishLiveTool(prev, callId, toolName, isErr, (cur) => {
                const summary = cur.tool ?? describeWorkspaceTool(toolName)
                const nextState = isErr ? 'failed' : 'done'
                const preview = typeof payload.preview === 'string' ? payload.preview : ''
                const startedAt = evStartedAt ?? cur.startedAt
                const durationMs =
                  evDurationMs ?? (startedAt ? Math.max(0, endedAt - startedAt) : undefined)
                return {
                  ...cur,
                  pending: false,
                  startedAt,
                  durationMs,
                  title: toolTitle(summary, nextState),
                  text: preview || cur.text,
                  tool: { ...summary, state: nextState },
                }
              }),
            )
            break
          }
          case 'subagent_start': {
            const rec = payload as unknown as SubagentRunRecord
            if (rec?.tool_call_id) {
              setSubagentRuns((prev) => ({
                ...prev,
                [rec.tool_call_id]: mergeSubagentRun(prev[rec.tool_call_id], rec),
              }))
              setLiveBlocks((prev) => upsertLiveSubagent(prev, rec.tool_call_id, nextLiveId))
            }
            break
          }
          case 'subagent_event': {
            const callId = typeof payload.tool_call_id === 'string' ? payload.tool_call_id : ''
            if (callId) {
              setSubagentRuns((prev) => {
                const cur =
                  prev[callId] ??
                  mergeSubagentRun(undefined, { tool_call_id: callId, status: 'running' })
                return {
                  ...prev,
                  [callId]: applySubagentStreamEvent(cur, payload),
                }
              })
            }
            break
          }
          case 'subagent_end': {
            const rec = payload as unknown as SubagentRunRecord
            if (rec?.tool_call_id) {
              setSubagentRuns((prev) => ({
                ...prev,
                [rec.tool_call_id]: mergeSubagentRun(prev[rec.tool_call_id], rec),
              }))
            }
            break
          }
          case 'subagent_message': {
            const msg = payload as unknown as SubagentMessagePayload
            if (msg?.id) {
              if (msg.waking_parent) {
                setRunning(true)
                setStreamError(null)
                setRunStartedAt((prev) => prev ?? Date.now())
              }
              setLiveBlocks((prev) => appendLiveSubagentMessage(prev, msg))
              if (!runningRef.current && !msg.waking_parent) {
                void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
              }
            }
            break
          }
          case 'skill_loaded': {
            const skillName =
              (typeof payload.name === 'string' && payload.name.trim()) ||
              (typeof payload.slug === 'string' && payload.slug.trim()) ||
              '业务技能'
            const skillFile =
              typeof payload.file === 'string' && payload.file.trim() ? payload.file.trim() : undefined
            const skillDesc =
              typeof payload.description === 'string' && payload.description.trim()
                ? payload.description.trim()
                : undefined
            setLiveBlocks((prev) =>
              appendLiveSkill(prev, { name: skillName, file: skillFile, description: skillDesc }, nextLiveId),
            )
            break
          }
          case 'action_card': {
            const card = data as ActionCardPayload
            setLiveActions((prev) => {
              const idx = prev.findIndex((x) => x.audit.id === card.audit.id)
              if (idx >= 0) return [...prev.slice(0, idx), card, ...prev.slice(idx + 1)]
              return [...prev, card]
            })
            setLiveBlocks((prev) => upsertLiveAction(prev, card))
            break
          }
          case 'session_compacted':
            setRunning(false)
            clearLiveTurnState()
            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
            break
          case 'data_view':
            setLiveBlocks((prev) => appendLiveDataView(prev, data as DataViewPayload))
            break
          case 'screenshot_captured':
            setLiveBlocks((prev) => appendLiveScreenshot(prev, data as ScreenshotCardPayload))
            break
          case 'file_generated':
            setLiveBlocks((prev) => appendLiveGeneratedFile(prev, data as GeneratedFileCardPayload))
            break
          case 'knowledge_evidences': {
            const arr = Array.isArray(payload.evidences) ? (payload.evidences as KbEvidenceItem[]) : []
            if (arr.length > 0) {
              setLiveEvidences((prev) => {
                const next = { ...prev }
                for (const item of arr) {
                  if (item?.ref) next[item.ref] = item
                }
                return next
              })
            }
            break
          }
          case 'ui_request': {
            const req = data as AskUserRequestPayload
            if (req?.request_id) {
              setPendingAsks((prev) => mergePendingUi(prev, [req]))
            }
            break
          }
          case 'ui_resolved':
            setPendingAsks((prev) => prev.filter((x) => x.request_id !== payload.request_id))
            break
          case 'steer_enqueued': {
            const text = typeof payload.text === 'string' ? payload.text.trim() : ''
            const id =
              typeof payload.entry_id === 'string' && payload.entry_id
                ? payload.entry_id
                : `steer-${Date.now()}-${text}`
            if (text) {
              setQueuedSteers((prev) => (prev.some((x) => x.id === id) ? prev : [...prev, { id, text }]))
            }
            break
          }
          case 'steer_delivered': {
            const text = typeof payload.text === 'string' ? payload.text.trim() : ''
            const id = typeof payload.entry_id === 'string' && payload.entry_id ? payload.entry_id : ''
            setQueuedSteers((prev) => {
              if (id) {
                const idx = prev.findIndex((x) => x.id === id)
                if (idx >= 0) return [...prev.slice(0, idx), ...prev.slice(idx + 1)]
              }
              if (text) {
                const idx = prev.findIndex((x) => x.text === text)
                if (idx >= 0) return [...prev.slice(0, idx), ...prev.slice(idx + 1)]
              }
              return prev.slice(1)
            })
            if (text) {
              setLiveBlocks((prev) =>
                appendLiveSteerUser(prev, id ? `__draft_steer_user_${id}__` : nextLiveId('steer_user'), text),
              )
              setSendTick((n) => n + 1)
            }
            break
          }
          case 'action_updated':
            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
            break
          case 'run_completed':
          case 'aborted': {
            setRunning(false)
            clearLiveTurnState()
            if (ev === 'run_completed' && Array.isArray(payload.reclaimed_steer) && payload.reclaimed_steer.length > 0) {
              const reclaimed = (payload.reclaimed_steer as unknown[])
                .filter((x): x is string => typeof x === 'string' && Boolean(x.trim()))
                .map((t) => t.trim())
              if (reclaimed.length > 0) {
                onReclaimedSteersRef.current(reclaimed)
              }
            }
            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
            void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
            break
          }
          case 'run_error':
            setRunning(false)
            clearLiveTurnState()
            setStreamError(String(payload.message || '执行出错'))
            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
            break
        }
      },
      undefined,
      {
        onOpen: (isReconnect) => {
          if (isReconnect) {
            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          }
        },
        onFatalError: (status) => {
          setRunning(false)
          clearLiveTurnState()
          if (status === 404) {
            setStreamError('当前会话不存在或已被删除')
          }
        },
      },
    )
    return unsub
  }, [sessionId, qc, sendingRef, clearLiveTurnState, mergeToolTimings, mergeSubagentRuns])

  const evidencesMap = useMemo(() => {
    const map: Record<string, KbEvidenceItem> = {}
    if (detailQuery.data?.evidences && typeof detailQuery.data.evidences === 'object') {
      for (const [ref, ev] of Object.entries(detailQuery.data.evidences)) {
        if (ev?.ref) map[ev.ref] = ev
        else if (ref && ev) map[ref] = { ...ev, ref }
      }
    }
    for (const m of detailQuery.data?.messages || []) {
      if (m.role === 'tool' && m.details && Array.isArray(m.details.evidences)) {
        for (const ev of m.details.evidences as KbEvidenceItem[]) {
          if (ev?.ref) map[ev.ref] = ev
        }
      }
    }
    for (const run of Object.values(subagentRuns)) {
      if (Array.isArray(run.evidences)) {
        for (const ev of run.evidences) {
          if (ev?.ref) map[ev.ref] = ev
        }
      }
    }
    return { ...map, ...liveEvidences }
  }, [detailQuery.data?.evidences, detailQuery.data?.messages, subagentRuns, liveEvidences])

  return {
    detailQuery,
    running,
    setRunning,
    optimisticUser,
    setOptimisticUser,
    liveBlocks,
    setLiveBlocks,
    liveActions,
    setLiveActions,
    pendingAsks,
    setPendingAsks,
    queuedSteers,
    setQueuedSteers,
    liveContextTokens,
    runStartedAt,
    setRunStartedAt,
    streamResynced,
    runBaseMessageCount: detailQuery.data?.run_base_message_count ?? null,
    clockOffsetMs,
    toolTimings,
    subagentRuns,
    streamError,
    setStreamError,
    sendTick,
    setSendTick,
    evidencesMap,
    clearLiveTurnState,
  }
}
