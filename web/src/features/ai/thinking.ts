import type { AiModelRecord, PermissionMode } from './types'

export const ALL_THINKING_LEVELS = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'] as const
export type ThinkingLevelKey = (typeof ALL_THINKING_LEVELS)[number]

export const THINKING_LEVEL_META: Record<
  ThinkingLevelKey,
  { label: string; menuLabel: string; compactLabel: string; description: string }
> = {
  off: {
    label: '关闭思考',
    menuLabel: 'Off · 关闭',
    compactLabel: 'Off',
    description: '不启用思考推理，直接作答',
  },
  minimal: {
    label: '极低',
    menuLabel: 'Minimal · 极低',
    compactLabel: 'Minimal',
    description: '极少量推理，响应最快',
  },
  low: {
    label: '低',
    menuLabel: 'Low · 低',
    compactLabel: 'Low',
    description: '轻量思考，适合常规检索与问答',
  },
  medium: {
    label: '中',
    menuLabel: 'Medium · 中',
    compactLabel: 'Medium',
    description: '平衡响应速度与推理深度',
  },
  high: {
    label: '高',
    menuLabel: 'High · 高',
    compactLabel: 'High',
    description: '深度推理，适合复杂排障与日志分析',
  },
  xhigh: {
    label: '极高',
    menuLabel: 'Extra High · 极高',
    compactLabel: 'Extra High',
    description: '最大思考深度，用于攻克复杂问题',
  },
}

export const DEFAULT_THINKING_LEVELS: ThinkingLevelKey[] = ['off', 'low', 'medium', 'high']

export function isThinkingLevelKey(raw: string): raw is ThinkingLevelKey {
  return (ALL_THINKING_LEVELS as readonly string[]).includes(raw)
}

export function normalizeThinkingLevels(
  raw?: string[] | null,
  supportsReasoning = true,
): ThinkingLevelKey[] {
  if (!supportsReasoning) return ['off']
  const lowered = new Set((raw || []).map((x) => x.trim().toLowerCase()).filter(Boolean))
  const ordered = ALL_THINKING_LEVELS.filter((lvl) => lowered.has(lvl))
  return ordered.length > 0 ? ordered : [...DEFAULT_THINKING_LEVELS]
}

export function normalizeDefaultThinkingLevel(
  raw: string | undefined | null,
  allowed: ThinkingLevelKey[],
  supportsReasoning = true,
): ThinkingLevelKey {
  if (!supportsReasoning) return 'off'
  const cand = (raw || '').trim().toLowerCase()
  if (isThinkingLevelKey(cand) && allowed.includes(cand)) return cand
  if (allowed.includes('medium')) return 'medium'
  return allowed[0] ?? 'off'
}

export function resolveThinkingForModel(
  requested: string | undefined | null,
  model?: Pick<AiModelRecord, 'supports_reasoning' | 'thinking_levels' | 'default_thinking_level'> | null,
): ThinkingLevelKey {
  if (!model) {
    const cand = (requested || '').trim().toLowerCase()
    return isThinkingLevelKey(cand) ? cand : 'medium'
  }
  const allowed = normalizeThinkingLevels(model.thinking_levels, model.supports_reasoning)
  if (!model.supports_reasoning) return 'off'
  const cand = (requested || '').trim().toLowerCase()
  if (isThinkingLevelKey(cand) && allowed.includes(cand)) return cand
  return normalizeDefaultThinkingLevel(model.default_thinking_level, allowed, model.supports_reasoning)
}

export function formatThinkingShort(level: string | undefined | null): string {
  const key = (level || 'medium').trim().toLowerCase()
  if (isThinkingLevelKey(key)) return THINKING_LEVEL_META[key].compactLabel
  return level || 'Medium'
}

export function formatThinkingCn(level: string | undefined | null): string {
  const key = (level || 'medium').trim().toLowerCase()
  if (isThinkingLevelKey(key)) return THINKING_LEVEL_META[key].label
  return level || '中'
}

export const PERMISSION_MODE_META: Record<
  PermissionMode,
  { label: string; badge: string; description: string }
> = {
  request_review: {
    label: 'Request Review',
    badge: '只读免审批 · 写需审批',
    description: '只读方法（查询、浏览文件、截屏）免审批直接执行；写操作与远程命令弹出审批卡片，确认后执行。',
  },
  bypass: {
    label: 'Bypass',
    badge: '写方法免审批',
    description: '读写方法全部免审批直接作为工具执行（不生成审批卡片，包括写文件、改配置、远程 Shell 命令与批量任务）。',
  },
}

export function normalizePermissionMode(raw?: string | null): PermissionMode {
  return (raw || '').trim().toLowerCase() === 'bypass' ? 'bypass' : 'request_review'
}
