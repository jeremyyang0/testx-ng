import type { AiModelRecord, ModelEndpoint, ProviderPreset } from '@/features/ai/types'
import {
  normalizeDefaultThinkingLevel,
  normalizeThinkingLevels,
  type ThinkingLevelKey,
} from '@/features/ai/thinking'

export type WireApi = 'chat_completions' | 'responses'
export type EndpointStrategy = 'failover' | 'balanced'
export type ModelType = 'chat' | 'embedding' | 'rerank'

export type CompatSwitch =
  | 'supports_developer_role'
  | 'supports_reasoning_effort'
  | 'supports_usage_in_streaming'
  | 'supports_store'
  | 'requires_reasoning_content'

export type Compat = Record<CompatSwitch, boolean> & {
  thinking_format: string
  max_tokens_field: string
}

export type SamplingKey = 'temperature' | 'top_p' | 'presence_penalty' | 'frequency_penalty'

export type EndpointDraft = {
  uid: number
  url: string
  api_key: string
  saved_url: string
  has_api_key: boolean
  label: string
}

export type ModelDraft = {
  name: string
  provider: string
  model_type: ModelType
  model_id: string
  wire_api: WireApi
  base_url: string
  api_key: string
  saved_key: boolean
  endpoints: EndpointDraft[]
  endpoint_strategy: EndpointStrategy
  compat: Compat
  supports_images: boolean
  supports_reasoning: boolean
  thinking_prefill: boolean
  thinking_levels: ThinkingLevelKey[]
  default_thinking_level: ThinkingLevelKey
  context_window: number
  max_tokens: number
  max_concurrency: number
  input_price_per_1m: string
  output_price_per_1m: string
  temperature: string
  top_p: string
  presence_penalty: string
  frequency_penalty: string
  extra_body: string
  is_default: boolean
  is_enabled: boolean
}

export type ProbeResult = {
  ok: boolean
  latency_ms: number
  status_code: number
  message: string
  reply_preview?: string
  checked_at: string
}

export const MODEL_TYPE_LABELS: Record<ModelType, string> = {
  chat: '对话',
  embedding: '嵌入',
  rerank: '重排',
}

export const MODEL_TYPE_HINTS: Record<ModelType, string> = {
  chat: '智测对话、排障与分析',
  embedding: '向量化与语义检索',
  rerank: '检索结果重排序',
}

export const WIRE_LABELS: Record<WireApi, string> = {
  chat_completions: 'Chat Completions',
  responses: 'Responses',
}

export const STRATEGY_LABELS: Record<EndpointStrategy, string> = {
  failover: '故障切换',
  balanced: '均衡',
}

export const THINKING_FORMAT_OPTIONS = [
  { value: 'openai', label: 'openai · reasoning_effort' },
  { value: 'deepseek', label: 'deepseek · thinking.type' },
  { value: 'zai', label: 'zai · thinking.type' },
  { value: 'qwen', label: 'qwen · enable_thinking' },
  { value: 'qwen-chat-template', label: 'qwen-chat-template · chat_template_kwargs' },
  { value: 'openrouter', label: 'openrouter · reasoning.effort' },
]

export const MAX_TOKENS_FIELD_OPTIONS = [
  { value: 'max_tokens', label: 'max_tokens' },
  { value: 'max_completion_tokens', label: 'max_completion_tokens' },
]

export const COMPAT_SWITCHES: { key: CompatSwitch; label: string }[] = [
  { key: 'supports_developer_role', label: 'developer 角色' },
  { key: 'supports_reasoning_effort', label: 'reasoning_effort 参数' },
  { key: 'supports_usage_in_streaming', label: '流式返回用量' },
  { key: 'supports_store', label: 'store 字段' },
  { key: 'requires_reasoning_content', label: '回传 reasoning_content' },
]

export const SAMPLING_FIELDS: { key: SamplingKey; min: number; max: number; responses: boolean }[] = [
  { key: 'temperature', min: 0, max: 2, responses: true },
  { key: 'top_p', min: 0, max: 1, responses: true },
  { key: 'presence_penalty', min: -2, max: 2, responses: false },
  { key: 'frequency_penalty', min: -2, max: 2, responses: false },
]

export const MAX_ENDPOINTS = 10

export const DEFAULT_COMPAT: Compat = {
  thinking_format: 'openai',
  max_tokens_field: 'max_tokens',
  supports_developer_role: false,
  supports_reasoning_effort: true,
  supports_usage_in_streaming: true,
  supports_store: false,
  requires_reasoning_content: false,
}

export function normalizeCompat(raw?: Record<string, unknown>): Compat {
  return {
    thinking_format: typeof raw?.thinking_format === 'string' ? raw.thinking_format : DEFAULT_COMPAT.thinking_format,
    max_tokens_field:
      typeof raw?.max_tokens_field === 'string' ? raw.max_tokens_field : DEFAULT_COMPAT.max_tokens_field,
    supports_developer_role: Boolean(raw?.supports_developer_role ?? DEFAULT_COMPAT.supports_developer_role),
    supports_reasoning_effort: Boolean(raw?.supports_reasoning_effort ?? DEFAULT_COMPAT.supports_reasoning_effort),
    supports_usage_in_streaming: Boolean(raw?.supports_usage_in_streaming ?? DEFAULT_COMPAT.supports_usage_in_streaming),
    supports_store: Boolean(raw?.supports_store ?? DEFAULT_COMPAT.supports_store),
    requires_reasoning_content: Boolean(raw?.requires_reasoning_content ?? DEFAULT_COMPAT.requires_reasoning_content),
  }
}

let endpointUidSeq = 0
export const emptyEndpoint = (): EndpointDraft => ({
  uid: ++endpointUidSeq,
  url: '',
  api_key: '',
  saved_url: '',
  has_api_key: false,
  label: '',
})

export function emptyDraft(preset?: ProviderPreset): ModelDraft {
  const supportsReasoning = preset?.supports_reasoning !== false
  const thinkingLevels = normalizeThinkingLevels(preset?.thinking_levels, supportsReasoning)
  const defaultThinkingLevel = normalizeDefaultThinkingLevel(
    preset?.default_thinking_level,
    thinkingLevels,
    supportsReasoning,
  )
  return {
    name: '',
    provider: preset?.key || 'openai',
    model_type: 'chat',
    model_id: '',
    wire_api: 'chat_completions',
    base_url: preset?.base_url || 'https://api.openai.com/v1',
    api_key: '',
    saved_key: false,
    endpoints: [],
    endpoint_strategy: 'failover',
    compat: normalizeCompat(preset?.compat),
    supports_images: Boolean(preset?.supports_images),
    supports_reasoning: supportsReasoning,
    thinking_prefill: false,
    thinking_levels: thinkingLevels,
    default_thinking_level: defaultThinkingLevel,
    context_window: 128000,
    max_tokens: 8192,
    max_concurrency: 0,
    input_price_per_1m: '',
    output_price_per_1m: '',
    temperature: '',
    top_p: '',
    presence_penalty: '',
    frequency_penalty: '',
    extra_body: '{}',
    is_default: false,
    is_enabled: true,
  }
}

export function uniqueCopyName(name: string, taken: Iterable<string>) {
  const used = new Set(taken)
  let candidate = `${name} 副本`
  for (let n = 2; used.has(candidate); n += 1) candidate = `${name} 副本 ${n}`
  return candidate
}

export function modelTypeOf(row: Pick<AiModelRecord, 'model_type'>): ModelType {
  if (row.model_type === 'embedding' || row.model_type === 'rerank') return row.model_type
  return 'chat'
}

export function draftFromRow(
  row: AiModelRecord,
  mode: 'edit' | 'copy',
  takenNames: string[] = [],
): ModelDraft {
  const copying = mode === 'copy'
  const overrides = { ...(row.request_overrides || {}) }
  const takeNum = (k: SamplingKey) => {
    const v = overrides[k]
    delete overrides[k]
    return typeof v === 'number' ? String(v) : ''
  }
  const temperature = takeNum('temperature')
  const top_p = takeNum('top_p')
  const presence_penalty = takeNum('presence_penalty')
  const frequency_penalty = takeNum('frequency_penalty')

  const supportsReasoning = row.supports_reasoning !== false
  const thinkingLevels = normalizeThinkingLevels(row.thinking_levels, supportsReasoning)
  const defaultThinkingLevel = normalizeDefaultThinkingLevel(
    row.default_thinking_level,
    thinkingLevels,
    supportsReasoning,
  )

  return {
    name: copying ? uniqueCopyName(row.name, takenNames) : row.name,
    provider: row.provider || 'custom',
    model_type: modelTypeOf(row),
    model_id: row.model_id,
    wire_api: row.wire_api === 'responses' ? 'responses' : 'chat_completions',
    base_url: row.base_url,
    api_key: '',
    saved_key: Boolean(row.has_api_key),
    endpoints: (row.endpoints || []).map((ep: ModelEndpoint) => ({
      uid: ++endpointUidSeq,
      url: ep.url,
      api_key: '',
      saved_url: ep.url,
      has_api_key: Boolean(ep.has_api_key),
      label: ep.label || '',
    })),
    endpoint_strategy: row.endpoint_strategy === 'balanced' ? 'balanced' : 'failover',
    compat: normalizeCompat(row.compat),
    supports_images: Boolean(row.supports_images),
    supports_reasoning: supportsReasoning,
    thinking_prefill: Boolean(row.thinking_prefill),
    thinking_levels: thinkingLevels,
    default_thinking_level: defaultThinkingLevel,
    context_window: Number(row.context_window || 128000),
    max_tokens: Number(row.max_tokens || 8192),
    max_concurrency: Number(row.max_concurrency || 0),
    input_price_per_1m: row.input_price_per_1m > 0 ? String(row.input_price_per_1m) : '',
    output_price_per_1m: row.output_price_per_1m > 0 ? String(row.output_price_per_1m) : '',
    temperature,
    top_p,
    presence_penalty,
    frequency_penalty,
    extra_body: Object.keys(overrides).length ? JSON.stringify(overrides, null, 2) : '{}',
    is_default: copying ? false : Boolean(row.is_default),
    is_enabled: row.is_enabled !== false,
  }
}

export function applyPreset(
  draft: ModelDraft,
  preset: ProviderPreset,
  previous?: ProviderPreset,
): ModelDraft {
  const addr = draft.base_url.trim()
  const followsPreset = !addr || (previous ? addr === previous.base_url : false)
  const thinkingLevels = normalizeThinkingLevels(preset.thinking_levels, preset.supports_reasoning)
  const defaultThinkingLevel = normalizeDefaultThinkingLevel(
    preset.default_thinking_level,
    thinkingLevels,
    preset.supports_reasoning,
  )
  return {
    ...draft,
    provider: preset.key,
    base_url: followsPreset ? preset.base_url : draft.base_url,
    compat: normalizeCompat(preset.compat),
    supports_images: draft.model_type === 'chat' ? preset.supports_images : false,
    supports_reasoning: preset.supports_reasoning,
    thinking_levels: thinkingLevels,
    default_thinking_level: defaultThinkingLevel,
  }
}

export function draftToPayload(draft: ModelDraft): Record<string, unknown> {
  const name = draft.name.trim()
  const model_id = draft.model_id.trim()
  const base_url = draft.base_url.trim().replace(/\/+$/, '')
  if (!name) throw new Error('请填写配置名称')
  if (!model_id) throw new Error('请填写模型标识')
  if (!base_url) throw new Error('请填写模型地址')
  try {
    const parsed = new URL(base_url)
    if (!['http:', 'https:'].includes(parsed.protocol)) throw new Error()
  } catch {
    throw new Error('模型地址必须是有效的 http 或 https 地址')
  }

  let extra: Record<string, unknown> = {}
  const rawExtra = draft.extra_body.trim()
  if (rawExtra && rawExtra !== '{}') {
    let parsed: unknown
    try {
      parsed = JSON.parse(rawExtra)
    } catch {
      throw new Error('自定义请求体必须是合法 JSON')
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error('自定义请求体必须是 JSON 对象')
    }
    extra = { ...(parsed as Record<string, unknown>) }
  }

  for (const field of SAMPLING_FIELDS) {
    const txt = draft[field.key].trim()
    if (!txt) continue
    const num = Number(txt)
    if (!Number.isFinite(num) || num < field.min || num > field.max) {
      throw new Error(`${field.key} 需要在 ${field.min} 到 ${field.max} 之间`)
    }
    extra[field.key] = num
  }

  const endpoints = draft.endpoints
    .filter((ep) => ep.url.trim())
    .map((ep, idx) => {
      const url = ep.url.trim().replace(/\/+$/, '')
      try {
        const parsed = new URL(url)
        if (!['http:', 'https:'].includes(parsed.protocol)) throw new Error()
      } catch {
        throw new Error(`备用端点 ${idx + 1} 地址无效`)
      }
      return {
        url,
        weight: 1,
        label: ep.label.trim() || `备用 ${idx + 1}`,
        ...(ep.api_key.trim() ? { api_key: ep.api_key.trim() } : {}),
      }
    })

  return {
    name,
    provider: draft.provider,
    model_type: draft.model_type,
    model_id,
    wire_api: draft.model_type === 'chat' ? draft.wire_api : 'chat_completions',
    base_url,
    api_key: draft.api_key.trim() || undefined,
    endpoints,
    endpoint_strategy: draft.endpoint_strategy,
    compat: draft.compat,
    request_overrides: extra,
    supports_images: draft.supports_images,
    supports_reasoning: draft.supports_reasoning,
    thinking_prefill: draft.wire_api === 'responses' ? false : draft.thinking_prefill,
    thinking_levels: normalizeThinkingLevels(draft.thinking_levels, draft.supports_reasoning),
    default_thinking_level: normalizeDefaultThinkingLevel(
      draft.default_thinking_level,
      normalizeThinkingLevels(draft.thinking_levels, draft.supports_reasoning),
      draft.supports_reasoning,
    ),
    context_window: Math.max(2048, Number(draft.context_window) || 128000),
    max_tokens: Math.max(256, Number(draft.max_tokens) || 8192),
    max_concurrency: Math.max(0, Number(draft.max_concurrency) || 0),
    input_price_per_1m: Math.max(0, Number(draft.input_price_per_1m) || 0),
    output_price_per_1m: Math.max(0, Number(draft.output_price_per_1m) || 0),
    is_default: draft.model_type === 'chat' && draft.is_default,
    is_enabled: draft.is_enabled,
  }
}

export function formatTokens(value: number) {
  if (value >= 1_000_000) return `${Number((value / 1_000_000).toFixed(1))}M`
  if (value >= 1000) return `${Number((value / 1000).toFixed(1))}K`
  return String(value)
}

export function formatLatency(ms: number | null | undefined) {
  if (ms == null) return ''
  return ms >= 1000 ? `${(ms / 1000).toFixed(1)} s` : `${ms} ms`
}

export function displayUrl(url: string) {
  return url.replace(/^https:\/\//, '').replace(/\/+$/, '')
}

export function providerMark(label: string) {
  return Array.from(label.replace(/[^\p{L}\p{N}]/gu, ''))
    .slice(0, 2)
    .join('')
    .toUpperCase()
}

export type StatusFilter = 'all' | 'enabled' | 'disabled'
export type TypeFilter = 'all' | ModelType

export const STATUS_FILTERS: { value: StatusFilter; label: string }[] = [
  { value: 'all', label: '全部' },
  { value: 'enabled', label: '启用' },
  { value: 'disabled', label: '停用' },
]

export const TYPE_FILTERS: { value: TypeFilter; label: string }[] = [
  { value: 'all', label: '全部类型' },
  { value: 'chat', label: '对话' },
  { value: 'embedding', label: '嵌入' },
  { value: 'rerank', label: '重排' },
]

export function matchesModel(
  row: AiModelRecord,
  query: string,
  status: StatusFilter,
  provider: string,
  type: TypeFilter,
) {
  if (type !== 'all' && modelTypeOf(row) !== type) return false
  const text = query.trim().toLowerCase()
  if (
    text &&
    ![row.name, row.model_id, row.base_url, row.provider].some((v) =>
      String(v || '').toLowerCase().includes(text),
    )
  ) {
    return false
  }
  if (provider && row.provider !== provider) return false
  if (status === 'enabled') return row.is_enabled
  if (status === 'disabled') return !row.is_enabled
  return true
}
