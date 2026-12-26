import { useState } from 'react'
import { Check, ChevronDown, Copy, Minimize2 } from 'lucide-react'
import { toast } from 'sonner'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { MarkdownMessage } from '../message-parts'

export function CompactionSummaryCard({ text, tokensBefore }: { text: string; tokensBefore?: number }) {
  const [expanded, setExpanded] = useState(false)
  const [copied, setCopied] = useState(false)
  const cleanText = text.trim()

  const handleCopy = async () => {
    try {
      await copyTextToClipboard(cleanText)
      setCopied(true)
      toast.success('已复制上下文压缩摘要')
      window.setTimeout(() => setCopied(false), 1800)
    } catch {
      toast.error('复制失败')
    }
  }

  return (
    <div
      data-testid="compaction-card"
      className="my-1.5 overflow-hidden rounded-xl border border-dashed border-border/80 bg-muted/35 text-xs transition-colors"
    >
      <button
        type="button"
        data-testid="compaction-card-toggle"
        aria-expanded={expanded}
        onClick={() => setExpanded((v) => !v)}
        className="flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-left transition-colors hover:bg-muted/60"
      >
        <div className="flex min-w-0 items-center gap-1.5 font-medium text-foreground/85">
          <Minimize2 className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate">较早对话已压缩为上下文摘要</span>
          {typeof tokensBefore === 'number' && tokensBefore > 0 && (
            <span className="shrink-0 rounded-full bg-background/80 px-1.5 py-0.5 text-[10px] font-normal tabular-nums text-muted-foreground">
              压缩前约 {tokensBefore.toLocaleString()} tokens
            </span>
          )}
        </div>
        <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-normal text-muted-foreground">
          {expanded ? '收起' : '展开全文'}
          <ChevronDown className={cn('size-3.5 transition-transform duration-150', expanded && 'rotate-180')} />
        </span>
      </button>

      {!expanded ? (
        cleanText ? (
          <div
            role="button"
            tabIndex={0}
            onClick={() => setExpanded(true)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                setExpanded(true)
              }
            }}
            className="cursor-pointer px-3.5 pb-2.5 text-muted-foreground transition-colors hover:text-foreground/80"
          >
            <p className="line-clamp-3 whitespace-pre-wrap leading-relaxed">{cleanText}</p>
          </div>
        ) : null
      ) : (
        <div
          data-testid="compaction-card-content"
          className="border-t border-dashed border-border/70 bg-background/50 px-3.5 py-3"
        >
          <div className="mb-2 flex items-center justify-between gap-2">
            <span className="text-[11px] text-muted-foreground">共 {cleanText.length.toLocaleString()} 字</span>
            <button
              type="button"
              data-testid="compaction-card-copy"
              onClick={() => void handleCopy()}
              className="inline-flex items-center gap-1 rounded-md border bg-background px-2 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            >
              {copied ? <Check className="size-3 text-emerald-600" /> : <Copy className="size-3" />}
              {copied ? '已复制' : '复制摘要'}
            </button>
          </div>
          <div className="max-h-[55vh] overflow-y-auto pr-1 text-xs leading-relaxed text-foreground/90">
            <MarkdownMessage content={cleanText} />
          </div>
        </div>
      )}
    </div>
  )
}
