import { isPlainObject, type ParsedToolArgs, type ParsedToolOutput } from './types'

function tryParseJson(text: string): { ok: true; value: unknown } | { ok: false } {
  const trimmed = text.trim()
  if (!trimmed) return { ok: false }
  const first = trimmed[0]
  if (first !== '{' && first !== '[') return { ok: false }
  try {
    return { ok: true, value: JSON.parse(trimmed) }
  } catch {
    return { ok: false }
  }
}

export function parseToolArgsData(rawArgs: unknown, argsText?: string, toolName?: string): ParsedToolArgs {
  let obj: Record<string, unknown> | null = null
  if (isPlainObject(rawArgs)) {
    obj = rawArgs
  } else if (typeof rawArgs === 'string') {
    const res = tryParseJson(rawArgs)
    if (res.ok && isPlainObject(res.value)) obj = res.value
  } else if (argsText) {
    const res = tryParseJson(argsText)
    if (res.ok && isPlainObject(res.value)) obj = res.value
  }

  let rawText = ''
  if (obj) {
    try {
      rawText = JSON.stringify(obj, null, 2)
    } catch {
      rawText = argsText?.trim() || ''
    }
  } else if (typeof argsText === 'string') {
    rawText = argsText.trim()
  }

  if (!obj || Object.keys(obj).length === 0) {
    return { rawText, parsed: null, displayParams: null }
  }

  const commandId =
    typeof obj.command_id === 'string' && obj.command_id.trim() ? obj.command_id.trim() : undefined

  // capability_invoke: 拆出 values / payload / items / steps，去掉已展示在标题行的 command_id
  if (toolName === 'capability_invoke' || (!toolName && (commandId || obj.steps || obj.items))) {
    const batchItems = Array.isArray(obj.items) && obj.items.length > 0 ? obj.items : undefined
    const planSteps =
      Array.isArray(obj.steps) && obj.steps.length > 0
        ? (obj.steps.filter(isPlainObject) as Array<{
            command_id?: string
            values?: Record<string, unknown>
          }>)
        : undefined
    const inner = isPlainObject(obj.values)
      ? obj.values
      : isPlainObject(obj.payload)
        ? obj.payload
        : null
    const merged: Record<string, unknown> = {}
    if (typeof obj.title === 'string' && obj.title.trim()) {
      merged.title = obj.title.trim()
    }
    if (inner) {
      for (const [k, v] of Object.entries(inner)) {
        merged[k] = v
      }
    }
    // 保留除已特殊处理字段外的其他顶层参数
    for (const [k, v] of Object.entries(obj)) {
      if (k === 'command_id' || k === 'values' || k === 'payload' || k === 'items' || k === 'steps' || k === 'title') {
        continue
      }
      merged[k] = v
    }
    return {
      rawText,
      parsed: obj,
      commandId,
      displayParams: Object.keys(merged).length > 0 ? merged : null,
      batchItems,
      planSteps,
    }
  }

  // capability_describe: command_id 已在标题行展示，仅在有联动 values 或其他参数时展示
  if (toolName === 'capability_describe') {
    const rest: Record<string, unknown> = {}
    if (isPlainObject(obj.values) && Object.keys(obj.values).length > 0) {
      Object.assign(rest, obj.values)
    }
    for (const [k, v] of Object.entries(obj)) {
      if (k === 'command_id' || k === 'values') continue
      rest[k] = v
    }
    return {
      rawText,
      parsed: obj,
      commandId,
      displayParams: Object.keys(rest).length > 0 ? rest : null,
    }
  }

  return {
    rawText,
    parsed: obj,
    commandId,
    displayParams: obj,
  }
}

function extractEnvelope(val: unknown): ParsedToolOutput['envelope'] {
  if (!isPlainObject(val)) return null
  const hasOk = typeof val.ok === 'boolean'
  const hasData = 'data' in val
  const hasMsg = typeof val.message === 'string' && val.message.trim().length > 0
  const hasErr =
    (typeof val.error === 'string' && val.error.trim().length > 0) ||
    (typeof val.error_message === 'string' && val.error_message.trim().length > 0)
  const overflowAttachmentId =
    typeof val.overflow_attachment_id === 'string' && val.overflow_attachment_id.trim()
      ? val.overflow_attachment_id.trim()
      : undefined
  const overflowHint =
    typeof val.overflow_hint === 'string' && val.overflow_hint.trim()
      ? val.overflow_hint.trim()
      : typeof val.hint === 'string' && val._truncated === true
        ? val.hint.trim()
        : undefined
  const truncated = val._truncated === true || val.truncated === true

  if (!hasOk && !hasData && !overflowAttachmentId) {
    // 单独 { error: "..." } / { detail: "..." } 错误包
    const keys = Object.keys(val)
    if (keys.length <= 2 && hasErr) {
      return {
        ok: false,
        error: (val.error as string) || (val.error_message as string),
      }
    }
    return null
  }

  // 检查除信封元数据键外是否还有其他业务键，若有则保留在 data 中一并展示
  const envelopeMeta = new Set([
    'ok',
    'message',
    'error',
    'error_message',
    'data',
    '_truncated',
    'overflow_attachment_id',
    'overflow_hint',
    'hint',
    'rpi.providerContext',
    'cleaned',
  ])
  const extraEntries = Object.entries(val).filter(([k]) => !envelopeMeta.has(k))

  let data: unknown = hasData ? val.data : undefined
  if (extraEntries.length > 0) {
    if (isPlainObject(data)) {
      data = { ...Object.fromEntries(extraEntries), ...data }
    } else if (data === undefined) {
      data = Object.fromEntries(extraEntries)
    } else {
      data = { ...Object.fromEntries(extraEntries), data }
    }
  }

  return {
    ok: hasOk ? (val.ok as boolean) : undefined,
    message: hasMsg ? (val.message as string).trim() : undefined,
    error: hasErr ? ((val.error as string) || (val.error_message as string)).trim() : undefined,
    data,
    overflowAttachmentId,
    overflowHint,
    truncated: truncated || undefined,
  }
}

export function parseToolOutputData(
  rawText: string,
  details?: Record<string, unknown>,
  toolName?: string,
): ParsedToolOutput {
  const trimmed = (rawText || '').trim()

  // 1) knowledge_search / knowledge_read_document: 持久化 details 里有完整结构化证据数组，优先用结构化视图
  if (
    (toolName === 'knowledge_search' || toolName === 'knowledge_read_document') &&
    isPlainObject(details) &&
    Array.isArray(details.evidences)
  ) {
    return {
      rawText: trimmed,
      json: details,
      hasJson: true,
      truncatedJson: false,
      envelope: null,
    }
  }

  // 2) ask_user 输出格式："用户已回复: {...}"
  if (trimmed.startsWith('用户已回复:')) {
    const rest = trimmed.slice('用户已回复:'.length).trim()
    const parsed = tryParseJson(rest)
    if (parsed.ok) {
      return {
        rawText: trimmed,
        json: parsed.value,
        hasJson: true,
        truncatedJson: false,
        prefixText: '用户已回复',
        envelope: null,
      }
    }
  }

  // 3) 尝试直接解析原始输出 JSON
  const direct = tryParseJson(trimmed)
  if (direct.ok) {
    return {
      rawText: trimmed,
      json: direct.value,
      hasJson: true,
      truncatedJson: false,
      envelope: extractEnvelope(direct.value),
    }
  }

  // 4) 若输出以 { 或 [ 开头但解析失败（通常因 6000 字符截断）：优先回退到完整 details
  const looksLikeJson = trimmed.startsWith('{') || trimmed.startsWith('[')
  if (looksLikeJson) {
    if (isPlainObject(details) && Object.keys(details).length > 0) {
      return {
        rawText: trimmed,
        json: details,
        hasJson: true,
        truncatedJson: false,
        envelope: extractEnvelope(details),
      }
    }
    return {
      rawText: trimmed,
      json: null,
      hasJson: true,
      truncatedJson: true,
      envelope: null,
    }
  }

  // 5) 非 JSON 纯文本输出（如审批卡片说明、截屏提示、文件生成说明、错误文本）
  //    仅当无原始文本时才考虑 details
  if (!trimmed && isPlainObject(details) && Object.keys(details).length > 0) {
    return {
      rawText: '',
      json: details,
      hasJson: true,
      truncatedJson: false,
      envelope: extractEnvelope(details),
    }
  }

  return {
    rawText: trimmed,
    json: null,
    hasJson: Boolean(isPlainObject(details) && Object.keys(details).length > 0),
    truncatedJson: false,
    envelope: null,
  }
}

/** 对截断的半截 JSON 做轻量缩进排版，避免单行压缩 JSON 糊成一团 */
export function softFormatTruncatedJson(raw: string): string {
  let out = ''
  let indent = 0
  let inString = false
  let escaped = false
  const limit = Math.min(raw.length, 6000)
  for (let i = 0; i < limit; i += 1) {
    const ch = raw[i]
    if (inString) {
      out += ch
      if (escaped) {
        escaped = false
      } else if (ch === '\\') {
        escaped = true
      } else if (ch === '"') {
        inString = false
      }
      continue
    }
    if (ch === '"') {
      inString = true
      out += ch
    } else if (ch === '{' || ch === '[') {
      indent += 1
      out += `${ch}\n${'  '.repeat(indent)}`
    } else if (ch === '}' || ch === ']') {
      indent = Math.max(0, indent - 1)
      out += `\n${'  '.repeat(indent)}${ch}`
    } else if (ch === ',') {
      out += `,\n${'  '.repeat(indent)}`
    } else if (ch === ':') {
      out += ': '
    } else if (!/\s/.test(ch)) {
      out += ch
    }
  }
  return out
}

export function formatPrettyJson(value: unknown, fallbackRaw = ''): string {
  if (value !== null && value !== undefined) {
    try {
      return JSON.stringify(value, null, 2)
    } catch {
      // fall through
    }
  }
  if (fallbackRaw.trim().startsWith('{') || fallbackRaw.trim().startsWith('[')) {
    return softFormatTruncatedJson(fallbackRaw.trim())
  }
  return fallbackRaw
}
