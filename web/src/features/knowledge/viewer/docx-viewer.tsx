import { useEffect, useRef, useState } from 'react'
import { AlertTriangle, FileText, LoaderCircle } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import { formatFileSize } from '../api'
import { applyEvidenceHighlight, extractQuoteProbes, findByQuote } from '../locator'
import { SlicedMarkdownViewer } from './text-viewer'

const LARGE_DOCX_BYTES = 6 * 1024 * 1024

/**
 * DOCX 原格式渲染器：
 * - 延迟到弹窗首帧渲染后再执行 docx-preview，避免点击打开时主线程卡死；
 * - 支持 AI 证据段落/表格行高亮与平滑定位；
 * - 超过 6 MB 的大型 Word 默认优先以毫秒级分段 Markdown 预览展示，用户可一键切换原排版渲染。
 */
export default function DocxViewer({
  docId,
  url,
  fileSize = 0,
  quote,
  headingPath,
  charStart,
  chunkIndex,
  navigationSeq = 0,
  fillHeight = false,
}: {
  docId: string
  url: string
  fileSize?: number
  quote?: string | null
  headingPath?: string | null
  charStart?: number | null
  chunkIndex?: number | null
  navigationSeq?: number
  fillHeight?: boolean
}) {
  const isLarge = fileSize > LARGE_DOCX_BYTES
  const [forceOriginal, setForceOriginal] = useState(!isLarge)
  const containerRef = useRef<HTMLDivElement | null>(null)
  const [loading, setLoading] = useState(!isLarge)
  const [rendered, setRendered] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    setForceOriginal(!isLarge)
    setRendered(false)
    setError(null)
  }, [url, isLarge])

  useEffect(() => {
    if (!forceOriginal) return
    let cancelled = false
    const controller = new AbortController()
    setLoading(true)
    setRendered(false)
    setError(null)

    const rafId = requestAnimationFrame(() => {
      const timerId = window.setTimeout(async () => {
        if (cancelled) return
        try {
          const resp = await fetch(url, { signal: controller.signal })
          if (!resp.ok) throw new Error(`下载 DOCX 失败 (${resp.status})`)
          const buf = await resp.arrayBuffer()
          if (cancelled) return
          const docx = await import('docx-preview')
          if (cancelled || !containerRef.current) return
          containerRef.current.innerHTML = ''
          await docx.renderAsync(buf, containerRef.current, undefined, {
            className: 'docx',
            inWrapper: true,
            breakPages: false,
            ignoreLastRenderedPageBreak: true,
            renderHeaders: false,
            renderFooters: false,
            renderFootnotes: false,
            renderEndnotes: false,
            ignoreWidth: false,
            ignoreHeight: true,
          })
          if (!cancelled) setRendered(true)
        } catch (e) {
          if (!cancelled && (e as Error).name !== 'AbortError') {
            setError((e as Error).message || '渲染 DOCX 失败')
          }
        } finally {
          if (!cancelled) setLoading(false)
        }
      }, 0)
      return () => window.clearTimeout(timerId)
    })

    const containerEl = containerRef.current
    return () => {
      cancelled = true
      cancelAnimationFrame(rafId)
      controller.abort()
      if (containerEl) containerEl.innerHTML = ''
    }
  }, [url, forceOriginal])

  // 渲染完成后按证据引用文本高亮并滚动到对应段落/表格行
  useEffect(() => {
    const root = containerRef.current
    if (!rendered || !root || (!quote && !headingPath)) return
    const blocks = Array.from(
      root.querySelectorAll<HTMLElement>('section.docx > article > p, section.docx > article > table, p, tr'),
    )
    const probes = extractQuoteProbes(quote, headingPath)
    let hit: HTMLElement | null = null
    for (const p of probes) {
      hit = findByQuote(blocks, p)
      if (hit) break
    }
    if (hit) applyEvidenceHighlight(root, hit)
  }, [rendered, quote, headingPath, navigationSeq])

  if (!forceOriginal) {
    return (
      <div
        className={cn('flex flex-col gap-3', fillHeight && 'min-h-0 flex-1')}
        data-testid="docx-large-guard"
      >
        <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-500/8 px-3.5 py-2 text-xs text-amber-900 dark:text-amber-200">
          <div className="flex items-center gap-2">
            <AlertTriangle className="size-4 shrink-0" />
            <span>
              该 Word 文件体积较大（{formatFileSize(fileSize)}），已自动切换为极速分段阅读模式以防页面卡顿。
            </span>
          </div>
          <Button size="xs" variant="outline" onClick={() => setForceOriginal(true)}>
            <FileText className="size-3.5" /> 切换 Word 原排版渲染
          </Button>
        </div>
        <SlicedMarkdownViewer
          docId={docId}
          quote={quote}
          headingPath={headingPath}
          charStart={charStart}
          chunkIndex={chunkIndex}
          navigationSeq={navigationSeq}
          fillHeight={fillHeight}
        />
      </div>
    )
  }

  return (
    <div
      className={cn('relative flex flex-col', fillHeight && 'min-h-0 flex-1')}
      data-testid="docx-viewer"
    >
      {loading && (
        <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
          <LoaderCircle className="size-4 animate-spin" /> 正在渲染 Word 文档…
        </div>
      )}
      {error && (
        <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
          {error}
        </div>
      )}
      <div
        ref={containerRef}
        className={cn(
          'overflow-auto rounded-lg border bg-white p-2 text-black',
          fillHeight ? 'min-h-0 flex-1' : 'max-h-[64vh]',
          loading && 'hidden',
        )}
      />
    </div>
  )
}
