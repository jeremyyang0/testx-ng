import { memo, useCallback, useDeferredValue, useEffect, useMemo, useRef } from 'react'
import { useQueries } from '@tanstack/react-query'
import { useVirtualizer } from '@tanstack/react-virtual'
import {
  ChevronRight,
  Database,
  FolderKanban,
  LoaderCircle,
  Plus,
  XCircle,
} from 'lucide-react'
import { cn } from '@/lib/utils'
import { knowledgeApi } from './api'
import { FileIcon, FolderIcon } from './file-icon'
import { buildScopeFileTree, type ScopeFileFolder } from './scope-tree'
import {
  buildFolderTreeFromSummary,
  getActiveFolderPaths,
  KB_DOC_PAGE_SIZE,
  useFolderDocsMap,
  type LazyFolderTreeNode,
} from './use-kb-docs'
import type { KbDocumentRecord, KbFolderSummary, KbTreeBaseNode, KbTreeSpaceNode } from './types'

export type ExplorerSelection =
  | { kind: 'space'; id: string }
  | { kind: 'kb'; id: string; spaceId: string }
  | { kind: 'doc'; id: string; kbId: string; spaceId: string }
  | { kind: 'search' }

type ExplorerRow =
  | { kind: 'space'; key: string; depth: number; space: KbTreeSpaceNode }
  | { kind: 'kb'; key: string; depth: number; space: KbTreeSpaceNode; kb: KbTreeBaseNode }
  | {
      kind: 'folder'
      key: string
      depth: number
      kb: KbTreeBaseNode
      folderPath: string
      folderName: string
      fileCount: number
    }
  | {
      kind: 'doc'
      key: string
      depth: number
      space: KbTreeSpaceNode
      kb: KbTreeBaseNode
      doc: KbDocumentRecord
    }
  | {
      kind: 'load-more'
      key: string
      depth: number
      kbId: string
      folderPath: string
      loaded: number
      total: number
      loading: boolean
      error?: string
    }
  | {
      kind: 'message'
      key: string
      depth: number
      text: string
      loading?: boolean
      error?: boolean
    }

const ROW_HEIGHT = 30

/**
 * 知识库左侧资源管理器虚拟目录树：
 * - 非搜索态：仅拉取已展开知识库的轻量目录汇总（<5KB），并在展开具体目录时按批（100 篇）懒加载与滚动自动加载；
 * - 搜索态：向后端按关键词查询命中文档，不把整库几千条记录拉回浏览器。
 */
export function KnowledgeExplorerTree({
  tree,
  filter,
  expanded,
  selected,
  onToggleKey,
  onSelectSpace,
  onSelectBase,
  onSelectDoc,
  onCreateBase,
}: {
  tree: KbTreeSpaceNode[]
  filter: string
  expanded: ReadonlySet<string>
  selected: ExplorerSelection | null
  onToggleKey: (key: string) => void
  onSelectSpace: (spaceId: string) => void
  onSelectBase: (kbId: string, spaceId: string) => void
  onSelectDoc: (doc: KbDocumentRecord, kbId: string, spaceId: string) => void
  onCreateBase: (spaceId: string) => void
}) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const lastScrolledKeyRef = useRef<string | null>(null)
  const deferredFilter = useDeferredValue(filter)
  const trimmedFilter = deferredFilter.trim()
  const lowerFilter = trimmedFilter.toLowerCase()

  // 非搜索态：仅对已展开的知识库拉取轻量目录汇总
  const expandedBases = useMemo(
    () =>
      trimmedFilter
        ? []
        : tree.flatMap((sp) =>
            expanded.has(`space:${sp.id}`)
              ? sp.bases.filter((kb) => expanded.has(`kb:${kb.id}`))
              : [],
          ),
    [tree, expanded, trimmedFilter],
  )

  const folderSummaryQueries = useQueries({
    queries: expandedBases.map((kb) => ({
      queryKey: ['kb-base-docs', kb.id, 'folders'],
      queryFn: () => knowledgeApi.listDocumentFolders(kb.id),
      staleTime: 15_000,
    })),
  })

  const summaryByKb = useMemo(() => {
    const map = new Map<
      string,
      { summary?: KbFolderSummary; isPending: boolean; isError: boolean; errorMsg?: string }
    >()
    expandedBases.forEach((kb, idx) => {
      const q = folderSummaryQueries[idx]
      map.set(kb.id, {
        summary: q?.data,
        isPending: Boolean(q?.isPending),
        isError: Boolean(q?.isError),
        errorMsg: q?.error instanceof Error ? q.error.message : undefined,
      })
    })
    return map
  }, [expandedBases, folderSummaryQueries])

  // 收集已展开且含直接文件的目录请求
  const folderRequests = useMemo(() => {
    if (trimmedFilter) return []
    const reqs: Array<{ kbId: string; folderPath: string }> = []
    for (const kb of expandedBases) {
      const st = summaryByKb.get(kb.id)
      const summary = st?.summary
      if (!summary) continue
      const fTree = buildFolderTreeFromSummary(summary)
      if (summary.root_count > 0) {
        reqs.push({ kbId: kb.id, folderPath: '' })
      }
      const prefix = `folder:${kb.id}:`
      const openPaths: string[] = []
      for (const k of expanded) {
        if (k.startsWith(prefix)) {
          const path = k.slice(prefix.length)
          const node = fTree.nodeByPath.get(path)
          if (node && node.directCount > 0) openPaths.push(path)
        }
      }
      openPaths.sort()
      for (const p of openPaths) reqs.push({ kbId: kb.id, folderPath: p })
    }
    return reqs
  }, [trimmedFilter, expandedBases, summaryByKb, expanded])

  const activePollTargets = useMemo(() => {
    if (!folderRequests.length) return []
    const activeByKb = new Map<string, Set<string>>()
    for (const kb of expandedBases) {
      const sum = summaryByKb.get(kb.id)?.summary
      if (sum && sum.active_count > 0) {
        activeByKb.set(kb.id, new Set(getActiveFolderPaths(sum)))
      }
    }
    if (!activeByKb.size) return []
    return folderRequests.filter((r) => activeByKb.get(r.kbId)?.has(r.folderPath))
  }, [folderRequests, expandedBases, summaryByKb])

  const folderLoader = useFolderDocsMap(folderRequests, KB_DOC_PAGE_SIZE, activePollTargets)

  // 搜索态：向后端按关键词查询（每库最多首 100 篇命中）
  const allBases = useMemo(() => (trimmedFilter ? tree.flatMap((sp) => sp.bases) : []), [tree, trimmedFilter])
  const searchQueries = useQueries({
    queries: allBases.map((kb) => ({
      queryKey: ['kb-base-docs', kb.id, 'explorer-search', trimmedFilter],
      queryFn: () => knowledgeApi.listDocumentsPage(kb.id, { q: trimmedFilter, page: 1, pageSize: 100 }),
      staleTime: 15_000,
    })),
  })

  const searchResultByKb = useMemo(() => {
    const map = new Map<
      string,
      { docs: KbDocumentRecord[]; total: number; isPending: boolean; isError: boolean; errorMsg?: string }
    >()
    allBases.forEach((kb, idx) => {
      const q = searchQueries[idx]
      map.set(kb.id, {
        docs: q?.data?.items ?? [],
        total: q?.data?.total ?? 0,
        isPending: Boolean(q?.isPending),
        isError: Boolean(q?.isError),
        errorMsg: q?.error instanceof Error ? q.error.message : undefined,
      })
    })
    return map
  }, [allBases, searchQueries])

  const rows = useMemo<ExplorerRow[]>(() => {
    const out: ExplorerRow[] = []

    const appendSearchTree = (
      folders: ScopeFileFolder<KbDocumentRecord>[],
      docs: KbDocumentRecord[],
      space: KbTreeSpaceNode,
      kb: KbTreeBaseNode,
      depth: number,
    ) => {
      for (const folder of folders) {
        const key = `folder:${kb.id}:${folder.path}`
        out.push({
          kind: 'folder',
          key,
          depth,
          kb,
          folderPath: folder.path,
          folderName: folder.name,
          fileCount: folder.fileCount,
        })
        appendSearchTree(folder.folders, folder.docs, space, kb, depth + 1)
      }
      for (const doc of docs) {
        out.push({ kind: 'doc', key: `doc:${doc.id}`, depth, space, kb, doc })
      }
    }

    const appendLazyFolderDocs = (
      space: KbTreeSpaceNode,
      kb: KbTreeBaseNode,
      folderPath: string,
      depth: number,
    ) => {
      const st = folderLoader.getState(kb.id, folderPath)
      if (!st || (st.loading && !st.loaded)) {
        out.push({
          kind: 'message',
          key: `msg:${kb.id}:${folderPath}:loading`,
          depth,
          text: '加载文件…',
          loading: true,
        })
        return
      }
      if (st.error && !st.loaded) {
        out.push({
          kind: 'message',
          key: `msg:${kb.id}:${folderPath}:error`,
          depth,
          text: st.error || '加载失败',
          error: true,
        })
        return
      }
      for (let i = 0; i < st.items.length; i += 1) {
        const doc = st.items[i]
        out.push({ kind: 'doc', key: `doc:${doc.id}`, depth, space, kb, doc })
      }
      if (st.hasMore) {
        out.push({
          kind: 'load-more',
          key: `more:${kb.id}:${folderPath}`,
          depth,
          kbId: kb.id,
          folderPath,
          loaded: st.items.length,
          total: st.total,
          loading: st.loadingMore,
          error: st.error,
        })
      }
    }

    const appendLazyFolders = (
      nodes: LazyFolderTreeNode[],
      space: KbTreeSpaceNode,
      kb: KbTreeBaseNode,
      depth: number,
    ) => {
      for (const node of nodes) {
        const key = `folder:${kb.id}:${node.path}`
        out.push({
          kind: 'folder',
          key,
          depth,
          kb,
          folderPath: node.path,
          folderName: node.name,
          fileCount: node.fileCount,
        })
        if (expanded.has(key)) {
          if (node.children.length) appendLazyFolders(node.children, space, kb, depth + 1)
          if (node.directCount > 0) appendLazyFolderDocs(space, kb, node.path, depth + 1)
        }
      }
    }

    for (const sp of tree) {
      const spKey = `space:${sp.id}`
      const spHit = !lowerFilter || sp.name.toLowerCase().includes(lowerFilter)

      if (trimmedFilter) {
        const visibleBases: Array<{
          kb: KbTreeBaseNode
          sState: ReturnType<typeof searchResultByKb.get>
        }> = []
        for (const kb of sp.bases) {
          const kbHit = spHit || kb.name.toLowerCase().includes(lowerFilter)
          const sState = searchResultByKb.get(kb.id)
          if (kbHit || (sState && sState.docs.length > 0)) {
            visibleBases.push({ kb, sState })
          }
        }
        if (!spHit && visibleBases.length === 0) continue
        out.push({ kind: 'space', key: spKey, depth: 0, space: sp })
        if (visibleBases.length === 0) {
          out.push({ kind: 'message', key: `${spKey}:empty`, depth: 1, text: '暂无匹配知识库' })
          continue
        }
        for (const { kb, sState } of visibleBases) {
          out.push({ kind: 'kb', key: `kb:${kb.id}`, depth: 1, space: sp, kb })
          if (!sState || sState.isPending) {
            out.push({ kind: 'message', key: `kb:${kb.id}:loading`, depth: 2, text: '搜索中…', loading: true })
          } else if (sState.isError) {
            out.push({ kind: 'message', key: `kb:${kb.id}:error`, depth: 2, text: sState.errorMsg || '搜索失败', error: true })
          } else if (!sState.docs.length) {
            out.push({ kind: 'message', key: `kb:${kb.id}:empty`, depth: 2, text: '无匹配文件' })
          } else {
            const matchedTree = buildScopeFileTree(sState.docs)
            appendSearchTree(matchedTree.folders, matchedTree.docs, sp, kb, 2)
            if (sState.total > sState.docs.length) {
              out.push({
                kind: 'message',
                key: `kb:${kb.id}:more-hint`,
                depth: 2,
                text: `仅展示前 ${sState.docs.length} / ${sState.total} 篇，可在右侧列表检索全部`,
              })
            }
          }
        }
        continue
      }

      out.push({ kind: 'space', key: spKey, depth: 0, space: sp })
      if (!expanded.has(spKey)) continue
      if (sp.bases.length === 0) {
        out.push({ kind: 'message', key: `${spKey}:empty`, depth: 1, text: '暂无知识库' })
        continue
      }

      for (const kb of sp.bases) {
        const kbKey = `kb:${kb.id}`
        out.push({ kind: 'kb', key: kbKey, depth: 1, space: sp, kb })
        if (!expanded.has(kbKey)) continue

        const st = summaryByKb.get(kb.id)
        if (!st || st.isPending) {
          out.push({ kind: 'message', key: `${kbKey}:loading`, depth: 2, text: '加载目录…', loading: true })
          continue
        }
        if (st.isError) {
          out.push({ kind: 'message', key: `${kbKey}:error`, depth: 2, text: st.errorMsg || '加载目录失败', error: true })
          continue
        }
        const summary = st.summary
        if (!summary || summary.kb_total === 0) {
          out.push({ kind: 'message', key: `${kbKey}:empty`, depth: 2, text: '暂无文件' })
          continue
        }
        const fTree = buildFolderTreeFromSummary(summary)
        appendLazyFolders(fTree.rootFolders, sp, kb, 2)
        if (summary.root_count > 0) {
          appendLazyFolderDocs(sp, kb, '', 2)
        }
      }
    }
    return out
  }, [tree, expanded, summaryByKb, folderLoader, searchResultByKb, trimmedFilter, lowerFilter])

  const getItemKey = useCallback((idx: number) => rows[idx].key, [rows])
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    getItemKey,
    overscan: 10,
  })

  const virtualItems = virtualizer.getVirtualItems()

  // 当「加载更多」占位行进入可视区域时自动加载下一页
  useEffect(() => {
    if (!virtualItems.length) return
    for (const vRow of virtualItems) {
      const row = rows[vRow.index]
      if (row?.kind === 'load-more' && !row.loading && !row.error) {
        folderLoader.loadMore(row.kbId, row.folderPath)
      }
    }
  }, [virtualItems, rows, folderLoader])

  const selectedKey =
    selected?.kind === 'space'
      ? `space:${selected.id}`
      : selected?.kind === 'kb'
        ? `kb:${selected.id}`
        : selected?.kind === 'doc'
          ? `doc:${selected.id}`
          : null

  useEffect(() => {
    if (!selectedKey) {
      lastScrolledKeyRef.current = null
      return
    }
    if (lastScrolledKeyRef.current === selectedKey) return
    const idx = rows.findIndex((r) => r.key === selectedKey)
    if (idx >= 0) {
      lastScrolledKeyRef.current = selectedKey
      virtualizer.scrollToIndex(idx, { align: 'auto' })
    }
  }, [selectedKey, rows, virtualizer])

  const handleLoadMore = useCallback(
    (kbId: string, folderPath: string) => folderLoader.loadMore(kbId, folderPath),
    [folderLoader],
  )

  return (
    <div
      ref={scrollRef}
      role="tree"
      aria-label="知识库目录树"
      data-testid="kb-explorer-tree"
      className="min-h-0 flex-1 overflow-auto p-1.5"
    >
      <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
        {virtualItems.map((vRow) => {
          const row = rows[vRow.index]
          const isOpen = Boolean(trimmedFilter) || expanded.has(row.key)
          return (
            <div
              key={vRow.key}
              className="absolute inset-x-0 top-0"
              style={{ height: vRow.size, transform: `translateY(${vRow.start}px)` }}
            >
              <ExplorerRowItem
                row={row}
                isOpen={isOpen}
                isSelected={selectedKey === row.key}
                onToggleKey={onToggleKey}
                onSelectSpace={onSelectSpace}
                onSelectBase={onSelectBase}
                onSelectDoc={onSelectDoc}
                onCreateBase={onCreateBase}
                onLoadMore={handleLoadMore}
              />
            </div>
          )
        })}
      </div>
    </div>
  )
}

const ExplorerRowItem = memo(function ExplorerRowItem({
  row,
  isOpen,
  isSelected,
  onToggleKey,
  onSelectSpace,
  onSelectBase,
  onSelectDoc,
  onCreateBase,
  onLoadMore,
}: {
  row: ExplorerRow
  isOpen: boolean
  isSelected: boolean
  onToggleKey: (key: string) => void
  onSelectSpace: (spaceId: string) => void
  onSelectBase: (kbId: string, spaceId: string) => void
  onSelectDoc: (doc: KbDocumentRecord, kbId: string, spaceId: string) => void
  onCreateBase: (spaceId: string) => void
  onLoadMore: (kbId: string, folderPath: string) => void
}) {
  const padLeft = 4 + row.depth * 14
  if (row.kind === 'space') {
    return (
      <div
        role="treeitem"
        aria-expanded={isOpen}
        aria-selected={isSelected}
        data-testid={`kb-tree-space-${row.space.id}`}
        style={{ paddingLeft: padLeft }}
        className={cn(
          'group flex h-[30px] items-center gap-1 rounded-md pr-1.5 text-xs transition-colors hover:bg-muted/70',
          isSelected && 'bg-primary/10 font-medium text-primary',
        )}
      >
        <button
          type="button"
          aria-label={isOpen ? `收起 ${row.space.name}` : `展开 ${row.space.name}`}
          className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-background/70 hover:text-foreground"
          onClick={() => onToggleKey(row.key)}
        >
          <ChevronRight
            className={cn('size-3.5 transition-transform', isOpen && 'rotate-90')}
          />
        </button>
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
          onClick={() => onSelectSpace(row.space.id)}
        >
          <FolderKanban className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
          <span className="truncate" title={row.space.name}>
            {row.space.name}
          </span>
        </button>
        <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
          {row.space.bases.length}
        </span>
        {row.space.effective_role === 'admin' && (
          <button
            type="button"
            title="在此空间新建知识库"
            aria-label={`在 ${row.space.name} 新建知识库`}
            className="rounded p-0.5 text-muted-foreground opacity-65 hover:bg-background hover:text-foreground hover:opacity-100"
            onClick={(e) => {
              e.stopPropagation()
              onCreateBase(row.space.id)
            }}
          >
            <Plus className="size-3.5" />
          </button>
        )}
      </div>
    )
  }
  if (row.kind === 'kb') {
    return (
      <div
        role="treeitem"
        aria-expanded={isOpen}
        aria-selected={isSelected}
        data-testid={`kb-tree-kb-${row.kb.id}`}
        style={{ paddingLeft: padLeft }}
        className={cn(
          'group flex h-[30px] items-center gap-1 rounded-md pr-2 text-xs transition-colors hover:bg-muted/70',
          isSelected && 'bg-primary/10 font-medium text-primary',
        )}
      >
        <button
          type="button"
          aria-label={isOpen ? `收起 ${row.kb.name}` : `展开 ${row.kb.name}`}
          className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-background/70 hover:text-foreground"
          onClick={() => onToggleKey(row.key)}
        >
          <ChevronRight
            className={cn('size-3.5 transition-transform', isOpen && 'rotate-90')}
          />
        </button>
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
          onClick={() => onSelectBase(row.kb.id, row.space.id)}
        >
          <Database className="size-3.5 shrink-0 text-primary/80" />
          <span className="min-w-0 flex-1 truncate" title={row.kb.name}>
            {row.kb.name}
          </span>
        </button>
        <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
          {row.kb.doc_count}
        </span>
      </div>
    )
  }
  if (row.kind === 'folder') {
    return (
      <button
        type="button"
        role="treeitem"
        aria-expanded={isOpen}
        data-testid={`kb-tree-folder-${row.folderPath}`}
        style={{ paddingLeft: padLeft }}
        onClick={() => onToggleKey(row.key)}
        className="flex h-[30px] w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs text-foreground/90 transition-colors hover:bg-muted/70"
      >
        <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <ChevronRight
            className={cn('size-3.5 transition-transform', isOpen && 'rotate-90')}
          />
        </span>
        <FolderIcon name={row.folderName} open={isOpen} className="size-4 shrink-0" />
        <span className="min-w-0 flex-1 truncate font-medium" title={row.folderPath}>
          {row.folderName}
        </span>
        <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
          {row.fileCount}
        </span>
      </button>
    )
  }
  if (row.kind === 'doc') {
    return (
      <button
        type="button"
        role="treeitem"
        aria-selected={isSelected}
        data-testid={`kb-tree-doc-${row.doc.id}`}
        style={{ paddingLeft: padLeft + 16 }}
        onClick={() => onSelectDoc(row.doc, row.kb.id, row.space.id)}
        className={cn(
          'flex h-[30px] w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs transition-colors hover:bg-muted/70',
          isSelected && 'bg-primary/10 font-medium text-primary',
        )}
      >
        <FileIcon
          fileName={row.doc.file_name}
          fileExt={row.doc.file_ext}
          className="size-4 shrink-0"
        />
        <span
          className="min-w-0 flex-1 truncate"
          title={row.doc.relative_path || row.doc.file_name}
        >
          {row.doc.file_name}
        </span>
        {['pending', 'processing', 'finalizing'].includes(row.doc.parse_status) && (
          <LoaderCircle className="size-3 shrink-0 animate-spin text-blue-500" />
        )}
        {row.doc.parse_status === 'failed' && (
          <XCircle className="size-3 shrink-0 text-destructive" />
        )}
      </button>
    )
  }
  if (row.kind === 'load-more') {
    return (
      <button
        type="button"
        style={{ paddingLeft: padLeft + 16 }}
        onClick={() => onLoadMore(row.kbId, row.folderPath)}
        className={cn(
          'flex h-[30px] w-full items-center gap-1.5 rounded-md pr-2 text-left text-[11px] hover:bg-muted/70',
          row.error ? 'text-destructive' : 'text-primary',
        )}
      >
        {row.loading && <LoaderCircle className="size-3 shrink-0 animate-spin" />}
        <span className="truncate">
          {row.error
            ? `加载失败，点击重试`
            : row.loading
              ? `加载中… (${row.loaded}/${row.total})`
              : `加载更多 (${row.loaded}/${row.total})`}
        </span>
      </button>
    )
  }
  return (
    <div
      style={{ paddingLeft: padLeft + 18 }}
      className={cn(
        'flex h-[30px] items-center gap-1.5 text-[11px] text-muted-foreground',
        row.error && 'text-destructive',
      )}
    >
      {row.loading && <LoaderCircle className="size-3 animate-spin" />}
      <span className="truncate">{row.text}</span>
    </div>
  )
})
