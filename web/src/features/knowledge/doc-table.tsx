import { memo, useCallback, useEffect, useMemo, useRef, type ReactNode } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import { ChevronRight, Eye, FolderOpen, LoaderCircle, RotateCcw, Square, Trash2 } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { cn } from '@/lib/utils'
import { formatFileSize } from './api'
import { FileIcon, FolderIcon } from './file-icon'
import type { KbDocumentRecord } from './types'

const FOLDER_ROW_HEIGHT = 38
const DOC_ROW_HEIGHT = 48
const STATUS_ROW_HEIGHT = 36

const GRID_COLS_EDIT = 'grid-cols-[40px_minmax(260px,1fr)_144px_96px_96px_136px]'
const GRID_COLS_READ = 'grid-cols-[minmax(260px,1fr)_144px_96px_96px_136px]'

export interface TableFolderMeta {
  path: string
  name: string
  fileCount: number
  directCount?: number
}

export type DocTableTreeRow =
  | { kind: 'folder'; key: string; depth: number; folder: TableFolderMeta }
  | { kind: 'doc'; key: string; depth: number; doc: KbDocumentRecord }
  | {
      kind: 'load-more'
      key: string
      depth: number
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
      folderPath: string
      text: string
      loading?: boolean
      error?: boolean
    }

interface DocTableProps {
  /** 切换视图、页码或知识库时自动重置滚动条到顶部 */
  resetKey: string
  canEdit: boolean
  isPending: boolean
  isTreeMode: boolean
  hasFilter: boolean
  emptyText?: string
  flatDocs: readonly KbDocumentRecord[]
  visibleTreeRows: readonly DocTableTreeRow[]
  expandedFolders: ReadonlySet<string>
  selectedDocIds: ReadonlySet<string>
  selectedCountByFolder: ReadonlyMap<string, number>
  /** 当前平铺/搜索态下是否还有下一页可滚动加载 */
  hasMoreList?: boolean
  loadingMoreList?: boolean
  loadMoreListError?: string
  totalListCount?: number
  statusBadge: (doc: KbDocumentRecord) => ReactNode
  onToggleAllVisible: (checked: boolean) => void
  onToggleFolderOpen: (folderKey: string) => void
  onToggleFolderSelect: (folder: TableFolderMeta, checked: boolean) => void
  onToggleDocSelect: (docId: string, checked: boolean) => void
  onLoadMoreList?: () => void
  onLoadMoreFolder?: (folderPath: string) => void
  onRetryFolder?: (folderPath: string) => void
  onOpenDoc: (doc: KbDocumentRecord) => void
  onStopDoc: (docId: string) => void
  onReparseDoc: (docId: string) => void
  onDeleteDoc: (docId: string) => void
}

const FolderVirtualRow = memo(function FolderVirtualRow({
  canEdit,
  folder,
  folderKey,
  depth,
  isOpen,
  selectedInFolder,
  onToggleOpen,
  onToggleSelect,
}: {
  canEdit: boolean
  folder: TableFolderMeta
  folderKey: string
  depth: number
  isOpen: boolean
  selectedInFolder: number
  onToggleOpen: (key: string) => void
  onToggleSelect: (folder: TableFolderMeta, checked: boolean) => void
}) {
  const folderChecked: boolean | 'indeterminate' =
    folder.fileCount > 0 && selectedInFolder >= folder.fileCount
      ? true
      : selectedInFolder > 0
        ? 'indeterminate'
        : false

  return (
    <div
      role="row"
      data-testid={`kb-table-folder-${folder.path}`}
      className={cn(
        'grid h-[38px] items-center border-b bg-muted/20 px-2 text-xs transition-colors hover:bg-muted/40',
        canEdit ? GRID_COLS_EDIT : GRID_COLS_READ,
      )}
    >
      {canEdit && (
        <div role="cell" className="flex items-center justify-center">
          <Checkbox
            checked={folderChecked}
            aria-label={`选择目录 ${folder.name}`}
            onCheckedChange={(v) => onToggleSelect(folder, Boolean(v))}
          />
        </div>
      )}
      <div
        role="cell"
        className={cn('min-w-0 pr-2', canEdit ? 'col-span-5' : 'col-span-4')}
      >
        <button
          type="button"
          className="flex w-full min-w-0 items-center gap-1.5 text-left text-xs font-medium"
          style={{ paddingLeft: depth * 18 }}
          onClick={() => onToggleOpen(folderKey)}
        >
          <ChevronRight
            className={cn(
              'size-3.5 shrink-0 text-muted-foreground transition-transform',
              isOpen && 'rotate-90',
            )}
          />
          <FolderIcon name={folder.name} open={isOpen} className="size-4 shrink-0" />
          <span className="truncate" title={folder.path}>
            {folder.name}
          </span>
          <Badge variant="secondary" className="ml-1 shrink-0 font-mono text-[10px] font-normal tabular-nums">
            {folder.fileCount}
          </Badge>
        </button>
      </div>
    </div>
  )
})

const DocVirtualRow = memo(function DocVirtualRow({
  canEdit,
  doc,
  depth,
  showFullPath,
  isSelected,
  statusBadge,
  onToggleSelect,
  onOpenDoc,
  onStopDoc,
  onReparseDoc,
  onDeleteDoc,
}: {
  canEdit: boolean
  doc: KbDocumentRecord
  depth: number
  showFullPath: boolean
  isSelected: boolean
  statusBadge: (doc: KbDocumentRecord) => ReactNode
  onToggleSelect: (docId: string, checked: boolean) => void
  onOpenDoc: (doc: KbDocumentRecord) => void
  onStopDoc: (docId: string) => void
  onReparseDoc: (docId: string) => void
  onDeleteDoc: (docId: string) => void
}) {
  const isRunning =
    doc.parse_status === 'pending' ||
    doc.parse_status === 'processing' ||
    doc.parse_status === 'finalizing'
  const label = showFullPath ? doc.relative_path || doc.file_name : doc.file_name

  return (
    <div
      role="row"
      data-testid={`kb-table-doc-${doc.id}`}
      data-state={isSelected ? 'selected' : undefined}
      className={cn(
        'grid h-[48px] items-center border-b px-2 text-xs transition-colors hover:bg-muted/50 data-[state=selected]:bg-muted/70',
        canEdit ? GRID_COLS_EDIT : GRID_COLS_READ,
      )}
    >
      {canEdit && (
        <div role="cell" className="flex items-center justify-center">
          <Checkbox
            checked={isSelected}
            aria-label={`选择 ${doc.file_name}`}
            onCheckedChange={(v) => onToggleSelect(doc.id, Boolean(v))}
          />
        </div>
      )}
      <div role="cell" className="min-w-0 pr-3">
        <button
          type="button"
          className="flex w-full max-w-full items-center gap-2 text-left hover:text-primary"
          style={depth > 0 ? { paddingLeft: depth * 18 } : undefined}
          onClick={() => onOpenDoc(doc)}
        >
          <FileIcon
            fileName={doc.file_name}
            fileExt={doc.file_ext}
            className="size-4 shrink-0"
          />
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="truncate text-xs font-medium" title={doc.relative_path || doc.file_name}>
              {label}
            </span>
            {doc.error_message ? (
              <span className="truncate text-[11px] text-destructive" title={doc.error_message}>
                {doc.error_message}
              </span>
            ) : doc.summary ? (
              <span className="truncate text-[11px] text-muted-foreground" title={doc.summary}>
                {doc.summary}
              </span>
            ) : null}
          </span>
        </button>
      </div>
      <div role="cell" className="min-w-0 pr-2">
        {statusBadge(doc)}
      </div>
      <div role="cell" className="pr-2 text-right font-mono text-xs tabular-nums text-muted-foreground">
        {doc.chunk_count} / {doc.image_count}
      </div>
      <div role="cell" className="pr-2 text-right font-mono text-xs tabular-nums text-muted-foreground">
        {formatFileSize(doc.file_size)}
      </div>
      <div role="cell" className="flex items-center justify-end gap-1">
        <Button
          size="icon-xs"
          variant="ghost"
          title="预览与分块编辑"
          onClick={() => onOpenDoc(doc)}
        >
          <Eye className="size-3.5" />
        </Button>
        {canEdit && isRunning && (
          <Button
            size="icon-xs"
            variant="ghost"
            title="停止解析"
            onClick={() => onStopDoc(doc.id)}
          >
            <Square className="size-3" />
          </Button>
        )}
        {canEdit && !isRunning && (
          <Button
            size="icon-xs"
            variant="ghost"
            title="重新解析"
            onClick={() => onReparseDoc(doc.id)}
          >
            <RotateCcw className="size-3.5" />
          </Button>
        )}
        {canEdit && (
          <Button
            size="icon-xs"
            variant="ghost"
            className="text-destructive hover:text-destructive"
            title="删除文档"
            onClick={() => onDeleteDoc(doc.id)}
          >
            <Trash2 className="size-3.5" />
          </Button>
        )}
      </div>
    </div>
  )
})

const LoadMoreRow = memo(function LoadMoreRow({
  depth,
  loaded,
  total,
  loading,
  error,
  onTrigger,
}: {
  depth: number
  loaded: number
  total: number
  loading: boolean
  error?: string
  onTrigger: () => void
}) {
  return (
    <div
      role="row"
      className="flex h-[36px] items-center border-b bg-muted/10 px-3 text-xs text-muted-foreground"
      style={{ paddingLeft: 12 + depth * 18 }}
    >
      {error ? (
        <button
          type="button"
          className="inline-flex items-center gap-1.5 text-destructive hover:underline"
          onClick={onTrigger}
        >
          加载失败：{error}，点击重试
        </button>
      ) : loading ? (
        <span className="inline-flex items-center gap-1.5">
          <LoaderCircle className="size-3.5 animate-spin" />
          正在加载更多…（已加载 {loaded} / {total}）
        </span>
      ) : (
        <button
          type="button"
          data-testid="kb-folder-load-more"
          className="inline-flex items-center gap-1.5 text-primary hover:underline"
          onClick={onTrigger}
        >
          已加载 {loaded} / {total} 篇，点击或滚动继续加载
        </button>
      )}
    </div>
  )
})

/**
 * 知识库文档管理虚拟列表表格：
 * - 同时虚拟化「目录树（按目录懒加载 + 分批滚动加载）」与「平铺（滚动加载 / 分页）」视图；
 * - 维持常数级 DOM（~20 行），使用 CSS Grid + 粘性表头确保像素级列对齐。
 */
export function VirtualizedDocumentTable({
  resetKey,
  canEdit,
  isPending,
  isTreeMode,
  hasFilter,
  emptyText,
  flatDocs,
  visibleTreeRows,
  expandedFolders,
  selectedDocIds,
  selectedCountByFolder,
  hasMoreList = false,
  loadingMoreList = false,
  loadMoreListError,
  totalListCount,
  statusBadge,
  onToggleAllVisible,
  onToggleFolderOpen,
  onToggleFolderSelect,
  onToggleDocSelect,
  onLoadMoreList,
  onLoadMoreFolder,
  onRetryFolder,
  onOpenDoc,
  onStopDoc,
  onReparseDoc,
  onDeleteDoc,
}: DocTableProps) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const itemCount = isTreeMode ? visibleTreeRows.length : flatDocs.length

  const estimateSize = useCallback(
    (index: number) => {
      if (isTreeMode) {
        const kind = visibleTreeRows[index]?.kind
        if (kind === 'folder') return FOLDER_ROW_HEIGHT
        if (kind === 'doc') return DOC_ROW_HEIGHT
        return STATUS_ROW_HEIGHT
      }
      return DOC_ROW_HEIGHT
    },
    [isTreeMode, visibleTreeRows],
  )

  const getItemKey = useCallback(
    (index: number) => {
      if (isTreeMode) return visibleTreeRows[index]?.key ?? index
      return flatDocs[index]?.id ?? index
    },
    [isTreeMode, visibleTreeRows, flatDocs],
  )

  const virtualizer = useVirtualizer({
    count: itemCount,
    getScrollElement: () => scrollRef.current,
    estimateSize,
    getItemKey,
    overscan: 10,
  })

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0
    }
  }, [resetKey])

  const virtualItems = virtualizer.getVirtualItems()

  // 当目录树中的「load-more」占位行进入可视区域时，自动触发该目录加载下一页
  useEffect(() => {
    if (!isTreeMode || !onLoadMoreFolder || !virtualItems.length) return
    for (const vRow of virtualItems) {
      const row = visibleTreeRows[vRow.index]
      if (row?.kind === 'load-more' && !row.loading && !row.error) {
        onLoadMoreFolder(row.folderPath)
      }
    }
  }, [isTreeMode, onLoadMoreFolder, virtualItems, visibleTreeRows])

  // 平铺滚动加载 / 搜索态树自动加载下一页
  const maybeLoadMoreList = useCallback(() => {
    if (!hasMoreList || loadingMoreList || loadMoreListError || !onLoadMoreList) return
    const el = scrollRef.current
    if (!el) return
    const remain = el.scrollHeight - el.scrollTop - el.clientHeight
    if (remain < 360) {
      onLoadMoreList()
    }
  }, [hasMoreList, loadingMoreList, loadMoreListError, onLoadMoreList])

  useEffect(() => {
    if (!hasMoreList || loadingMoreList || loadMoreListError || !onLoadMoreList) return
    const el = scrollRef.current
    if (!el) return
    if (el.scrollHeight <= el.clientHeight + 80) {
      onLoadMoreList()
    }
  }, [hasMoreList, loadingMoreList, loadMoreListError, onLoadMoreList, itemCount])

  const visibleDocIds = useMemo(() => {
    if (!isTreeMode) return flatDocs.map((d) => d.id)
    const ids: string[] = []
    for (let i = 0; i < visibleTreeRows.length; i += 1) {
      const r = visibleTreeRows[i]
      if (r.kind === 'doc') ids.push(r.doc.id)
    }
    return ids
  }, [isTreeMode, flatDocs, visibleTreeRows])

  const headerCheckState = useMemo<boolean | 'indeterminate'>(() => {
    if (!visibleDocIds.length || selectedDocIds.size === 0) return false
    let hit = 0
    for (let i = 0; i < visibleDocIds.length; i += 1) {
      if (selectedDocIds.has(visibleDocIds[i])) hit += 1
      else if (hit > 0) return 'indeterminate'
    }
    if (hit === visibleDocIds.length) return true
    return hit > 0 ? 'indeterminate' : false
  }, [visibleDocIds, selectedDocIds])

  const gridCols = canEdit ? GRID_COLS_EDIT : GRID_COLS_READ
  const isEmpty = isTreeMode ? visibleTreeRows.length === 0 : flatDocs.length === 0

  return (
    <div
      ref={scrollRef}
      role="table"
      aria-label="知识库文档列表"
      data-testid="kb-doc-table-scroll"
      data-view-mode={isTreeMode ? 'tree' : 'list'}
      onScroll={maybeLoadMoreList}
      className="min-h-0 flex-1 overflow-auto rounded-xl border"
    >
      <div className="min-w-[700px]">
        <div
          role="row"
          className={cn(
            'sticky top-0 z-10 grid h-10 items-center border-b bg-background/95 px-2 text-xs font-medium text-foreground backdrop-blur-sm',
            gridCols,
          )}
        >
          {canEdit && (
            <div role="columnheader" className="flex items-center justify-center">
              <Checkbox
                checked={headerCheckState}
                aria-label="全选当前已加载文档"
                onCheckedChange={(v) => onToggleAllVisible(Boolean(v))}
              />
            </div>
          )}
          <div role="columnheader" className="pr-3">
            文档路径
          </div>
          <div role="columnheader" className="pr-2">
            解析状态
          </div>
          <div role="columnheader" className="pr-2 text-right">
            分块 / 图
          </div>
          <div role="columnheader" className="pr-2 text-right">
            大小
          </div>
          <div role="columnheader" className="text-right">
            操作
          </div>
        </div>

        {isPending ? (
          <div className="flex items-center justify-center gap-1.5 py-12 text-xs text-muted-foreground">
            <LoaderCircle className="size-4 animate-spin" /> 加载文档…
          </div>
        ) : isEmpty ? (
          <div className="flex flex-col items-center gap-2 py-14 text-center text-xs text-muted-foreground">
            <FolderOpen className="size-8 opacity-40" />
            <p>
              {emptyText ||
                '暂无文档。支持拖拽或上传 PDF / DOCX / XLSX / PPTX / Markdown / TXT / CSV / 图片等格式。'}
            </p>
          </div>
        ) : (
          <>
            <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
              {virtualItems.map((vRow) => {
                const style = {
                  height: vRow.size,
                  transform: `translateY(${vRow.start}px)`,
                }
                if (isTreeMode) {
                  const row = visibleTreeRows[vRow.index]
                  if (!row) return null
                  if (row.kind === 'folder') {
                    return (
                      <div key={vRow.key} className="absolute inset-x-0 top-0" style={style}>
                        <FolderVirtualRow
                          canEdit={canEdit}
                          folder={row.folder}
                          folderKey={row.key}
                          depth={row.depth}
                          isOpen={hasFilter || expandedFolders.has(row.key)}
                          selectedInFolder={selectedCountByFolder.get(row.folder.path) ?? 0}
                          onToggleOpen={onToggleFolderOpen}
                          onToggleSelect={onToggleFolderSelect}
                        />
                      </div>
                    )
                  }
                  if (row.kind === 'load-more') {
                    return (
                      <div key={vRow.key} className="absolute inset-x-0 top-0" style={style}>
                        <LoadMoreRow
                          depth={row.depth}
                          loaded={row.loaded}
                          total={row.total}
                          loading={row.loading}
                          error={row.error}
                          onTrigger={() => onLoadMoreFolder?.(row.folderPath)}
                        />
                      </div>
                    )
                  }
                  if (row.kind === 'message') {
                    return (
                      <div key={vRow.key} className="absolute inset-x-0 top-0" style={style}>
                        <div
                          role="row"
                          className={cn(
                            'flex h-[36px] items-center gap-1.5 border-b px-3 text-xs text-muted-foreground',
                            row.error && 'text-destructive',
                          )}
                          style={{ paddingLeft: 12 + row.depth * 18 }}
                        >
                          {row.loading && <LoaderCircle className="size-3.5 animate-spin" />}
                          <span className="truncate">{row.text}</span>
                          {row.error && onRetryFolder && (
                            <button
                              type="button"
                              className="ml-1 text-primary hover:underline"
                              onClick={() => onRetryFolder(row.folderPath)}
                            >
                              重试
                            </button>
                          )}
                        </div>
                      </div>
                    )
                  }
                  return (
                    <div key={vRow.key} className="absolute inset-x-0 top-0" style={style}>
                      <DocVirtualRow
                        canEdit={canEdit}
                        doc={row.doc}
                        depth={row.depth}
                        showFullPath={false}
                        isSelected={selectedDocIds.has(row.doc.id)}
                        statusBadge={statusBadge}
                        onToggleSelect={onToggleDocSelect}
                        onOpenDoc={onOpenDoc}
                        onStopDoc={onStopDoc}
                        onReparseDoc={onReparseDoc}
                        onDeleteDoc={onDeleteDoc}
                      />
                    </div>
                  )
                }

                const doc = flatDocs[vRow.index]
                if (!doc) return null
                return (
                  <div key={vRow.key} className="absolute inset-x-0 top-0" style={style}>
                    <DocVirtualRow
                      canEdit={canEdit}
                      doc={doc}
                      depth={0}
                      showFullPath
                      isSelected={selectedDocIds.has(doc.id)}
                      statusBadge={statusBadge}
                      onToggleSelect={onToggleDocSelect}
                      onOpenDoc={onOpenDoc}
                      onStopDoc={onStopDoc}
                      onReparseDoc={onReparseDoc}
                      onDeleteDoc={onDeleteDoc}
                    />
                  </div>
                )
              })}
            </div>

            {(hasMoreList || loadingMoreList || loadMoreListError) && (
              <div
                data-testid="kb-list-scroll-footer"
                className="flex items-center justify-center gap-2 border-t bg-muted/10 px-3 py-2.5 text-xs text-muted-foreground"
              >
                {loadMoreListError ? (
                  <button
                    type="button"
                    className="text-destructive hover:underline"
                    onClick={() => onLoadMoreList?.()}
                  >
                    加载更多失败：{loadMoreListError}，点击重试
                  </button>
                ) : loadingMoreList ? (
                  <>
                    <LoaderCircle className="size-3.5 animate-spin" />
                    正在加载更多…
                  </>
                ) : (
                  <button
                    type="button"
                    className="text-primary hover:underline"
                    onClick={() => onLoadMoreList?.()}
                  >
                    滚动或点击加载更多
                    {typeof totalListCount === 'number'
                      ? `（已加载 ${isTreeMode ? '' : `${flatDocs.length} / `}${totalListCount} 篇）`
                      : ''}
                  </button>
                )}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  )
}
