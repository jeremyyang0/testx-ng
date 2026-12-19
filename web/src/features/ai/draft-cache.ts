const STORAGE_KEY = 'testx:ai:composer-drafts:v1'
const MAX_CACHED_DRAFTS = 50

const memoryDrafts = new Map<string, string>()
let hydrated = false

function hydrateOnce() {
  if (hydrated) return
  hydrated = true
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return
    const parsed = JSON.parse(raw)
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === 'string' && v.length > 0) {
          memoryDrafts.set(k, v)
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
    const obj: Record<string, string> = {}
    for (const [k, v] of memoryDrafts.entries()) {
      obj[k] = v
    }
    localStorage.setItem(STORAGE_KEY, JSON.stringify(obj))
  } catch {
    // ignore storage quota errors
  }
}

export function getSessionDraft(sessionId: string | null | undefined): string {
  if (!sessionId) return ''
  hydrateOnce()
  return memoryDrafts.get(sessionId) ?? ''
}

export function setSessionDraft(sessionId: string | null | undefined, text: string): void {
  if (!sessionId) return
  hydrateOnce()
  if (!text) {
    if (memoryDrafts.delete(sessionId)) {
      flushToStorage()
    }
    return
  }
  // 刷新 LRU 顺序
  memoryDrafts.delete(sessionId)
  memoryDrafts.set(sessionId, text)
  flushToStorage()
}

export function clearSessionDraft(sessionId: string | null | undefined): void {
  if (!sessionId) return
  hydrateOnce()
  if (memoryDrafts.delete(sessionId)) {
    flushToStorage()
  }
}
