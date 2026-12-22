import { useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ChevronLeft,
  ChevronRight,
  History,
  LoaderCircle,
  Pencil,
  RotateCcw,
  Save,
  Search,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'
import { knowledgeApi } from '../api'
import type { DocumentPathRef } from '../links'
import type { KbChunkRecord } from '../types'
import { KnowledgeMarkdown } from './knowledge-markdown'

const CHUNKS_PAGE_SIZE = 30

/**
 * 分页式文档分块与在线修订面板（仅在切到「分块与修订」页签时按需挂载请求）：
 * - 每页仅拉取 30 条分块，彻底消除千级分块大文档点击预览时的 DOM 卡死；
 * - 支持关键词筛选、精准 `aroundChunk` 证据自动翻页定位、在线编辑与历史版本一键回滚。
 */
export default function ChunksPanel({
  docId,
  canEdit,
  highlightChunkIndex,
  currentPath = '',
  documents = [],
  onOpenDocument,
}: {
  docId: string
  canEdit: boolean
  highlightChunkIndex?: number | null
  currentPath?: string
  documents?: readonly DocumentPathRef[]
  onOpenDocument?: (docId: string, anchor: string | null) => void
}) {
  const qc = useQueryClient()
  const [linkNotice, setLinkNotice] = useState<string | null>(null)
  const [page, setPage] = useState(1)
  const [searchInput, setSearchInput] = useState('')
  const [keyword, setKeyword] = useState('')
  const [useAround, setUseAround] = useState(Boolean(highlightChunkIndex))
  const [editingChunkId, setEditingChunkId] = useState<string | null>(null)
  const [editContent, setEditContent] = useState('')
  const [editNote, setEditNote] = useState('')
  const [savingChunk, setSavingChunk] = useState(false)
  const [historyChunkId, setHistoryChunkId] = useState<string | null>(null)
  const [revertingId, setRevertingId] = useState<string | null>(null)
  const chunkRefs = useRef<Record<number, HTMLDivElement | null>>({})

  useEffect(() => {
    setPage(1)
    setSearchInput('')
    setKeyword('')
    setUseAround(Boolean(highlightChunkIndex))
    setEditingChunkId(null)
    setHistoryChunkId(null)
  }, [docId, highlightChunkIndex])

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const next = searchInput.trim()
      if (next !== keyword) {
        setKeyword(next)
        setPage(1)
        setUseAround(false)
      }
    }, 260)
    return () => window.clearTimeout(timer)
  }, [searchInput, keyword])

  const chunksQ = useQuery({
    queryKey: [
      'kb-doc-chunks-page',
      docId,
      page,
      keyword,
      useAround ? highlightChunkIndex : null,
    ],
    queryFn: () =>
      knowledgeApi.listChunksPage(docId, {
        page,
        pageSize: CHUNKS_PAGE_SIZE,
        keyword,
        aroundChunk: useAround ? highlightChunkIndex : undefined,
      }),
  })

  // 当后端根据 aroundChunk 自动跳转到目标页时同步本地页码
  useEffect(() => {
    if (useAround && chunksQ.data && chunksQ.data.page !== page) {
      setPage(chunksQ.data.page)
      setUseAround(false)
    }
  }, [useAround, chunksQ.data, page])

  const revisionsQ = useQuery({
    queryKey: ['kb-chunk-revisions', historyChunkId],
    queryFn: () => knowledgeApi.listChunkRevisions(historyChunkId!),
    enabled: Boolean(historyChunkId),
  })

  const items = chunksQ.data?.items || []
  const total = chunksQ.data?.total ?? 0
  const totalPages = Math.max(1, Math.ceil(total / CHUNKS_PAGE_SIZE))

  useEffect(() => {
    if (!highlightChunkIndex || !items.length) return
    const timer = window.setTimeout(() => {
      const el = chunkRefs.current[highlightChunkIndex]
      if (el) el.scrollIntoView({ behavior: 'smooth', block: 'center' })
    }, 100)
    return () => window.clearTimeout(timer)
  }, [highlightChunkIndex, items])

  const startEdit = (chunk: KbChunkRecord) => {
    setEditingChunkId(chunk.id)
    setEditContent(chunk.content)
    setEditNote('')
  }

  const handleSaveChunk = async (chunkId: string) => {
    if (!editContent.trim()) {
      toast.error('分块正文不能为空')
      return
    }
    setSavingChunk(true)
    try {
      await knowledgeApi.updateChunk(chunkId, editContent, editNote)
      toast.success('分块已保存并自动重建索引')
      setEditingChunkId(null)
      void qc.invalidateQueries({ queryKey: ['kb-doc-chunks-page', docId] })
      if (historyChunkId === chunkId) {
        void qc.invalidateQueries({ queryKey: ['kb-chunk-revisions', chunkId] })
      }
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSavingChunk(false)
    }
  }

  const handleToggleChunk = async (chunk: KbChunkRecord, next: boolean) => {
    try {
      await knowledgeApi.toggleChunk(chunk.id, next)
      void qc.invalidateQueries({ queryKey: ['kb-doc-chunks-page', docId] })
      toast.success(next ? `分块 #${chunk.chunk_index} 已启用` : `分块 #${chunk.chunk_index} 已停用`)
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const handleRevert = async (chunkId: string, revisionId: string) => {
    setRevertingId(revisionId)
    try {
      await knowledgeApi.revertChunk(chunkId, revisionId)
      toast.success('已回滚至所选历史版本并重建索引')
      void qc.invalidateQueries({ queryKey: ['kb-doc-chunks-page', docId] })
      void qc.invalidateQueries({ queryKey: ['kb-chunk-revisions', chunkId] })
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setRevertingId(null)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-hidden" data-testid="chunks-panel">
      {/* 搜索与分页工具条 */}
      {linkNotice && (
        <div
          role="status"
          className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-1.5 text-xs text-amber-900 dark:text-amber-200"
        >
          {linkNotice}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="relative w-64">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={searchInput}
            onChange={(e) => setSearchInput(e.target.value)}
            placeholder="筛选分块正文或标题路径…"
            className="h-8 pl-8 text-xs"
          />
        </div>
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <span className="font-mono tabular-nums">
            共 {total} 块 · 第 {page} / {totalPages} 页
          </span>
          <Button
            size="xs"
            variant="outline"
            disabled={page <= 1 || chunksQ.isFetching}
            onClick={() => {
              setUseAround(false)
              setPage((p) => Math.max(1, p - 1))
            }}
            aria-label="上一页分块"
          >
            <ChevronLeft className="size-3.5" />
          </Button>
          <Button
            size="xs"
            variant="outline"
            disabled={page >= totalPages || chunksQ.isFetching}
            onClick={() => {
              setUseAround(false)
              setPage((p) => Math.min(totalPages, p + 1))
            }}
            aria-label="下一页分块"
          >
            <ChevronRight className="size-3.5" />
          </Button>
        </div>
      </div>

      {/* 主体分块列表 + 修订历史侧栏 */}
      <div className="flex min-h-0 flex-1 gap-3 overflow-hidden">
        <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-auto pr-1">
          {chunksQ.isPending && (
            <div className="flex h-40 items-center justify-center gap-2 text-sm text-muted-foreground">
              <LoaderCircle className="size-4 animate-spin" /> 加载分块列表…
            </div>
          )}
          {chunksQ.isError && (
            <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
              {(chunksQ.error as Error).message}
            </div>
          )}
          {!chunksQ.isPending && !chunksQ.isError && items.length === 0 && (
            <div className="py-12 text-center text-sm text-muted-foreground">
              {keyword ? '未找到匹配的分块' : '暂无分块数据'}
            </div>
          )}
          {items.map((c) => {
            const isTarget = highlightChunkIndex === c.chunk_index
            const isEditing = editingChunkId === c.id
            return (
              <div
                key={c.id}
                ref={(el) => {
                  chunkRefs.current[c.chunk_index] = el
                }}
                className={cn(
                  'rounded-xl border p-3 transition-all',
                  c.chunk_kind === 'parent' ? 'bg-muted/25' : 'bg-card',
                  !c.is_enabled && 'opacity-55',
                  isTarget && 'border-primary ring-2 ring-primary/35',
                )}
              >
                <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Badge
                      variant={c.chunk_kind === 'parent' ? 'outline' : 'secondary'}
                      className="font-mono text-[10px]"
                    >
                      #{c.chunk_index} ·{' '}
                      {c.chunk_kind === 'parent' ? '父块' : c.chunk_kind === 'child' ? '子块' : '分块'}
                    </Badge>
                    {c.heading_path && (
                      <span className="max-w-72 truncate text-muted-foreground" title={c.heading_path}>
                        {c.heading_path}
                      </span>
                    )}
                    {c.page_no && (
                      <Badge variant="outline" className="text-[10px]">
                        P.{c.page_no}
                      </Badge>
                    )}
                    <span className="font-mono text-[11px] text-muted-foreground">
                      ~{c.token_count} tok · v{c.version}
                    </span>
                  </div>

                  <div className="flex items-center gap-1.5">
                    {canEdit && c.chunk_kind !== 'parent' && (
                      <Switch
                        checked={c.is_enabled}
                        onCheckedChange={(v) => void handleToggleChunk(c, v)}
                        aria-label="启用或停用该分块"
                      />
                    )}
                    <Button
                      variant={historyChunkId === c.id ? 'secondary' : 'ghost'}
                      size="xs"
                      onClick={() => setHistoryChunkId(historyChunkId === c.id ? null : c.id)}
                    >
                      <History className="size-3.5" /> 历史
                    </Button>
                    {canEdit && !isEditing && (
                      <Button variant="ghost" size="xs" onClick={() => startEdit(c)}>
                        <Pencil className="size-3.5" /> 编辑
                      </Button>
                    )}
                  </div>
                </div>

                {isEditing ? (
                  <div className="flex flex-col gap-2">
                    <Textarea
                      rows={6}
                      value={editContent}
                      onChange={(e) => setEditContent(e.target.value)}
                      className="font-mono text-xs leading-relaxed"
                    />
                    <div className="flex flex-wrap items-center gap-2">
                      <Input
                        value={editNote}
                        onChange={(e) => setEditNote(e.target.value)}
                        placeholder="修订备注（可选）"
                        className="h-8 flex-1 text-xs"
                      />
                      <Button
                        size="xs"
                        variant="outline"
                        disabled={savingChunk}
                        onClick={() => setEditingChunkId(null)}
                      >
                        取消
                      </Button>
                      <Button
                        size="xs"
                        disabled={savingChunk}
                        onClick={() => void handleSaveChunk(c.id)}
                      >
                        {savingChunk ? (
                          <LoaderCircle className="size-3.5 animate-spin" />
                        ) : (
                          <Save className="size-3.5" />
                        )}
                        保存并重建索引
                      </Button>
                    </div>
                  </div>
                ) : (
                  <div className="ws-prose text-xs leading-relaxed text-foreground/90">
                    <KnowledgeMarkdown
                      content={c.content}
                      docId={docId}
                      currentPath={currentPath}
                      documents={documents}
                      onLocateAnchor={(a) => onOpenDocument?.(docId, a)}
                      onOpenDocument={onOpenDocument}
                      onLinkNotice={setLinkNotice}
                    />
                  </div>
                )}
              </div>
            )
          })}
        </div>

        {historyChunkId && (
          <div className="flex w-72 shrink-0 flex-col gap-2 overflow-auto rounded-xl border bg-muted/20 p-3">
            <div className="flex items-center justify-between text-xs font-medium">
              <span className="flex items-center gap-1.5">
                <History className="size-3.5" /> 修订历史
              </span>
              <Button variant="ghost" size="xs" onClick={() => setHistoryChunkId(null)}>
                关闭
              </Button>
            </div>
            {revisionsQ.isPending ? (
              <div className="py-6 text-center text-xs text-muted-foreground">加载中…</div>
            ) : (revisionsQ.data || []).length === 0 ? (
              <div className="py-6 text-center text-xs text-muted-foreground">暂无历史修订记录</div>
            ) : (
              (revisionsQ.data || []).map((rev) => (
                <div key={rev.id} className="rounded-lg border bg-card p-2.5 text-xs">
                  <div className="mb-1 flex items-center justify-between gap-1">
                    <Badge variant="outline" className="font-mono text-[10px]">
                      v{rev.version}
                    </Badge>
                    <span className="truncate text-[11px] text-muted-foreground">
                      {rev.edited_by_name}
                    </span>
                  </div>
                  {rev.change_note && (
                    <p className="mb-1 text-[11px] text-muted-foreground">{rev.change_note}</p>
                  )}
                  <p className="line-clamp-4 whitespace-pre-wrap rounded bg-muted/40 p-1.5 font-mono text-[11px]">
                    {rev.content}
                  </p>
                  {canEdit && (
                    <Button
                      variant="outline"
                      size="xs"
                      className="mt-2 w-full"
                      disabled={revertingId === rev.id}
                      onClick={() => void handleRevert(historyChunkId, rev.id)}
                    >
                      {revertingId === rev.id ? (
                        <LoaderCircle className="size-3 animate-spin" />
                      ) : (
                        <RotateCcw className="size-3" />
                      )}
                      一键回滚到此版本
                    </Button>
                  )}
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </div>
  )
}
