import { useDeferredValue, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useInfiniteQuery, useQueries, useQuery } from '@tanstack/react-query'
import { useVirtualizer } from '@tanstack/react-virtual'
import { BookOpen, ChevronRight, Code2, Eye, FolderKanban, LoaderCircle, Search, X } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Popover, PopoverAnchor, PopoverContent } from '@/components/ui/popover'
import { cn } from '@/lib/utils'
import { formatFileSize, knowledgeApi } from './api'
import { FileIcon, FolderIcon } from './file-icon'
import { buildScopeFileTree, flattenScopeFiles } from './scope-tree'
import {
  buildFolderTreeFromSummary,
  getActiveFolderPaths,
  KB_DOC_PAGE_SIZE,
  useFolderDocsMap,
  useKbFolderSummary,
  type LazyFolderTreeNode,
} from './use-kb-docs'
import type {
  CodeTreeEntry,
  KbDocumentRecord,
  KbScopeChip,
  KbTreeBaseNode,
  KbTreeSpaceNode,
} from './types'

const SCOPE_LIMITS: Record<KbScopeChip['kind'], number> = {
  space: 20,
  kb: 20,
  doc: 50,
  code_path: 50,
}

const SCOPE_LIMIT_LABEL: Record<KbScopeChip['kind'], string> = {
  space: '空间',
  kb: '知识库',
  doc: '文件',
  code_path: '代码路径',
}

const SCOPE_PREFIX: Record<KbScopeChip['kind'], string> = {
  space: '空间',
  kb: '知识库',
  doc: '文件',
  code_path: '代码',
}

const ROW_HEIGHT = 34

export function buildKnowledgeScopePayload(chips: KbScopeChip[]): Record<string, unknown> | undefined {
  if (!chips.length) return undefined
  const space_ids = chips.filter((c) => c.kind === 'space').map((c) => c.id)
  const kb_ids = chips.filter((c) => c.kind === 'kb').map((c) => c.id)
  const doc_ids = chips.filter((c) => c.kind === 'doc').map((c) => c.id)
  const code_paths = chips
    .filter((c) => c.kind === 'code_path' && c.kbId && c.path)
    .map((c) => ({ kb_id: c.kbId!, path: c.path!, is_dir: Boolean(c.isDir) }))
  return {
    ...(space_ids.length ? { space_ids } : {}),
    ...(kb_ids.length ? { kb_ids } : {}),
    ...(doc_ids.length ? { doc_ids } : {}),
    ...(code_paths.length ? { code_paths } : {}),
    labels: chips.map((c) => `${SCOPE_PREFIX[c.kind]}：${c.label}`),
  }
}

function toggleScopeChip(selected: KbScopeChip[], chip: KbScopeChip): KbScopeChip[] {
  const exists = selected.some((c) => c.kind === chip.kind && c.id === chip.id)
  if (exists) {
    return selected.filter((c) => !(c.kind === chip.kind && c.id === chip.id))
  }
  const sameKindCount = selected.filter((c) => c.kind === chip.kind).length
  const limit = SCOPE_LIMITS[chip.kind]
  if (sameKindCount >= limit) {
    toast.warning(`最多选择 ${limit} 个${SCOPE_LIMIT_LABEL[chip.kind]}`)
    return selected
  }
  return [...selected, chip]
}

function ScopePanel({
  title,
  search,
  onSearch,
  placeholder,
  onClose,
  className,
  footer,
  testId,
  children,
}: {
  title: string
  search: string
  onSearch: (value: string) => void
  placeholder: string
  onClose?: () => void
  className?: string
  footer?: ReactNode
  testId?: string
  children: ReactNode
}) {
  return (
    <section
      aria-label={title}
      data-testid={testId}
      className={cn(
        'flex h-80 shrink-0 flex-col overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg',
        className,
      )}
    >
      <div className="flex items-center gap-1 border-b px-2.5 py-2">
        <span className="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground" title={title}>
          {title}
        </span>
        {onClose && (
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            className="size-5 text-muted-foreground"
            aria-label={`关闭${title}`}
            onClick={onClose}
          >
            <X className="size-3.5" />
          </Button>
        )}
      </div>
      <div className="border-b p-2">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={search}
            onChange={(e) => onSearch(e.target.value)}
            placeholder={placeholder}
            aria-label={placeholder}
            className="h-7 pl-7 text-xs"
          />
        </div>
      </div>
      <div className="min-h-0 flex-1">{children}</div>
      {footer}
    </section>
  )
}

/** 选项行：左侧复选框多选，不关闭弹层；右侧箭头展开下级卡片。 */
function ScopeOption({
  checked,
  active,
  icon,
  label,
  title,
  count,
  onToggle,
  onExpand,
  expandLabel,
  extra,
}: {
  checked: boolean
  active?: boolean
  icon: ReactNode
  label: string
  title?: string
  count?: string
  onToggle: () => void
  onExpand?: () => void
  expandLabel?: string
  extra?: ReactNode
}) {
  return (
    <div
      className={cn(
        'group flex h-8 items-center gap-1 rounded-md pr-1 pl-2 text-xs transition-colors hover:bg-accent',
        active && 'bg-accent/80 font-medium',
      )}
    >
      <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1">
        <Checkbox checked={checked} onCheckedChange={() => onToggle()} aria-label={label} />
        {icon}
        <span className="min-w-0 flex-1 truncate" title={title || label}>
          {label}
        </span>
      </label>
      {count && <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">{count}</span>}
      {extra}
      {onExpand && (
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className="size-6 shrink-0 text-muted-foreground hover:text-foreground"
          aria-label={expandLabel || `展开 ${label}`}
          onClick={onExpand}
        >
          <ChevronRight className="size-3.5" />
        </Button>
      )}
    </div>
  )
}

function ScopeList<T>({
  items,
  itemKey,
  empty,
  render,
  onEndReached,
  onVisibleRange,
}: {
  items: readonly T[]
  itemKey: (item: T) => string
  empty: string
  render: (item: T) => ReactNode
  onEndReached?: () => void
  onVisibleRange?: (startIndex: number, endIndex: number) => void
}) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const virtualizer = useVirtualizer({
    count: items.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 8,
    getItemKey: (index) => itemKey(items[index]),
  })
  const virtualItems = virtualizer.getVirtualItems()

  useEffect(() => {
    if (!virtualItems.length) return
    const first = virtualItems[0].index
    const last = virtualItems[virtualItems.length - 1].index
    onVisibleRange?.(first, last)
    if (onEndReached && last >= items.length - 8) {
      onEndReached()
    }
  }, [virtualItems, items.length, onEndReached, onVisibleRange])

  if (!items.length) {
    return <p className="px-3 py-8 text-center text-xs text-muted-foreground">{empty}</p>
  }
  return (
    <div ref={scrollRef} className="h-full overflow-auto p-1">
      <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
        {virtualItems.map((row) => (
          <div
            key={row.key}
            className="absolute inset-x-0 top-0"
            style={{ transform: `translateY(${row.start}px)` }}
          >
            {render(items[row.index])}
          </div>
        ))}
      </div>
    </div>
  )
}

type PickerRow =
  | { kind: 'folder'; key: string; depth: number; path: string; name: string; fileCount: number }
  | { kind: 'doc'; key: string; depth: number; doc: KbDocumentRecord }
  | { kind: 'load-more'; key: string; depth: number; folderPath: string; loaded: number; total: number; loading: boolean; error?: string }
  | { kind: 'message'; key: string; depth: number; text: string; loading?: boolean; error?: boolean }

function FilePanel({
  kb,
  selectedDocIds,
  onToggleDoc,
  onPreviewDoc,
  onClose,
}: {
  kb: KbTreeBaseNode
  selectedDocIds: ReadonlySet<string>
  onToggleDoc: (doc: KbDocumentRecord) => void
  onPreviewDoc?: (doc: KbDocumentRecord) => void
  onClose: () => void
}) {
  const [search, setSearch] = useState('')
  const deferredSearch = useDeferredValue(search)
  const trimmedSearch = deferredSearch.trim()
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set())

  const foldersQ = useKbFolderSummary(kb.id, !trimmedSearch)
  const folderTree = useMemo(() => buildFolderTreeFromSummary(foldersQ.data), [foldersQ.data])

  const folderRequests = useMemo(() => {
    if (trimmedSearch || !foldersQ.data) return []
    const reqs: Array<{ kbId: string; folderPath: string }> = []
    if (foldersQ.data.root_count > 0) reqs.push({ kbId: kb.id, folderPath: '' })
    const openPaths = Array.from(expanded)
      .filter((k) => k.startsWith('folder:'))
      .map((k) => k.slice('folder:'.length))
      .filter((p) => {
        const node = folderTree.nodeByPath.get(p)
        return Boolean(node && node.directCount > 0)
      })
      .sort()
    for (const p of openPaths) reqs.push({ kbId: kb.id, folderPath: p })
    return reqs
  }, [trimmedSearch, foldersQ.data, expanded, folderTree, kb.id])

  const activePollTargets = useMemo(() => {
    if (!folderRequests.length || !foldersQ.data) return []
    const activeSet = new Set(getActiveFolderPaths(foldersQ.data))
    if (!activeSet.size) return []
    return folderRequests.filter((r) => activeSet.has(r.folderPath))
  }, [folderRequests, foldersQ.data])

  const folderLoader = useFolderDocsMap(folderRequests, KB_DOC_PAGE_SIZE, activePollTargets)

  const searchInfQ = useInfiniteQuery({
    queryKey: ['kb-base-docs', kb.id, 'picker-search', trimmedSearch],
    initialPageParam: 1,
    queryFn: ({ pageParam }) =>
      knowledgeApi.listDocumentsPage(kb.id, { page: pageParam, pageSize: KB_DOC_PAGE_SIZE, q: trimmedSearch }),
    getNextPageParam: (last) => (last.has_more ? last.page + 1 : undefined),
    enabled: Boolean(trimmedSearch),
    staleTime: 15_000,
  })

  const searchDocs = useMemo(() => {
    const pages = searchInfQ.data?.pages
    if (!pages?.length) return []
    const seen = new Set<string>()
    const out: KbDocumentRecord[] = []
    for (const pg of pages) {
      for (const item of pg.items) {
        if (!seen.has(item.id)) {
          seen.add(item.id)
          out.push(item)
        }
      }
    }
    return out
  }, [searchInfQ.data])

  const rows = useMemo<PickerRow[]>(() => {
    if (trimmedSearch) {
      const matched = buildScopeFileTree(searchDocs)
      return flattenScopeFiles(matched, new Set(), true).map((row) =>
        row.kind === 'folder'
          ? { kind: 'folder', key: row.key, depth: row.depth, path: row.folder.path, name: row.folder.name, fileCount: row.folder.fileCount }
          : { kind: 'doc', key: row.key, depth: row.depth, doc: row.doc },
      )
    }

    const out: PickerRow[] = []
    const appendFolderDocs = (folderPath: string, depth: number) => {
      const st = folderLoader.getState(kb.id, folderPath)
      if (!st || (st.loading && !st.loaded)) {
        out.push({ kind: 'message', key: `msg:${folderPath}:loading`, depth, text: '加载文件…', loading: true })
        return
      }
      if (st.error && !st.loaded) {
        out.push({ kind: 'message', key: `msg:${folderPath}:error`, depth, text: st.error || '加载失败', error: true })
        return
      }
      for (const doc of st.items) {
        out.push({ kind: 'doc', key: `doc:${doc.id}`, depth, doc })
      }
      if (st.hasMore) {
        out.push({
          kind: 'load-more',
          key: `more:${folderPath}`,
          depth,
          folderPath,
          loaded: st.items.length,
          total: st.total,
          loading: st.loadingMore,
          error: st.error,
        })
      }
    }
    const walk = (nodes: LazyFolderTreeNode[], depth: number) => {
      for (const n of nodes) {
        const key = `folder:${n.path}`
        out.push({ kind: 'folder', key, depth, path: n.path, name: n.name, fileCount: n.fileCount })
        if (expanded.has(key)) {
          if (n.children.length) walk(n.children, depth + 1)
          if (n.directCount > 0) appendFolderDocs(n.path, depth + 1)
        }
      }
    }
    walk(folderTree.rootFolders, 0)
    if ((foldersQ.data?.root_count ?? 0) > 0) appendFolderDocs('', 0)
    return out
  }, [trimmedSearch, searchDocs, folderTree, expanded, folderLoader, kb.id, foldersQ.data])

  const toggleFolder = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })

  const isPending = trimmedSearch ? searchInfQ.isPending : foldersQ.isPending
  const isError = trimmedSearch ? searchInfQ.isError : foldersQ.isError
  const errorMsg = trimmedSearch
    ? (searchInfQ.error as Error)?.message
    : (foldersQ.error as Error)?.message

  return (
    <ScopePanel
      title={`${kb.name} · 文件`}
      search={search}
      onSearch={setSearch}
      placeholder="搜索文件或路径"
      onClose={onClose}
      className="w-80"
      testId="knowledge-scope-files-panel"
    >
      {isPending ? (
        <div className="flex h-full items-center justify-center gap-1.5 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 animate-spin" />
          加载文件…
        </div>
      ) : isError ? (
        <p className="px-3 py-8 text-center text-xs text-destructive">
          {errorMsg || '加载文件失败'}
        </p>
      ) : (
        <ScopeList
          items={rows}
          itemKey={(row) => row.key}
          empty={trimmedSearch ? '没有匹配的文件' : '暂无文件'}
          onEndReached={
            trimmedSearch && searchInfQ.hasNextPage && !searchInfQ.isFetchingNextPage
              ? () => void searchInfQ.fetchNextPage()
              : undefined
          }
          onVisibleRange={(start, end) => {
            if (trimmedSearch) return
            for (let i = start; i <= end; i += 1) {
              const row = rows[i]
              if (row?.kind === 'load-more' && !row.loading && !row.error) {
                folderLoader.loadMore(kb.id, row.folderPath)
              }
            }
          }}
          render={(row) => {
            if (row.kind === 'folder') {
              const isOpen = Boolean(trimmedSearch) || expanded.has(row.key)
              return (
                <button
                  type="button"
                  aria-expanded={isOpen}
                  className="flex h-8 w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs hover:bg-accent"
                  style={{ paddingLeft: 8 + row.depth * 14 }}
                  onClick={() => toggleFolder(row.key)}
                >
                  <ChevronRight
                    className={cn(
                      'size-3.5 shrink-0 text-muted-foreground transition-transform',
                      isOpen && 'rotate-90',
                    )}
                  />
                  <FolderIcon name={row.name} open={isOpen} className="size-4 shrink-0" />
                  <span className="min-w-0 flex-1 truncate" title={row.path}>
                    {row.name}
                  </span>
                  <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                    {row.fileCount}
                  </span>
                </button>
              )
            }
            if (row.kind === 'load-more') {
              return (
                <button
                  type="button"
                  className={cn(
                    'flex h-8 w-full items-center gap-1.5 rounded-md pr-2 text-left text-[11px] hover:bg-accent',
                    row.error ? 'text-destructive' : 'text-primary',
                  )}
                  style={{ paddingLeft: 18 + row.depth * 14 }}
                  onClick={() => folderLoader.loadMore(kb.id, row.folderPath)}
                >
                  {row.loading && <LoaderCircle className="size-3 shrink-0 animate-spin" />}
                  <span className="truncate">
                    {row.error
                      ? '加载失败，点击重试'
                      : row.loading
                        ? `加载中… (${row.loaded}/${row.total})`
                        : `加载更多 (${row.loaded}/${row.total})`}
                  </span>
                </button>
              )
            }
            if (row.kind === 'message') {
              return (
                <div
                  className={cn(
                    'flex h-8 items-center gap-1.5 pr-2 text-[11px] text-muted-foreground',
                    row.error && 'text-destructive',
                  )}
                  style={{ paddingLeft: 18 + row.depth * 14 }}
                >
                  {row.loading && <LoaderCircle className="size-3 shrink-0 animate-spin" />}
                  <span className="truncate">{row.text}</span>
                </div>
              )
            }
            const doc = row.doc
            const checked = selectedDocIds.has(doc.id)
            const pathTip = `${doc.relative_path || doc.file_name} (${formatFileSize(doc.file_size)})`
            return (
              <div
                className="group flex h-8 items-center gap-1 rounded-md pr-1 text-xs hover:bg-accent"
                style={{ paddingLeft: 8 + row.depth * 14 }}
              >
                <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 py-1">
                  <Checkbox
                    checked={checked}
                    onCheckedChange={() => onToggleDoc(doc)}
                    aria-label={doc.file_name}
                  />
                  <FileIcon fileName={doc.file_name} fileExt={doc.file_ext} className="size-4 shrink-0" />
                  <span className="min-w-0 flex-1 truncate" title={pathTip}>
                    {doc.file_name}
                  </span>
                </label>
                {onPreviewDoc && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    className="size-6 shrink-0 text-muted-foreground opacity-65 transition-opacity group-hover:opacity-100 hover:bg-background hover:text-primary"
                    title={`预览 ${doc.file_name}`}
                    aria-label={`预览 ${doc.file_name}`}
                    data-testid={`scope-preview-doc-${doc.id}`}
                    onClick={(e) => {
                      e.stopPropagation()
                      onPreviewDoc(doc)
                    }}
                  >
                    <Eye className="size-3.5" />
                  </Button>
                )}
              </div>
            )
          }}
        />
      )}
    </ScopePanel>
  )
}

type CodePickerRow =
  | { kind: 'dir'; key: string; depth: number; entry: CodeTreeEntry }
  | { kind: 'file'; key: string; depth: number; path: string; name: string; lang?: string; lines?: number }
  | { kind: 'message'; key: string; depth: number; text: string; loading?: boolean; error?: boolean }

function CodePathPanel({
  kb,
  selectedCodePathIds,
  onToggleCodePath,
  onClose,
}: {
  kb: KbTreeBaseNode
  selectedCodePathIds: ReadonlySet<string>
  onToggleCodePath: (path: string, isDir: boolean, label: string) => void
  onClose: () => void
}) {
  const [search, setSearch] = useState('')
  const deferredSearch = useDeferredValue(search)
  const trimmedSearch = deferredSearch.trim()
  const [expandedDirs, setExpandedDirs] = useState<string[]>([])

  const dirsToLoad = useMemo(
    () => (trimmedSearch ? [] : ['', ...expandedDirs]),
    [trimmedSearch, expandedDirs],
  )
  const treeQueries = useQueries({
    queries: dirsToLoad.map((dir) => ({
      queryKey: ['kb-code-tree', kb.id, dir],
      queryFn: () => knowledgeApi.codeTree(kb.id, dir),
      staleTime: 20_000,
    })),
  })

  const entriesByDir = useMemo(() => {
    const map = new Map<string, { items?: CodeTreeEntry[]; loading: boolean; error?: string }>()
    dirsToLoad.forEach((dir, idx) => {
      const q = treeQueries[idx]
      map.set(dir, {
        items: q?.data,
        loading: Boolean(q?.isPending),
        error: q?.error instanceof Error ? q.error.message : undefined,
      })
    })
    return map
  }, [dirsToLoad, treeQueries])

  const searchFilesQ = useQuery({
    queryKey: ['kb-code-files-picker', kb.id, trimmedSearch],
    queryFn: () => knowledgeApi.codeFiles(kb.id, { q: trimmedSearch, limit: 100 }),
    enabled: Boolean(trimmedSearch),
    staleTime: 15_000,
  })

  const expandedSet = useMemo(() => new Set(expandedDirs), [expandedDirs])
  const toggleDir = (path: string) => {
    setExpandedDirs((prev) =>
      prev.includes(path) ? prev.filter((p) => p !== path) : [...prev, path],
    )
  }

  const rows = useMemo<CodePickerRow[]>(() => {
    if (trimmedSearch) {
      return (searchFilesQ.data?.items || []).map((f) => ({
        kind: 'file',
        key: `file:${f.path}`,
        depth: 0,
        path: f.path,
        name: f.path.split('/').pop() || f.path,
        lang: f.lang,
        lines: f.lines,
      }))
    }
    const out: CodePickerRow[] = []
    const walk = (dir: string, depth: number) => {
      const st = entriesByDir.get(dir)
      if (!st || st.loading) {
        if (depth > 0) {
          out.push({ kind: 'message', key: `msg:${dir}:loading`, depth, text: '加载目录…', loading: true })
        }
        return
      }
      if (st.error) {
        out.push({ kind: 'message', key: `msg:${dir}:err`, depth, text: st.error, error: true })
        return
      }
      for (const item of st.items || []) {
        if (item.kind === 'dir') {
          out.push({ kind: 'dir', key: `dir:${item.path}`, depth, entry: item })
          if (expandedSet.has(item.path)) {
            walk(item.path, depth + 1)
          }
        } else {
          out.push({
            kind: 'file',
            key: `file:${item.path}`,
            depth,
            path: item.path,
            name: item.name,
            lang: item.lang,
            lines: item.lines,
          })
        }
      }
    }
    walk('', 0)
    return out
  }, [trimmedSearch, searchFilesQ.data, entriesByDir, expandedSet])

  const rootState = entriesByDir.get('')
  const isPending = trimmedSearch ? searchFilesQ.isPending : Boolean(rootState?.loading)
  const errorMsg = trimmedSearch
    ? (searchFilesQ.error as Error)?.message
    : rootState?.error

  return (
    <ScopePanel
      title={`${kb.name} · 代码目录`}
      search={search}
      onSearch={setSearch}
      placeholder="搜索源码路径或文件名"
      onClose={onClose}
      className="w-80"
      testId="knowledge-scope-code-panel"
    >
      {isPending ? (
        <div className="flex h-full items-center justify-center gap-1.5 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 animate-spin" />
          加载代码目录…
        </div>
      ) : errorMsg ? (
        <p className="px-3 py-8 text-center text-xs text-destructive">{errorMsg}</p>
      ) : (
        <ScopeList
          items={rows}
          itemKey={(row) => row.key}
          empty={trimmedSearch ? '没有匹配的源码文件' : '尚未同步代码'}
          render={(row) => {
            if (row.kind === 'message') {
              return (
                <div
                  className={cn(
                    'flex h-8 items-center gap-1.5 pr-2 text-[11px] text-muted-foreground',
                    row.error && 'text-destructive',
                  )}
                  style={{ paddingLeft: 18 + row.depth * 14 }}
                >
                  {row.loading && <LoaderCircle className="size-3 shrink-0 animate-spin" />}
                  <span className="truncate">{row.text}</span>
                </div>
              )
            }
            if (row.kind === 'dir') {
              const isOpen = expandedSet.has(row.entry.path)
              const chipId = `${kb.id}:${row.entry.path}`
              const checked = selectedCodePathIds.has(chipId)
              return (
                <div
                  className="flex h-8 items-center gap-1 rounded-md pr-2 text-xs hover:bg-accent"
                  style={{ paddingLeft: 6 + row.depth * 14 }}
                >
                  <button
                    type="button"
                    aria-expanded={isOpen}
                    aria-label={isOpen ? `收起 ${row.entry.name}` : `展开 ${row.entry.name}`}
                    className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:text-foreground"
                    onClick={() => toggleDir(row.entry.path)}
                  >
                    <ChevronRight className={cn('size-3.5 transition-transform', isOpen && 'rotate-90')} />
                  </button>
                  <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 py-1">
                    <Checkbox
                      checked={checked}
                      onCheckedChange={() => onToggleCodePath(row.entry.path, true, `${kb.name}/${row.entry.path}`)}
                      aria-label={row.entry.path}
                    />
                    <FolderIcon name={row.entry.name} open={isOpen} className="size-4 shrink-0" />
                    <span className="min-w-0 flex-1 truncate" title={row.entry.path}>
                      {row.entry.name}
                    </span>
                  </label>
                  <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
                    {row.entry.file_count}
                  </span>
                </div>
              )
            }
            const chipId = `${kb.id}:${row.path}`
            const checked = selectedCodePathIds.has(chipId)
            return (
              <div
                className="flex h-8 items-center gap-1 rounded-md pr-2 text-xs hover:bg-accent"
                style={{ paddingLeft: (trimmedSearch ? 8 : 24) + row.depth * 14 }}
              >
                <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 py-1">
                  <Checkbox
                    checked={checked}
                    onCheckedChange={() => onToggleCodePath(row.path, false, `${kb.name}/${row.path}`)}
                    aria-label={row.path}
                  />
                  <FileIcon fileName={row.name} className="size-4 shrink-0" />
                  <span className="min-w-0 flex-1 truncate" title={row.path}>
                    {trimmedSearch ? row.path : row.name}
                  </span>
                </label>
                {typeof row.lines === 'number' && row.lines > 0 && (
                  <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
                    {row.lines}L
                  </span>
                )}
              </div>
            )
          }}
        />
      )}
    </ScopePanel>
  )
}

export function KnowledgeScopeCards({
  selected,
  onChange,
  onClose,
  onPreviewDoc,
  embedded = false,
}: {
  selected: KbScopeChip[]
  onChange: (next: KbScopeChip[]) => void
  onClose: () => void
  onPreviewDoc?: (doc: KbDocumentRecord) => void
  embedded?: boolean
}) {
  const treeQ = useQuery({
    queryKey: ['kb-tree-picker'],
    queryFn: knowledgeApi.getTree,
    staleTime: 15_000,
  })
  const spaces: KbTreeSpaceNode[] = treeQ.data ?? []
  const [spaceSearch, setSpaceSearch] = useState('')
  const [kbSearch, setKbSearch] = useState('')
  const [activeSpaceId, setActiveSpaceId] = useState<string | null>(null)
  const [activeKbId, setActiveKbId] = useState<string | null>(null)

  const selectedSpaces = useMemo(
    () => new Set(selected.filter((c) => c.kind === 'space').map((c) => c.id)),
    [selected],
  )
  const selectedKbs = useMemo(
    () => new Set(selected.filter((c) => c.kind === 'kb').map((c) => c.id)),
    [selected],
  )
  const selectedDocs = useMemo(
    () => new Set(selected.filter((c) => c.kind === 'doc').map((c) => c.id)),
    [selected],
  )
  const selectedCodePaths = useMemo(
    () => new Set(selected.filter((c) => c.kind === 'code_path').map((c) => c.id)),
    [selected],
  )

  const filteredSpaces = useMemo(() => {
    const q = spaceSearch.trim().toLowerCase()
    return q ? spaces.filter((s) => s.name.toLowerCase().includes(q)) : spaces
  }, [spaces, spaceSearch])

  const activeSpace = spaces.find((s) => s.id === activeSpaceId) ?? null
  const filteredKbs = useMemo(() => {
    const list = activeSpace?.bases ?? []
    const q = kbSearch.trim().toLowerCase()
    return q ? list.filter((b) => b.name.toLowerCase().includes(q)) : list
  }, [activeSpace, kbSearch])
  const activeKb = activeSpace?.bases.find((b) => b.id === activeKbId) ?? null

  const openSpace = (spaceId: string) => {
    setActiveSpaceId((cur) => (cur === spaceId ? null : spaceId))
    setActiveKbId(null)
    setKbSearch('')
  }

  return (
    <div className={cn('flex items-end gap-2', !embedded && 'overflow-x-auto pb-0.5')}>
      <ScopePanel
        title="空间"
        search={spaceSearch}
        onSearch={setSpaceSearch}
        placeholder="搜索空间"
        className="w-60"
        testId="knowledge-scope-spaces-panel"
        footer={
          embedded ? undefined : (
            <div className="flex items-center justify-between gap-2 border-t px-2.5 py-1.5 text-xs">
              <span className="text-muted-foreground">
                {selected.length ? `已选 ${selected.length} 项` : '点击 > 展开下级'}
              </span>
              <div className="flex items-center gap-1">
                {selected.length > 0 && (
                  <Button type="button" variant="ghost" size="xs" onClick={() => onChange([])}>
                    清空
                  </Button>
                )}
                <Button type="button" size="xs" onClick={onClose}>
                  完成
                </Button>
              </div>
            </div>
          )
        }
      >
        {treeQ.isPending ? (
          <div className="flex h-full items-center justify-center gap-1.5 text-xs text-muted-foreground">
            <LoaderCircle className="size-3.5 animate-spin" />
            加载知识库…
          </div>
        ) : treeQ.isError ? (
          <p className="px-3 py-8 text-center text-xs text-destructive">
            {(treeQ.error as Error)?.message || '加载失败'}
          </p>
        ) : (
          <ScopeList
            items={filteredSpaces}
            itemKey={(s) => s.id}
            empty={spaceSearch.trim() ? '没有匹配的空间' : '暂无可见空间'}
            render={(space) => (
              <ScopeOption
                checked={selectedSpaces.has(space.id)}
                active={activeSpace?.id === space.id}
                icon={<FolderKanban className="size-3.5 shrink-0 text-primary/80" />}
                label={space.name}
                count={`${space.bases.length} 个库`}
                onToggle={() =>
                  onChange(toggleScopeChip(selected, { kind: 'space', id: space.id, label: space.name }))
                }
                onExpand={() => openSpace(space.id)}
                expandLabel={`展开 ${space.name} 的知识库`}
              />
            )}
          />
        )}
      </ScopePanel>

      {activeSpace && (
        <ScopePanel
          title={`${activeSpace.name} · 知识库`}
          search={kbSearch}
          onSearch={setKbSearch}
          placeholder="搜索知识库"
          onClose={() => {
            setActiveSpaceId(null)
            setActiveKbId(null)
          }}
          className="w-60"
          testId="knowledge-scope-bases-panel"
        >
          <ScopeList
            items={filteredKbs}
            itemKey={(kb) => kb.id}
            empty={kbSearch.trim() ? '没有匹配的知识库' : '暂无知识库'}
            render={(kb) => {
              const isCodeRepo = kb.kb_kind === 'code_repo'
              const branchLabel = isCodeRepo && kb.code_repo?.branch ? `@${kb.code_repo.branch}` : ''
              return (
                <ScopeOption
                  checked={selectedKbs.has(kb.id)}
                  active={activeKb?.id === kb.id}
                  icon={
                    isCodeRepo ? (
                      <Code2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                    ) : (
                      <BookOpen className="size-3.5 shrink-0 text-primary/80" />
                    )
                  }
                  label={kb.name}
                  title={branchLabel ? `${kb.name} (${branchLabel})` : kb.name}
                  count={isCodeRepo ? `${branchLabel || '代码'} · ${kb.doc_count}` : `${kb.doc_count} 个文件`}
                  onToggle={() =>
                    onChange(
                      toggleScopeChip(selected, {
                        kind: 'kb',
                        id: kb.id,
                        label: kb.name,
                        sublabel: activeSpace.name,
                        kbKind: kb.kb_kind,
                      }),
                    )
                  }
                  onExpand={
                    kb.doc_count > 0
                      ? () => setActiveKbId((cur) => (cur === kb.id ? null : kb.id))
                      : undefined
                  }
                  expandLabel={`展开 ${kb.name} 的${isCodeRepo ? '代码目录' : '文件'}`}
                />
              )
            }}
          />
        </ScopePanel>
      )}

      {activeKb &&
        (activeKb.kb_kind === 'code_repo' ? (
          <CodePathPanel
            key={activeKb.id}
            kb={activeKb}
            selectedCodePathIds={selectedCodePaths}
            onToggleCodePath={(path, isDir, label) =>
              onChange(
                toggleScopeChip(selected, {
                  kind: 'code_path',
                  id: `${activeKb.id}:${path}`,
                  label,
                  sublabel: activeKb.name,
                  kbId: activeKb.id,
                  kbKind: 'code_repo',
                  path,
                  isDir,
                }),
              )
            }
            onClose={() => setActiveKbId(null)}
          />
        ) : (
          <FilePanel
            key={activeKb.id}
            kb={activeKb}
            selectedDocIds={selectedDocs}
            onToggleDoc={(doc) =>
              onChange(
                toggleScopeChip(selected, {
                  kind: 'doc',
                  id: doc.id,
                  label: doc.file_name,
                  sublabel: activeKb.name,
                  fileExt: doc.file_ext,
                }),
              )
            }
            onPreviewDoc={onPreviewDoc}
            onClose={() => setActiveKbId(null)}
          />
        ))}
    </div>
  )
}

/**
 * 与老版 TestX 对齐的 `@` 三级联知识范围选择器（空间 → 知识库 → 文件目录树），
 * 支持每个文件展示官方 VS Code 文件图标，并可直接点击预览图标打开文档预览弹窗。
 */
export function KnowledgeScopePicker({
  open,
  selected,
  onOpenChange,
  onChange,
  onReturnFocus,
  onPreviewDoc,
}: {
  open: boolean
  selected: KbScopeChip[]
  onOpenChange: (open: boolean) => void
  onChange: (next: KbScopeChip[]) => void
  onReturnFocus?: () => void
  onPreviewDoc?: (doc: KbDocumentRecord) => void
}) {
  const close = () => {
    onOpenChange(false)
    requestAnimationFrame(() => onReturnFocus?.())
  }

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        onOpenChange(next)
        if (!next) requestAnimationFrame(() => onReturnFocus?.())
      }}
    >
      <PopoverAnchor className="pointer-events-none absolute inset-x-0 top-0 h-0" />
      <PopoverContent
        side="top"
        align="start"
        sideOffset={8}
        data-testid="knowledge-scope-picker"
        onCloseAutoFocus={(e) => e.preventDefault()}
        className="w-auto max-w-[calc(100vw-2rem)] border-0 bg-transparent p-0 shadow-none ring-0"
      >
        {open && (
          <KnowledgeScopeCards
            selected={selected}
            onChange={onChange}
            onClose={close}
            onPreviewDoc={(doc) => {
              onOpenChange(false)
              onPreviewDoc?.(doc)
            }}
          />
        )}
      </PopoverContent>
    </Popover>
  )
}

/** 输入框上方已选知识范围标签条（与老版 TestX 对齐：空间 / 知识库 / 文件，文件支持点击直接预览）。 */
export function KnowledgeScopeChips({
  chips,
  onRemove,
  onPreviewDoc,
}: {
  chips: KbScopeChip[]
  onRemove: (kind: KbScopeChip['kind'], id: string) => void
  onPreviewDoc?: (chip: KbScopeChip) => void
}) {
  if (!chips.length) return null
  return (
    <div
      className="flex flex-wrap items-center gap-1.5 px-3 pt-2"
      aria-label="已选知识范围"
      data-testid="knowledge-scope-chips"
    >
      {chips.map((chip) => {
        const displayText = `${SCOPE_PREFIX[chip.kind]}：${chip.label}`
        return (
          <span
            key={`${chip.kind}:${chip.id}`}
            data-testid="knowledge-scope-chip"
            className="inline-flex max-w-full items-center gap-1.5 rounded-md border bg-muted/70 py-0.5 pr-1 pl-2 text-xs text-foreground/90"
          >
            {chip.kind === 'space' ? (
              <FolderKanban className="size-3.5 shrink-0 text-primary/80" />
            ) : chip.kind === 'kb' ? (
              chip.kbKind === 'code_repo' ? (
                <Code2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
              ) : (
                <BookOpen className="size-3.5 shrink-0 text-primary/80" />
              )
            ) : chip.kind === 'code_path' ? (
              chip.isDir ? (
                <FolderIcon name={chip.path?.split('/').pop() || chip.label} className="size-3.5 shrink-0" />
              ) : (
                <FileIcon fileName={chip.path?.split('/').pop() || chip.label} className="size-3.5 shrink-0" />
              )
            ) : (
              <FileIcon fileName={chip.label} fileExt={chip.fileExt} className="size-3.5 shrink-0" />
            )}
            {chip.kind === 'doc' && onPreviewDoc ? (
              <button
                type="button"
                className="max-w-52 truncate text-left hover:text-primary hover:underline"
                title={`点击预览 ${chip.label}`}
                onClick={() => onPreviewDoc(chip)}
              >
                {displayText}
              </button>
            ) : (
              <span className="max-w-52 truncate" title={displayText}>
                {displayText}
              </span>
            )}
            <button
              type="button"
              aria-label={`移除 ${displayText}`}
              className="rounded p-0.5 text-muted-foreground transition-colors hover:bg-background hover:text-foreground"
              onClick={() => onRemove(chip.kind, chip.id)}
            >
              <X className="size-3" />
            </button>
          </span>
        )
      })}
    </div>
  )
}
