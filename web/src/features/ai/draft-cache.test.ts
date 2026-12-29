import assert from 'node:assert/strict'
import { beforeEach, describe, it } from 'node:test'
import {
  clearSessionDraft,
  getSessionDraft,
  getSessionDraftState,
  resetDraftCacheForTest,
  setSessionDraft,
  setSessionDraftKbChips,
  setSessionDraftMentions,
} from './draft-cache.ts'

class MemoryStorage implements Storage {
  private map = new Map<string, string>()

  get length(): number {
    return this.map.size
  }

  clear(): void {
    this.map.clear()
  }

  getItem(key: string): string | null {
    return this.map.get(key) ?? null
  }

  key(index: number): string | null {
    return Array.from(this.map.keys())[index] ?? null
  }

  removeItem(key: string): void {
    this.map.delete(key)
  }

  setItem(key: string, value: string): void {
    this.map.set(key, String(value))
  }
}

describe('ai/draft-cache', () => {
  let storage: MemoryStorage

  beforeEach(() => {
    storage = new MemoryStorage()
    ;(globalThis as unknown as { localStorage: Storage }).localStorage = storage
    resetDraftCacheForTest()
  })

  it('persists @ context mentions and knowledge chips across page unmount/reload even when input text is cleared', () => {
    // 模拟用户在空输入框输入 @ -> 选择平台任务对象 -> 输入框清掉触发符 @
    setSessionDraft('sess-1', '@')
    setSessionDraftMentions('sess-1', [
      { kind: 'task', id: 'task-42', label: '每日回归', subtitle: '项目A · 98.5%', route: '/test/execution/task-42' },
    ])
    setSessionDraftKbChips('sess-1', [
      { kind: 'doc', id: 'doc-9', label: '接口规范.md', sublabel: '研发空间 / 接口库', fileExt: 'md' },
    ])
    setSessionDraft('sess-1', '')

    // 模拟切换网页导致组件卸载并重新从 localStorage 恢复
    resetDraftCacheForTest()
    const restored = getSessionDraftState('sess-1')
    assert.equal(restored.text, '')
    assert.equal(restored.contextMentions.length, 1)
    assert.equal(restored.contextMentions[0].id, 'task-42')
    assert.equal(restored.kbScopeChips.length, 1)
    assert.equal(restored.kbScopeChips[0].id, 'doc-9')
    assert.equal(restored.kbScopeChips[0].sublabel, '研发空间 / 接口库')
    assert.equal(restored.kbScopeChips[0].fileExt, 'md')
  })

  it('isolates drafts per session and supports null new-session draft key', () => {
    setSessionDraftMentions(null, [{ kind: 'project', id: 'p-1', label: '核心平台' }])
    setSessionDraftMentions('sess-a', [{ kind: 'machine', id: 'm-1', label: 'Win11-01' }])
    setSessionDraft('sess-a', '帮我检查这台机器')

    resetDraftCacheForTest()
    assert.equal(getSessionDraftState(null).contextMentions[0].id, 'p-1')
    assert.equal(getSessionDraft('sess-a'), '帮我检查这台机器')
    assert.equal(getSessionDraftState('sess-a').contextMentions[0].id, 'm-1')
    assert.deepEqual(getSessionDraftState('sess-b'), { text: '', contextMentions: [], kbScopeChips: [] })

    clearSessionDraft('sess-a')
    resetDraftCacheForTest()
    assert.deepEqual(getSessionDraftState('sess-a'), { text: '', contextMentions: [], kbScopeChips: [] })
    assert.equal(getSessionDraftState(null).contextMentions.length, 1)
  })

  it('migrates legacy plain-string draft entries from localStorage without data loss', () => {
    storage.setItem(
      'testx:ai:composer-drafts:v1',
      JSON.stringify({
        'legacy-sess': '旧版本缓存草稿',
      }),
    )
    const restored = getSessionDraftState('legacy-sess')
    assert.equal(restored.text, '旧版本缓存草稿')
    assert.deepEqual(restored.contextMentions, [])
    assert.deepEqual(restored.kbScopeChips, [])
  })
})
