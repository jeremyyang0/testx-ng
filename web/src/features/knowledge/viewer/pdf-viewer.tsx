import { useCallback, useEffect, useRef, useState } from 'react'
import { ChevronLeft, ChevronRight, LoaderCircle, ZoomIn, ZoomOut } from 'lucide-react'
import * as pdfjs from 'pdfjs-dist'
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from 'pdfjs-dist'
import PdfWorker from 'pdfjs-dist/build/pdf.worker.min.mjs?worker'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'

// 复用单一打包内置 Web Worker（Vite ?worker 输出 .js，兼容离线与任意代理）
if (typeof window !== 'undefined' && !pdfjs.GlobalWorkerOptions.workerPort) {
  pdfjs.GlobalWorkerOptions.workerPort = new PdfWorker()
}

interface PageBox {
  width: number
  height: number
}

function PdfPageSlot({
  pdfDoc,
  pageNumber,
  scale,
  defaultBox,
  rootEl,
  onVisible,
}: {
  pdfDoc: PDFDocumentProxy
  pageNumber: number
  scale: number
  defaultBox: PageBox
  rootEl: HTMLDivElement | null
  onVisible?: (page: number) => void
}) {
  const holderRef = useRef<HTMLDivElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const [nearViewport, setNearViewport] = useState(pageNumber <= 2)
  const [box, setBox] = useState<PageBox>(defaultBox)
  const [rendering, setRendering] = useState(false)

  useEffect(() => {
    const el = holderRef.current
    if (!el || typeof IntersectionObserver === 'undefined') {
      setNearViewport(true)
      return
    }
    const renderObserver = new IntersectionObserver(
      (entries) => {
        const hit = entries.some((e) => e.isIntersecting)
        setNearViewport(hit)
      },
      { root: rootEl, rootMargin: '500px 0px' },
    )
    renderObserver.observe(el)

    const activeObserver = onVisible
      ? new IntersectionObserver(
          (entries) => {
            if (entries.some((e) => e.isIntersecting)) {
              onVisible(pageNumber)
            }
          },
          { root: rootEl, threshold: 0.5 },
        )
      : null
    activeObserver?.observe(el)

    return () => {
      renderObserver.disconnect()
      activeObserver?.disconnect()
    }
  }, [rootEl, pageNumber, onVisible])

  useEffect(() => {
    const canvas = canvasRef.current
    if (!nearViewport) {
      // 离开可视区较远时释放 GPU 显存，500 页大 PDF 依然流畅低内存
      if (canvas && (canvas.width > 0 || canvas.height > 0)) {
        canvas.width = 0
        canvas.height = 0
      }
      return
    }

    let cancelled = false
    let renderTask: RenderTask | null = null
    setRendering(true)

    ;(async () => {
      try {
        const page = await pdfDoc.getPage(pageNumber)
        if (cancelled) return
        const baseViewport = page.getViewport({ scale: 1 })
        setBox({ width: baseViewport.width, height: baseViewport.height })

        const targetCanvas = canvasRef.current
        if (!targetCanvas) return
        const dpr = Math.min(window.devicePixelRatio || 1, 2)
        const viewport = page.getViewport({ scale: scale * dpr })
        const ctx = targetCanvas.getContext('2d')
        if (!ctx) return

        targetCanvas.width = Math.floor(viewport.width)
        targetCanvas.height = Math.floor(viewport.height)
        targetCanvas.style.width = `${Math.floor(baseViewport.width * scale)}px`
        targetCanvas.style.height = `${Math.floor(baseViewport.height * scale)}px`

        renderTask = page.render({ canvasContext: ctx, viewport, canvas: targetCanvas })
        await renderTask.promise
      } catch {
        // 忽略快速缩放/滚动触发的取消异常
      } finally {
        if (!cancelled) setRendering(false)
      }
    })()

    return () => {
      cancelled = true
      try {
        renderTask?.cancel()
      } catch {
        // ignore
      }
    }
  }, [pdfDoc, pageNumber, scale, nearViewport])

  const displayW = Math.max(200, Math.floor(box.width * scale))
  const displayH = Math.max(260, Math.floor(box.height * scale))

  return (
    <div
      ref={holderRef}
      data-pdf-page={pageNumber}
      className="relative mx-auto flex items-center justify-center rounded-md bg-white shadow-sm ring-1 ring-border/70"
      style={{ width: displayW, height: displayH }}
    >
      <canvas ref={canvasRef} className={cn('block rounded-md', !nearViewport && 'hidden')} />
      {(!nearViewport || rendering) && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-xs text-muted-foreground">
          {rendering ? (
            <span className="inline-flex items-center gap-1.5 rounded bg-background/85 px-2.5 py-1 shadow-xs">
              <LoaderCircle className="size-3.5 animate-spin" /> 第 {pageNumber} 页
            </span>
          ) : (
            <span>第 {pageNumber} 页</span>
          )}
        </div>
      )}
    </div>
  )
}

/**
 * 零卡顿大 PDF 流式预览器：
 * - 基于 HTTP Range (206 Partial Content) 按需拉取字节块（disableAutoFetch），大文件首屏毫秒级打开；
 * - 仅读取第 1 页获取默认尺寸，绝不预遍历全部页面；
 * - 结合 IntersectionObserver 仅渲染视口及邻近页，远离视口自动释放 Canvas 显存。
 */
export default function PdfViewer({
  url,
  initialPage,
  navigationSeq = 0,
  fillHeight = false,
}: {
  url: string
  initialPage?: number | null
  navigationSeq?: number
  fillHeight?: boolean
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const [pdfDoc, setPdfDoc] = useState<PDFDocumentProxy | null>(null)
  const [numPages, setNumPages] = useState(0)
  const [defaultBox, setDefaultBox] = useState<PageBox>({ width: 595, height: 842 })
  const [currentPage, setCurrentPage] = useState(initialPage && initialPage > 0 ? initialPage : 1)
  const [pageInput, setPageInput] = useState(String(initialPage && initialPage > 0 ? initialPage : 1))
  const [scale, setScale] = useState(1.15)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)

  const jumpToPage = useCallback((target: number) => {
    const clamped = Math.max(1, Math.min(numPages || 1, target))
    setCurrentPage(clamped)
    setPageInput(String(clamped))
    const el = scrollRef.current?.querySelector<HTMLElement>(`[data-pdf-page="${clamped}"]`)
    if (el) el.scrollIntoView({ behavior: 'auto', block: 'start' })
  }, [numPages])

  useEffect(() => {
    let cancelled = false
    let loadingTask: PDFDocumentLoadingTask | null = null

    setLoading(true)
    setError(null)
    setPdfDoc(null)

    ;(async () => {
      try {
        loadingTask = pdfjs.getDocument({
          url,
          disableAutoFetch: true,
          disableStream: false,
          rangeChunkSize: 65536,
        })
        const doc = await loadingTask.promise
        if (cancelled) {
          void loadingTask.destroy()
          return
        }
        // 仅读取第 1 页用于初始化默认宽高估算，不预遍历全部页
        try {
          const p1 = await doc.getPage(1)
          if (!cancelled) {
            const vp = p1.getViewport({ scale: 1 })
            setDefaultBox({ width: vp.width, height: vp.height })
          }
        } catch {
          // 保留默认 A4 比例
        }
        if (cancelled) return
        setPdfDoc(doc)
        setNumPages(doc.numPages)
        const target = initialPage && initialPage >= 1 && initialPage <= doc.numPages ? initialPage : 1
        setCurrentPage(target)
        setPageInput(String(target))
        if (target > 1) {
          requestAnimationFrame(() => {
            const el = scrollRef.current?.querySelector<HTMLElement>(`[data-pdf-page="${target}"]`)
            el?.scrollIntoView({ behavior: 'auto', block: 'start' })
          })
        }
      } catch (e) {
        if (!cancelled) setError((e as Error).message || '加载 PDF 失败')
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()

    return () => {
      cancelled = true
      if (loadingTask) void loadingTask.destroy()
    }
  }, [url, initialPage])

  const handleVisible = useCallback((page: number) => {
    setCurrentPage(page)
    setPageInput(String(page))
  }, [])

  // 同一 PDF 文档中点击指向不同页码的证据时，直接滚动跳转至目标页
  useEffect(() => {
    if (!pdfDoc || !initialPage || initialPage < 1 || initialPage > numPages) return
    jumpToPage(initialPage)
  }, [pdfDoc, initialPage, numPages, navigationSeq, jumpToPage])

  if (loading) {
    return (
      <div className="flex h-96 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在流式打开 PDF…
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
  if (!pdfDoc || numPages <= 0) {
    return <p className="py-12 text-center text-sm text-muted-foreground">未检测到可渲染的 PDF 页面。</p>
  }

  return (
    <div
      className={cn('flex flex-col gap-2.5', fillHeight && 'min-h-0 flex-1')}
      data-testid="pdf-viewer"
    >
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/40 px-3 py-1.5 text-xs">
        <div className="flex items-center gap-1.5">
          <Button
            variant="outline"
            size="xs"
            disabled={currentPage <= 1}
            onClick={() => jumpToPage(currentPage - 1)}
            aria-label="上一页"
          >
            <ChevronLeft className="size-3.5" />
          </Button>
          <form
            className="flex items-center gap-1"
            onSubmit={(e) => {
              e.preventDefault()
              const n = Number.parseInt(pageInput, 10)
              if (Number.isFinite(n)) jumpToPage(n)
            }}
          >
            <Input
              value={pageInput}
              onChange={(e) => setPageInput(e.target.value)}
              className="h-6 w-12 px-1.5 text-center font-mono text-xs tabular-nums"
              aria-label="页码"
            />
            <span className="font-mono text-muted-foreground tabular-nums">/ {numPages} 页</span>
          </form>
          <Button
            variant="outline"
            size="xs"
            disabled={currentPage >= numPages}
            onClick={() => jumpToPage(currentPage + 1)}
            aria-label="下一页"
          >
            <ChevronRight className="size-3.5" />
          </Button>
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            variant="outline"
            size="xs"
            onClick={() => setScale((s) => Math.max(0.6, +(s - 0.15).toFixed(2)))}
            aria-label="缩小"
          >
            <ZoomOut className="size-3.5" />
          </Button>
          <span className="w-12 text-center font-mono tabular-nums">{Math.round(scale * 100)}%</span>
          <Button
            variant="outline"
            size="xs"
            onClick={() => setScale((s) => Math.min(2.4, +(s + 0.15).toFixed(2)))}
            aria-label="放大"
          >
            <ZoomIn className="size-3.5" />
          </Button>
        </div>
      </div>

      <div
        ref={scrollRef}
        className={cn(
          'flex flex-col gap-4 overflow-auto rounded-lg border bg-muted/30 p-4',
          fillHeight ? 'min-h-0 flex-1' : 'h-[62vh]',
        )}
      >
        {Array.from({ length: numPages }, (_, idx) => (
          <PdfPageSlot
            key={idx + 1}
            pdfDoc={pdfDoc}
            pageNumber={idx + 1}
            scale={scale}
            defaultBox={defaultBox}
            rootEl={scrollRef.current}
            onVisible={handleVisible}
          />
        ))}
      </div>
    </div>
  )
}
