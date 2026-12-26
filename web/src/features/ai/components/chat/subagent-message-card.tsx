import { useContext, useRef, useState } from 'react'
import { Bot, ChevronDown, ChevronRight, ExternalLink } from 'lucide-react'
import { cn } from '@/lib/utils'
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
 * AGY 风格子 Agent 异步回传消息卡片（`Message from <Role> v`）：
 * - 默认折叠为清爽的顶部预览 + 底部渐隐遮罩，点击标题或预览区即可展开完整 Markdown 报告；
 * - 悬停/右侧提供一键跳转该子 Agent 完整对话标签页的快捷入口。
 */
export function SubagentMessageCard({
  payload,
  onOpenSubagent,
  onLinkClick,
}: {
  payload: SubagentMessagePayload
  onOpenSubagent?: (toolCallId: string) => void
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
  const isLong = rawBody.length > 220 || rawBody.split('\n').length > 4 || Boolean(title && rawBody.length > 100)

  const toggle = () => {
    if (rootRef.current) hold(rootRef.current)
    setExpanded((v) => !v)
  }

  return (
    <div
      ref={rootRef}
      data-testid="subagent-message-card"
      data-subagent-id={payload.tool_call_id || payload.subagent_id}
      className="group/smsg min-w-0 max-w-full py-1"
    >
      {/* AGY 风格静默页眉：Message from <Role> v */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          onClick={toggle}
          aria-expanded={expanded}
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
          {expanded ? (
            <ChevronDown aria-hidden="true" className="size-3.5 shrink-0 opacity-70" />
          ) : (
            <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 opacity-70" />
          )}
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

      {/* 内容区：折叠时呈顶部预览 + 底部平滑渐隐，展开后展示完整 Markdown */}
      <div
        className={cn(
          'relative mt-2 min-w-0 max-w-full text-[14px] font-normal leading-[1.68] text-foreground [overflow-wrap:anywhere]',
          !expanded && isLong && 'max-h-36 cursor-pointer overflow-hidden',
        )}
        onClick={!expanded && isLong ? toggle : undefined}
        title={!expanded && isLong ? '点击展开完整汇报' : undefined}
      >
        {title && (
          <h3 className="mb-2 text-[15.5px] font-semibold leading-[1.4] tracking-[-0.01em] text-foreground">
            {title}
          </h3>
        )}
        {rawBody && <MarkdownMessage content={rawBody} onLinkClick={onLinkClick} />}
        {!expanded && isLong && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-x-0 bottom-0 h-14 bg-gradient-to-t from-background via-background/80 to-transparent"
          />
        )}
      </div>
    </div>
  )
}
