import { useState } from 'react'
import { Download, Loader2 } from 'lucide-react'
import { toast } from 'sonner'
import { FileIcon } from '@/features/knowledge/file-icon'
import { cn } from '@/lib/utils'
import { authBlobUrl } from '../api'
import {
  formatFileSizeShort,
  makeAttachmentFileTarget,
  type FileViewerTarget,
} from '../file-viewer-utils'
import type { GeneratedFileCardPayload, UserMessageAttachment } from '../types'

interface CompactFilePillProps {
  filename: string
  sizeBytes?: number
  description?: string
  downloadUrl: string
  publicMode?: boolean
  active?: boolean
  onOpen?: () => void
  testId?: string
}

/**
 * 紧凑型文件附件标签（图标 + 文件名 + 悬停一键下载），对齐上传附件风格。
 * 点击标签主体在右侧多标签 File Viewer 中打开预览。
 */
export function CompactFileAttachmentPill({
  filename,
  sizeBytes,
  description,
  downloadUrl,
  publicMode = false,
  active = false,
  onOpen,
  testId = 'generated-file-pill',
}: CompactFilePillProps) {
  const [downloading, setDownloading] = useState(false)
  const sizeLabel = formatFileSizeShort(sizeBytes)
  const resolvedDownloadUrl = publicMode ? downloadUrl : authBlobUrl(downloadUrl)

  const handleDownload = async (e: React.MouseEvent) => {
    e.stopPropagation()
    if (downloading) return
    setDownloading(true)
    try {
      const resp = await fetch(resolvedDownloadUrl)
      if (!resp.ok) {
        throw new Error(resp.status === 404 ? '文件已过期或不存在' : `下载失败 (HTTP ${resp.status})`)
      }
      const blob = await resp.blob()
      const objectUrl = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = objectUrl
      a.download = filename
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

  const tip = [filename, sizeLabel, description, onOpen ? '点击在右侧预览' : '']
    .filter(Boolean)
    .join(' · ')

  return (
    <div
      data-testid={testId}
      data-active={active ? 'true' : undefined}
      className={cn(
        'group/filepill inline-flex max-w-full items-center rounded-lg border text-[12.5px] transition-colors',
        active
          ? 'border-primary/45 bg-primary/[0.08] text-foreground shadow-2xs'
          : 'border-border/80 bg-muted/40 text-foreground/90 hover:border-primary/35 hover:bg-muted/75',
      )}
    >
      <button
        type="button"
        title={tip}
        onClick={onOpen}
        disabled={!onOpen}
        className={cn(
          'inline-flex min-w-0 items-center gap-1.5 py-1.5 pl-2.5 pr-1.5 text-left',
          onOpen ? 'cursor-pointer' : 'cursor-default',
        )}
      >
        <FileIcon fileName={filename} className="size-4 shrink-0" />
        <span className="max-w-52 truncate font-medium text-foreground">{filename}</span>
        {sizeLabel && (
          <span className="shrink-0 font-mono text-[10.5px] tabular-nums text-muted-foreground/75">
            {sizeLabel}
          </span>
        )}
      </button>
      <button
        type="button"
        title={`下载 ${filename}`}
        aria-label={`下载 ${filename}`}
        disabled={downloading}
        onClick={(e) => void handleDownload(e)}
        className="mr-1 inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground/75 transition-colors hover:bg-background/80 hover:text-foreground"
      >
        {downloading ? <Loader2 className="size-3 animate-spin" /> : <Download className="size-3" />}
      </button>
    </div>
  )
}

export function GeneratedFileCard({
  file,
  publicMode = false,
  active = false,
  onOpenFile,
}: {
  file: GeneratedFileCardPayload
  publicMode?: boolean
  active?: boolean
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
}) {
  const target = makeAttachmentFileTarget(file, { publicMode })
  return (
    <CompactFileAttachmentPill
      filename={file.filename}
      sizeBytes={file.size_bytes}
      description={file.description}
      downloadUrl={target.downloadUrl || ''}
      publicMode={publicMode}
      active={active}
      onOpen={onOpenFile ? () => onOpenFile(target) : undefined}
      testId="generated-file-pill"
    />
  )
}

export function UserAttachmentPill({
  attachment,
  publicMode = false,
  active = false,
  onOpenFile,
}: {
  attachment: UserMessageAttachment
  publicMode?: boolean
  active?: boolean
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
}) {
  const target = makeAttachmentFileTarget(attachment, { publicMode })
  return (
    <CompactFileAttachmentPill
      filename={attachment.filename}
      sizeBytes={attachment.size_bytes}
      downloadUrl={target.downloadUrl || ''}
      publicMode={publicMode}
      active={active}
      onOpen={onOpenFile ? () => onOpenFile(target) : undefined}
      testId="user-attachment-pill"
    />
  )
}
