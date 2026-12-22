import { useCallback, useEffect, useRef, useState } from 'react'
import { Download, Maximize2, Minimize2, X, ZoomIn, ZoomOut } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { cn } from '@/lib/utils'

const ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2, 2.5, 3] as const

export interface ImageLightboxDialogProps {
  open: boolean
  src: string
  title?: string
  subtitle?: string
  downloadName?: string
  testId?: string
  onOpenChange: (open: boolean) => void
}

/**
 * 近全屏可缩放图片预览灯箱（对话截图/用户上传图片 & 知识库 Markdown 插图共用）：
 * - 默认按近全屏窗口（94vw × 90vh）自适应展示，大幅提升宽屏截图清晰度；
 * - 支持一键切换「1:1 原图」/「适应窗口」、50%~300% 多档缩放、点击图片切换原图与下载原图；
 * - 支持快捷键：`+`/`-` 缩放、`0` 适应窗口、`1` 切换 100% 原图、`Esc` 关闭。
 */
export function ImageLightboxDialog({
  open,
  src,
  title,
  subtitle,
  downloadName,
  testId = 'image-lightbox-dialog',
  onOpenChange,
}: ImageLightboxDialogProps) {
  const [mode, setMode] = useState<'fit' | 'zoom'>('fit')
  const [scale, setScale] = useState<number>(1)
  const [naturalSize, setNaturalSize] = useState<{ w: number; h: number } | null>(null)
  const canvasRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    if (open) {
      setMode('fit')
      setScale(1)
      setNaturalSize(null)
    }
  }, [open, src])

  const estimateFitScale = useCallback(() => {
    if (!naturalSize || !canvasRef.current) return 1
    const rect = canvasRef.current.getBoundingClientRect()
    if (rect.width <= 0 || rect.height <= 0) return 1
    const availW = Math.max(120, rect.width - 32)
    const availH = Math.max(120, rect.height - 32)
    return Math.min(1, availW / naturalSize.w, availH / naturalSize.h)
  }, [naturalSize])

  const handleZoomIn = useCallback(() => {
    setMode('zoom')
    setScale((prev) => {
      const base = mode === 'fit' ? estimateFitScale() : prev
      const next = ZOOM_STEPS.find((s) => s > base + 0.04)
      return next ?? ZOOM_STEPS[ZOOM_STEPS.length - 1]
    })
  }, [estimateFitScale, mode])

  const handleZoomOut = useCallback(() => {
    setMode('zoom')
    setScale((prev) => {
      const base = mode === 'fit' ? estimateFitScale() : prev
      const reversed = [...ZOOM_STEPS].reverse()
      const next = reversed.find((s) => s < base - 0.04)
      return next ?? ZOOM_STEPS[0]
    })
  }, [estimateFitScale, mode])

  const handleResetFit = useCallback(() => {
    setMode('fit')
    setScale(1)
  }, [])

  const handleToggleActual = useCallback(() => {
    if (mode === 'fit') {
      setMode('zoom')
      setScale(1)
    } else {
      setMode('fit')
      setScale(1)
    }
  }, [mode])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return
      if (e.key === '+' || e.key === '=') {
        e.preventDefault()
        handleZoomIn()
      } else if (e.key === '-') {
        e.preventDefault()
        handleZoomOut()
      } else if (e.key === '0') {
        e.preventDefault()
        handleResetFit()
      } else if (e.key === '1') {
        e.preventDefault()
        handleToggleActual()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [open, handleResetFit, handleToggleActual, handleZoomIn, handleZoomOut])

  const displayTitle = title?.trim() || '图片预览'
  const dimText = naturalSize ? `${naturalSize.w} × ${naturalSize.h}` : ''
  const displaySubtitle = [subtitle?.trim(), dimText].filter(Boolean).join(' · ')
  const canZoomIn = mode === 'fit' || scale < ZOOM_STEPS[ZOOM_STEPS.length - 1]
  const canZoomOut = mode === 'fit' || scale > ZOOM_STEPS[0]
  const scaledWidth = mode === 'zoom' && naturalSize ? Math.round(naturalSize.w * scale) : undefined
  const scaledHeight = mode === 'zoom' && naturalSize ? Math.round(naturalSize.h * scale) : undefined

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        data-testid={testId}
        className="flex h-[90vh] max-h-[90vh] w-[94vw] max-w-[94vw] flex-col gap-0 overflow-hidden p-0 sm:max-w-[94vw]"
      >
        <DialogHeader className="flex shrink-0 flex-row items-center justify-between gap-3 border-b bg-background/95 px-4 py-2.5 text-left">
          <div className="min-w-0 flex-1">
            <DialogTitle className="truncate text-sm font-medium">{displayTitle}</DialogTitle>
            <DialogDescription className={cn('truncate text-xs', !displaySubtitle && 'sr-only')}>
              {displaySubtitle || '图片原图预览'}
            </DialogDescription>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-8"
              title="缩小 (-)"
              aria-label="缩小"
              disabled={!canZoomOut}
              data-testid="lightbox-zoom-out"
              onClick={handleZoomOut}
            >
              <ZoomOut className="size-4" />
            </Button>
            <button
              type="button"
              title={mode === 'fit' ? '点击切换到 100% 原图' : '点击恢复适应窗口'}
              data-testid="lightbox-zoom-label"
              onClick={handleToggleActual}
              className="inline-flex h-8 min-w-[4.25rem] items-center justify-center rounded-md border bg-muted/40 px-2 text-xs font-medium tabular-nums text-foreground transition-colors hover:bg-muted"
            >
              {mode === 'fit' ? '适应窗口' : `${Math.round(scale * 100)}%`}
            </button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-8"
              title="放大 (+)"
              aria-label="放大"
              disabled={!canZoomIn}
              data-testid="lightbox-zoom-in"
              onClick={handleZoomIn}
            >
              <ZoomIn className="size-4" />
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="ml-1 hidden h-8 gap-1.5 px-2.5 text-xs sm:inline-flex"
              data-testid="lightbox-toggle-actual"
              onClick={handleToggleActual}
            >
              {mode === 'fit' ? (
                <>
                  <Maximize2 className="size-3.5" />
                  1:1 原图
                </>
              ) : (
                <>
                  <Minimize2 className="size-3.5" />
                  适应窗口
                </>
              )}
            </Button>
            {src && (
              <a
                href={src}
                download={downloadName || displayTitle}
                className="ml-1 inline-flex h-8 shrink-0 items-center gap-1.5 rounded-md border px-2.5 text-xs font-medium transition-colors hover:bg-muted"
              >
                <Download className="size-3.5" />
                <span className="hidden sm:inline">下载原图</span>
              </a>
            )}
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="ml-1 size-8"
              title="关闭 (Esc)"
              aria-label="关闭预览"
              data-testid="lightbox-close"
              onClick={() => onOpenChange(false)}
            >
              <X className="size-4" />
            </Button>
          </div>
        </DialogHeader>

        <div
          ref={canvasRef}
          data-testid="lightbox-canvas"
          className="min-h-0 flex-1 overflow-auto bg-muted/35 dark:bg-zinc-950/85"
        >
          {src && (
            <div
              className={cn(
                'flex items-center justify-center p-3 sm:p-4',
                mode === 'fit' ? 'h-full w-full' : 'min-h-full min-w-full w-max',
              )}
            >
              <img
                src={src}
                alt={displayTitle}
                data-testid="lightbox-image"
                onLoad={(e) => {
                  const img = e.currentTarget
                  if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                    setNaturalSize({ w: img.naturalWidth, h: img.naturalHeight })
                  }
                }}
                onClick={handleToggleActual}
                title={mode === 'fit' ? '点击查看 100% 原图' : '点击恢复适应窗口'}
                style={
                  mode === 'zoom' && scaledWidth && scaledHeight
                    ? { width: `${scaledWidth}px`, height: `${scaledHeight}px` }
                    : undefined
                }
                className={cn(
                  'select-none rounded-md bg-background/60 shadow-md transition-opacity',
                  mode === 'fit'
                    ? 'max-h-full max-w-full cursor-zoom-in object-contain'
                    : 'max-w-none shrink-0 cursor-zoom-out',
                )}
              />
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
