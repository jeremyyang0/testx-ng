import { useCallback, useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { knowledgeApi } from './api'
import type { KbDocumentRecord, KbFolderNodeSummary, KbFolderSummary } from './types'

export const KB_DOC_PAGE_SIZE = 100
export const KB_DOC_PAGE_SIZES = [50, 100, 200] as const

const MAX_FOLDER_FETCH_CONCURRENCY = 4
const collator = new Intl.Collator('zh-CN')

export interface LazyFolderTreeNode {
  path: string
  name: string
  parentPath: string
  directCount: number
  fileCount: number
  activeCount: number
  children: LazyFolderTreeNode[]
}

export interface LazyFolderTree {
  rootFolders: LazyFolderTreeNode[]
  nodeByPath: Map<string, LazyFolderTreeNode>
  folderCount: number
}

const folderTreeCache = new WeakMap<KbFolderSummary, LazyFolderTree>()

/** 将后端返回的扁平目录汇总构造成有序目录树（按引用 WeakMap 缓存）。 */
export function buildFolderTreeFromSummary(summary?: KbFolderSummary | null): LazyFolderTree {
  if (!summary) {
    return { rootFolders: [], nodeByPath: new Map(), folderCount: 0 }
  }
  const cached = folderTreeCache.get(summary)
  if (cached) return cached

  const nodeByPath = new Map<string, LazyFolderTreeNode>()
  for (const f of summary.folders) {
    nodeByPath.set(f.path, {
      path: f.path,
      name: f.name,
      parentPath: f.parent_path,
      directCount: f.direct_count,
      fileCount: f.file_count,
      activeCount: f.active_count,
      children: [],
    })
  }
  const rootFolders: LazyFolderTreeNode[] = []
  for (const f of summary.folders) {
    const node = nodeByPath.get(f.path)
    if (!node) continue
    if (!f.parent_path) {
      rootFolders.push(node)
    } else {
      const parent = nodeByPath.get(f.parent_path)
      if (parent) parent.children.push(node)
      else rootFolders.push(node)
    }
  }
  const sortRecursive = (nodes: LazyFolderTreeNode[]) => {
    nodes.sort((a, b) => collator.compare(a.name, b.name))
    for (const n of nodes) {
      if (n.children.length > 1) sortRecursive(n.children)
    }
  }
  sortRecursive(rootFolders)
  const result: LazyFolderTree = {
    rootFolders,
    nodeByPath,
    folderCount: summary.folders.length,
  }
  folderTreeCache.set(summary, result)
  return result
}

export function getActiveFolderPaths(summary?: KbFolderSummary | null): string[] {
  if (!summary || summary.active_count <= 0) return []
  const out: string[] = []
  if (summary.root_active_count > 0) out.push('')
  for (const f of summary.folders as KbFolderNodeSummary[]) {
    if (f.active_count > 0 && f.direct_count > 0) {
      out.push(f.path)
    }
  }
  return out
}

export interface FolderLoadState {
  items: KbDocumentRecord[]
  total: number
  page: number
  hasMore: boolean
  loading: boolean
  loadingMore: boolean
  loaded: boolean
  error?: string
}

export interface FolderRequestTarget {
  kbId: string
  folderPath: string
}

const makeMapKey = (kbId: string, folderPath: string) => `${kbId}\0${folderPath}`

function dedupeAppend(prev: KbDocumentRecord[], next: KbDocumentRecord[]): KbDocumentRecord[] {
  if (!prev.length) return next
  const seen = new Set(prev.map((d) => d.id))
  const merged = prev.slice()
  for (const item of next) {
    if (!seen.has(item.id)) {
      seen.add(item.id)
      merged.push(item)
    }
  }
  return merged
}

/** 知识库轻量目录汇总查询（仅在存在解析中文档时轮询，避免拉取全量文档列表）。 */
export function useKbFolderSummary(kbId: string | null, enabled = true) {
  return useQuery({
    queryKey: ['kb-base-docs', kbId ?? '', 'folders'],
    queryFn: () => knowledgeApi.listDocumentFolders(kbId!),
    enabled: Boolean(kbId && enabled),
    staleTime: 15_000,
    refetchInterval: (q) => ((q.state.data?.active_count ?? 0) > 0 ? 3500 : false),
  })
}

/**
 * 统一的目录懒加载与分批滚动加载 Hook：
 * - 共享 React Query 缓存（['kb-base-docs', kbId, 'folder', folderPath, page, pageSize]）；
 * - 并发限流为 4，防止一次性展开大量目录打爆浏览器与后端；
 * - 仅响应 ['kb-base-docs', kbId] 失效通知与解析中目录轮询，避免全量重刷。
 */
export function useFolderDocsMap(
  requests: readonly FolderRequestTarget[],
  pageSize = KB_DOC_PAGE_SIZE,
  activePollTargets: readonly FolderRequestTarget[] = [],
) {
  const qc = useQueryClient()
  const [states, setStates] = useState<Map<string, FolderLoadState>>(() => new Map())
  const statesRef = useRef(states)
  statesRef.current = states

  const inFlightRef = useRef<Set<string>>(new Set())
  const runningRef = useRef(0)
  const queueRef = useRef<Array<() => Promise<void>>>([])
  const epochRef = useRef(0)
  const prevPageSizeRef = useRef(pageSize)
  const requestsRef = useRef(requests)
  requestsRef.current = requests
  const activePollRef = useRef(activePollTargets)
  activePollRef.current = activePollTargets
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  const updateKeyState = useCallback(
    (key: string, updater: (prev: FolderLoadState | undefined) => FolderLoadState | undefined) => {
      if (!mountedRef.current) return
      setStates((prev) => {
        const cur = prev.get(key)
        const nextVal = updater(cur)
        if (nextVal === cur) return prev
        const next = new Map(prev)
        if (nextVal === undefined) next.delete(key)
        else next.set(key, nextVal)
        statesRef.current = next
        return next
      })
    },
    [],
  )

  const pumpQueue = useCallback(() => {
    while (runningRef.current < MAX_FOLDER_FETCH_CONCURRENCY && queueRef.current.length > 0) {
      const job = queueRef.current.shift()
      if (!job) break
      runningRef.current += 1
      void job().finally(() => {
        runningRef.current -= 1
        pumpQueue()
      })
    }
  }, [])

  const enqueue = useCallback(
    (job: () => Promise<void>) => {
      queueRef.current.push(job)
      pumpQueue()
    },
    [pumpQueue],
  )

  const fetchFolderPage = useCallback(
    (kbId: string, folderPath: string, page: number, mode: 'initial' | 'more' | 'refresh') => {
      const key = makeMapKey(kbId, folderPath)
      const flightKey = `${key}\0${mode}`
      if (inFlightRef.current.has(flightKey)) return
      if (mode === 'initial' && inFlightRef.current.has(`${key}\0refresh`)) return
      inFlightRef.current.add(flightKey)
      const myEpoch = epochRef.current

      if (mode === 'initial') {
        updateKeyState(key, (prev) => ({
          items: prev?.items ?? [],
          total: prev?.total ?? 0,
          page: prev?.page ?? 0,
          hasMore: prev?.hasMore ?? false,
          loading: true,
          loadingMore: false,
          loaded: prev?.loaded ?? false,
          error: undefined,
        }))
      } else if (mode === 'more') {
        updateKeyState(key, (prev) =>
          prev
            ? { ...prev, loadingMore: true, error: undefined }
            : {
                items: [],
                total: 0,
                page: 0,
                hasMore: false,
                loading: true,
                loadingMore: true,
                loaded: false,
              },
        )
      }

      enqueue(async () => {
        try {
          if (mode === 'refresh') {
            const pagesToLoad = Math.max(1, statesRef.current.get(key)?.page ?? 1)
            const collected: KbDocumentRecord[] = []
            let total = 0
            let hasMore = false
            for (let p = 1; p <= pagesToLoad; p += 1) {
              const res = await qc.fetchQuery({
                queryKey: ['kb-base-docs', kbId, 'folder', folderPath, p, pageSize],
                queryFn: () =>
                  knowledgeApi.listDocumentsPage(kbId, {
                    folder: folderPath,
                    recursive: false,
                    page: p,
                    pageSize,
                  }),
                staleTime: 0,
              })
              if (epochRef.current !== myEpoch) return
              collected.push(...res.items)
              total = res.total
              hasMore = res.has_more
              if (!res.has_more) break
            }
            const seen = new Set<string>()
            const deduped: KbDocumentRecord[] = []
            for (const item of collected) {
              if (!seen.has(item.id)) {
                seen.add(item.id)
                deduped.push(item)
              }
            }
            updateKeyState(key, () => ({
              items: deduped,
              total,
              page: pagesToLoad,
              hasMore,
              loading: false,
              loadingMore: false,
              loaded: true,
              error: undefined,
            }))
            return
          }

          const res = await qc.fetchQuery({
            queryKey: ['kb-base-docs', kbId, 'folder', folderPath, page, pageSize],
            queryFn: () =>
              knowledgeApi.listDocumentsPage(kbId, {
                folder: folderPath,
                recursive: false,
                page,
                pageSize,
              }),
            staleTime: 15_000,
          })
          if (epochRef.current !== myEpoch) return
          updateKeyState(key, (prev) => ({
            items: mode === 'more' && prev ? dedupeAppend(prev.items, res.items) : res.items,
            total: res.total,
            page: res.page,
            hasMore: res.has_more,
            loading: false,
            loadingMore: false,
            loaded: true,
            error: undefined,
          }))
        } catch (err) {
          if (epochRef.current !== myEpoch) return
          const msg = err instanceof Error ? err.message : '加载目录失败'
          updateKeyState(key, (prev) => ({
            items: prev?.items ?? [],
            total: prev?.total ?? 0,
            page: prev?.page ?? 0,
            hasMore: prev?.hasMore ?? false,
            loading: false,
            loadingMore: false,
            loaded: prev?.loaded ?? false,
            error: msg,
          }))
        } finally {
          inFlightRef.current.delete(flightKey)
        }
      })
    },
    [qc, pageSize, enqueue, updateKeyState],
  )

  // pageSize 变更时清空当前分页状态并按新条数重新加载
  useEffect(() => {
    if (prevPageSizeRef.current === pageSize) return
    prevPageSizeRef.current = pageSize
    epochRef.current += 1
    inFlightRef.current.clear()
    queueRef.current = []
    setStates(new Map())
    statesRef.current = new Map()
  }, [pageSize])

  // 为所有新请求但尚未加载的目录拉取第 1 页
  useEffect(() => {
    for (const req of requests) {
      if (!req.kbId) continue
      const key = makeMapKey(req.kbId, req.folderPath)
      const st = statesRef.current.get(key)
      if (!st || (!st.loaded && !st.loading && !st.error)) {
        fetchFolderPage(req.kbId, req.folderPath, 1, 'initial')
      }
    }
  }, [requests, pageSize, fetchFolderPage])

  // 监听 ['kb-base-docs', kbId] 失效/移除事件，按需静默刷新已加载目录
  useEffect(() => {
    const cache = qc.getQueryCache()
    const pendingRefreshKbs = new Set<string>()
    let timer: number | null = null

    const flush = () => {
      timer = null
      const kbs = Array.from(pendingRefreshKbs)
      pendingRefreshKbs.clear()
      for (const kbId of kbs) {
        const prefix = `${kbId}\0`
        for (const [key, st] of statesRef.current.entries()) {
          if (key.startsWith(prefix) && st.loaded) {
            fetchFolderPage(kbId, key.slice(prefix.length), 1, 'refresh')
          }
        }
      }
    }

    return cache.subscribe((event) => {
      const qk = event.query.queryKey
      if (qk[0] !== 'kb-base-docs' || typeof qk[1] !== 'string') return
      const kbId = qk[1]
      if (!kbId) return

      if (event.type === 'removed' && (qk.length === 2 || qk[2] === 'folders')) {
        const prefix = `${kbId}\0`
        let changed = false
        const next = new Map(statesRef.current)
        for (const key of Array.from(next.keys())) {
          if (key.startsWith(prefix)) {
            next.delete(key)
            changed = true
          }
        }
        if (changed && mountedRef.current) {
          statesRef.current = next
          setStates(next)
        }
        return
      }

      if (
        event.type === 'updated' &&
        event.action.type === 'invalidate' &&
        (qk.length === 2 || qk[2] === 'folders')
      ) {
        pendingRefreshKbs.add(kbId)
        if (timer === null) {
          timer = window.setTimeout(flush, 60)
        }
      }
    })
  }, [qc, fetchFolderPage])

  // 仅对存在解析中文件的已加载目录做轻量轮询
  useEffect(() => {
    if (!activePollTargets.length) return
    const timer = window.setInterval(() => {
      for (const target of activePollRef.current) {
        const key = makeMapKey(target.kbId, target.folderPath)
        const st = statesRef.current.get(key)
        if (st?.loaded) {
          fetchFolderPage(target.kbId, target.folderPath, 1, 'refresh')
        }
      }
    }, 3500)
    return () => window.clearInterval(timer)
  }, [activePollTargets.length, fetchFolderPage])

  const getState = useCallback(
    (kbId: string, folderPath: string): FolderLoadState | undefined =>
      states.get(makeMapKey(kbId, folderPath)),
    [states],
  )

  const loadMore = useCallback(
    (kbId: string, folderPath: string) => {
      const key = makeMapKey(kbId, folderPath)
      const st = statesRef.current.get(key)
      if (!st || st.loading || st.loadingMore || !st.hasMore) return
      fetchFolderPage(kbId, folderPath, st.page + 1, 'more')
    },
    [fetchFolderPage],
  )

  const retry = useCallback(
    (kbId: string, folderPath: string) => {
      const key = makeMapKey(kbId, folderPath)
      const st = statesRef.current.get(key)
      if (st && st.page > 0 && st.loaded) {
        fetchFolderPage(kbId, folderPath, st.page + 1, 'more')
      } else {
        fetchFolderPage(kbId, folderPath, 1, 'initial')
      }
    },
    [fetchFolderPage],
  )

  return { getState, loadMore, retry, states }
}
