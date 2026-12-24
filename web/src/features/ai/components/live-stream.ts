import type {
  ActionCardPayload,
  DataViewPayload,
  GeneratedFileCardPayload,
  ScreenshotCardPayload,
} from '../types'
import type { ActivityItem, SkillLoadedInfo } from './message-parts'

/**
 * 实时流式时间线块：严格按 SSE 事件到达的先后顺序追加/原地更新，
 * 避免流式阶段把思考、工具调用（如知识库检索/精读）、技能与卡片统一堆在回复文本上方，
 * 保证生成中与对话结束后的历史渲染顺序完全一致。
 */
export type LiveStreamBlock =
  | { kind: 'activity'; id: string; items: ActivityItem[] }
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
      },
    ]
    return [...blocks.slice(0, lastIdx), { ...last, items }]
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
        },
      ]
      return [...blocks.slice(0, prevIdx), { ...prev, items }, last]
    }
    if (!delta.trim()) return blocks
    const inserted: LiveStreamBlock = {
      kind: 'activity',
      id: nextId('act'),
      items: [
        {
          id: nextId('think'),
          role: 'thinking',
          title: '思考过程',
          text: delta,
          pending: false,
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
      items: [
        {
          id: nextId('think'),
          role: 'thinking',
          title: '思考过程',
          text: delta,
          pending: true,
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
  const closed = closeLiveTurn(blocks)
  const lastIdx = closed.length - 1
  const last = lastIdx >= 0 ? closed[lastIdx] : null
  if (last && last.kind === 'activity') {
    return [
      ...closed.slice(0, lastIdx),
      { ...last, items: [...last.items, item] },
    ]
  }
  return [
    ...closed,
    {
      kind: 'activity',
      id: nextId('act'),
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
