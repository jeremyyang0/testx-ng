import { useState } from 'react'
import { ZoomIn, ZoomOut } from 'lucide-react'
import { Button } from '@/components/ui/button'

const AUDIO_EXTS = new Set(['mp3', 'wav', 'm4a', 'flac', 'ogg', 'aac'])

/** 原生 Range 流式音视频预览（零整文件 Blob 缓冲，拖动进度条秒响应）。 */
export function MediaStreamViewer({
  url,
  fileName,
  fileExt,
}: {
  url: string
  fileName: string
  fileExt: string
}) {
  const isAudio = AUDIO_EXTS.has(fileExt.toLowerCase())
  return (
    <div
      className="flex min-h-72 flex-col items-center justify-center rounded-lg border bg-muted/35 p-6"
      data-testid="media-viewer"
    >
      {isAudio ? (
        <div className="w-full max-w-xl space-y-3 text-center">
          <p className="truncate text-sm font-medium">{fileName}</p>
          <audio controls preload="metadata" className="w-full" src={url} />
        </div>
      ) : (
        <video
          controls
          playsInline
          preload="metadata"
          className="max-h-[60vh] max-w-full rounded-lg bg-black shadow-sm"
          src={url}
        >
          {fileName}
        </video>
      )}
    </div>
  )
}

/** 图片原图预览（支持缩放切换 + 展示 VLM 视觉解析描述）。 */
export function ImagePreviewViewer({
  url,
  fileName,
  vlmCaption,
}: {
  url: string
  fileName: string
  vlmCaption?: string
}) {
  const [zoomed, setZoomed] = useState(false)
  return (
    <div className="flex flex-col items-center gap-3" data-testid="image-viewer">
      <div className="flex w-full items-center justify-end">
        <Button size="xs" variant="outline" onClick={() => setZoomed((z) => !z)}>
          {zoomed ? <ZoomOut className="size-3.5" /> : <ZoomIn className="size-3.5" />}
          {zoomed ? '适应窗口' : '查看原尺寸'}
        </Button>
      </div>
      <div className="flex max-h-[58vh] w-full justify-center overflow-auto rounded-lg border bg-muted/25 p-3">
        <img
          src={url}
          alt={fileName}
          decoding="async"
          className={zoomed ? 'max-w-none rounded' : 'max-h-[54vh] max-w-full rounded object-contain'}
        />
      </div>
      {vlmCaption && (
        <div className="w-full rounded-lg border bg-muted/40 p-3 text-xs leading-relaxed">
          <div className="mb-1 font-medium text-foreground">VLM 图片解析描述</div>
          <p className="text-muted-foreground">{vlmCaption}</p>
        </div>
      )}
    </div>
  )
}
