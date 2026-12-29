import { useContext, useRef, useState } from 'react'
import { Bot, ChevronDown, ChevronRight, ExternalLink } from 'lucide-react'
import { cn } from '@/lib/utils'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import type { FileViewerTarget } from '../../file-viewer-utils'
import type { SubagentMessagePayload } from '../../types'
import { MarkdownMessage, ScrollHoldContext } from '../message-parts'

const STATUS_BADGE: Record<string, { label: string; className: string }> = {
  progress: {
    label: '阶段进展',
    className: 'border-sky-500/30 bg-sky-500/10 text-sky-600 dark:text-sky-400',
  },
  blocked: {
    label: '需要协助',
    className: 'border-amber-500/35 bg-amber-500/10 text-amber-700 dark:text-amber-300',
  },
  failed: {
    label: '执行失败',
    className: 'border-destructive/30 bg-destructive/10 text-destructive',
  },
  aborted: {
    label: '已中止',
    className: 'border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300',
  },
}

/**
 * 子 Agent 异步回传消息卡片（`来自 <Role> 的消息 >`）：
 * - 默认完全折叠为单行标题，不占用主对话空间；
 * - 用户点击后在固定高度的可滚动容器内展开完整 Markdown 汇报（支持证据角标点击跳原文）；
 * - 悬停/右侧提供一键跳转该子 Agent 完整对话标签页的快捷入口。
 */
export function SubagentMessageCard({
  payload,
  evidences,
  onEvidenceClick,
  onOpenSubagent,
  onOpenFile,
  defaultWorkDir,
  onLinkClick,
}: {
  payload: SubagentMessagePayload
  evidences?: Record<string, KbEvidenceItem>
  onEvidenceClick?: (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => void
  onOpenSubagent?: (toolCallId: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  defaultWorkDir?: string | null
  onLinkClick?: (href: string) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const hold = useContext(ScrollHoldContext)
  const rootRef = useRef<HTMLDivElement>(null)

  const rawBody = (payload.message || '').trim()
  const title = (payload.title || '').trim()
  const roleLabel = (payload.role || '子 Agent').trim()
  const modeLabel = payload.mode === 'full' ? '全权限' : payload.mode === 'readonly' ? '只读' : ''
  const statusMeta = payload.status ? STATUS_BADGE[payload.status] : undefined
  const hasContent = Boolean(title || rawBody)

  const toggle = () => {
    if (!hasContent) return
    if (rootRef.current) hold(rootRef.current)
    setExpanded((v) => !v)
  }

  return (
    <div
      ref={rootRef}
      data-testid="subagent-message-card"
      data-subagent-id={payload.tool_call_id || payload.subagent_id}
      className="group/smsg min-w-0 max-w-full py-0.5"
    >
      {/* 静默页眉：默认收起不展示正文，点击展开固定高度内容块 */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          onClick={toggle}
          aria-expanded={expanded}
          title={title ? `${title}（点击${expanded ? '收起' : '查看'}消息）` : undefined}
          className="inline-flex min-w-0 max-w-full cursor-pointer items-center gap-1.5 rounded-sm py-0.5 text-left text-[13px] font-normal text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span className="min-w-0 truncate">
            来自 {roleLabel}
            {modeLabel ? ` (${modeLabel})` : ''} 的消息
          </span>
          {statusMeta && (
            <span
              className={cn(
                'shrink-0 rounded-full border px-1.5 py-0 text-[10.5px] leading-[1.45]',
                statusMeta.className,
              )}
            >
              {statusMeta.label}
            </span>
          )}
          {hasContent &&
            (expanded ? (
              <ChevronDown aria-hidden="true" className="size-3.5 shrink-0 opacity-70" />
            ) : (
              <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 opacity-70" />
            ))}
        </button>

        {payload.tool_call_id && onOpenSubagent && (
          <button
            type="button"
            onClick={() => onOpenSubagent(payload.tool_call_id)}
            title={`在右侧打开 ${roleLabel} 的完整对话`}
            className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] text-muted-foreground/80 opacity-0 transition-all hover:bg-muted hover:text-foreground focus-visible:opacity-100 group-hover/smsg:opacity-100"
          >
            <Bot className="size-3 shrink-0" />
            <span>查看子对话</span>
            <ExternalLink className="size-2.5 shrink-0 opacity-70" />
          </button>
        )}
      </div>

      {/* 仅在用户点击展开后，在固定高度可滚动容器内渲染子 Agent 汇报 */}
      {expanded && hasContent && (
        <div
          data-testid="subagent-message-body"
          className="mt-2 h-72 min-w-0 max-w-full overflow-y-auto rounded-lg border border-border/75 bg-muted/25 px-3.5 py-3 text-[13.5px] font-normal leading-[1.65] text-foreground [overflow-wrap:anywhere]"
        >
          {title && (
            <h3 className="mb-2 text-[14.5px] font-semibold leading-[1.4] tracking-[-0.01em] text-foreground">
              {title}
            </h3>
          )}
          {rawBody && (
            <MarkdownMessage
              content={rawBody}
              evidences={evidences}
              onEvidenceClick={onEvidenceClick}
              onLinkClick={onLinkClick}
              onOpenFile={onOpenFile}
              defaultWorkDir={defaultWorkDir}
            />
          )}
        </div>
      )}
    </div>
  )
}
