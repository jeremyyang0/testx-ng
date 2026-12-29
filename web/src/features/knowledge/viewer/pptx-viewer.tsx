import { useEffect, useRef, useState } from 'react'
import { Download, LoaderCircle } from 'lucide-react'
import { cn } from '@/lib/utils'
import { extractQuoteProbes, findByQuote } from '../locator'
import { SlicedMarkdownViewer } from './text-viewer'

interface SlideItem {
  index: number
  text: string
}

const SLIDE_PAGE_SIZE = 20

/** 解析 PPTX 压缩包内 ppt/slides/slideN.xml 的幻灯片文本（支持分页展示，避免百页演示文稿卡顿）。 */
async function extractPptxSlides(buf: ArrayBuffer): Promise<SlideItem[]> {
  const { default: JSZip } = await import('jszip')
  const zip = await JSZip.loadAsync(buf)
  const slideEntries: Array<{ num: number; name: string }> = []
  zip.forEach((relativePath) => {
    const m = /^ppt\/slides\/slide(\d+)\.xml$/i.exec(relativePath)
    if (m) slideEntries.push({ num: Number(m[1]), name: relativePath })
  })
  slideEntries.sort((a, b) => a.num - b.num)
  const parser = new DOMParser()
  const slides: SlideItem[] = []
  for (const entry of slideEntries) {
    const xmlStr = await zip.file(entry.name)?.async('string')
    if (!xmlStr) continue
    const doc = parser.parseFromString(xmlStr, 'application/xml')
    const paragraphs: string[] = []
    const pNodes = Array.from(doc.getElementsByTagName('*')).filter((el) => (el.localName || el.tagName) === 'p')
    for (const p of pNodes) {
      const texts = Array.from(p.getElementsByTagName('*'))
        .filter((el) => (el.localName || el.tagName) === 't')
        .map((el) => el.textContent || '')
        .join('')
        .trim()
      if (texts) paragraphs.push(texts)
    }
    slides.push({ index: entry.num, text: paragraphs.join('\n') || '（此页仅包含图形或无文字）' })
  }
  return slides
}

export default function PptxViewer({
  docId,
  url,
  fileName,
  fileExt,
  quote,
  navigationSeq = 0,
  fillHeight = false,
}: {
  docId: string
  url: string
  fileName: string
  fileExt: string
  quote?: string | null
  navigationSeq?: number
  fillHeight?: boolean
}) {
  const containerRef = useRef<HTMLDivElement | null>(null)
  const sentinelRef = useRef<HTMLDivElement | null>(null)
  const [slides, setSlides] = useState<SlideItem[] | null>(null)
  const [visibleCount, setVisibleCount] = useState(SLIDE_PAGE_SIZE)
  const [hitSlide, setHitSlide] = useState<number | null>(null)
  const [loading, setLoading] = useState(true)
  const [fallbackMd, setFallbackMd] = useState(false)

  useEffect(() => {
    if (fileExt !== 'pptx' && fileExt !== 'pptm') {
      setFallbackMd(true)
      setLoading(false)
      return
    }
    let cancelled = false
    const controller = new AbortController()
    setLoading(true)
    setFallbackMd(false)
    setVisibleCount(SLIDE_PAGE_SIZE)

    ;(async () => {
      try {
        const resp = await fetch(url, { signal: controller.signal })
        if (!resp.ok) throw new Error(`下载 PPTX 失败 (${resp.status})`)
        const buf = await resp.arrayBuffer()
        if (cancelled) return
        const parsed = await extractPptxSlides(buf)
        if (cancelled) return
        if (!parsed.length) setFallbackMd(true)
        else setSlides(parsed)
      } catch (e) {
        if (!cancelled && (e as Error).name !== 'AbortError') {
          setFallbackMd(true)
        }
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()

    return () => {
      cancelled = true
      controller.abort()
    }
  }, [url, fileExt])

  useEffect(() => {
    if (!slides?.length || !quote?.trim()) {
      setHitSlide(null)
      return
    }
    const probes = extractQuoteProbes(quote)
    const candidates = slides.map((s) => ({ index: s.index, textContent: s.text }))
    let found: { index: number } | null = null
    for (const p of probes) {
      found = findByQuote(candidates, p)
      if (found) break
    }
    if (!found) return
    setHitSlide(found.index)
    if (found.index > visibleCount) {
      setVisibleCount(Math.min(slides.length, found.index + 5))
    }
    const targetIdx = found.index
    requestAnimationFrame(() => {
      containerRef.current
        ?.querySelector<HTMLElement>(`[data-slide-idx="${targetIdx}"]`)
        ?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    })
  }, [slides, quote, navigationSeq, visibleCount])

  const hasMoreSlides = Boolean(!loading && slides && visibleCount < slides.length)

  useEffect(() => {
    const root = containerRef.current
    const sentinel = sentinelRef.current
    if (!root || !sentinel || !hasMoreSlides || !slides) return
    if (typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisibleCount((n) => Math.min(slides.length, n + SLIDE_PAGE_SIZE))
        }
      },
      { root, rootMargin: '0px 0px 360px 0px' },
    )
    observer.observe(sentinel)
    return () => observer.disconnect()
  }, [hasMoreSlides, slides, visibleCount])

  if (loading) {
    return (
      <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在解析幻灯片…
      </div>
    )
  }

  if (fallbackMd || !slides) {
    if (!docId) {
      return (
        <div className="flex flex-col items-center justify-center gap-3 rounded-lg border bg-muted/25 p-8 text-center text-sm text-muted-foreground">
          <p>暂无法在线解析该演示文稿内容，请下载原件查看。</p>
          <a
            href={url}
            download={fileName}
            className="inline-flex items-center gap-1.5 rounded-md border bg-background px-3 py-1.5 text-xs font-medium text-foreground shadow-xs hover:bg-muted"
          >
            <Download className="size-3.5" /> 下载 {fileName}
          </a>
        </div>
      )
    }
    return (
      <SlicedMarkdownViewer
        docId={docId}
        quote={quote}
        navigationSeq={navigationSeq}
        fillHeight={fillHeight}
      />
    )
  }

  const visibleSlides = slides.slice(0, visibleCount)

  return (
    <div
      className={cn('flex flex-col gap-2.5', fillHeight && 'min-h-0 flex-1')}
      data-testid="pptx-viewer"
    >
      <div className="flex shrink-0 items-center justify-between rounded-lg border bg-muted/40 px-3 py-1.5 text-xs text-muted-foreground">
        <span>
          幻灯片文本视图（共 {slides.length} 张，当前展示 {visibleSlides.length} 张）
        </span>
        <a
          href={url}
          download={fileName}
          className="inline-flex items-center gap-1 rounded px-2 py-0.5 text-foreground hover:bg-muted"
        >
          <Download className="size-3.5" /> 下载原件
        </a>
      </div>

      <div
        ref={containerRef}
        className={cn(
          'space-y-3 overflow-auto rounded-lg border bg-muted/25 p-4',
          fillHeight ? 'min-h-0 flex-1' : 'max-h-[62vh]',
        )}
      >
        {visibleSlides.map((slide) => (
          <section
            key={slide.index}
            data-slide-idx={slide.index}
            className={cn(
              'rounded-lg border bg-card p-4 shadow-xs',
              hitSlide === slide.index && 'kb-evidence-hit ring-2 ring-amber-400',
            )}
          >
            <p className="mb-2 font-mono text-[11px] font-medium text-muted-foreground">
              第 {slide.index} 张
            </p>
            <p className="text-sm leading-relaxed whitespace-pre-wrap">{slide.text}</p>
          </section>
        ))}

        {visibleCount < slides.length && (
          <div
            ref={sentinelRef}
            className="flex items-center justify-center py-3 text-xs text-muted-foreground"
          >
            向下滚动自动加载更多幻灯片（剩余 {slides.length - visibleCount} 张）
          </div>
        )}
      </div>
    </div>
  )
}
