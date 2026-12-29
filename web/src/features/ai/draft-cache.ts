import type { KbScopeChip } from '../knowledge/types'
import type { ContextMention } from './types'

const STORAGE_KEY = 'testx:ai:composer-drafts:v1'
const NEW_SESSION_DRAFT_KEY = '__new_session__'
const MAX_CACHED_DRAFTS = 50

export interface SessionComposerDraft {
  text: string
  contextMentions: ContextMention[]
  kbScopeChips: KbScopeChip[]
}

const memoryDrafts = new Map<string, SessionComposerDraft>()
let hydrated = false

function resolveDraftKey(sessionId: string | null | undefined): string {
  const trimmed = typeof sessionId === 'string' ? sessionId.trim() : ''
  return trimmed || NEW_SESSION_DRAFT_KEY
}

function sanitizeMentions(raw: unknown): ContextMention[] {
  if (!Array.isArray(raw)) return []
  const out: ContextMention[] = []
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue
    const rec = item as Record<string, unknown>
    if (typeof rec.kind !== 'string' || typeof rec.id !== 'string' || typeof rec.label !== 'string') {
      continue
    }
    const clean: ContextMention = {
      kind: rec.kind as ContextMention['kind'],
      id: rec.id,
      label: rec.label,
    }
    if (typeof rec.subtitle === 'string' && rec.subtitle) clean.subtitle = rec.subtitle
    if (typeof rec.route === 'string' && rec.route) clean.route = rec.route
    out.push(clean)
  }
  return out
}

function sanitizeKbChips(raw: unknown): KbScopeChip[] {
  if (!Array.isArray(raw)) return []
  const out: KbScopeChip[] = []
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue
    const rec = item as Record<string, unknown>
    if (
      (rec.kind !== 'space' && rec.kind !== 'kb' && rec.kind !== 'doc') ||
      typeof rec.id !== 'string' ||
      typeof rec.label !== 'string'
    ) {
      continue
    }
    const clean: KbScopeChip = {
      kind: rec.kind,
      id: rec.id,
      label: rec.label,
    }
    if (typeof rec.sublabel === 'string' && rec.sublabel) clean.sublabel = rec.sublabel
    if (typeof rec.fileExt === 'string' && rec.fileExt) clean.fileExt = rec.fileExt
    out.push(clean)
  }
  return out
}

function isDraftEmpty(draft: SessionComposerDraft): boolean {
  return draft.text.length === 0 && draft.contextMentions.length === 0 && draft.kbScopeChips.length === 0
}

function cloneDraft(draft: SessionComposerDraft): SessionComposerDraft {
  return {
    text: draft.text,
    contextMentions: draft.contextMentions.map((m) => ({ ...m })),
    kbScopeChips: draft.kbScopeChips.map((c) => ({ ...c })),
  }
}

function getStorage(): Storage | null {
  try {
    return typeof localStorage !== 'undefined' ? localStorage : null
  } catch {
    return null
  }
}

function hydrateOnce() {
  if (hydrated) return
  hydrated = true
  try {
    const storage = getStorage()
    const raw = storage?.getItem(STORAGE_KEY)
    if (!raw) return
    const parsed = JSON.parse(raw)
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === 'string') {
          if (v.length > 0) {
            memoryDrafts.set(k, { text: v, contextMentions: [], kbScopeChips: [] })
          }
          continue
        }
        if (v && typeof v === 'object' && !Array.isArray(v)) {
          const rec = v as Record<string, unknown>
          const draft: SessionComposerDraft = {
            text: typeof rec.text === 'string' ? rec.text : '',
            contextMentions: sanitizeMentions(rec.contextMentions),
            kbScopeChips: sanitizeKbChips(rec.kbScopeChips),
          }
          if (!isDraftEmpty(draft)) {
            memoryDrafts.set(k, draft)
          }
        }
      }
    }
  } catch {
    // ignore storage errors
  }
}

function flushToStorage() {
  try {
    while (memoryDrafts.size > MAX_CACHED_DRAFTS) {
      const oldestKey = memoryDrafts.keys().next().value
      if (oldestKey === undefined) break
      memoryDrafts.delete(oldestKey)
    }
    const storage = getStorage()
    if (!storage) return
    const obj: Record<string, SessionComposerDraft> = {}
    for (const [k, v] of memoryDrafts.entries()) {
      obj[k] = v
    }
    storage.setItem(STORAGE_KEY, JSON.stringify(obj))
  } catch {
    // ignore storage quota errors
  }
}

function upsertDraft(key: string, next: SessionComposerDraft): void {
  if (isDraftEmpty(next)) {
    if (memoryDrafts.delete(key)) {
      flushToStorage()
    }
    return
  }
  // 刷新 LRU 顺序
  memoryDrafts.delete(key)
  memoryDrafts.set(key, cloneDraft(next))
  flushToStorage()
}

export function getSessionDraftState(sessionId: string | null | undefined): SessionComposerDraft {
  hydrateOnce()
  const key = resolveDraftKey(sessionId)
  const hit = memoryDrafts.get(key)
  if (!hit) {
    return { text: '', contextMentions: [], kbScopeChips: [] }
  }
  return cloneDraft(hit)
}

export function getSessionDraft(sessionId: string | null | undefined): string {
  return getSessionDraftState(sessionId).text
}

export function setSessionDraft(sessionId: string | null | undefined, text: string): void {
  hydrateOnce()
  const key = resolveDraftKey(sessionId)
  const prev = memoryDrafts.get(key) ?? { text: '', contextMentions: [], kbScopeChips: [] }
  upsertDraft(key, {
    ...prev,
    text,
  })
}

export function setSessionDraftMentions(
  sessionId: string | null | undefined,
  contextMentions: ContextMention[],
): void {
  hydrateOnce()
  const key = resolveDraftKey(sessionId)
  const prev = memoryDrafts.get(key) ?? { text: '', contextMentions: [], kbScopeChips: [] }
  upsertDraft(key, {
    ...prev,
    contextMentions,
  })
}

export function setSessionDraftKbChips(
  sessionId: string | null | undefined,
  kbScopeChips: KbScopeChip[],
): void {
  hydrateOnce()
  const key = resolveDraftKey(sessionId)
  const prev = memoryDrafts.get(key) ?? { text: '', contextMentions: [], kbScopeChips: [] }
  upsertDraft(key, {
    ...prev,
    kbScopeChips,
  })
}

export function clearSessionDraft(sessionId: string | null | undefined): void {
  hydrateOnce()
  const key = resolveDraftKey(sessionId)
  if (memoryDrafts.delete(key)) {
    flushToStorage()
  }
}

export function resetDraftCacheForTest(): void {
  memoryDrafts.clear()
  hydrated = false
}
