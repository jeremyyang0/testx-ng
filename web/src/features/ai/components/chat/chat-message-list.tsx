import { useCallback, useEffect, useMemo, useRef, type Dispatch, type SetStateAction } from 'react'
import { useNavigate } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import { Camera, LoaderCircle, Monitor } from 'lucide-react'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { Button } from '@/components/ui/button'
import { Empty, EmptyContent, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Message, MessageContent } from '@/components/ui/message'
import {
  MessageScroller,
  MessageScrollerButton,
  MessageScrollerContent,
  MessageScrollerItem,
  MessageScrollerProvider,
  MessageScrollerViewport,
  useMessageScroller,
} from '@/components/ui/message-scroller'
import { cn } from '@/lib/utils'
import { AiMarkIcon } from '@/shared/ai-icons'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import type { DocumentViewerTarget } from '@/features/knowledge/viewer-dialog'
import { authBlobUrl } from '../../api'
import { makeCodeKbFileTarget, parseCodeEvidenceRef, type FileViewerTarget } from '../../file-viewer-utils'
import type { ActionCardPayload, GeneratedFileCardPayload } from '../../types'
import { ActionApprovalCard } from '../action-approval-card'
import { UserMessageContextTags } from '../context-mention-picker'
import { DataViewCard } from '../data-view-card'
import { GeneratedFileCard, UserAttachmentPill } from '../generated-file-card'
import { MessageActions } from '../message-actions'
import {
  ActivityGroup,
  MarkdownMessage,
  ScrollHoldContext,
  SkillLoadedMarker,
  TurnStatus,
} from '../message-parts'
import { PersonalUsageHeatmap } from '../usage-heatmap'
import { CompactionSummaryCard } from './compaction-summary-card'
import type { RenderedBlock } from './render-blocks'
import { SubagentGroupCard } from './subagent-group'
import { SubagentMessageCard } from './subagent-message-card'

const COLLAPSE_HOLD_MS = 320

function FollowOnSend({ signal }: { signal: number }) {
  const { scrollToEnd } = useMessageScroller()
  useEffect(() => {
    if (signal > 0) scrollToEnd({ behavior: 'smooth' })
  }, [signal, scrollToEnd])
  return null
}

type DisplayRow =
  | RenderedBlock
  | { kind: 'generated_file_group'; id: string; files: GeneratedFileCardPayload[] }

function groupBlocksForDisplay(blocks: RenderedBlock[]): DisplayRow[] {
  const out: DisplayRow[] = []
  for (const blk of blocks) {
    if (blk.kind === 'generated_file') {
      const prev = out[out.length - 1]
      if (prev && prev.kind === 'generated_file_group') {
        prev.files.push(blk.file)
      } else {
        out.push({
          kind: 'generated_file_group',
          id: blk.id,
          files: [blk.file],
        })
      }
    } else {
      out.push(blk)
    }
  }
  return out
}

export function ChatMessageList({
  isDock,
  sessionId,
  blocks,
  running,
  clockOffsetMs = 0,
  activeSubagentId,
  activeFileId,
  targetMachineCode,
  targetWorkDir,
  archived,
  detailLoading,
  sendTick,
  streamError,
  evidencesMap,
  setLiveActions,
  onPreviewImg,
  onOpenKnowledgePreview,
  onOpenSubagent,
  onOpenMachine,
  onOpenFile,
  onSendPrompt,
  onRewind,
  onFork,
}: {
  isDock: boolean
  sessionId: string | null
  blocks: RenderedBlock[]
  running: boolean
  clockOffsetMs?: number
  activeSubagentId?: string | null
  activeFileId?: string | null
  targetMachineCode?: string | null
  targetWorkDir?: string | null
  archived: boolean
  detailLoading: boolean
  sendTick: number
  streamError: string | null
  evidencesMap: Record<string, KbEvidenceItem>
  setLiveActions: Dispatch<SetStateAction<ActionCardPayload[]>>
  onPreviewImg: (img: { url: string; title: string }) => void
  onOpenKnowledgePreview: (next: Omit<DocumentViewerTarget, 'navigationSeq'>) => void
  onOpenSubagent?: (toolCallId: string) => void
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  onSendPrompt: (text: string) => void
  onRewind: (entryId: string, originalText: string) => Promise<void>
  onFork: (entryId: string) => Promise<void>
}) {
  const navigate = useNavigate()
  const qc = useQueryClient()
  const viewportRef = useRef<HTMLDivElement>(null)
  const holdFrame = useRef(0)

  const holdScroll = useCallback((trigger: HTMLElement) => {
    const viewport = viewportRef.current
    if (!viewport) return
    viewport.dispatchEvent(new WheelEvent('wheel', { bubbles: true, deltaY: 0 }))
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
  useEffect(() => () => cancelAnimationFrame(holdFrame.current), [])

  const handleEvidenceClick = useCallback(
    (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => {
      const codeParsed = parseCodeEvidenceRef(ev.ref)
      if ((codeParsed || ev.doc_id.startsWith('code:')) && onOpenFile) {
        onOpenFile(
          makeCodeKbFileTarget({
            kbId: codeParsed?.kbId || ev.kb_id,
            kbName: ev.kb_name,
            path: codeParsed?.path || ev.relative_path || ev.file_name,
            filename: ev.file_name,
            lineStart: codeParsed?.lineStart ?? (ev.chunk_index > 0 ? ev.chunk_index : undefined),
            lineEnd: codeParsed?.lineEnd ?? (ev.page_no && ev.page_no > 0 ? ev.page_no : undefined),
          }),
        )
        return
      }
      onOpenKnowledgePreview({
        docId: ev.doc_id,
        chunkIndex: ev.chunk_index,
        pageNo: ev.page_no,
        charStart: ev.char_start,
        charEnd: ev.char_end,
        quote: ev.snippet,
        headingPath: ev.heading_path,
        claimText: ctx?.claimText,
        messageHint: ctx?.messageHint,
        evidenceRef: ev.ref,
        initialTab: 'preview',
        title: ev.file_name,
      })
    },
    [onOpenKnowledgePreview, onOpenFile],
  )

  const displayRows = useMemo(() => groupBlocksForDisplay(blocks), [blocks])

  const renderMarkdownBlock = (blockText: string, streaming?: boolean) => (
    <MarkdownMessage
      content={blockText}
      streaming={streaming}
      evidences={evidencesMap}
      onEvidenceClick={handleEvidenceClick}
      onOpenFile={onOpenFile}
      defaultWorkDir={targetWorkDir}
      onLinkClick={(href) => {
        if (href.startsWith('/')) navigate(href)
        else window.open(href, '_blank', 'noopener,noreferrer')
      }}
    />
  )

  return (
    <>
      <MessageScrollerProvider key={sessionId || 'new'} autoScroll defaultScrollPosition="end">
        <MessageScroller className={cn('min-h-0 flex-1', isDock ? 'px-3 py-3' : 'px-5 py-5')}>
          <MessageScrollerViewport ref={viewportRef} className="[overflow-anchor:none]">
            <ScrollHoldContext.Provider value={holdScroll}>
              <FollowOnSend signal={sendTick} />
              <MessageScrollerContent className={cn('mx-auto w-full gap-5', isDock ? 'max-w-none' : 'max-w-3xl')}>
                {!blocks.length && !running && !detailLoading && (
                  <MessageScrollerItem messageId="empty" className="my-auto w-full">
                    <Empty className={cn('border-0', isDock ? 'gap-4 px-1 py-6' : 'gap-5 px-0 py-8')}>
                      <EmptyHeader>
                        <EmptyMedia variant="icon">
                          <AiMarkIcon />
                        </EmptyMedia>
                        <EmptyTitle>今天需要处理什么？</EmptyTitle>
                      </EmptyHeader>
                      {!archived && (
                        <PersonalUsageHeatmap
                          isDock={isDock}
                          className={isDock ? 'max-w-full' : 'max-w-3xl'}
                        />
                      )}
                      <EmptyContent className="max-w-2xl flex-row flex-wrap justify-center gap-2">
                        {!archived &&
                          (targetMachineCode
                            ? [
                                targetWorkDir
                                  ? `查看工作目录 ${targetWorkDir} 下的文件结构`
                                  : `查看测试机 ${targetMachineCode} 工作区的文件结构`,
                                `截屏查看测试机 ${targetMachineCode} 当前桌面状态`,
                                `检查测试机 ${targetMachineCode} 当前运行环境与进程状态`,
                              ]
                            : [
                                '查看最近失败的测试任务并分析原因',
                                '统计近 14 天各项目用例通过率趋势',
                                '检查当前在线测试机并截屏查看桌面',
                              ]
                          ).map((prompt) => (
                            <Button
                              key={prompt}
                              variant="secondary"
                              size="sm"
                              className="ws-press font-normal text-foreground/80"
                              onClick={() => onSendPrompt(prompt)}
                            >
                              {prompt}
                            </Button>
                          ))}
                      </EmptyContent>
                    </Empty>
                  </MessageScrollerItem>
                )}

                {displayRows.map((block) => {
                  if (block.kind === 'action') {
                    if (!sessionId) return null
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <ActionApprovalCard
                          sessionId={sessionId}
                          initial={block.card}
                          onUpdated={(updated) => {
                            setLiveActions((prev) => {
                              const exists = prev.some((c) => c.audit.id === updated.audit.id)
                              return exists
                                ? prev.map((c) => (c.audit.id === updated.audit.id ? updated : c))
                                : [...prev, updated]
                            })
                            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
                          }}
                          onRetryCreated={(retryCard) => {
                            setLiveActions((prev) => {
                              const exists = prev.some((c) => c.audit.id === retryCard.audit.id)
                              return exists ? prev : [...prev, retryCard]
                            })
                            void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
                          }}
                        />
                      </MessageScrollerItem>
                    )
                  }
                  if (block.kind === 'data_view') {
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <DataViewCard data={block.data} />
                      </MessageScrollerItem>
                    )
                  }
                  if (block.kind === 'generated_file_group') {
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <div className="flex flex-wrap items-center gap-1.5" data-testid="generated-file-group">
                          {block.files.map((file) => (
                            <GeneratedFileCard
                              key={file.attachment_id}
                              file={file}
                              active={activeFileId === `attachment:${file.attachment_id}`}
                              onOpenFile={onOpenFile}
                            />
                          ))}
                        </div>
                      </MessageScrollerItem>
                    )
                  }
                  if (block.kind === 'generated_file') {
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <GeneratedFileCard
                            file={block.file}
                            active={activeFileId === `attachment:${block.file.attachment_id}`}
                            onOpenFile={onOpenFile}
                          />
                        </div>
                      </MessageScrollerItem>
                    )
                  }
                  if (block.kind === 'screenshot') {
                    const shot = block.shot
                    const url = shot.image_url ? authBlobUrl(shot.image_url) : ''
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <div className="flex flex-wrap items-start gap-2">
                          <div className="overflow-hidden rounded-xl border bg-card p-1.5 transition-shadow hover:shadow-sm">
                            <button
                              type="button"
                              className="group block text-left"
                              onClick={() =>
                                url && onPreviewImg({ url, title: `${shot.machine_code} (${shot.width}×${shot.height})` })
                              }
                            >
                              {url ? (
                                <img src={url} alt={shot.machine_code} className="h-28 w-44 rounded-lg object-cover" />
                              ) : (
                                <div className="flex h-20 w-36 items-center justify-center gap-1 text-xs text-muted-foreground">
                                  <Camera className="size-4" /> {shot.machine_code}
                                </div>
                              )}
                            </button>
                            <div className="mt-1 flex items-center justify-between gap-2 px-0.5 text-[11px] text-muted-foreground">
                              {onOpenMachine && shot.machine_code ? (
                                <button
                                  type="button"
                                  onClick={() => onOpenMachine(shot.machine_code)}
                                  title={`点击在右侧分栏打开测试机 ${shot.machine_code} 实时画面/终端`}
                                  className="inline-flex cursor-pointer items-center gap-1 font-mono font-medium text-foreground/85 transition-colors hover:text-primary"
                                >
                                  <Monitor className="size-3 text-emerald-600 dark:text-emerald-400" />
                                  <span>{shot.machine_code}</span>
                                </button>
                              ) : (
                                <span className="font-medium text-foreground/85">{shot.machine_code}</span>
                              )}
                              <span className="font-mono">
                                {shot.width}×{shot.height}
                              </span>
                            </div>
                          </div>
                        </div>
                      </MessageScrollerItem>
                    )
                  }
                  return (
                    <MessageScrollerItem
                      key={block.id}
                      messageId={block.id}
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
                              activeSubagentId={activeSubagentId}
                              clockOffsetMs={clockOffsetMs}
                              onSelect={onOpenSubagent}
                              onOpenMachine={onOpenMachine}
                            />
                          ) : block.kind === 'subagent_message' ? (
                            <SubagentMessageCard
                              payload={block.payload}
                              evidences={evidencesMap}
                              onEvidenceClick={handleEvidenceClick}
                              onOpenSubagent={onOpenSubagent}
                              onOpenFile={onOpenFile}
                              defaultWorkDir={targetWorkDir}
                              onLinkClick={(href) => {
                                if (href.startsWith('/')) navigate(href)
                                else window.open(href, '_blank', 'noopener,noreferrer')
                              }}
                            />
                          ) : block.kind === 'activity' ? (
                            <ActivityGroup
                              items={block.items}
                              pending={block.pending}
                              startedAt={block.startedAt}
                              durationMs={block.durationMs}
                              clockOffsetMs={clockOffsetMs}
                              onOpenMachine={onOpenMachine}
                              onOpenFile={onOpenFile}
                            />
                          ) : (
                            <>
                              {block.kind === 'user' && (
                                <UserMessageContextTags
                                  tags={block.contextTags}
                                  onNavigate={(route) => navigate(route)}
                                  onOpenMachine={onOpenMachine}
                                />
                              )}
                              {block.kind === 'user' && block.attachments && block.attachments.length > 0 && (
                                <div
                                  className="mb-1.5 flex flex-wrap justify-end gap-1.5"
                                  data-testid="user-message-attachments"
                                >
                                  {block.attachments.map((att) => (
                                    <UserAttachmentPill
                                      key={att.attachment_id}
                                      attachment={att}
                                      active={activeFileId === `attachment:${att.attachment_id}`}
                                      onOpenFile={onOpenFile}
                                    />
                                  ))}
                                </div>
                              )}
                              {block.kind === 'user' && block.images && block.images.length > 0 && (
                                <div
                                  className="mb-1.5 flex flex-wrap justify-end gap-2"
                                  data-testid="user-message-images"
                                >
                                  {block.images.map((img, idx) => {
                                    const imgUrl = authBlobUrl(img.url)
                                    const imgTitle = img.filename || `上传图片 #${idx + 1}`
                                    return (
                                      <button
                                        key={`${block.id}-img-${img.index}-${idx}`}
                                        type="button"
                                        title="点击查看大图"
                                        data-testid="user-message-image-thumb"
                                        onClick={() => onPreviewImg({ url: imgUrl, title: imgTitle })}
                                        className="group overflow-hidden rounded-xl border bg-muted/20 shadow-xs transition-all hover:border-primary/40 hover:shadow-md"
                                      >
                                        <img
                                          src={imgUrl}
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
                                <BubbleContent
                                  className={cn(
                                    'font-normal [overflow-wrap:anywhere]',
                                    isDock ? 'text-[13.5px] leading-[1.65]' : 'text-[14px] leading-[1.7]',
                                  )}
                                >
                                  {block.kind === 'assistant' ? (
                                    renderMarkdownBlock(block.text, block.streaming)
                                  ) : (
                                    <div className="whitespace-pre-wrap break-words">{block.text}</div>
                                  )}
                                </BubbleContent>
                              </Bubble>

                              {block.kind === 'user' && block.entryId ? (
                                <MessageActions
                                  role="user"
                                  text={block.text}
                                  disabled={running || archived}
                                  onRewind={() => onRewind(block.entryId!, block.text)}
                                />
                              ) : block.kind === 'assistant' && block.entryId && block.isTurnEnd ? (
                                <MessageActions
                                  role="assistant"
                                  text={block.text}
                                  disabled={running || archived}
                                  onFork={() => onFork(block.entryId!)}
                                />
                              ) : block.kind === 'assistant' && block.streaming ? (
                                <MessageActions role="assistant" text="" disabled reserve />
                              ) : null}
                            </>
                          )}
                        </MessageContent>
                      </Message>
                    </MessageScrollerItem>
                  )
                })}

                {detailLoading && (
                  <MessageScrollerItem messageId="loading">
                    <div role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
                      <LoaderCircle className="size-4 animate-spin" /> 加载会话…
                    </div>
                  </MessageScrollerItem>
                )}
              </MessageScrollerContent>
            </ScrollHoldContext.Provider>
          </MessageScrollerViewport>
          <MessageScrollerButton aria-label="回到最新消息" />
        </MessageScroller>
      </MessageScrollerProvider>

      {streamError && (
        <div className={cn('mx-auto w-full shrink-0', isDock ? 'px-3' : 'max-w-3xl px-5')}>
          <div className="mb-2.5 rounded-lg bg-destructive/8 px-3 py-2 text-sm text-destructive">{streamError}</div>
        </div>
      )}
    </>
  )
}
