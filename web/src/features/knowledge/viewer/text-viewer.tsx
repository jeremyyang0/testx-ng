import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Check, ChevronUp, Code2, Copy, Eye, LoaderCircle, RotateCcw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import { formatFileSize, knowledgeApi } from '../api'
import { findDocumentAnchor, type DocumentPathRef } from '../links'
import {
  applyEvidenceHighlight,
  extractQuoteProbes,
  findEvidenceBlockInDom,
  findQuoteRange,
} from '../locator'
import { KnowledgeMarkdown } from './knowledge-markdown'

const RAW_SLICE_LIMIT = 131_072 // 128 KB 每次增量加载
const MD_SLICE_LIMIT = 65_536 // 64K 字符每次增量渲染
const WINDOW_LEAD_CHARS = 2048 // 证据跳窗时保留前文约 2K 字符上下文
const AUTO_LOAD_THRESHOLD_PX = 420 // 距底部约 420px 时自动预加载下一段

interface SliceBlock {
  offset: number
  text: string
}

/**
 * 分段增量 Markdown 预览器：
 * - 首屏仅拉取 64K 字符片段并由 KnowledgeMarkdown（memo）渲染，15MB 文档毫秒秒开；
 * - 滚动接近底部时通过 IntersectionObserver + 滚动兜底自动无缝加载下一段，无需手动点击按钮；
 * - 支持 AI 证据正文定位：按 `charStart` 或后端 `/locate-anchor` 直接跳窗并琥珀色高亮；
 * - 支持文档内 `#anchor` 定位与同库相对链接跨文档跳转（含同库相对路径图片）。
 */
export function SlicedMarkdownViewer({
  docId,
  currentPath = '',
  documents = [],
  anchor,
  charStart,
  quote,
  headingPath,
  claimText,
  messageHint,
  chunkIndex,
  navigationSeq = 0,
  fillHeight = false,
  onOpenDocument,
}: {
  docId: string
  currentPath?: string
  documents?: readonly DocumentPathRef[]
  anchor?: string | null
  charStart?: number | null
  quote?: string | null
  headingPath?: string | null
  claimText?: string | null
  messageHint?: string | null
  chunkIndex?: number | null
  navigationSeq?: number
  fillHeight?: boolean
  onOpenDocument?: (docId: string, anchor: string | null) => void
}) {
  const containerRef = useRef<HTMLDivElement | null>(null)
  const sentinelRef = useRef<HTMLDivElement | null>(null)
  const loadingMoreRef = useRef(false)
  const loadedDocIdRef = useRef<string>('')
  const requestSeqRef = useRef(0)
  const [chunks, setChunks] = useState<SliceBlock[]>([])
  const [startOffset, setStartOffset] = useState(0)
  const [nextOffset, setNextOffset] = useState(0)
  const [total, setTotal] = useState(0)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(true)
  const [loadingMore, setLoadingMore] = useState(false)
  const [loadingPrev, setLoadingPrev] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [linkNotice, setLinkNotice] = useState<string | null>(null)
  const [pendingAnchor, setPendingAnchor] = useState<string | null>(null)
  const [pendingEvidenceSeq, setPendingEvidenceSeq] = useState<number>(0)

  const hasEvidence = Boolean(
    (quote && quote.trim()) ||
      (headingPath && headingPath.trim()) ||
      (charStart && charStart > 0) ||
      (chunkIndex && chunkIndex > 0),
  )

  const loadSlice = useCallback(
    async (offset: number, mode: 'replace' | 'append' | 'prepend', alignStart = false) => {
      if (mode === 'append') {
        if (loadingMoreRef.current) return null
        loadingMoreRef.current = true
        setLoadingMore(true)
      } else if (mode === 'prepend') {
        setLoadingPrev(true)
      } else {
        loadingMoreRef.current = false
        setLoading(true)
      }
      const reqSeq = mode === 'replace' ? ++requestSeqRef.current : requestSeqRef.current
      const targetDocId = docId
      setError(null)
      try {
        const res = await knowledgeApi.getDocumentContent(
          targetDocId,
          'markdown',
          offset,
          MD_SLICE_LIMIT,
          alignStart,
        )
        if (reqSeq !== requestSeqRef.current) return null
        if (mode === 'append') {
          if (res.text) {
            setChunks((prev) => [...prev, { offset: res.offset, text: res.text }])
          }
          setNextOffset(res.next_offset)
          setHasMore(res.has_more && res.next_offset > offset)
        } else if (mode === 'prepend') {
          const el = containerRef.current
          const prevScrollHeight = el?.scrollHeight ?? 0
          setStartOffset(res.offset)
          if (res.text) {
            setChunks((prev) => [{ offset: res.offset, text: res.text }, ...prev])
            requestAnimationFrame(() => {
              if (el) el.scrollTop += el.scrollHeight - prevScrollHeight
            })
          }
        } else {
          loadedDocIdRef.current = targetDocId
          setStartOffset(res.offset)
          setChunks(res.text ? [{ offset: res.offset, text: res.text }] : [])
          setNextOffset(res.next_offset)
          setHasMore(res.has_more)
          if (containerRef.current) containerRef.current.scrollTop = 0
        }
        setTotal(res.total)
        return res
      } catch (e) {
        if (reqSeq === requestSeqRef.current) {
          setError((e as Error).message || '读取 Markdown 内容失败')
        }
        return null
      } finally {
        if (mode === 'append') {
          loadingMoreRef.current = false
          setLoadingMore(false)
        } else if (mode === 'prepend') {
          setLoadingPrev(false)
        } else if (reqSeq === requestSeqRef.current) {
          setLoading(false)
        }
      }
    },
    [docId],
  )

  const triggerAppend = useCallback(() => {
    if (!hasMore || loading || loadingMoreRef.current) return
    void loadSlice(nextOffset, 'append', false)
  }, [hasMore, loading, nextOffset, loadSlice])

  // 底部哨兵进入视口前 420px 自动续载下一段
  useEffect(() => {
    const root = containerRef.current
    const sentinel = sentinelRef.current
    if (!root || !sentinel || !hasMore || loading) return
    if (typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          triggerAppend()
        }
      },
      { root, rootMargin: `0px 0px ${AUTO_LOAD_THRESHOLD_PX}px 0px` },
    )
    observer.observe(sentinel)
    return () => observer.disconnect()
  }, [hasMore, loading, nextOffset, triggerAppend])

  // 滚动事件兜底（快速拖动滚动条直接到底部时立即响应）
  const handleContainerScroll = useCallback(() => {
    const el = containerRef.current
    if (!el || !hasMore || loading || loadingMoreRef.current) return
    const remaining = el.scrollHeight - el.scrollTop - el.clientHeight
    if (remaining <= AUTO_LOAD_THRESHOLD_PX) {
      triggerAppend()
    }
  }, [hasMore, loading, triggerAppend])

  // 初始化与每次点击新证据/新锚点时定位到正确正文窗口
  useEffect(() => {
    let cancelled = false
    setLinkNotice(null)

    ;(async () => {
      let targetOffset = 0
      const lastHeading = (headingPath || '')
        .split('>')
        .map((s) => s.trim())
        .filter(Boolean)
        .pop()

      if (anchor) {
        setPendingAnchor(anchor)
        const res = await knowledgeApi.locateDocumentAnchor(docId, { anchor }).catch(() => null)
        if (cancelled) return
        if (res?.found && typeof res.char_offset === 'number' && res.char_offset > MD_SLICE_LIMIT / 2) {
          targetOffset = Math.max(0, res.char_offset - WINDOW_LEAD_CHARS)
        }
      } else if (hasEvidence) {
        if (typeof charStart === 'number' && charStart > 0) {
          targetOffset = charStart > WINDOW_LEAD_CHARS ? charStart - WINDOW_LEAD_CHARS : 0
        } else {
          const probe = extractQuoteProbes(quote, headingPath)[0]
          const res = await knowledgeApi
            .locateDocumentAnchor(docId, {
              chunkIndex,
              quote: probe,
              anchor: lastHeading,
            })
            .catch(() => null)
          if (cancelled) return
          if (res?.found && typeof res.char_offset === 'number') {
            targetOffset =
              res.char_offset > WINDOW_LEAD_CHARS ? res.char_offset - WINDOW_LEAD_CHARS : 0
          }
        }
      }

      if (cancelled) return
      const isSameDoc = loadedDocIdRef.current === docId
      if (!isSameDoc) {
        setChunks([])
        setStartOffset(0)
        setNextOffset(0)
        setHasMore(false)
      }
      const alreadyLoaded =
        isSameDoc &&
        chunks.length > 0 &&
        targetOffset >= startOffset &&
        targetOffset < Math.max(startOffset + 1, nextOffset - 512)

      if (!alreadyLoaded || chunks.length === 0) {
        await loadSlice(targetOffset, 'replace', targetOffset > 0)
      }
      if (!cancelled && hasEvidence && !anchor) {
        setPendingEvidenceSeq((n) => n + 1)
      }
    })()

    return () => {
      cancelled = true
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [docId, anchor, charStart, quote, headingPath, claimText, messageHint, chunkIndex, navigationSeq])

  const locateAnchor = useCallback(
    async (targetAnchor: string) => {
      const clean = targetAnchor.trim()
      if (!clean) return
      setLinkNotice(null)
      const root = containerRef.current
      if (root) {
        const hit = findDocumentAnchor(root, clean)
        if (hit) {
          applyEvidenceHighlight(root, hit)
          return
        }
      }
      if (hasMore || startOffset > 0) {
        try {
          const res = await knowledgeApi.locateDocumentAnchor(docId, { anchor: clean })
          if (res.found && typeof res.char_offset === 'number') {
            const windowStart = Math.max(0, res.char_offset - WINDOW_LEAD_CHARS)
            setPendingAnchor(clean)
            await loadSlice(windowStart, 'replace', windowStart > 0)
            return
          }
        } catch {
          // fall through
        }
      }
      setLinkNotice(`未找到锚点：${clean}`)
    },
    [docId, hasMore, startOffset, loadSlice],
  )

  // 执行锚点滚动高亮
  useEffect(() => {
    if (!pendingAnchor || loading || !chunks.length) return
    const target = pendingAnchor
    let cancelled = false
    const frame = requestAnimationFrame(() => {
      if (cancelled || !containerRef.current) return
      const hit = findDocumentAnchor(containerRef.current, target)
      if (hit) {
        setPendingAnchor(null)
        applyEvidenceHighlight(containerRef.current, hit)
      } else if (hasMore && startOffset === 0) {
        setPendingAnchor(null)
        void locateAnchor(target)
      } else {
        setPendingAnchor(null)
        setLinkNotice(`未找到锚点：${target}`)
      }
    })
    return () => {
      cancelled = true
      cancelAnimationFrame(frame)
    }
  }, [pendingAnchor, loading, chunks, hasMore, startOffset, locateAnchor])

  // 执行 AI 证据正文定位与持久化高亮
  useEffect(() => {
    if (!pendingEvidenceSeq || loading || !chunks.length) return
    let cancelled = false
    const frame = requestAnimationFrame(() => {
      if (cancelled || !containerRef.current) return
      const hit = findEvidenceBlockInDom(
        containerRef.current,
        quote,
        headingPath,
        claimText,
        messageHint,
      )
      if (hit) {
        applyEvidenceHighlight(containerRef.current, hit)
      }
    })
    return () => {
      cancelled = true
      cancelAnimationFrame(frame)
    }
  }, [pendingEvidenceSeq, loading, chunks, quote, headingPath, claimText, messageHint])

  const handleLoadPrev = async () => {
    if (startOffset <= 0 || loadingPrev) return
    const prevStart = Math.max(0, startOffset - MD_SLICE_LIMIT)
    const sliceLen = startOffset - prevStart
    setLoadingPrev(true)
    try {
      const el = containerRef.current
      const prevScrollHeight = el?.scrollHeight ?? 0
      const res = await knowledgeApi.getDocumentContent(docId, 'markdown', prevStart, sliceLen, false)
      setStartOffset(res.offset)
      if (res.text) {
        setChunks((prev) => [{ offset: res.offset, text: res.text }, ...prev])
        requestAnimationFrame(() => {
          if (el) el.scrollTop += el.scrollHeight - prevScrollHeight
        })
      }
    } catch (e) {
      setError((e as Error).message || '加载上一段失败')
    } finally {
      setLoadingPrev(false)
    }
  }

  if (loading) {
    return (
      <div className="flex h-56 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在加载并定位正文…
      </div>
    )
  }
  if (error) {
    return (
      <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
        {error}
      </div>
    )
  }

  return (
    <div
      className={cn('flex flex-col gap-2', fillHeight && 'min-h-0 flex-1')}
      data-testid="markdown-viewer"
    >
      {(startOffset > 0 || (total > 0 && hasMore)) && (
        <div
          className="flex shrink-0 flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/35 px-3 py-1.5 text-xs text-muted-foreground"
          data-testid="markdown-slice-status"
        >
          <span>
            {startOffset > 0
              ? `正文窗口：第 ${startOffset.toLocaleString()} ~ ${nextOffset.toLocaleString()} / ${total.toLocaleString()} 字符（向下滚动自动续载）`
              : `已加载 ${nextOffset.toLocaleString()} / ${total.toLocaleString()} 字符（滚到底部自动加载）`}
          </span>
          <div className="flex items-center gap-1.5">
            {loadingMore && (
              <span className="inline-flex items-center gap-1 text-primary">
                <LoaderCircle className="size-3 animate-spin" /> 续载中…
              </span>
            )}
            {startOffset > 0 && (
              <Button size="xs" variant="ghost" onClick={() => void loadSlice(0, 'replace', false)}>
                <RotateCcw className="size-3" /> 回到开头
              </Button>
            )}
          </div>
        </div>
      )}

      {linkNotice && (
        <div
          role="status"
          data-testid="markdown-link-notice"
          className="shrink-0 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-1.5 text-xs text-amber-900 dark:text-amber-200"
        >
          {linkNotice}
        </div>
      )}

      <div
        ref={containerRef}
        onScroll={handleContainerScroll}
        data-testid="markdown-scroll-container"
        className={cn(
          'ws-prose overflow-auto rounded-lg border bg-card p-5 text-sm leading-relaxed',
          fillHeight ? 'min-h-0 flex-1' : 'max-h-[62vh]',
        )}
      >
        {startOffset > 0 && (
          <div className="mb-4 flex justify-center border-b pb-3">
            <Button size="xs" variant="outline" disabled={loadingPrev} onClick={() => void handleLoadPrev()}>
              {loadingPrev ? (
                <LoaderCircle className="size-3.5 animate-spin" />
              ) : (
                <ChevronUp className="size-3.5" />
              )}
              加载上文内容（前面还有 {startOffset.toLocaleString()} 字符）
            </Button>
          </div>
        )}

        {chunks.length === 0 ? (
          <p className="text-muted-foreground">（暂无解析正文）</p>
        ) : (
          chunks.map((chunk) => (
            <KnowledgeMarkdown
              key={chunk.offset}
              content={chunk.text}
              docId={docId}
              currentPath={currentPath}
              documents={documents}
              onLocateAnchor={(a) => void locateAnchor(a)}
              onOpenDocument={onOpenDocument}
              onLinkNotice={setLinkNotice}
            />
          ))
        )}

        {hasMore && (
          <div
            ref={sentinelRef}
            data-testid="markdown-auto-load-sentinel"
            className="mt-4 flex items-center justify-center gap-2 border-t pt-4 text-xs text-muted-foreground"
          >
            {loadingMore ? (
              <>
                <LoaderCircle className="size-3.5 animate-spin text-primary" />
                <span>正在自动加载后续内容…（剩余 {Math.max(0, total - nextOffset).toLocaleString()} 字符）</span>
              </>
            ) : (
              <span>向下滚动自动加载更多（剩余 {Math.max(0, total - nextOffset).toLocaleString()} 字符）</span>
            )}
          </div>
        )}
      </div>
    </div>
  )
}

/**
 * 分段增量纯文本 / 代码 / 日志 / HTML 预览器：
 * - 后端按文件字节 seek 切片（每次 128 KB），滚到底部自动续载下一段；
 * - 支持 AI 证据高亮定位与滚动。
 */
export default function SlicedTextViewer({
  docId,
  fileExt = '',
  quote,
  navigationSeq = 0,
  fillHeight = false,
}: {
  docId: string
  fileExt?: string
  quote?: string | null
  navigationSeq?: number
  fillHeight?: boolean
}) {
  const isHtml = fileExt === 'html' || fileExt === 'htm'
  const [htmlRendered, setHtmlRendered] = useState(isHtml)
  const [chunks, setChunks] = useState<string[]>([])
  const [nextOffset, setNextOffset] = useState(0)
  const [total, setTotal] = useState(0)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(true)
  const [loadingMore, setLoadingMore] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const markRef = useRef<HTMLElement | null>(null)
  const scrollContainerRef = useRef<HTMLDivElement | null>(null)
  const sentinelRef = useRef<HTMLDivElement | null>(null)
  const loadingMoreRef = useRef(false)
  const requestSeqRef = useRef(0)

  useEffect(() => {
    setHtmlRendered(isHtml)
  }, [isHtml, docId])

  const loadSlice = useCallback(
    async (offset: number, append: boolean) => {
      if (append) {
        if (loadingMoreRef.current) return
        loadingMoreRef.current = true
        setLoadingMore(true)
      } else {
        loadingMoreRef.current = false
        setLoading(true)
      }
      const reqSeq = append ? requestSeqRef.current : ++requestSeqRef.current
      setError(null)
      try {
        const res = await knowledgeApi.getDocumentContent(docId, 'raw', offset, RAW_SLICE_LIMIT)
        if (reqSeq !== requestSeqRef.current) return
        setChunks((prev) => (append ? [...prev, res.text] : [res.text]))
        setNextOffset(res.next_offset)
        setTotal(res.total)
        setHasMore(res.has_more && res.next_offset > offset)
        if (!append && scrollContainerRef.current) scrollContainerRef.current.scrollTop = 0
      } catch (e) {
        if (reqSeq === requestSeqRef.current) {
          setError((e as Error).message || '读取文件原文失败')
        }
      } finally {
        if (append) {
          loadingMoreRef.current = false
          setLoadingMore(false)
        } else if (reqSeq === requestSeqRef.current) {
          setLoading(false)
        }
      }
    },
    [docId],
  )

  useEffect(() => {
    void loadSlice(0, false)
  }, [loadSlice])

  const triggerAppend = useCallback(() => {
    if (!hasMore || loading || loadingMoreRef.current) return
    void loadSlice(nextOffset, true)
  }, [hasMore, loading, nextOffset, loadSlice])

  useEffect(() => {
    if (isHtml && htmlRendered) return
    const root = scrollContainerRef.current
    const sentinel = sentinelRef.current
    if (!root || !sentinel || !hasMore || loading) return
    if (typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          triggerAppend()
        }
      },
      { root, rootMargin: `0px 0px ${AUTO_LOAD_THRESHOLD_PX}px 0px` },
    )
    observer.observe(sentinel)
    return () => observer.disconnect()
  }, [isHtml, htmlRendered, hasMore, loading, nextOffset, triggerAppend])

  const handleScroll = useCallback(() => {
    const el = scrollContainerRef.current
    if (!el || !hasMore || loading || loadingMoreRef.current) return
    if (el.scrollHeight - el.scrollTop - el.clientHeight <= AUTO_LOAD_THRESHOLD_PX) {
      triggerAppend()
    }
  }, [hasMore, loading, triggerAppend])

  const joined = useMemo(() => chunks.join(''), [chunks])
  const highlightRange = useMemo(() => {
    if (!quote?.trim() || !joined) return null
    const probes = extractQuoteProbes(quote)
    for (const p of probes) {
      const r = findQuoteRange(joined, p)
      if (r) return r
    }
    return null
  }, [joined, quote])

  useEffect(() => {
    if (!highlightRange) return
    const frame = requestAnimationFrame(() => {
      markRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    })
    return () => cancelAnimationFrame(frame)
  }, [highlightRange, navigationSeq])

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(joined)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1500)
    } catch {
      // ignore
    }
  }

  if (loading) {
    return (
      <div className="flex h-56 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在分段读取原文…
      </div>
    )
  }
  if (error) {
    return (
      <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
        {error}
      </div>
    )
  }

  return (
    <div
      className={cn('flex flex-col gap-2', fillHeight && 'min-h-0 flex-1')}
      data-testid="text-viewer"
    >
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/35 px-3 py-1.5 text-xs text-muted-foreground">
        <span>
          已加载 {formatFileSize(nextOffset)} / {formatFileSize(total)}
          {hasMore ? '（滚到底部自动续载）' : ''}
        </span>
        <div className="flex items-center gap-1.5">
          {loadingMore && (
            <span className="inline-flex items-center gap-1 text-primary">
              <LoaderCircle className="size-3 animate-spin" /> 续载中…
            </span>
          )}
          {isHtml && (
            <Button size="xs" variant="outline" onClick={() => setHtmlRendered((v) => !v)}>
              {htmlRendered ? <Code2 className="size-3.5" /> : <Eye className="size-3.5" />}
              {htmlRendered ? '查看源码' : '网页预览'}
            </Button>
          )}
          <Button size="xs" variant="ghost" onClick={() => void handleCopy()}>
            {copied ? <Check className="size-3.5 text-emerald-600" /> : <Copy className="size-3.5" />}
            {copied ? '已复制' : '复制'}
          </Button>
          {isHtml && htmlRendered && hasMore && (
            <Button
              size="xs"
              variant="outline"
              disabled={loadingMore}
              onClick={() => void loadSlice(nextOffset, true)}
            >
              继续加载 (+128 KB)
            </Button>
          )}
        </div>
      </div>

      {isHtml && htmlRendered ? (
        <iframe
          title="HTML 安全预览"
          sandbox=""
          srcDoc={joined}
          className={cn('w-full rounded-lg border bg-white', fillHeight ? 'min-h-0 flex-1' : 'h-[62vh]')}
        />
      ) : (
        <div
          ref={scrollContainerRef}
          onScroll={handleScroll}
          data-testid="text-scroll-container"
          className={cn(
            'overflow-auto rounded-lg border bg-muted/30',
            fillHeight ? 'min-h-0 flex-1' : 'max-h-[62vh]',
          )}
        >
          {highlightRange ? (
            <pre className="m-0 px-4 py-2 font-mono text-xs leading-relaxed break-words whitespace-pre-wrap">
              {joined.slice(0, highlightRange.start)}
              <mark
                ref={markRef}
                className="kb-evidence-hit rounded bg-amber-200/85 px-0.5 text-foreground ring-1 ring-amber-400 dark:bg-amber-800/60"
              >
                {joined.slice(highlightRange.start, highlightRange.end)}
              </mark>
              {joined.slice(highlightRange.end)}
            </pre>
          ) : (
            chunks.map((chunk, idx) => (
              <pre
                key={idx}
                className="m-0 px-4 py-2 font-mono text-xs leading-relaxed break-words whitespace-pre-wrap"
              >
                {chunk}
              </pre>
            ))
          )}
          {hasMore && (
            <div
              ref={sentinelRef}
              data-testid="text-auto-load-sentinel"
              className="flex items-center justify-center gap-2 border-t bg-card/80 p-3 text-xs text-muted-foreground"
            >
              {loadingMore ? (
                <>
                  <LoaderCircle className="size-3.5 animate-spin text-primary" />
                  <span>正在自动加载后续内容…（剩余 {formatFileSize(Math.max(0, total - nextOffset))}）</span>
                </>
              ) : (
                <span>向下滚动自动加载更多（剩余 {formatFileSize(Math.max(0, total - nextOffset))}）</span>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  )
}
