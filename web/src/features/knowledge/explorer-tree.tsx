import { useCallback, useEffect, useMemo, useRef } from 'react'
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
import { buildScopeFileTree, filterScopeFileTree, type ScopeFileFolder } from './scope-tree'
import type { KbDocumentRecord, KbTreeBaseNode, KbTreeSpaceNode } from './types'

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
      folder: ScopeFileFolder<KbDocumentRecord>
    }
  | {
      kind: 'doc'
      key: string
      depth: number
      space: KbTreeSpaceNode
      kb: KbTreeBaseNode
      doc: KbDocumentRecord
    }
  | { kind: 'message'; key: string; depth: number; text: string; loading?: boolean; error?: boolean }

const ROW_HEIGHT = 30

/**
 * 知识库左侧资源管理器虚拟目录树（对齐老版 TestX）：
 * 空间 → 知识库 → 文件夹（按 relative_path 自动构建层级）→ 文件（带官方 VS Code 图标与解析状态），
 * 仅对已展开的知识库按需拉取文档列表，千级文件依然流畅滚动。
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
  const trimmedFilter = filter.trim()
  const lowerFilter = trimmedFilter.toLowerCase()

  // 仅对已展开的知识库按需拉取文档列表（复用 ['kb-base-docs', kb.id] 缓存）
  const expandedBases = useMemo(
    () =>
      tree.flatMap((sp) =>
        expanded.has(`space:${sp.id}`) || Boolean(trimmedFilter)
          ? sp.bases.filter((kb) => expanded.has(`kb:${kb.id}`) || Boolean(trimmedFilter))
          : [],
      ),
    [tree, expanded, trimmedFilter],
  )

  const docQueries = useQueries({
    queries: expandedBases.map((kb) => ({
      queryKey: ['kb-base-docs', kb.id],
      queryFn: () => knowledgeApi.listDocuments(kb.id),
      staleTime: 15_000,
    })),
  })

  const docsByKb = useMemo(() => {
    const map = new Map<
      string,
      { docs: KbDocumentRecord[]; isPending: boolean; isError: boolean; errorMsg?: string }
    >()
    expandedBases.forEach((kb, idx) => {
      const q = docQueries[idx]
      map.set(kb.id, {
        docs: q?.data ?? [],
        isPending: Boolean(q?.isPending),
        isError: Boolean(q?.isError),
        errorMsg: q?.error instanceof Error ? q.error.message : undefined,
      })
    })
    return map
  }, [expandedBases, docQueries])

  const rows = useMemo<ExplorerRow[]>(() => {
    const out: ExplorerRow[] = []

    const appendFolderTree = (
      folders: ScopeFileFolder<KbDocumentRecord>[],
      docs: KbDocumentRecord[],
      space: KbTreeSpaceNode,
      kb: KbTreeBaseNode,
      depth: number,
    ) => {
      for (const folder of folders) {
        const key = `folder:${kb.id}:${folder.path}`
        out.push({ kind: 'folder', key, depth, kb, folder })
        if (Boolean(trimmedFilter) || expanded.has(key)) {
          appendFolderTree(folder.folders, folder.docs, space, kb, depth + 1)
        }
      }
      for (const doc of docs) {
        out.push({ kind: 'doc', key: `doc:${doc.id}`, depth, space, kb, doc })
      }
    }

    for (const sp of tree) {
      const spKey = `space:${sp.id}`
      const spHit = !lowerFilter || sp.name.toLowerCase().includes(lowerFilter)

      // 筛选态下预先计算该空间下命中的知识库与文件
      const visibleBases: Array<{
        kb: KbTreeBaseNode
        filteredTree: ReturnType<typeof buildScopeFileTree<KbDocumentRecord>> | null
        state: ReturnType<typeof docsByKb.get>
        kbHit: boolean
      }> = []

      for (const kb of sp.bases) {
        const kbHit = spHit || kb.name.toLowerCase().includes(lowerFilter)
        const state = docsByKb.get(kb.id)
        if (!trimmedFilter) {
          const rawTree = state ? buildScopeFileTree(state.docs) : null
          visibleBases.push({ kb, filteredTree: rawTree, state, kbHit: true })
          continue
        }
        const rawTree = state ? buildScopeFileTree(state.docs) : null
        const matchedTree = rawTree
          ? kbHit
            ? rawTree
            : filterScopeFileTree(rawTree, trimmedFilter)
          : null
        const hasMatchedDocs = Boolean(
          matchedTree && (matchedTree.folders.length > 0 || matchedTree.docs.length > 0),
        )
        if (kbHit || hasMatchedDocs) {
          visibleBases.push({ kb, filteredTree: matchedTree, state, kbHit })
        }
      }

      if (trimmedFilter && !spHit && visibleBases.length === 0) continue

      out.push({ kind: 'space', key: spKey, depth: 0, space: sp })
      const spOpen = Boolean(trimmedFilter) || expanded.has(spKey)
      if (!spOpen) continue

      if (visibleBases.length === 0) {
        out.push({ kind: 'message', key: `${spKey}:empty`, depth: 1, text: '暂无知识库' })
        continue
      }

      for (const { kb, filteredTree, state } of visibleBases) {
        const kbKey = `kb:${kb.id}`
        out.push({ kind: 'kb', key: kbKey, depth: 1, space: sp, kb })
        const kbOpen = Boolean(trimmedFilter) || expanded.has(kbKey)
        if (!kbOpen) continue

        if (!state || state.isPending) {
          out.push({
            kind: 'message',
            key: `${kbKey}:loading`,
            depth: 2,
            text: '加载文件…',
            loading: true,
          })
          continue
        }
        if (state.isError) {
          out.push({
            kind: 'message',
            key: `${kbKey}:error`,
            depth: 2,
            text: state.errorMsg || '加载文件失败',
            error: true,
          })
          continue
        }
        if (!filteredTree || (!filteredTree.folders.length && !filteredTree.docs.length)) {
          out.push({
            kind: 'message',
            key: `${kbKey}:empty`,
            depth: 2,
            text: trimmedFilter ? '无匹配文件' : '暂无文件',
          })
          continue
        }
        appendFolderTree(filteredTree.folders, filteredTree.docs, sp, kb, 2)
      }
    }
    return out
  }, [tree, expanded, docsByKb, trimmedFilter, lowerFilter])

  const getItemKey = useCallback((idx: number) => rows[idx].key, [rows])
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    getItemKey,
    overscan: 10,
  })

  const selectedKey =
    selected?.kind === 'space'
      ? `space:${selected.id}`
      : selected?.kind === 'kb'
        ? `kb:${selected.id}`
        : selected?.kind === 'doc'
          ? `doc:${selected.id}`
          : null

  useEffect(() => {
    if (!selectedKey) return
    const idx = rows.findIndex((r) => r.key === selectedKey)
    if (idx >= 0) {
      virtualizer.scrollToIndex(idx, { align: 'auto' })
    }
  }, [selectedKey, rows, virtualizer])

  return (
    <div
      ref={scrollRef}
      role="tree"
      aria-label="知识库目录树"
      data-testid="kb-explorer-tree"
      className="min-h-0 flex-1 overflow-auto p-1.5"
    >
      <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((vRow) => {
          const row = rows[vRow.index]
          const padLeft = 4 + row.depth * 14
          return (
            <div
              key={vRow.key}
              className="absolute inset-x-0 top-0"
              style={{ height: vRow.size, transform: `translateY(${vRow.start}px)` }}
            >
              {row.kind === 'space' ? (
                <div
                  role="treeitem"
                  aria-expanded={Boolean(trimmedFilter) || expanded.has(row.key)}
                  aria-selected={selectedKey === row.key}
                  data-testid={`kb-tree-space-${row.space.id}`}
                  style={{ paddingLeft: padLeft }}
                  className={cn(
                    'group flex h-[30px] items-center gap-1 rounded-md pr-1.5 text-xs transition-colors hover:bg-muted/70',
                    selectedKey === row.key && 'bg-primary/10 font-medium text-primary',
                  )}
                >
                  <button
                    type="button"
                    aria-label={expanded.has(row.key) ? `收起 ${row.space.name}` : `展开 ${row.space.name}`}
                    className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-background/70 hover:text-foreground"
                    onClick={() => onToggleKey(row.key)}
                  >
                    <ChevronRight
                      className={cn(
                        'size-3.5 transition-transform',
                        (Boolean(trimmedFilter) || expanded.has(row.key)) && 'rotate-90',
                      )}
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
              ) : row.kind === 'kb' ? (
                <div
                  role="treeitem"
                  aria-expanded={Boolean(trimmedFilter) || expanded.has(row.key)}
                  aria-selected={selectedKey === row.key}
                  data-testid={`kb-tree-kb-${row.kb.id}`}
                  style={{ paddingLeft: padLeft }}
                  className={cn(
                    'group flex h-[30px] items-center gap-1 rounded-md pr-2 text-xs transition-colors hover:bg-muted/70',
                    selectedKey === row.key && 'bg-primary/10 font-medium text-primary',
                  )}
                >
                  <button
                    type="button"
                    aria-label={expanded.has(row.key) ? `收起 ${row.kb.name}` : `展开 ${row.kb.name}`}
                    className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-background/70 hover:text-foreground"
                    onClick={() => onToggleKey(row.key)}
                  >
                    <ChevronRight
                      className={cn(
                        'size-3.5 transition-transform',
                        (Boolean(trimmedFilter) || expanded.has(row.key)) && 'rotate-90',
                      )}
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
              ) : row.kind === 'folder' ? (
                <button
                  type="button"
                  role="treeitem"
                  aria-expanded={Boolean(trimmedFilter) || expanded.has(row.key)}
                  data-testid={`kb-tree-folder-${row.folder.path}`}
                  style={{ paddingLeft: padLeft }}
                  onClick={() => onToggleKey(row.key)}
                  className="flex h-[30px] w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs text-foreground/90 transition-colors hover:bg-muted/70"
                >
                  <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
                    <ChevronRight
                      className={cn(
                        'size-3.5 transition-transform',
                        (Boolean(trimmedFilter) || expanded.has(row.key)) && 'rotate-90',
                      )}
                    />
                  </span>
                  <FolderIcon
                    name={row.folder.name}
                    open={Boolean(trimmedFilter) || expanded.has(row.key)}
                    className="size-4 shrink-0"
                  />
                  <span className="min-w-0 flex-1 truncate font-medium" title={row.folder.path}>
                    {row.folder.name}
                  </span>
                  <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
                    {row.folder.fileCount}
                  </span>
                </button>
              ) : row.kind === 'doc' ? (
                <button
                  type="button"
                  role="treeitem"
                  aria-selected={selectedKey === row.key}
                  data-testid={`kb-tree-doc-${row.doc.id}`}
                  style={{ paddingLeft: padLeft + 16 }}
                  onClick={() => onSelectDoc(row.doc, row.kb.id, row.space.id)}
                  className={cn(
                    'flex h-[30px] w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs transition-colors hover:bg-muted/70',
                    selectedKey === row.key && 'bg-primary/10 font-medium text-primary',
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
              ) : (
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
              )}
            </div>
          )
        })}
      </div>
    </div>
  )
}
