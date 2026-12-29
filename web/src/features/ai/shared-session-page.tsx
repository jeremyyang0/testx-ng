import { useCallback, useMemo, useRef, useState } from 'react'
import { useParams } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import {
  Camera,
  Check,
  Clock,
  Copy,
  Download,
  Folder,
  Globe,
  Link2Off,
  LoaderCircle,
  Monitor,
  ShieldCheck,
  User,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { Button } from '@/components/ui/button'
import { Card, CardHeader } from '@/components/ui/card'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Message, MessageContent } from '@/components/ui/message'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { AiMarkIcon } from '@/shared/ai-icons'
import { ImageLightboxDialog } from '@/shared/image-lightbox'
import { aiApi } from './api'
import {
  CompactionSummaryCard,
  buildRenderedBlocks,
  type RenderedBlock,
} from './components/chat-surface'
import { workDirLabel } from './components/chat/composer-target-bar'
import { SubagentGroupCard } from './components/chat/subagent-group'
import { SubagentMessageCard } from './components/chat/subagent-message-card'
import { WorkspaceRightSplitPane } from './components/chat/subagent-side-pane'
import { useSplitPane } from './components/chat/use-split-pane'
import { UserMessageContextTags } from './components/context-mention-picker'
import { DataViewCard } from './components/data-view-card'
import { GeneratedFileCard, UserAttachmentPill } from './components/generated-file-card'
import { MessageActions } from './components/message-actions'
import {
  ActivityGroup,
  MarkdownMessage,
  ScrollHoldContext,
  SkillLoadedMarker,
  TurnStatus,
} from './components/message-parts'
import type { ActionCardPayload, GeneratedFileCardPayload, SubagentRunRecord } from './types'

const COLLAPSE_HOLD_MS = 320

const ACTION_STATUS_LABEL: Record<string, string> = {
  pending: '待确认',
  executing: '执行中',
  confirmed: '已确认执行',
  partial: '部分成功',
  failed: '执行失败',
  cancelled: '已取消',
  expired: '已过期',
}

function formatSharedTime(iso?: string | null): string {
  if (!iso) return ''
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ''
  return d.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  })
}

function ReadonlyActionSummaryCard({ card }: { card: ActionCardPayload }) {
  const statusText = card.auto_executed
    ? 'Bypass 自动执行'
    : ACTION_STATUS_LABEL[card.audit.status] || card.audit.status || '审批操作'
  return (
    <Card className="border-border/80 bg-card/85 shadow-none">
      <CardHeader className="flex flex-row items-center justify-between gap-2 space-y-0 px-3.5 py-2.5">
        <div className="flex min-w-0 items-center gap-2">
          <ShieldCheck className="size-4 shrink-0 text-primary" />
          <div className="min-w-0">
            <div className="truncate text-xs font-medium text-foreground">
              {card.audit.title || card.audit.command_id}
            </div>
            {card.audit.command_id && (
              <div className="truncate font-mono text-[11px] text-muted-foreground">
                {card.audit.command_id}
              </div>
            )}
          </div>
        </div>
        <Badge variant="secondary" className="shrink-0 text-[11px]">
          {statusText}
        </Badge>
      </CardHeader>
    </Card>
  )
}

export default function SharedAiSessionPage() {
  const { token } = useParams()
  const shareToken = (token || '').trim()
  const scrollRef = useRef<HTMLDivElement>(null)
  const holdFrame = useRef(0)
  const [copiedLink, setCopiedLink] = useState(false)
  const [previewImg, setPreviewImg] = useState<{ url: string; title: string } | null>(null)
  const split = useSplitPane(shareToken || null)

  const shareQuery = useQuery({
    queryKey: ['ai-public-share', shareToken],
    queryFn: () => aiApi.getPublicShare(shareToken),
    enabled: Boolean(shareToken),
    retry: false,
  })

  const holdScroll = useCallback((trigger: HTMLElement) => {
    const viewport = scrollRef.current
    if (!viewport) return
    const top = trigger.getBoundingClientRect().top
    const until = performance.now() + COLLAPSE_HOLD_MS
    cancelAnimationFrame(holdFrame.current)
    const pin = () => {
      const drift = trigger.getBoundingClientRect().top - top
      if (Math.abs(drift) > 0.5) viewport.scrollTop += drift
      if (performance.now() < until) holdFrame.current = requestAnimationFrame(pin)
    }
    holdFrame.current = requestAnimationFrame(pin)
  }, [])

  const data = shareQuery.data
  const blocks: RenderedBlock[] = useMemo(() => {
    if (!data) return []
    return buildRenderedBlocks(
      data.messages || [],
      {
        running: false,
        optimisticUser: null,
        blocks: [],
        actions: [],
      },
      {
        audits: [],
        cards: data.cards || [],
      },
      {
        subagentRuns: data.subagent_runs,
      },
    )
  }, [data])

  const displayRows = useMemo(() => {
    const out: Array<
      RenderedBlock | { kind: 'generated_file_group'; id: string; files: GeneratedFileCardPayload[] }
    > = []
    for (const blk of blocks) {
      if (blk.kind === 'generated_file') {
        const prev = out[out.length - 1]
        if (prev && prev.kind === 'generated_file_group') {
          prev.files.push(blk.file)
        } else {
          out.push({ kind: 'generated_file_group', id: blk.id, files: [blk.file] })
        }
      } else {
        out.push(blk)
      }
    }
    return out
  }, [blocks])

  const subagentRunsById = useMemo(() => {
    const map: Record<string, SubagentRunRecord> = { ...(data?.subagent_runs || {}) }
    for (const blk of blocks) {
      if (blk.kind === 'subagent_group') {
        for (const r of blk.runs) {
          map[r.tool_call_id] = r
        }
      }
    }
    return map
  }, [blocks, data?.subagent_runs])

  const handleCopyCurrentLink = async () => {
    try {
      await copyTextToClipboard(window.location.href)
      setCopiedLink(true)
      toast.success('已复制分享链接')
      window.setTimeout(() => setCopiedLink(false), 1800)
    } catch {
      toast.error('复制失败，请手动复制浏览器地址栏')
    }
  }

  const handleExport = () => {
    if (!data?.export_url) return
    const a = document.createElement('a')
    a.href = data.export_url
    a.download = `${data.session.title || 'session'}.md`
    document.body.appendChild(a)
    a.click()
    a.remove()
  }

  if (shareQuery.isLoading) {
    return (
      <div className="flex min-h-screen items-center justify-center gap-2 bg-background text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" />
        <span>正在加载分享对话…</span>
      </div>
    )
  }

  if (shareQuery.isError || !data) {
    const msg = shareQuery.error instanceof Error ? shareQuery.error.message : '分享链接不存在或已被取消分享'
    return (
      <div className="flex min-h-screen items-center justify-center bg-background p-6">
        <Empty className="max-w-md border">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Link2Off className="size-5" />
            </EmptyMedia>
            <EmptyTitle>无法访问该分享对话</EmptyTitle>
            <EmptyDescription>{msg}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </div>
    )
  }

  const meta = data.session

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-background" data-testid="shared-ai-session-page">
      <header className="flex h-14 shrink-0 items-center justify-between gap-3 border-b bg-background/95 px-4 backdrop-blur sm:px-6">
        <div className="flex min-w-0 items-center gap-3">
          <div className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-muted/40">
            <AiMarkIcon className="size-4" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <h1 className="truncate text-sm font-semibold text-foreground">{meta.title || 'AI 对话分享'}</h1>
              <Badge variant="secondary" className="hidden shrink-0 gap-1 text-[10px] sm:inline-flex">
                <Globe className="size-3" />
                公开分享 · 只读
              </Badge>
              {meta.target_machine_code && (
                <Badge
                  variant="outline"
                  title={
                    meta.target_work_dir
                      ? `目标机器：${meta.target_machine_code}\n工作目录：${meta.target_work_dir}`
                      : `目标机器：${meta.target_machine_code}`
                  }
                  className="hidden max-w-56 shrink-0 gap-1 rounded-full text-[10px] font-normal sm:inline-flex"
                >
                  <Monitor className="size-3 shrink-0 text-muted-foreground" />
                  <span className="truncate font-mono">{meta.target_machine_code}</span>
                  {meta.target_work_dir && (
                    <>
                      <span className="text-muted-foreground/50">/</span>
                      <Folder className="size-3 shrink-0 text-muted-foreground" />
                      <span className="truncate">{workDirLabel(meta.target_work_dir)}</span>
                    </>
                  )}
                </Badge>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-[11px] text-muted-foreground">
              {meta.username && (
                <span className="inline-flex items-center gap-1">
                  <User className="size-3" />
                  {meta.username}
                </span>
              )}
              <span>
                {meta.agent_name || '小测'}
                {meta.model_name ? ` · ${meta.model_name}` : ''}
              </span>
              {(meta.shared_at || meta.updated_at) && (
                <span className="hidden items-center gap-1 sm:inline-flex">
                  <Clock className="size-3" />
                  {formatSharedTime(meta.shared_at || meta.updated_at)}
                </span>
              )}
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8 gap-1.5 px-2.5 text-xs"
            onClick={() => void handleCopyCurrentLink()}
          >
            {copiedLink ? <Check className="size-3.5 text-emerald-500" /> : <Copy className="size-3.5" />}
            <span>{copiedLink ? '已复制' : '复制链接'}</span>
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8 gap-1.5 px-2.5 text-xs"
            onClick={handleExport}
          >
            <Download className="size-3.5" />
            <span className="hidden sm:inline">导出 Markdown</span>
          </Button>
        </div>
      </header>

      <div
        ref={split.splitContainerRef}
        className={cn(
          'relative flex min-h-0 flex-1 overflow-hidden',
          split.draggingSplit && 'select-none',
        )}
      >
        <div ref={scrollRef} className="ws-chat min-h-0 flex-1 overflow-y-auto px-4 py-6 sm:px-6">
          <ScrollHoldContext.Provider value={holdScroll}>
            <div className="mx-auto flex w-full max-w-3xl flex-col gap-5 pb-12">
            {blocks.length === 0 ? (
              <Empty className="border-0 py-16">
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <AiMarkIcon />
                  </EmptyMedia>
                  <EmptyTitle>该会话暂无消息记录</EmptyTitle>
                </EmptyHeader>
              </Empty>
            ) : (
              displayRows.map((block) => {
                if (block.kind === 'action') {
                  return (
                    <div key={block.id} className="-mt-2">
                      <ReadonlyActionSummaryCard card={block.card} />
                    </div>
                  )
                }
                if (block.kind === 'data_view') {
                  return (
                    <div key={block.id} className="-mt-2">
                      <DataViewCard data={block.data} />
                    </div>
                  )
                }
                if (block.kind === 'generated_file_group') {
                  return (
                    <div key={block.id} className="-mt-2 flex flex-wrap items-center gap-1.5">
                      {block.files.map((file) => (
                        <GeneratedFileCard
                          key={file.attachment_id}
                          file={file}
                          publicMode
                          active={split.activeFileId === `attachment:${file.attachment_id}`}
                          onOpenFile={split.openFile}
                        />
                      ))}
                    </div>
                  )
                }
                if (block.kind === 'generated_file') {
                  return (
                    <div key={block.id} className="-mt-2 flex flex-wrap items-center gap-1.5">
                      <GeneratedFileCard
                        file={block.file}
                        publicMode
                        active={split.activeFileId === `attachment:${block.file.attachment_id}`}
                        onOpenFile={split.openFile}
                      />
                    </div>
                  )
                }
                if (block.kind === 'screenshot') {
                  const shot = block.shot
                  const url = shot.image_url || ''
                  return (
                    <div key={block.id} className="-mt-2">
                      <div className="flex flex-wrap gap-2">
                        <button
                          type="button"
                          className="group overflow-hidden rounded-xl border bg-card p-1.5 text-left transition-shadow hover:shadow-sm"
                          onClick={() =>
                            url && setPreviewImg({ url, title: `${shot.machine_code} (${shot.width}×${shot.height})` })
                          }
                        >
                          {url ? (
                            <img src={url} alt={shot.machine_code} className="h-28 w-44 rounded-lg object-cover" />
                          ) : (
                            <div className="flex h-20 w-36 items-center justify-center gap-1 text-xs text-muted-foreground">
                              <Camera className="size-4" /> {shot.machine_code}
                            </div>
                          )}
                          <div className="mt-1 flex items-center justify-between px-0.5 text-[11px] text-muted-foreground">
                            <span className="font-medium text-foreground/85">{shot.machine_code}</span>
                            <span className="font-mono">
                              {shot.width}×{shot.height}
                            </span>
                          </div>
                        </button>
                      </div>
                    </div>
                  )
                }

                return (
                  <div
                    key={block.id}
                    className={cn(
                      (block.kind === 'activity' || block.kind === 'skill' || block.kind === 'subagent_group') &&
                        '-mt-3.5',
                    )}
                  >
                    <Message align={block.kind === 'user' ? 'end' : 'start'}>
                      <MessageContent>
                        {block.kind === 'status' ? (
                          <TurnStatus failed={Boolean(block.failed)} text={block.text} />
                        ) : block.kind === 'compaction' ? (
                          <CompactionSummaryCard text={block.text} tokensBefore={block.tokensBefore} />
                        ) : block.kind === 'skill' ? (
                          <SkillLoadedMarker skill={block.skill} />
                        ) : block.kind === 'subagent_group' ? (
                          <SubagentGroupCard
                            runs={block.runs}
                            activeSubagentId={split.activeSubagentId}
                            onSelect={split.openSubagent}
                          />
                        ) : block.kind === 'subagent_message' ? (
                          <SubagentMessageCard
                            payload={block.payload}
                            onOpenSubagent={split.openSubagent}
                          />
                        ) : block.kind === 'activity' ? (
                          <ActivityGroup
                            items={block.items}
                            pending={false}
                            startedAt={block.startedAt}
                            durationMs={block.durationMs}
                          />
                        ) : (
                          <>
                            {block.kind === 'user' && <UserMessageContextTags tags={block.contextTags} />}
                            {block.kind === 'user' && block.attachments && block.attachments.length > 0 && (
                              <div className="mb-1.5 flex flex-wrap justify-end gap-1.5">
                                {block.attachments.map((att) => (
                                  <UserAttachmentPill
                                    key={att.attachment_id}
                                    attachment={att}
                                    publicMode
                                    active={split.activeFileId === `attachment:${att.attachment_id}`}
                                    onOpenFile={split.openFile}
                                  />
                                ))}
                              </div>
                            )}
                            {block.kind === 'user' && block.images && block.images.length > 0 && (
                              <div className="mb-1.5 flex flex-wrap justify-end gap-2">
                                {block.images.map((img, idx) => {
                                  const imgTitle = img.filename || `上传图片 #${idx + 1}`
                                  return (
                                    <button
                                      key={`${block.id}-img-${img.index}-${idx}`}
                                      type="button"
                                      title="点击查看大图"
                                      onClick={() => setPreviewImg({ url: img.url, title: imgTitle })}
                                      className="group overflow-hidden rounded-xl border bg-muted/20 shadow-xs transition-all hover:border-primary/40 hover:shadow-md"
                                    >
                                      <img
                                        src={img.url}
                                        alt={imgTitle}
                                        loading="lazy"
                                        decoding="async"
                                        className="max-h-44 max-w-64 cursor-zoom-in object-contain"
                                      />
                                    </button>
                                  )
                                })}
                              </div>
                            )}
                            <Bubble
                              variant={block.kind === 'user' ? 'muted' : 'ghost'}
                              className={cn(block.kind === 'user' && '*:data-[slot=bubble-content]:rounded-2xl')}
                            >
                              <BubbleContent className="text-[14px] font-normal leading-[1.7] [overflow-wrap:anywhere]">
                                {block.kind === 'assistant' ? (
                                  <MarkdownMessage content={block.text} />
                                ) : (
                                  <div className="whitespace-pre-wrap break-words">{block.text}</div>
                                )}
                              </BubbleContent>
                            </Bubble>
                            {block.kind === 'assistant' && block.text?.trim() && (
                              <MessageActions role="assistant" text={block.text} disabled={false} />
                            )}
                          </>
                        )}
                      </MessageContent>
                    </Message>
                  </div>
                )
              })
            )}
            </div>
          </ScrollHoldContext.Provider>
        </div>

        {split.hasRightPane && (
          <>
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="调整右侧子 Agent 对话宽度"
              onPointerDown={split.startSplitResize}
              className={cn(
                'hidden w-1.5 shrink-0 cursor-col-resize items-center justify-center bg-border/60 transition-colors hover:bg-primary/40 md:flex',
                split.draggingSplit && 'bg-primary/60',
              )}
            >
              <span className="h-8 w-0.5 rounded-full bg-muted-foreground/40" />
            </div>
            <div
              className="h-full min-h-0 shrink-0 max-md:absolute max-md:inset-y-0 max-md:right-0 max-md:z-30 max-md:w-[min(92vw,42rem)] max-md:shadow-2xl"
              style={{ width: `${split.sidePaneRatio}%` }}
            >
              <WorkspaceRightSplitPane
                activePaneTab={split.activePaneTab}
                openSubagentIds={split.openSubagentIds}
                openFiles={split.openFiles}
                subagentRunsById={subagentRunsById}
                kbViewerTarget={null}
                onSelectSubagentTab={split.selectSubagentTab}
                onCloseSubagentTab={split.closeSubagent}
                onSelectFileTab={split.selectFileTab}
                onCloseFileTab={split.closeFile}
                onSelectKbTab={split.selectKbTab}
                onCloseKbTab={split.closeKbTab}
                onClosePane={split.closeRightPane}
              />
            </div>
          </>
        )}
      </div>

      <ImageLightboxDialog
        open={Boolean(previewImg)}
        src={previewImg?.url ?? ''}
        title={previewImg?.title}
        downloadName={previewImg?.title}
        testId="shared-chat-image-lightbox"
        onOpenChange={(v) => !v && setPreviewImg(null)}
      />
    </div>
  )
}
