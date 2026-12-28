import type {
  ActionCardPayload,
  DataViewPayload,
  GeneratedFileCardPayload,
  ScreenshotCardPayload,
  SubagentMessagePayload,
  SubagentRunRecord,
  SubagentTraceBlock,
} from '../types'
import type { ActivityItem, SkillLoadedInfo } from './message-parts'

/**
 * 实时流式时间线块：严格按 SSE 事件到达的先后顺序追加/原地更新，
 * 避免流式阶段把思考、工具调用（如知识库检索/精读）、技能与卡片统一堆在回复文本上方，
 * 保证生成中与对话结束后的历史渲染顺序完全一致。
 */
export type LiveStreamBlock =
  | { kind: 'activity'; id: string; items: ActivityItem[]; startedAt?: number }
  | { kind: 'subagent_group'; id: string; runIds: string[] }
  | { kind: 'subagent_message'; id: string; payload: SubagentMessagePayload }
  | { kind: 'skill'; id: string; skill: SkillLoadedInfo }
  | { kind: 'action'; id: string; auditId: string; card: ActionCardPayload }
  | { kind: 'data_view'; id: string; data: DataViewPayload }
  | { kind: 'screenshot'; id: string; shotKey: string; shot: ScreenshotCardPayload }
  | { kind: 'generated_file'; id: string; file: GeneratedFileCardPayload }
  | { kind: 'assistant'; id: string; text: string; closed?: boolean }
  | { kind: 'user'; id: string; text: string }

function closePendingThinking(blocks: LiveStreamBlock[]): LiveStreamBlock[] {
  const lastIdx = blocks.length - 1
  if (lastIdx < 0) return blocks
  const last = blocks[lastIdx]
  if (last.kind !== 'activity' || !last.items.some((x) => x.role === 'thinking' && x.pending)) {
    return blocks
  }
  const items = last.items.map((x) => (x.role === 'thinking' && x.pending ? { ...x, pending: false } : x))
  return [...blocks.slice(0, lastIdx), { ...last, items }]
}

export function closeLiveTurn(blocks: LiveStreamBlock[]): LiveStreamBlock[] {
  const next = closePendingThinking(blocks)
  const lastIdx = next.length - 1
  if (lastIdx < 0) return next
  const last = next[lastIdx]
  if (last.kind === 'assistant' && !last.closed) {
    return [...next.slice(0, lastIdx), { ...last, closed: true }]
  }
  return next
}

export function appendLiveThinking(
  blocks: LiveStreamBlock[],
  delta: string,
  nextId: (prefix: string) => string,
  startedAt?: number,
): LiveStreamBlock[] {
  if (!delta) return blocks
  const lastIdx = blocks.length - 1
  const last = lastIdx >= 0 ? blocks[lastIdx] : null
  if (last && last.kind === 'activity') {
    const itemIdx = last.items.length - 1
    const lastItem = itemIdx >= 0 ? last.items[itemIdx] : null
    if (lastItem && lastItem.role === 'thinking' && lastItem.pending) {
      const items = [
        ...last.items.slice(0, itemIdx),
        { ...lastItem, text: lastItem.text + delta },
      ]
      return [...blocks.slice(0, lastIdx), { ...last, items }]
    }
    if (!delta.trim()) return blocks
    const items: ActivityItem[] = [
      ...last.items,
      {
        id: nextId('think'),
        role: 'thinking',
        title: '思考过程',
        text: delta,
        pending: true,
        startedAt,
      },
    ]
    return [
      ...blocks.slice(0, lastIdx),
      { ...last, items, startedAt: last.startedAt ?? startedAt },
    ]
  }

  // 同一轮正文正在流式输出时，若又收到延迟/尾随的 thinking_delta，
  // 归并到当前正文块之前的活动块中，避免在正文中间插入「思考过程」把句子截断。
  if (last && last.kind === 'assistant' && !last.closed) {
    const prevIdx = lastIdx - 1
    const prev = prevIdx >= 0 ? blocks[prevIdx] : null
    if (prev && prev.kind === 'activity') {
      const itemIdx = prev.items.length - 1
      const lastItem = itemIdx >= 0 ? prev.items[itemIdx] : null
      if (lastItem && lastItem.role === 'thinking') {
        const items = [
          ...prev.items.slice(0, itemIdx),
          { ...lastItem, text: lastItem.text + delta },
        ]
        return [...blocks.slice(0, prevIdx), { ...prev, items }, last]
      }
      if (!delta.trim()) return blocks
      const items: ActivityItem[] = [
        ...prev.items,
        {
          id: nextId('think'),
          role: 'thinking',
          title: '思考过程',
          text: delta,
          pending: false,
          startedAt,
        },
      ]
      return [
        ...blocks.slice(0, prevIdx),
        { ...prev, items, startedAt: prev.startedAt ?? startedAt },
        last,
      ]
    }
    if (!delta.trim()) return blocks
    const inserted: LiveStreamBlock = {
      kind: 'activity',
      id: nextId('act'),
      startedAt,
      items: [
        {
          id: nextId('think'),
          role: 'thinking',
          title: '思考过程',
          text: delta,
          pending: false,
          startedAt,
        },
      ],
    }
    return [...blocks.slice(0, lastIdx), inserted, last]
  }

  if (!delta.trim()) return blocks
  return [
    ...blocks,
    {
      kind: 'activity',
      id: nextId('act'),
      startedAt,
      items: [
        {
          id: nextId('think'),
          role: 'thinking',
          title: '思考过程',
          text: delta,
          pending: true,
          startedAt,
        },
      ],
    },
  ]
}

export function appendLiveText(
  blocks: LiveStreamBlock[],
  delta: string,
  nextId: (prefix: string) => string,
): LiveStreamBlock[] {
  if (!delta) return blocks
  const closed = closePendingThinking(blocks)
  const lastIdx = closed.length - 1
  const last = lastIdx >= 0 ? closed[lastIdx] : null
  if (last && last.kind === 'assistant' && !last.closed) {
    return [
      ...closed.slice(0, lastIdx),
      { ...last, text: last.text + delta },
    ]
  }
  if (!delta.trim()) return closed
  return [
    ...closed,
    {
      kind: 'assistant',
      id: nextId('asst'),
      text: delta,
    },
  ]
}

export function startLiveTool(
  blocks: LiveStreamBlock[],
  item: ActivityItem,
  nextId: (prefix: string) => string,
): LiveStreamBlock[] {
  // 切换页面/重连重放 SSE 时按 tool_call_id 去重并保留既有起始时间戳，避免重复行与计时重置
  for (let bIdx = blocks.length - 1; bIdx >= 0; bIdx -= 1) {
    const blk = blocks[bIdx]
    if (blk.kind !== 'activity') continue
    const existingIdx = blk.items.findIndex((t) => t.id === item.id)
    if (existingIdx >= 0) {
      const existing = blk.items[existingIdx]
      const preservedStart = existing.startedAt ?? item.startedAt
      const merged: ActivityItem = {
        ...existing,
        args: existing.args ?? item.args,
        toolName: existing.toolName ?? item.toolName,
        rawArgs: existing.rawArgs ?? item.rawArgs,
        details: existing.details ?? item.details,
        startedAt:
          typeof existing.startedAt === 'number' && typeof item.startedAt === 'number'
            ? Math.min(existing.startedAt, item.startedAt)
            : preservedStart,
      }
      const nextItems = [...blk.items.slice(0, existingIdx), merged, ...blk.items.slice(existingIdx + 1)]
      return [...blocks.slice(0, bIdx), { ...blk, items: nextItems, startedAt: blk.startedAt ?? merged.startedAt }, ...blocks.slice(bIdx + 1)]
    }
  }
  const closed = closeLiveTurn(blocks)
  const lastIdx = closed.length - 1
  const last = lastIdx >= 0 ? closed[lastIdx] : null
  if (last && last.kind === 'activity') {
    const blockStart =
      typeof last.startedAt === 'number' && typeof item.startedAt === 'number'
        ? Math.min(last.startedAt, item.startedAt)
        : (last.startedAt ?? item.startedAt)
    return [
      ...closed.slice(0, lastIdx),
      { ...last, items: [...last.items, item], startedAt: blockStart },
    ]
  }
  return [
    ...closed,
    {
      kind: 'activity',
      id: nextId('act'),
      startedAt: item.startedAt,
      items: [item],
    },
  ]
}

export function updateLiveTool(
  blocks: LiveStreamBlock[],
  callId: string | null,
  updateItem: (cur: ActivityItem) => ActivityItem,
): LiveStreamBlock[] {
  for (let bIdx = blocks.length - 1; bIdx >= 0; bIdx -= 1) {
    const blk = blocks[bIdx]
    if (blk.kind !== 'activity') continue
    let targetIdx = -1
    if (callId) {
      targetIdx = blk.items.findIndex((t) => t.id === callId)
    } else {
      for (let j = blk.items.length - 1; j >= 0; j -= 1) {
        if (blk.items[j].role === 'tool' && blk.items[j].pending) {
          targetIdx = j
          break
        }
      }
    }
    if (targetIdx === -1) continue
    const updated = updateItem(blk.items[targetIdx])
    const nextItems = [...blk.items.slice(0, targetIdx), updated, ...blk.items.slice(targetIdx + 1)]
    return [...blocks.slice(0, bIdx), { ...blk, items: nextItems }, ...blocks.slice(bIdx + 1)]
  }
  return blocks
}

export function finishLiveTool(
  blocks: LiveStreamBlock[],
  callId: string | null,
  toolName: string,
  isErr: boolean,
  updateItem: (cur: ActivityItem) => ActivityItem,
): LiveStreamBlock[] {
  for (let bIdx = blocks.length - 1; bIdx >= 0; bIdx -= 1) {
    const blk = blocks[bIdx]
    if (blk.kind !== 'activity') continue
    let targetIdx = -1
    if (callId) {
      targetIdx = blk.items.findIndex((t) => t.id === callId)
    } else {
      for (let j = blk.items.length - 1; j >= 0; j -= 1) {
        if (blk.items[j].role === 'tool' && blk.items[j].pending) {
          targetIdx = j
          break
        }
      }
    }
    if (targetIdx === -1) continue
    // load_skill 成功时由独立 SkillLoadedMarker 胶囊呈现，避免工具列表重复展示；空活动块一并移除
    if (toolName === 'load_skill' && !isErr) {
      const nextItems = [...blk.items.slice(0, targetIdx), ...blk.items.slice(targetIdx + 1)]
      if (nextItems.length === 0) {
        return [...blocks.slice(0, bIdx), ...blocks.slice(bIdx + 1)]
      }
      return [...blocks.slice(0, bIdx), { ...blk, items: nextItems }, ...blocks.slice(bIdx + 1)]
    }
    const updated = updateItem(blk.items[targetIdx])
    const nextItems = [...blk.items.slice(0, targetIdx), updated, ...blk.items.slice(targetIdx + 1)]
    return [...blocks.slice(0, bIdx), { ...blk, items: nextItems }, ...blocks.slice(bIdx + 1)]
  }
  return blocks
}

export function appendLiveSkill(
  blocks: LiveStreamBlock[],
  skill: SkillLoadedInfo,
  nextId: (prefix: string) => string,
): LiveStreamBlock[] {
  const closed = closeLiveTurn(blocks)
  for (let i = closed.length - 1; i >= 0; i -= 1) {
    const blk = closed[i]
    if (blk.kind === 'user') break
    if (blk.kind === 'skill' && blk.skill.name === skill.name && blk.skill.file === skill.file) {
      return closed
    }
  }
  return [...closed, { kind: 'skill', id: nextId('skill'), skill }]
}

export function upsertLiveAction(
  blocks: LiveStreamBlock[],
  card: ActionCardPayload,
): LiveStreamBlock[] {
  const auditId = card?.audit?.id
  if (!auditId) return blocks
  const idx = blocks.findIndex((b) => b.kind === 'action' && b.auditId === auditId)
  if (idx >= 0) {
    const cur = blocks[idx] as Extract<LiveStreamBlock, { kind: 'action' }>
    return [...blocks.slice(0, idx), { ...cur, card }, ...blocks.slice(idx + 1)]
  }
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'action', id: `action-${auditId}`, auditId, card }]
}

export function appendLiveScreenshot(
  blocks: LiveStreamBlock[],
  shot: ScreenshotCardPayload,
): LiveStreamBlock[] {
  const shotKey = shot.attachment_id || shot.machine_code
  if (!shotKey) return blocks
  if (blocks.some((b) => b.kind === 'screenshot' && b.shotKey === shotKey)) return blocks
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'screenshot', id: `__draft_shot_${shotKey}`, shotKey, shot }]
}

export function appendLiveDataView(
  blocks: LiveStreamBlock[],
  data: DataViewPayload,
): LiveStreamBlock[] {
  if (!data?.id) return blocks
  if (blocks.some((b) => b.kind === 'data_view' && b.data.id === data.id)) return blocks
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'data_view', id: `dv-${data.id}`, data }]
}

export function appendLiveGeneratedFile(
  blocks: LiveStreamBlock[],
  file: GeneratedFileCardPayload,
): LiveStreamBlock[] {
  if (!file?.attachment_id) return blocks
  if (blocks.some((b) => b.kind === 'generated_file' && b.file.attachment_id === file.attachment_id)) {
    return blocks
  }
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'generated_file', id: `file-${file.attachment_id}`, file }]
}

export function appendLiveSteerUser(
  blocks: LiveStreamBlock[],
  id: string,
  text: string,
): LiveStreamBlock[] {
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'user', id, text }]
}

export function appendLiveSubagentMessage(
  blocks: LiveStreamBlock[],
  payload: SubagentMessagePayload,
): LiveStreamBlock[] {
  if (!payload?.id) return blocks
  if (blocks.some((b) => b.kind === 'subagent_message' && b.payload.id === payload.id)) {
    return blocks
  }
  const closed = closeLiveTurn(blocks)
  return [...closed, { kind: 'subagent_message', id: `smsg-${payload.id}`, payload }]
}

export function upsertLiveSubagent(
  blocks: LiveStreamBlock[],
  toolCallId: string,
  nextId: (prefix: string) => string,
): LiveStreamBlock[] {
  if (!toolCallId) return blocks
  for (const blk of blocks) {
    if (blk.kind === 'subagent_group' && blk.runIds.includes(toolCallId)) {
      return blocks
    }
  }
  const closed = closeLiveTurn(blocks)
  const lastIdx = closed.length - 1
  const last = lastIdx >= 0 ? closed[lastIdx] : null
  if (last && last.kind === 'subagent_group') {
    return [
      ...closed.slice(0, lastIdx),
      { ...last, runIds: [...last.runIds, toolCallId] },
    ]
  }
  return [
    ...closed,
    {
      kind: 'subagent_group',
      id: nextId('subgrp'),
      runIds: [toolCallId],
    },
  ]
}

export function mergeSubagentRun(
  prev: SubagentRunRecord | undefined,
  incoming: Partial<SubagentRunRecord> & { tool_call_id: string },
): SubagentRunRecord {
  const incomingSeq = typeof incoming.last_sub_seq === 'number' ? incoming.last_sub_seq : -1
  const prevSeq = typeof prev?.last_sub_seq === 'number' ? prev.last_sub_seq : -1
  const incomingHasBlocks = Array.isArray(incoming.blocks) && incoming.blocks.length > 0
  const prevHasBlocks = Boolean(prev && prev.blocks.length > 0)

  const preferIncomingBlocks =
    incomingHasBlocks &&
    (incomingSeq >= prevSeq ||
      !prevHasBlocks ||
      (incoming.status !== 'running' && prev?.status === 'running'))

  const blocks = preferIncomingBlocks
    ? (incoming.blocks as SubagentTraceBlock[])
    : (prev?.blocks ?? incoming.blocks ?? [])

  const effectiveStatus =
    incomingSeq > prevSeq && incoming.status
      ? incoming.status
      : incoming.status && incoming.status !== 'running' && prev?.status === 'running'
        ? incoming.status
        : prev?.status && prevSeq > incomingSeq
          ? prev.status
          : incoming.status || prev?.status || 'running'

  const mergedStartedAt =
    typeof incoming.started_at === 'number' && incoming.started_at > 0
      ? typeof prev?.started_at === 'number' && prev.started_at > 0
        ? Math.min(prev.started_at, incoming.started_at)
        : incoming.started_at
      : prev?.started_at

  return {
    tool_call_id: incoming.tool_call_id,
    child_session_id: incoming.child_session_id ?? prev?.child_session_id,
    role: incoming.role?.trim() || prev?.role || '专项分析助手',
    task: incoming.task ?? prev?.task ?? '',
    context: incoming.context ?? prev?.context,
    mode: incoming.mode || prev?.mode || 'readonly',
    downgraded_from_full: incoming.downgraded_from_full ?? prev?.downgraded_from_full,
    status: effectiveStatus,
    status_label:
      incomingSeq > prevSeq
        ? (incoming.status_label ?? prev?.status_label)
        : (prev?.status_label ?? incoming.status_label),
    started_at: mergedStartedAt,
    ended_at: effectiveStatus === 'running' ? undefined : (incoming.ended_at ?? prev?.ended_at),
    duration_ms:
      effectiveStatus === 'running' ? undefined : (incoming.duration_ms ?? prev?.duration_ms),
    turns: Math.max(prev?.turns ?? 0, incoming.turns ?? 0),
    tool_calls: Math.max(prev?.tool_calls ?? 0, incoming.tool_calls ?? 0),
    last_sub_seq: Math.max(prevSeq, incomingSeq, 0),
    error: incoming.error ?? prev?.error,
    steps_log: incoming.steps_log ?? prev?.steps_log,
    fallback_text: incoming.fallback_text ?? prev?.fallback_text,
    blocks,
    evidences: mergeSubagentEvidences(prev?.evidences, incoming.evidences),
  }
}

function mergeSubagentEvidences(
  prev?: SubagentRunRecord['evidences'],
  incoming?: SubagentRunRecord['evidences'],
): SubagentRunRecord['evidences'] {
  if (!prev?.length && !incoming?.length) return undefined
  const map = new Map<string, NonNullable<SubagentRunRecord['evidences']>[number]>()
  for (const item of prev || []) {
    if (item?.ref) map.set(item.ref, item)
  }
  for (const item of incoming || []) {
    if (item?.ref) map.set(item.ref, item)
  }
  return map.size > 0 ? Array.from(map.values()) : undefined
}

function closeSubagentOpenThinking(blocks: SubagentTraceBlock[]): SubagentTraceBlock[] {
  const lastIdx = blocks.length - 1
  if (lastIdx < 0) return blocks
  const last = blocks[lastIdx]
  if (last.kind === 'thinking' && last.pending) {
    return [...blocks.slice(0, lastIdx), { ...last, pending: false }]
  }
  return blocks
}

function closeSubagentOpenAssistant(blocks: SubagentTraceBlock[]): SubagentTraceBlock[] {
  const lastIdx = blocks.length - 1
  if (lastIdx < 0) return blocks
  const last = blocks[lastIdx]
  if (last.kind === 'assistant' && !last.closed) {
    return [...blocks.slice(0, lastIdx), { ...last, closed: true }]
  }
  return blocks
}

export function applySubagentStreamEvent(
  prev: SubagentRunRecord,
  ev: Record<string, unknown>,
): SubagentRunRecord {
  const subSeq = typeof ev.sub_seq === 'number' ? ev.sub_seq : 0
  if (subSeq > 0 && typeof prev.last_sub_seq === 'number' && subSeq <= prev.last_sub_seq) {
    return prev
  }
  const kind = String(ev.kind || '')
  let blocks = prev.blocks
  let turns = prev.turns
  let toolCalls = prev.tool_calls

  switch (kind) {
    case 'turn_start': {
      turns = typeof ev.turns === 'number' ? Math.max(turns, ev.turns) : turns + 1
      blocks = closeSubagentOpenAssistant(closeSubagentOpenThinking(blocks))
      break
    }
    case 'thinking_delta': {
      const delta = typeof ev.delta === 'string' ? ev.delta : ''
      if (!delta) break
      const ts = typeof ev.ts === 'number' && ev.ts > 0 ? ev.ts : Date.now()
      const lastIdx = blocks.length - 1
      const last = lastIdx >= 0 ? blocks[lastIdx] : null
      if (last && last.kind === 'thinking' && last.pending) {
        blocks = [...blocks.slice(0, lastIdx), { ...last, text: last.text + delta }]
      } else if (delta.trim()) {
        blocks = [
          ...blocks,
          { kind: 'thinking', id: `think-${subSeq || blocks.length + 1}`, text: delta, pending: true, started_at: ts },
        ]
      }
      break
    }
    case 'text_delta': {
      const delta = typeof ev.delta === 'string' ? ev.delta : ''
      if (!delta) break
      blocks = closeSubagentOpenThinking(blocks)
      const lastIdx = blocks.length - 1
      const last = lastIdx >= 0 ? blocks[lastIdx] : null
      if (last && last.kind === 'assistant' && !last.closed) {
        blocks = [...blocks.slice(0, lastIdx), { ...last, text: last.text + delta }]
      } else if (delta.trim()) {
        blocks = [
          ...blocks,
          { kind: 'assistant', id: `asst-${subSeq || blocks.length + 1}`, text: delta, closed: false },
        ]
      }
      break
    }
    case 'tool_start': {
      const childId = String(ev.child_tool_call_id || `tool-${subSeq || blocks.length + 1}`)
      const toolName = String(ev.tool_name || 'tool')
      const startedAt = typeof ev.started_at === 'number' && ev.started_at > 0 ? ev.started_at : Date.now()
      toolCalls = typeof ev.tool_calls === 'number' ? Math.max(toolCalls, ev.tool_calls) : toolCalls + 1
      blocks = closeSubagentOpenAssistant(closeSubagentOpenThinking(blocks))
      const existingIdx = blocks.findIndex((b) => b.kind === 'tool' && b.id === childId)
      if (existingIdx >= 0) {
        const cur = blocks[existingIdx] as Extract<SubagentTraceBlock, { kind: 'tool' }>
        blocks = [
          ...blocks.slice(0, existingIdx),
          { ...cur, args: cur.args ?? ev.args, started_at: Math.min(cur.started_at, startedAt) },
          ...blocks.slice(existingIdx + 1),
        ]
      } else {
        blocks = [
          ...blocks,
          {
            kind: 'tool',
            id: childId,
            name: toolName,
            args: ev.args,
            status: 'running',
            started_at: startedAt,
            preview: '',
          },
        ]
      }
      break
    }
    case 'tool_update': {
      const childId = String(ev.child_tool_call_id || '')
      const preview = typeof ev.preview === 'string' ? ev.preview : ''
      if (!childId || !preview) break
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const blk = blocks[i]
        if (blk.kind === 'tool' && blk.id === childId) {
          blocks = [...blocks.slice(0, i), { ...blk, preview }, ...blocks.slice(i + 1)]
          break
        }
      }
      break
    }
    case 'tool_end': {
      const childId = String(ev.child_tool_call_id || '')
      const toolName = String(ev.tool_name || 'tool')
      const isErr = Boolean(ev.is_error)
      const preview = typeof ev.preview === 'string' ? ev.preview : ''
      const endedAt = typeof ev.ended_at === 'number' && ev.ended_at > 0 ? ev.ended_at : Date.now()
      const evStart = typeof ev.started_at === 'number' && ev.started_at > 0 ? ev.started_at : undefined
      const evDur = typeof ev.duration_ms === 'number' && ev.duration_ms >= 0 ? ev.duration_ms : undefined
      let matched = false
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const blk = blocks[i]
        if (blk.kind === 'tool' && blk.id === childId) {
          const startedAt = evStart ?? blk.started_at
          blocks = [
            ...blocks.slice(0, i),
            {
              ...blk,
              status: isErr ? 'failed' : 'done',
              started_at: startedAt,
              ended_at: endedAt,
              duration_ms: evDur ?? Math.max(0, endedAt - startedAt),
              preview: preview || blk.preview,
            },
            ...blocks.slice(i + 1),
          ]
          matched = true
          break
        }
      }
      if (!matched && childId) {
        blocks = [
          ...blocks,
          {
            kind: 'tool',
            id: childId,
            name: toolName,
            status: isErr ? 'failed' : 'done',
            started_at: evStart ?? endedAt,
            ended_at: endedAt,
            duration_ms: evDur ?? 0,
            preview,
          },
        ]
      }
      break
    }
    case 'turn_end': {
      blocks = closeSubagentOpenAssistant(closeSubagentOpenThinking(blocks))
      const text = typeof ev.text === 'string' ? ev.text.trim() : ''
      if (text) {
        blocks = [
          ...blocks,
          { kind: 'assistant', id: `asst-${subSeq || blocks.length + 1}`, text, closed: true },
        ]
      }
      break
    }
    case 'parent_message': {
      blocks = closeSubagentOpenAssistant(closeSubagentOpenThinking(blocks))
      const text = typeof ev.text === 'string' ? ev.text.trim() : ''
      if (text) {
        const msgId = typeof ev.id === 'string' && ev.id ? ev.id : `parent-msg-${subSeq || blocks.length + 1}`
        const ts = typeof ev.timestamp === 'number' && ev.timestamp > 0 ? ev.timestamp : Date.now()
        if (!blocks.some((b) => b.kind === 'user' && b.id === msgId)) {
          blocks = [...blocks, { kind: 'user', id: msgId, text, timestamp: ts }]
        }
      }
      break
    }
    case 'report_sent': {
      blocks = closeSubagentOpenAssistant(closeSubagentOpenThinking(blocks))
      const text = typeof ev.text === 'string' ? ev.text.trim() : ''
      const reportId = typeof ev.id === 'string' && ev.id ? ev.id : `report-${subSeq || blocks.length + 1}`
      const title = typeof ev.title === 'string' ? ev.title : ''
      const status = typeof ev.status === 'string' && ev.status ? ev.status : 'done'
      const ts = typeof ev.timestamp === 'number' && ev.timestamp > 0 ? ev.timestamp : Date.now()
      if (text && !blocks.some((b) => b.kind === 'report' && b.id === reportId)) {
        blocks = [...blocks, { kind: 'report', id: reportId, title, text, status, timestamp: ts }]
      }
      break
    }
    default:
      break
  }

  return {
    ...prev,
    ...(kind === 'parent_message' ? { status: 'running', status_label: '运行中', ended_at: undefined } : {}),
    turns,
    tool_calls: toolCalls,
    last_sub_seq: subSeq > 0 ? subSeq : prev.last_sub_seq,
    blocks,
  }
}
