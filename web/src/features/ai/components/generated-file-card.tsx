import { useState } from 'react'
import {
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Download,
  FileCode2,
  FileSpreadsheet,
  FileText,
  Loader2,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { authBlobUrl } from '../api'
import type { GeneratedFileCardPayload } from '../types'

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B'
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

function pickFileIcon(ext: string) {
  const e = ext.toLowerCase()
  if (e === 'csv' || e === 'tsv') return FileSpreadsheet
  if (
    ['patch', 'diff', 'py', 'rs', 'ts', 'tsx', 'js', 'jsx', 'sh', 'ps1', 'bat', 'json', 'yaml', 'yml', 'sql', 'xml', 'html', 'css', 'go', 'java', 'c', 'cpp'].includes(e)
  ) {
    return FileCode2
  }
  return FileText
}

function renderDiffPreview(text: string) {
  const lines = text.split('\n')
  return (
    <pre className="max-h-80 overflow-auto rounded-md bg-muted/60 p-2.5 font-mono text-[11px] leading-relaxed">
      {lines.map((line, i) => {
        const cls =
          line.startsWith('+++') || line.startsWith('---')
            ? 'font-semibold text-foreground/85'
            : line.startsWith('@@')
              ? 'text-sky-600 dark:text-sky-400'
              : line.startsWith('+')
                ? 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                : line.startsWith('-')
                  ? 'bg-rose-500/12 text-rose-700 dark:text-rose-300'
                  : 'text-foreground/80'
        return (
          <div key={i} className={cn('whitespace-pre px-1', cls)}>
            {line || ' '}
          </div>
        )
      })}
    </pre>
  )
}

export function GeneratedFileCard({
  file,
  publicMode = false,
}: {
  file: GeneratedFileCardPayload
  publicMode?: boolean
}) {
  const [expanded, setExpanded] = useState(false)
  const [fullContent, setFullContent] = useState<string | null>(null)
  const [loadingFull, setLoadingFull] = useState(false)
  const [downloading, setDownloading] = useState(false)
  const [copied, setCopied] = useState(false)

  const ext = (file.extension || file.filename.split('.').pop() || 'txt').toLowerCase()
  const Icon = pickFileIcon(ext)
  const isDiff = ext === 'patch' || ext === 'diff'
  const contentUrl = file.content_url || `/api/v1/ai/workspace/attachments/${encodeURIComponent(file.attachment_id)}/content`
  const downloadUrl = file.download_url || `${contentUrl}?download=1`

  const resolveUrl = (url: string) => (publicMode ? url : authBlobUrl(url))

  const fetchFullText = async (): Promise<string> => {
    if (fullContent !== null) return fullContent
    if (!file.preview_truncated && typeof file.preview === 'string') {
      return file.preview
    }
    const resp = await fetch(resolveUrl(contentUrl))
    if (!resp.ok) {
      throw new Error(`加载文件内容失败 (HTTP ${resp.status})`)
    }
    const text = await resp.text()
    setFullContent(text)
    return text
  }

  const handleLoadFull = async () => {
    if (loadingFull) return
    setLoadingFull(true)
    try {
      await fetchFullText()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载完整内容失败')
    } finally {
      setLoadingFull(false)
    }
  }

  const handleCopy = async () => {
    try {
      const text = await fetchFullText()
      await copyTextToClipboard(text)
      setCopied(true)
      toast.success(`已复制 ${file.filename}`)
      window.setTimeout(() => setCopied(false), 1800)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '复制失败')
    }
  }

  const handleDownload = async () => {
    if (downloading) return
    setDownloading(true)
    try {
      const resp = await fetch(resolveUrl(downloadUrl))
      if (!resp.ok) {
        throw new Error(resp.status === 404 ? '文件已过期或不存在' : `下载失败 (HTTP ${resp.status})`)
      }
      const blob = await resp.blob()
      const objectUrl = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = objectUrl
      a.download = file.filename
      document.body.appendChild(a)
      a.click()
      a.remove()
      URL.revokeObjectURL(objectUrl)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '下载文件失败')
    } finally {
      setDownloading(false)
    }
  }

  const displayPreview = fullContent ?? file.preview ?? ''

  return (
    <Card className="overflow-hidden border-border/80 bg-card/90 shadow-none">
      <CardHeader className="flex flex-row items-center justify-between gap-2.5 space-y-0 px-3 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          <div className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-muted/50 text-primary">
            <Icon className="size-4" />
          </div>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate font-mono text-xs font-semibold text-foreground" title={file.filename}>
                {file.filename}
              </span>
              <Badge variant="secondary" className="h-4 px-1.5 text-[10px] uppercase">
                {ext}
              </Badge>
              <span className="text-[11px] text-muted-foreground">
                {formatBytes(file.size_bytes)}
                {file.line_count > 0 ? ` · ${file.line_count} 行` : ''}
              </span>
            </div>
            {file.description ? (
              <p className="mt-0.5 truncate text-[11px] text-muted-foreground" title={file.description}>
                {file.description}
              </p>
            ) : null}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 gap-1 px-2 text-xs text-muted-foreground hover:text-foreground"
            onClick={() => setExpanded((v) => !v)}
          >
            {expanded ? <ChevronUp className="size-3.5" /> : <ChevronDown className="size-3.5" />}
            <span>{expanded ? '收起' : '预览'}</span>
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 gap-1 px-2 text-xs text-muted-foreground hover:text-foreground"
            onClick={() => void handleCopy()}
            title="复制全文"
          >
            {copied ? <Check className="size-3.5 text-emerald-500" /> : <Copy className="size-3.5" />}
            <span>{copied ? '已复制' : '复制'}</span>
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-7 gap-1 px-2.5 text-xs"
            disabled={downloading}
            onClick={() => void handleDownload()}
          >
            {downloading ? <Loader2 className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
            <span>下载</span>
          </Button>
        </div>
      </CardHeader>
      {expanded && (
        <CardContent className="border-t px-3 py-2.5">
          {isDiff ? (
            renderDiffPreview(displayPreview)
          ) : (
            <pre className="max-h-80 overflow-auto whitespace-pre rounded-md bg-muted/60 p-2.5 font-mono text-[11px] leading-relaxed text-foreground/85">
              {displayPreview}
            </pre>
          )}
          {file.preview_truncated && fullContent === null && (
            <div className="mt-2 flex items-center justify-between text-[11px] text-muted-foreground">
              <span>仅展示前部预览（完整文件共 {file.line_count} 行）</span>
              <Button
                type="button"
                variant="link"
                size="sm"
                className="h-auto p-0 text-[11px]"
                disabled={loadingFull}
                onClick={() => void handleLoadFull()}
              >
                {loadingFull ? '加载中…' : '加载完整预览'}
              </Button>
            </div>
          )}
        </CardContent>
      )}
    </Card>
  )
}
