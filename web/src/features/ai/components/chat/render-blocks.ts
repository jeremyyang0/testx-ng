import { describeWorkspaceTool, toolTitle } from '@/shared/tool-summary'
import type { KbEvidenceItem, KbScopeChip } from '@/features/knowledge/types'
import type {
  ActionAuditRecord,
  ActionCardPayload,
  AttachmentRecord,
  ContextMention,
  DataViewPayload,
  DisplayMessage,
  GeneratedFileCardPayload,
  ScreenshotCardPayload,
  SubagentMessagePayload,
  SubagentRunRecord,
  SubagentTraceBlock,
  ToolTimingRecord,
  UserContextTag,
  UserMessageAttachment,
  UserMessageImage,
} from '../../types'
import { mergeSubagentRun, type LiveStreamBlock } from '../live-stream'
import type { ActivityItem, SkillLoadedInfo } from '../message-parts'

export const COMPOSER_TOOL =
  'ws-press h-7 gap-1.5 rounded-md border-transparent bg-transparent px-2.5 text-xs font-normal text-foreground/70 shadow-none hover:bg-muted hover:text-foreground dark:border-transparent dark:bg-transparent dark:hover:bg-muted'

export function providerAccent(provider?: string): string {
  switch ((provider || '').toLowerCase()) {
    case 'openai':
      return 'text-emerald-600 dark:text-emerald-400'
    case 'deepseek':
      return 'text-blue-600 dark:text-blue-400'
    case 'qwen':
    case 'vllm':
      return 'text-violet-600 dark:text-violet-400'
    case 'zhipu':
      return 'text-indigo-600 dark:text-indigo-400'
    case 'openrouter':
      return 'text-amber-600 dark:text-amber-400'
    default:
      return 'text-primary'
  }
}

export type RenderedBlock =
  | {
      kind: 'user'
      id: string
      text: string
      entryId?: string
      contextTags?: UserContextTag[]
      images?: UserMessageImage[]
      attachments?: UserMessageAttachment[]
    }
  | { kind: 'activity'; id: string; items: ActivityItem[]; pending?: boolean; startedAt?: number; durationMs?: number }
  | { kind: 'subagent_group'; id: string; runs: SubagentRunRecord[] }
  | { kind: 'subagent_message'; id: string; payload: SubagentMessagePayload }
  | { kind: 'skill'; id: string; skill: SkillLoadedInfo }
  | { kind: 'action'; id: string; card: ActionCardPayload }
  | { kind: 'data_view'; id: string; data: DataViewPayload }
  | { kind: 'screenshot'; id: string; shot: ScreenshotCardPayload }
  | { kind: 'generated_file'; id: string; file: GeneratedFileCardPayload }
  | { kind: 'assistant'; id: string; text: string; entryId?: string; streaming?: boolean; isTurnEnd?: boolean }
  | { kind: 'compaction'; id: string; text: string; tokensBefore?: number }
  | { kind: 'status'; id: string; text: string; failed?: boolean }

export interface OptimisticUserMessage {
  text: string
  contextTags?: UserContextTag[]
  images?: UserMessageImage[]
  attachments?: UserMessageAttachment[]
}

export interface QueuedMessage {
  id: number
  text: string
  kbScopeChips: KbScopeChip[]
  contextMentions: ContextMention[]
  attachments: AttachmentRecord[]
  pageContext: Record<string, unknown> | null
}

export interface PendingSteerItem {
  id: string
  text: string
}

export function formatToolArgs(raw: unknown): string | undefined {
  if (raw == null) return undefined
  if (typeof raw === 'string') {
    const trimmed = raw.trim()
    if (!trimmed || trimmed === '{}') return undefined
    return trimmed.slice(0, 2000)
  }
  if (typeof raw === 'object') {
    if (!Array.isArray(raw) && Object.keys(raw as Record<string, unknown>).length === 0) {
      return undefined
    }
    try {
      const serialized = JSON.stringify(raw, null, 2)
      return serialized && serialized !== '{}' ? serialized.slice(0, 2000) : undefined
    } catch {
      return undefined
    }
  }
  return String(raw).slice(0, 2000)
}

export function formatCompactTokens(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return '0'
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`
  if (tokens >= 10_000) return `${Math.round(tokens / 1000)}k`
  if (tokens >= 1_000) return `${(tokens / 1000).toFixed(1)}k`
  return String(Math.round(tokens))
}

function extractAuditFromDetails(details: Record<string, unknown>): ActionAuditRecord | null {
  const raw = details.audit
  if (!raw || typeof raw !== 'object') return null
  const rec = raw as Record<string, unknown>
  if (typeof rec.id !== 'string' || !rec.id.trim()) return null
  return raw as ActionAuditRecord
}

function isDirectOrBypassAudit(audit: ActionAuditRecord | undefined, autoExec?: boolean): boolean {
  if (autoExec) return true
  const req = audit?.request_data
  if (!req || typeof req !== 'object') return false
  if (req.direct === true) return true
  const ep = typeof req.entry_point === 'string' ? req.entry_point.trim().toLowerCase() : ''
  return ep === 'submit' || ep === 'execute'
}

function extractDataViewFromDetails(
  idFallback: string,
  details: Record<string, unknown>,
): DataViewPayload | null {
  if (details.show_to_user === false) return null
  const nested = details.data_view
  if (nested && typeof nested === 'object') {
    const dv = nested as Record<string, unknown>
    if (Array.isArray(dv.columns) && Array.isArray(dv.rows)) {
      return {
        id: typeof dv.id === 'string' && dv.id ? dv.id : idFallback,
        title: typeof dv.title === 'string' && dv.title ? dv.title : '统计分析结果',
        dataset: typeof dv.dataset === 'string' ? dv.dataset : '',
        columns: dv.columns as DataViewPayload['columns'],
        rows: dv.rows as DataViewPayload['rows'],
        truncated: Boolean(dv.truncated),
        chart_hint: typeof dv.chart_hint === 'string' ? dv.chart_hint : undefined,
      }
    }
  }
  if (Array.isArray(details.columns) && Array.isArray(details.rows)) {
    return {
      id: idFallback,
      title: typeof details.title === 'string' && details.title ? details.title : '统计分析结果',
      dataset: typeof details.dataset === 'string' ? details.dataset : '',
      columns: details.columns as DataViewPayload['columns'],
      rows: details.rows as DataViewPayload['rows'],
      truncated: Boolean(details.truncated),
      chart_hint: typeof details.chart_hint === 'string' ? details.chart_hint : undefined,
    }
  }
  return null
}

function extractScreenshotFromDetails(details: Record<string, unknown>): ScreenshotCardPayload | null {
  if (typeof details.machine_code !== 'string' || !details.machine_code.trim()) return null
  if (!details.image_url && !details.attachment_id) return null
  return {
    machine_code: details.machine_code,
    width: Number(details.width || 0),
    height: Number(details.height || 0),
    backend: typeof details.backend === 'string' ? details.backend : 'unknown',
    attachment_id: typeof details.attachment_id === 'string' ? details.attachment_id : undefined,
    image_url: typeof details.image_url === 'string' ? details.image_url : null,
    compressed_bytes: typeof details.compressed_bytes === 'number' ? details.compressed_bytes : undefined,
  }
}

function extractGeneratedFileFromDetails(
  details: Record<string, unknown>,
): GeneratedFileCardPayload | null {
  const raw =
    details.file_card && typeof details.file_card === 'object'
      ? (details.file_card as Record<string, unknown>)
      : details
  const aid = typeof raw.attachment_id === 'string' ? raw.attachment_id.trim() : ''
  const filename = typeof raw.filename === 'string' ? raw.filename.trim() : ''
  if (!aid || !filename) return null
  return {
    attachment_id: aid,
    filename,
    description: typeof raw.description === 'string' ? raw.description : undefined,
    mime_type: typeof raw.mime_type === 'string' ? raw.mime_type : undefined,
    extension: typeof raw.extension === 'string' ? raw.extension : undefined,
    size_bytes: Number(raw.size_bytes || 0),
    line_count: Number(raw.line_count || 0),
    preview: typeof raw.preview === 'string' ? raw.preview : undefined,
    preview_truncated: Boolean(raw.preview_truncated),
    content_url: typeof raw.content_url === 'string' ? raw.content_url : undefined,
    download_url: typeof raw.download_url === 'string' ? raw.download_url : undefined,
    expires_at: typeof raw.expires_at === 'string' ? raw.expires_at : undefined,
  }
}

function summarizeActivityTiming(
  items: ActivityItem[],
  fallbackStart?: number,
  toolTimings?: Record<string, ToolTimingRecord>,
): { startedAt?: number; durationMs?: number } {
  let minStart: number | undefined =
    typeof fallbackStart === 'number' && fallbackStart > 0 ? fallbackStart : undefined
  let maxEnd: number | undefined
  for (const item of items) {
    if (typeof item.startedAt === 'number' && item.startedAt > 0) {
      minStart = minStart === undefined ? item.startedAt : Math.min(minStart, item.startedAt)
      if (typeof item.durationMs === 'number' && item.durationMs >= 0) {
        const ended = item.startedAt + item.durationMs
        maxEnd = maxEnd === undefined ? ended : Math.max(maxEnd, ended)
      }
    }
    const rec = toolTimings?.[item.id]
    if (rec && typeof rec.started_at === 'number' && rec.started_at > 0) {
      minStart = minStart === undefined ? rec.started_at : Math.min(minStart, rec.started_at)
      const ended =
        typeof rec.ended_at === 'number' && rec.ended_at >= rec.started_at
          ? rec.ended_at
          : typeof rec.duration_ms === 'number' && rec.duration_ms >= 0
            ? rec.started_at + rec.duration_ms
            : undefined
      if (ended !== undefined) {
        maxEnd = maxEnd === undefined ? ended : Math.max(maxEnd, ended)
      }
    }
  }
  const hasPending = items.some((x) => x.pending)
  const durationMs =
    !hasPending && minStart !== undefined && maxEnd !== undefined && maxEnd >= minStart
      ? maxEnd - minStart
      : undefined
  return { startedAt: minStart, durationMs }
}

function parseArgsObject(raw: unknown): Record<string, unknown> {
  if (!raw) return {}
  if (typeof raw === 'object' && !Array.isArray(raw)) return raw as Record<string, unknown>
  if (typeof raw === 'string') {
    try {
      const parsed = JSON.parse(raw)
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        return parsed as Record<string, unknown>
      }
    } catch {
      // ignore
    }
  }
  return {}
}

function stripSubagentSummaryHeader(rawText: string): string {
  const trimmed = (rawText || '').trim()
  if (!trimmed.startsWith('[子 Agent ')) return trimmed
  const sepIdx = trimmed.indexOf('\n---\n')
  if (sepIdx >= 0) {
    return trimmed.slice(sepIdx + 5).trim()
  }
  return trimmed
}

function normalizePersistedSubagentTrace(
  raw: unknown,
  fallbackId: string,
): SubagentRunRecord | null {
  if (!raw || typeof raw !== 'object') return null
  const obj = raw as Record<string, unknown>
  const toolCallId =
    typeof obj.tool_call_id === 'string' && obj.tool_call_id.trim()
      ? obj.tool_call_id.trim()
      : fallbackId
  if (!toolCallId) return null
  const blocks = Array.isArray(obj.blocks) ? (obj.blocks as SubagentTraceBlock[]) : []
  return {
    tool_call_id: toolCallId,
    child_session_id: typeof obj.child_session_id === 'string' ? obj.child_session_id : undefined,
    role: typeof obj.role === 'string' && obj.role.trim() ? obj.role.trim() : '专项分析助手',
    task: typeof obj.task === 'string' ? obj.task : '',
    context: typeof obj.context === 'string' ? obj.context : undefined,
    mode: typeof obj.mode === 'string' && obj.mode ? obj.mode : 'readonly',
    downgraded_from_full: Boolean(obj.downgraded_from_full),
    status: typeof obj.status === 'string' && obj.status ? obj.status : 'done',
    status_label: typeof obj.status_label === 'string' ? obj.status_label : undefined,
    started_at: typeof obj.started_at === 'number' && obj.started_at > 0 ? obj.started_at : undefined,
    ended_at: typeof obj.ended_at === 'number' && obj.ended_at > 0 ? obj.ended_at : undefined,
    duration_ms:
      typeof obj.duration_ms === 'number' && obj.duration_ms >= 0 ? obj.duration_ms : undefined,
    turns: typeof obj.turns === 'number' ? obj.turns : 0,
    tool_calls: typeof obj.tool_calls === 'number' ? obj.tool_calls : 0,
    last_sub_seq: typeof obj.last_sub_seq === 'number' ? obj.last_sub_seq : 0,
    error: typeof obj.error === 'string' ? obj.error : undefined,
    evidences: Array.isArray(obj.evidences) ? (obj.evidences as KbEvidenceItem[]) : undefined,
    blocks,
  }
}

function buildSubagentRunFromToolMessage(
  m: DisplayMessage,
  matchedArgs: unknown,
  liveRuns?: Record<string, SubagentRunRecord>,
  toolTimings?: Record<string, ToolTimingRecord>,
): SubagentRunRecord {
  const callId = m.tool_call_id || m.id
  const details = (m.details && typeof m.details === 'object' ? m.details : {}) as Record<string, unknown>
  const argsObj = parseArgsObject(matchedArgs)
  const timingRec = toolTimings?.[callId]
  const liveRec = liveRuns?.[callId]
  const persistedTrace = normalizePersistedSubagentTrace(details.subagent_trace, callId)
  const stepsLog = Array.isArray(details.steps_log)
    ? (details.steps_log as unknown[]).filter((x): x is string => typeof x === 'string')
    : undefined
  const fallbackText = stripSubagentSummaryHeader(m.text || '')

  const isAsyncLaunch = Boolean(details.async) || details.status === 'running'
  const statusLabel =
    typeof details.status_label === 'string'
      ? details.status_label
      : typeof details.status === 'string'
        ? details.status
        : undefined
  const inferredStatus = m.is_error
    ? 'failed'
    : isAsyncLaunch
      ? 'running'
      : statusLabel?.includes('失败')
        ? 'failed'
        : statusLabel?.includes('中止') || statusLabel?.includes('挂起')
          ? 'aborted'
          : 'done'

  const base: SubagentRunRecord = {
    tool_call_id: callId,
    child_session_id:
      (typeof details.subagent_id === 'string' && details.subagent_id) ||
      (typeof details.child_session_id === 'string' ? details.child_session_id : undefined),
    role:
      (typeof details.role === 'string' && details.role.trim()) ||
      (typeof argsObj.role === 'string' && argsObj.role.trim()) ||
      '专项分析助手',
    task: typeof argsObj.task === 'string' ? argsObj.task : '',
    context: typeof argsObj.context === 'string' ? argsObj.context : undefined,
    mode:
      (typeof details.mode === 'string' && details.mode) ||
      (typeof argsObj.mode === 'string' && argsObj.mode) ||
      'readonly',
    downgraded_from_full: Boolean(details.downgraded_from_full),
    status: inferredStatus,
    status_label:
      statusLabel || (inferredStatus === 'failed' ? '执行失败' : inferredStatus === 'running' ? '运行中' : '已完成'),
    started_at: timingRec?.started_at,
    ended_at: isAsyncLaunch ? undefined : timingRec?.ended_at,
    duration_ms: isAsyncLaunch ? undefined : timingRec?.duration_ms,
    turns: typeof details.turns === 'number' ? details.turns : 0,
    tool_calls: typeof details.tool_calls === 'number' ? details.tool_calls : 0,
    error: m.is_error ? m.text || '执行失败' : undefined,
    steps_log: stepsLog,
    fallback_text: isAsyncLaunch ? undefined : fallbackText || undefined,
    blocks: [],
  }

  let merged = base
  if (persistedTrace) {
    merged = mergeSubagentRun(merged, {
      ...persistedTrace,
      steps_log: stepsLog ?? persistedTrace.steps_log,
      fallback_text: isAsyncLaunch ? persistedTrace.fallback_text : fallbackText || persistedTrace.fallback_text,
    })
  }
  if (liveRec) {
    merged = mergeSubagentRun(merged, {
      ...liveRec,
      steps_log: stepsLog ?? liveRec.steps_log,
      fallback_text: isAsyncLaunch ? liveRec.fallback_text : fallbackText || liveRec.fallback_text,
    })
  }
  return merged
}

export function buildRenderedBlocks(
  messages: DisplayMessage[],
  live: {
    running: boolean
    optimisticUser: OptimisticUserMessage | null
    blocks: LiveStreamBlock[]
    actions: ActionCardPayload[]
    resynced?: boolean
    runBaseMessageCount?: number | null
    detailRunning?: boolean
  },
  persisted: {
    audits: ActionAuditRecord[]
    cards: Array<{ type: string; data: unknown; timestamp: number }>
  },
  timing?: {
    toolTimings?: Record<string, ToolTimingRecord>
    runStartedAt?: number | null
    subagentRuns?: Record<string, SubagentRunRecord>
  },
): RenderedBlock[] {
  const toolTimings = timing?.toolTimings
  const liveSubagentRuns = timing?.subagentRuns
  const runStartedAt =
    typeof timing?.runStartedAt === 'number' && timing.runStartedAt > 0
      ? timing.runStartedAt
      : undefined
  const blocks: RenderedBlock[] = []
  let pendingActivity: ActivityItem[] = []
  let pendingSubagents: SubagentRunRecord[] = []
  let pendingCards: Array<
    | { kind: 'action'; id: string; card: ActionCardPayload }
    | { kind: 'data_view'; id: string; data: DataViewPayload }
    | { kind: 'screenshot'; id: string; shot: ScreenshotCardPayload }
    | { kind: 'generated_file'; id: string; file: GeneratedFileCardPayload }
  > = []

  const liveToolCallIds = new Set<string>()
  if (live.running) {
    for (const blk of live.blocks) {
      if (blk.kind === 'activity') {
        for (const item of blk.items) {
          if (item.role === 'tool' && item.id) liveToolCallIds.add(item.id)
        }
      } else if (blk.kind === 'subagent_group') {
        for (const rid of blk.runIds) {
          if (rid) liveToolCallIds.add(rid)
        }
      }
    }
  }

  // 运行期间若后端返回了精确的 run_base_message_count 且 SSE 流未发生溢出重置，
  // 历史渲染严格止步于本轮起始边界（仅保留本轮首条持久化 user 消息），本轮工具/思考/正文统一由 live.blocks 呈现，
  // 彻底避免 8s 轮询或切页重连拉取到本轮已落盘消息后与 SSE 实时时间线双重展示。
  const hasValidRunBase =
    live.running &&
    typeof live.runBaseMessageCount === 'number' &&
    live.runBaseMessageCount >= 0 &&
    live.runBaseMessageCount <= messages.length
  const liveOwnsCurrentRun = hasValidRunBase && !live.resynced && live.blocks.length > 0

  let historyMessages: DisplayMessage[] = messages
  let hasPersistedCurrentRunUser = false
  const activeRunPlatformActions: DisplayMessage[] = []
  if (liveOwnsCurrentRun) {
    const baseCount = live.runBaseMessageCount!
    const preRunMessages = messages.slice(0, baseCount)
    const activeRunMessages = messages.slice(baseCount)
    if (activeRunMessages[0]?.role === 'user') {
      hasPersistedCurrentRunUser = true
      historyMessages = [...preRunMessages, activeRunMessages[0]]
    } else {
      historyMessages = preRunMessages
    }
    for (const am of activeRunMessages) {
      if (am.role === 'platform_action') {
        activeRunPlatformActions.push(am)
      }
    }
  } else if (hasValidRunBase) {
    hasPersistedCurrentRunUser = messages
      .slice(live.runBaseMessageCount!)
      .some((m) => m.role === 'user')
  }

  const fallbackCurrentRunStartIdx = hasValidRunBase
    ? live.runBaseMessageCount!
    : (() => {
        for (let idx = historyMessages.length - 1; idx >= 0; idx -= 1) {
          if (historyMessages[idx].role === 'user') return idx
        }
        return 0
      })()

  const auditsById = new Map<string, ActionAuditRecord>()
  for (const a of persisted.audits) {
    if (a?.id) auditsById.set(a.id, a)
  }
  const liveActionsById = new Map<string, ActionCardPayload>()
  for (const c of live.actions) {
    if (c?.audit?.id) liveActionsById.set(c.audit.id, c)
  }
  const toolCallArgsById = new Map<string, unknown>()
  for (const m of historyMessages) {
    if (m.role === 'assistant' && m.tool_calls?.length) {
      for (const tc of m.tool_calls) {
        if (tc.id) toolCallArgsById.set(tc.id, tc.arguments)
      }
    }
  }

  const placedAuditIds = new Set<string>()
  const placedDataViewIds = new Set<string>()
  const placedShotKeys = new Set<string>()
  const placedFileIds = new Set<string>()
  const placedSubagentIds = new Set<string>()
  const placedSubagentMessageIds = new Set<string>()
  const placedToolCallIds = new Set<string>()
  const placedCurrentRunAssistantTexts = new Set<string>()
  const placedCurrentRunThinkingTexts = new Set<string>()
  const placedCurrentRunSkillKeys = new Set<string>()
  const placedCurrentRunSteerTexts = new Set<string>()

  const flushSubagents = (keyPrefix: string) => {
    if (pendingSubagents.length > 0) {
      blocks.push({
        kind: 'subagent_group',
        id: `${keyPrefix}-sub-${blocks.length}`,
        runs: pendingSubagents,
      })
      pendingSubagents = []
    }
  }

  const flushActivity = (keyPrefix: string) => {
    if (pendingActivity.length > 0) {
      const { startedAt, durationMs } = summarizeActivityTiming(pendingActivity, undefined, toolTimings)
      blocks.push({
        kind: 'activity',
        id: `${keyPrefix}-act-${blocks.length}`,
        items: pendingActivity,
        startedAt,
        durationMs,
      })
      pendingActivity = []
    }
    flushSubagents(keyPrefix)
    if (pendingCards.length > 0) {
      blocks.push(...pendingCards)
      pendingCards = []
    }
  }

  for (let i = 0; i < historyMessages.length; i += 1) {
    const m = historyMessages[i]
    const inFallbackCurrentRun = !liveOwnsCurrentRun && i >= fallbackCurrentRunStartIdx
    if (m.role === 'user') {
      flushActivity(m.id)
      if (inFallbackCurrentRun && i > fallbackCurrentRunStartIdx && m.text.trim()) {
        placedCurrentRunSteerTexts.add(m.text.trim())
      }
      blocks.push({
        kind: 'user',
        id: m.id,
        text: m.text,
        entryId: m.id,
        contextTags: m.context_tags,
        images: m.images,
        attachments: m.attachments,
      })
    } else if (m.role === 'tool') {
      if (m.tool_call_id) {
        placedToolCallIds.add(m.tool_call_id)
      }
      const details = (m.details && typeof m.details === 'object' ? m.details : {}) as Record<string, unknown>
      const matchedArgs = m.tool_call_id ? toolCallArgsById.get(m.tool_call_id) : undefined
      if (m.tool_name === 'subagent') {
        if (pendingActivity.length > 0) {
          const { startedAt, durationMs } = summarizeActivityTiming(pendingActivity, undefined, toolTimings)
          blocks.push({
            kind: 'activity',
            id: `${m.id}-act-${blocks.length}`,
            items: pendingActivity,
            startedAt,
            durationMs,
          })
          pendingActivity = []
        }
        const runRec = buildSubagentRunFromToolMessage(m, matchedArgs, liveSubagentRuns, toolTimings)
        placedSubagentIds.add(runRec.tool_call_id)
        pendingSubagents.push(runRec)
        continue
      }
      flushSubagents(m.id)
      const summary = describeWorkspaceTool(m.tool_name || 'tool', matchedArgs)
      if (!summary.machineCode) {
        const directMachine = typeof details.machine_code === 'string' ? details.machine_code.trim() : ''
        const nestedData =
          details.data && typeof details.data === 'object' ? (details.data as Record<string, unknown>) : null
        const nestedMachine = typeof nestedData?.machine_code === 'string' ? nestedData.machine_code.trim() : ''
        const detailMachine = directMachine || nestedMachine
        if (detailMachine) {
          summary.machineCode = detailMachine
        }
      }
      const state = m.is_error ? 'failed' : 'done'
      if (m.tool_name === 'load_skill' && !m.is_error) {
        flushActivity(m.id)
        const skillName =
          (typeof details.name === 'string' && details.name.trim()) ||
          (typeof details.slug === 'string' && details.slug.trim()) ||
          summary.target ||
          '业务技能'
        const skillFile = typeof details.file === 'string' && details.file.trim() ? details.file.trim() : undefined
        const skillDesc =
          (typeof details.description === 'string' && details.description.trim()) ||
          m.text?.slice(0, 240)
        if (inFallbackCurrentRun) {
          placedCurrentRunSkillKeys.add(`${skillName}::${skillFile ?? ''}`)
        }
        blocks.push({
          kind: 'skill',
          id: `skill-${m.id}`,
          skill: { name: skillName, file: skillFile, description: skillDesc },
        })
      } else {
        const rec = m.tool_call_id ? toolTimings?.[m.tool_call_id] : undefined
        pendingActivity.push({
          id: m.tool_call_id || m.id,
          role: 'tool',
          title: toolTitle(summary, state),
          text: m.text || '',
          args: formatToolArgs(matchedArgs),
          toolName: m.tool_name,
          rawArgs: matchedArgs,
          details,
          startedAt: rec?.started_at,
          durationMs: rec?.duration_ms,
          tool: { ...summary, state },
        })

        // 将工具产出的审批卡片、数据图表、测试机截屏内联插入到该轮工具活动下方，不再堆叠在会话底部
        // Bypass 模式与免审批直执行（submit/execute）只以普通工具调用展示，不渲染审批卡片
        if (!m.is_error && m.tool_name === 'capability_invoke') {
          const detailAudit = extractAuditFromDetails(details)
          if (detailAudit && !placedAuditIds.has(detailAudit.id)) {
            placedAuditIds.add(detailAudit.id)
            const liveCard = liveActionsById.get(detailAudit.id)
            const latestAudit = auditsById.get(detailAudit.id) ?? liveCard?.audit ?? detailAudit
            const autoExec = Boolean(
              liveCard?.auto_executed ??
                details.auto_executed ??
                (typeof m.text === 'string' && m.text.startsWith('Bypass 模式已')),
            )
            if (!isDirectOrBypassAudit(latestAudit, autoExec)) {
              const card: ActionCardPayload = {
                audit: latestAudit,
                spec: liveCard?.spec ?? (details.spec as ActionCardPayload['spec']),
                previews: liveCard?.previews ?? (details.previews as ActionCardPayload['previews']),
                errors: liveCard?.errors ?? (details.errors as ActionCardPayload['errors']),
              }
              pendingCards.push({ kind: 'action', id: `action-${detailAudit.id}`, card })
            }
          }

          const shot = extractScreenshotFromDetails(details)
          if (shot) {
            const shotKey = shot.attachment_id || `${shot.machine_code}-${m.id}`
            if (!placedShotKeys.has(shotKey)) {
              placedShotKeys.add(shotKey)
              pendingCards.push({ kind: 'screenshot', id: `shot-${m.id}`, shot })
            }
          }
        } else if (!m.is_error && m.tool_name === 'analytics_query') {
          const dv = extractDataViewFromDetails(`dv-${m.id}`, details)
          if (dv && !placedDataViewIds.has(dv.id)) {
            placedDataViewIds.add(dv.id)
            pendingCards.push({ kind: 'data_view', id: `dv-${dv.id}`, data: dv })
          }
        } else if (!m.is_error && m.tool_name === 'create_downloadable_file') {
          const fileCard = extractGeneratedFileFromDetails(details)
          if (fileCard && !placedFileIds.has(fileCard.attachment_id)) {
            placedFileIds.add(fileCard.attachment_id)
            pendingCards.push({
              kind: 'generated_file',
              id: `file-${fileCard.attachment_id}`,
              file: fileCard,
            })
          }
        }
      }
    } else if (m.role === 'platform_action') {
      flushActivity(m.id)
      blocks.push({ kind: 'status', id: m.id, text: m.text, failed: Boolean(m.is_error) })
    } else if (m.role === 'subagent_message') {
      flushActivity(m.id)
      const data = (m.data && typeof m.data === 'object' ? m.data : {}) as Record<string, unknown>
      const msgId = typeof data.id === 'string' && data.id ? data.id : m.id
      if (!placedSubagentMessageIds.has(msgId)) {
        placedSubagentMessageIds.add(msgId)
        blocks.push({
          kind: 'subagent_message',
          id: `smsg-${msgId}`,
          payload: {
            id: msgId,
            tool_call_id: typeof data.tool_call_id === 'string' ? data.tool_call_id : '',
            subagent_id: typeof data.subagent_id === 'string' ? data.subagent_id : '',
            role: typeof data.role === 'string' && data.role ? data.role : '子 Agent',
            mode: typeof data.mode === 'string' ? data.mode : undefined,
            title: typeof data.title === 'string' ? data.title : undefined,
            message: typeof data.message === 'string' && data.message ? data.message : m.text || '',
            status: typeof data.status === 'string' ? data.status : undefined,
            turns: typeof data.turns === 'number' ? data.turns : undefined,
            tool_calls: typeof data.tool_calls === 'number' ? data.tool_calls : undefined,
            duration_ms: typeof data.duration_ms === 'number' ? data.duration_ms : undefined,
            timestamp: typeof data.timestamp === 'number' ? data.timestamp : m.timestamp,
          },
        })
      }
    } else if (m.role === 'compaction') {
      flushActivity(m.id)
      const tokensBefore =
        typeof m.data?.tokens_before === 'number' && Number.isFinite(m.data.tokens_before)
          ? m.data.tokens_before
          : undefined
      blocks.push({ kind: 'compaction', id: m.id, text: m.text, tokensBefore })
    } else if (m.role === 'assistant') {
      if (pendingCards.length > 0) {
        flushActivity(`${m.id}-pre`)
      }
      if (m.thinking?.trim()) {
        if (inFallbackCurrentRun) {
          placedCurrentRunThinkingTexts.add(m.thinking.trim())
        }
        pendingActivity.push({
          id: `${m.id}-think`,
          role: 'thinking',
          title: '思考过程',
          text: m.thinking,
        })
      }
      if (m.tool_calls?.length) {
        for (const tc of m.tool_calls) {
          const summary = describeWorkspaceTool(tc.name, tc.arguments)
          // 仅做参数补充，真正工具结果行由后续 role=tool 提供；若紧跟没有结果行则仍保留摘要
          // 若当前会话仍在运行且该工具仍处于执行中（在 live.blocks 或未结束的 toolTimings 中），不伪造已完成项
          const hasResultLater = historyMessages
            .slice(i + 1, i + 16)
            .some(
              (x) =>
                x.role === 'tool' &&
                ((x.tool_call_id && x.tool_call_id === tc.id) || x.tool_name === tc.name),
            )
          const stillInFlight =
            live.running &&
            (liveToolCallIds.has(tc.id) ||
              Boolean(toolTimings?.[tc.id]?.started_at && !toolTimings?.[tc.id]?.ended_at))
          if (!hasResultLater && !stillInFlight) {
            if (tc.name === 'subagent') {
              if (pendingActivity.length > 0) {
                const { startedAt, durationMs } = summarizeActivityTiming(pendingActivity, undefined, toolTimings)
                blocks.push({
                  kind: 'activity',
                  id: `${m.id}-act-${blocks.length}`,
                  items: pendingActivity,
                  startedAt,
                  durationMs,
                })
                pendingActivity = []
              }
              const liveRec = liveSubagentRuns?.[tc.id]
              const argsObj = parseArgsObject(tc.arguments)
              const timingRec = toolTimings?.[tc.id]
              const fallbackRec: SubagentRunRecord = liveRec
                ? mergeSubagentRun(liveRec, {
                    tool_call_id: tc.id,
                    role: liveRec.role || (typeof argsObj.role === 'string' ? argsObj.role : '专项分析助手'),
                    task: liveRec.task || (typeof argsObj.task === 'string' ? argsObj.task : ''),
                  })
                : {
                    tool_call_id: tc.id,
                    role:
                      typeof argsObj.role === 'string' && argsObj.role.trim()
                        ? argsObj.role.trim()
                        : '专项分析助手',
                    task: typeof argsObj.task === 'string' ? argsObj.task : '',
                    context: typeof argsObj.context === 'string' ? argsObj.context : undefined,
                    mode: typeof argsObj.mode === 'string' ? argsObj.mode : 'readonly',
                    status: live.running ? 'running' : 'done',
                    status_label: live.running ? '运行中' : '已完成',
                    started_at: timingRec?.started_at,
                    ended_at: timingRec?.ended_at,
                    duration_ms: timingRec?.duration_ms,
                    turns: 0,
                    tool_calls: 0,
                    blocks: [],
                  }
              placedSubagentIds.add(fallbackRec.tool_call_id)
              pendingSubagents.push(fallbackRec)
            } else {
              flushSubagents(`${m.id}-tc`)
              if (tc.id) placedToolCallIds.add(tc.id)
              pendingActivity.push({
                id: `${m.id}-tc-${tc.id}`,
                role: 'tool',
                title: toolTitle(summary, 'done'),
                text: '',
                args: formatToolArgs(tc.arguments),
                toolName: tc.name,
                rawArgs: tc.arguments,
                tool: { ...summary, state: 'done' },
              })
            }
          }
        }
      }
      if (m.text?.trim()) {
        if (inFallbackCurrentRun) {
          placedCurrentRunAssistantTexts.add(m.text.trim())
        }
        flushActivity(m.id)
        blocks.push({
          kind: 'assistant',
          id: m.id,
          text: m.text,
          entryId: m.id,
          streaming: false,
        })
      }
    }
  }
  flushActivity('hist-tail')

  // 标记每轮最后一条助手消息（显示分叉按钮）
  for (let i = 0; i < blocks.length; i += 1) {
    if (blocks[i].kind === 'assistant') {
      const nextUser = blocks.slice(i + 1).findIndex((b) => b.kind === 'user')
      const rest = nextUser === -1 ? blocks.slice(i + 1) : blocks.slice(i + 1, i + 1 + nextUser)
      if (!rest.some((b) => b.kind === 'assistant')) {
        ;(blocks[i] as Extract<RenderedBlock, { kind: 'assistant' }>).isTurnEnd = true
      }
    }
  }

  // 进行中的实时流式块：严格按 SSE 事件到达时间顺序渲染（思考 / 工具调用 / 技能 / 卡片 / 正文 / 中途引导）
  if (live.running) {
    const lastHistUser = [...historyMessages].reverse().find((m) => m.role === 'user')
    const shouldShowOptimisticUser =
      Boolean(live.optimisticUser) &&
      (hasValidRunBase
        ? !hasPersistedCurrentRunUser
        : live.detailRunning
          ? lastHistUser?.text !== live.optimisticUser!.text
          : true)
    if (shouldShowOptimisticUser && live.optimisticUser) {
      blocks.push({
        kind: 'user',
        id: '__draft_user__',
        text: live.optimisticUser.text,
        contextTags: live.optimisticUser.contextTags,
        images: live.optimisticUser.images,
        attachments: live.optimisticUser.attachments,
      })
    }
    if (live.blocks.length === 0) {
      blocks.push({
        kind: 'activity',
        id: '__draft_activity__',
        items: [],
        pending: true,
        startedAt: runStartedAt,
      })
    } else {
      for (let i = 0; i < live.blocks.length; i += 1) {
        const blk = live.blocks[i]
        const isTail = i === live.blocks.length - 1
        switch (blk.kind) {
          case 'activity': {
            const filteredItems = liveOwnsCurrentRun
              ? blk.items
              : blk.items.filter((item) => {
                  if (item.role === 'tool' && item.id && placedToolCallIds.has(item.id)) {
                    return false
                  }
                  if (
                    item.role === 'thinking' &&
                    !item.pending &&
                    placedCurrentRunThinkingTexts.has(item.text.trim())
                  ) {
                    return false
                  }
                  return true
                })
            if (filteredItems.length === 0) break
            const enrichedItems = filteredItems.map((item) => {
              if (item.role !== 'tool') return item
              if (item.id) placedToolCallIds.add(item.id)
              const rec = toolTimings?.[item.id]
              if (!rec) return item
              return {
                ...item,
                startedAt: item.startedAt ?? rec.started_at,
                durationMs: item.durationMs ?? rec.duration_ms,
              }
            })
            const hasPendingItem = enrichedItems.some((x) => x.pending)
            const isPending = hasPendingItem || isTail
            const { startedAt, durationMs } = summarizeActivityTiming(
              enrichedItems,
              blk.startedAt ?? (isPending ? runStartedAt : undefined),
              toolTimings,
            )
            blocks.push({
              kind: 'activity',
              id: blk.id,
              items: enrichedItems,
              pending: isPending,
              startedAt: isPending ? (runStartedAt ?? startedAt) : startedAt,
              durationMs: isPending ? undefined : durationMs,
            })
            break
          }
          case 'subagent_group': {
            const runs: SubagentRunRecord[] = []
            for (const runId of blk.runIds) {
              if (placedSubagentIds.has(runId)) continue
              placedSubagentIds.add(runId)
              const rec = liveSubagentRuns?.[runId]
              if (rec) {
                runs.push(rec)
              } else {
                const tRec = toolTimings?.[runId]
                runs.push({
                  tool_call_id: runId,
                  role: '子 Agent',
                  task: '',
                  mode: 'readonly',
                  status: 'running',
                  status_label: '运行中',
                  started_at: tRec?.started_at,
                  ended_at: tRec?.ended_at,
                  duration_ms: tRec?.duration_ms,
                  turns: 0,
                  tool_calls: 0,
                  blocks: [],
                })
              }
            }
            if (runs.length > 0) {
              blocks.push({ kind: 'subagent_group', id: blk.id, runs })
            }
            break
          }
          case 'subagent_message': {
            if (placedSubagentMessageIds.has(blk.payload.id)) break
            placedSubagentMessageIds.add(blk.payload.id)
            blocks.push({ kind: 'subagent_message', id: blk.id, payload: blk.payload })
            break
          }
          case 'skill': {
            const skillKey = `${blk.skill.name}::${blk.skill.file ?? ''}`
            if (!liveOwnsCurrentRun && placedCurrentRunSkillKeys.has(skillKey)) break
            blocks.push({ kind: 'skill', id: blk.id, skill: blk.skill })
            break
          }
          case 'action': {
            if (placedAuditIds.has(blk.auditId)) break
            placedAuditIds.add(blk.auditId)
            const latestCard = liveActionsById.get(blk.auditId) ?? blk.card
            const latestAudit = auditsById.get(blk.auditId) ?? latestCard.audit
            if (isDirectOrBypassAudit(latestAudit, latestCard.auto_executed)) break
            blocks.push({
              kind: 'action',
              id: blk.id,
              card: { ...latestCard, audit: latestAudit },
            })
            break
          }
          case 'screenshot':
            if (placedShotKeys.has(blk.shotKey)) break
            placedShotKeys.add(blk.shotKey)
            blocks.push({ kind: 'screenshot', id: blk.id, shot: blk.shot })
            break
          case 'data_view':
            if (placedDataViewIds.has(blk.data.id)) break
            placedDataViewIds.add(blk.data.id)
            blocks.push({ kind: 'data_view', id: blk.id, data: blk.data })
            break
          case 'generated_file':
            if (placedFileIds.has(blk.file.attachment_id)) break
            placedFileIds.add(blk.file.attachment_id)
            blocks.push({ kind: 'generated_file', id: blk.id, file: blk.file })
            break
          case 'assistant':
            if (
              !liveOwnsCurrentRun &&
              blk.closed &&
              placedCurrentRunAssistantTexts.has(blk.text.trim())
            ) {
              break
            }
            blocks.push({
              kind: 'assistant',
              id: blk.id,
              text: blk.text,
              streaming: isTail,
            })
            break
          case 'user':
            if (!liveOwnsCurrentRun && placedCurrentRunSteerTexts.has(blk.text.trim())) {
              break
            }
            blocks.push({ kind: 'user', id: blk.id, text: blk.text })
            break
        }
      }
    }
    for (const pa of activeRunPlatformActions) {
      blocks.push({ kind: 'status', id: pa.id, text: pa.text, failed: Boolean(pa.is_error) })
    }
    // 兜底：若 ring 溢出导致 subagent_start 未重放，仍把内存中活跃运行中的子 Agent 渲染出来
    if (liveSubagentRuns) {
      const danglingRunning = Object.values(liveSubagentRuns).filter(
        (r) => r.status === 'running' && !placedSubagentIds.has(r.tool_call_id),
      )
      if (danglingRunning.length > 0) {
        for (const r of danglingRunning) placedSubagentIds.add(r.tool_call_id)
        blocks.push({
          kind: 'subagent_group',
          id: '__draft_subagent_group__',
          runs: danglingRunning,
        })
      }
    }
  }

  // 兜底：若存在未能匹配到历史工具条目的孤立卡片（如压缩后或旧版本会话），仍按原时间保底展示
  for (const card of persisted.cards) {
    if (card.type === 'data_view') {
      const dv = card.data as DataViewPayload
      if (dv?.id && !placedDataViewIds.has(dv.id)) {
        placedDataViewIds.add(dv.id)
        blocks.push({ kind: 'data_view', id: `dv-${dv.id}`, data: dv })
      }
    } else if (card.type === 'screenshot_captured') {
      const shot = card.data as ScreenshotCardPayload
      const key = shot?.attachment_id || shot?.machine_code
      if (key && !placedShotKeys.has(key)) {
        placedShotKeys.add(key)
        blocks.push({ kind: 'screenshot', id: `shot-orphan-${key}`, shot })
      }
    }
  }
  const fallbackAudits = [...persisted.audits].sort((a, b) => {
    const ta = a?.created_at ? Date.parse(a.created_at) : 0
    const tb = b?.created_at ? Date.parse(b.created_at) : 0
    return (Number.isFinite(ta) ? ta : 0) - (Number.isFinite(tb) ? tb : 0)
  })
  for (const audit of fallbackAudits) {
    if (!audit?.id || placedAuditIds.has(audit.id)) continue
    placedAuditIds.add(audit.id)
    const liveCard = liveActionsById.get(audit.id)
    if (isDirectOrBypassAudit(audit, liveCard?.auto_executed)) continue
    blocks.push({
      kind: 'action',
      id: `action-${audit.id}`,
      card: liveCard ? { ...liveCard, audit } : { audit },
    })
  }
  for (const card of live.actions) {
    if (!card?.audit?.id || placedAuditIds.has(card.audit.id)) continue
    placedAuditIds.add(card.audit.id)
    if (isDirectOrBypassAudit(card.audit, card.auto_executed)) continue
    blocks.push({ kind: 'action', id: `action-${card.audit.id}`, card })
  }

  return blocks
}
