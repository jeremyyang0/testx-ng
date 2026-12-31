import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type Dispatch,
  type DragEvent as ReactDragEvent,
  type SetStateAction,
} from 'react'
import { ArrowUp, Compass, Square, X } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import { FileIcon } from '@/features/knowledge/file-icon'
import { cn } from '@/lib/utils'
import type { KbScopeChip } from '@/features/knowledge/types'
import type { DocumentViewerTarget } from '@/features/knowledge/viewer-dialog'
import { makeCodeKbFileTarget, type FileViewerTarget } from '../../file-viewer-utils'
import { authBlobUrl } from '../../api'
import type { ThinkingLevelKey } from '../../thinking'
import type {
  AiModelRecord,
  AskUserRequestPayload,
  AttachmentRecord,
  ContextMention,
  ContextUsageSummary,
  PermissionMode,
  SkillRecord,
  WorkspaceSkillsSnapshot,
} from '../../types'
import { AskUserCard } from '../ask-user-card'
import {
  ContextMentionChips,
  ContextMentionPicker,
  type MentionCategory,
} from '../context-mention-picker'
import {
  SlashCommandMenu,
  buildSlashCommands,
  filterSlashCommands,
  matchSlashTrigger,
  type SlashCommandItem,
} from '../slash-menu'
import {
  COMPOSER_MAX_HEIGHT_DOCK_PX,
  COMPOSER_MAX_HEIGHT_FULL_PX,
  COMPOSER_MIN_HEIGHT_PX,
  computeComposerTextareaLayout,
} from './composer-layout'
import { ComposerQueueBar } from './composer-queue-bar'
import { ComposerTargetBar } from './composer-target-bar'
import { ComposerToolbar } from './composer-toolbar'
import type { PendingSteerItem, QueuedMessage } from './render-blocks'

export function ChatComposer({
  isDock,
  sessionId,
  hasMessages = false,
  archived,
  running,
  sending,
  stopping,
  uploading,
  compacting,
  input,
  setInput,
  cursorPos,
  setCursorPos,
  pendingAsks,
  onResolveAsk,
  pageContext,
  contextDismissed,
  dismissPageContext,
  restorePageContext,
  kbScopeChips,
  setKbScopeChips,
  contextMentions,
  setContextMentions,
  scopePickerOpen,
  setScopePickerOpen,
  pendingAttachments,
  setPendingAttachments,
  queuedSteers,
  queue,
  queuePaused,
  setQueuePaused,
  steeringId,
  activeSkills,
  activeMcpCount,
  contextUsage,
  liveContextTokens,
  permissionMode,
  targetMachineCode = null,
  targetWorkDir = null,
  workspaceSkills = null,
  refreshingWorkspaceSkills = false,
  models,
  effectiveModelId,
  effectiveModel,
  effectiveModelName,
  effectiveThinking,
  thinkingLevel,
  onUploadFiles,
  onSend,
  onDirectSteer,
  onSteerQueued,
  onRemoveQueued,
  onAbort,
  onOpenKnowledgePreview,
  onOpenFile,
  onPreviewImg,
  onOpenEnvironment,
  onRefreshWorkspaceSkills,
  onOpenWorkspaceSkills,
  onCompact,
  onFork,
  onClone,
  onOpenRename,
  onExport,
  onCreateNewSession,
  onPatchConfig,
  onRefreshBootstrap,
}: {
  isDock: boolean
  sessionId: string | null
  hasMessages?: boolean
  archived: boolean
  running: boolean
  sending: boolean
  stopping: boolean
  uploading: boolean
  compacting: boolean
  input: string
  setInput: (next: string | ((prev: string) => string)) => void
  cursorPos: number | null
  setCursorPos: Dispatch<SetStateAction<number | null>>
  pendingAsks: AskUserRequestPayload[]
  onResolveAsk: (requestId: string) => void
  pageContext: { route: string; title: string; summary?: string } | null
  contextDismissed: boolean
  dismissPageContext: () => void
  restorePageContext: () => void
  kbScopeChips: KbScopeChip[]
  setKbScopeChips: Dispatch<SetStateAction<KbScopeChip[]>>
  contextMentions: ContextMention[]
  setContextMentions: Dispatch<SetStateAction<ContextMention[]>>
  scopePickerOpen: boolean
  setScopePickerOpen: Dispatch<SetStateAction<boolean>>
  pendingAttachments: AttachmentRecord[]
  setPendingAttachments: Dispatch<SetStateAction<AttachmentRecord[]>>
  queuedSteers: PendingSteerItem[]
  queue: QueuedMessage[]
  queuePaused: boolean
  setQueuePaused: Dispatch<SetStateAction<boolean>>
  steeringId: number | null
  activeSkills: SkillRecord[]
  activeMcpCount: number
  contextUsage?: ContextUsageSummary
  liveContextTokens: number | null
  permissionMode: PermissionMode
  targetMachineCode?: string | null
  targetWorkDir?: string | null
  workspaceSkills?: WorkspaceSkillsSnapshot | null
  refreshingWorkspaceSkills?: boolean
  models: AiModelRecord[]
  effectiveModelId: string
  effectiveModel: AiModelRecord | null
  effectiveModelName: string
  effectiveThinking: ThinkingLevelKey
  thinkingLevel: string
  onUploadFiles: (files: FileList | File[]) => Promise<void>
  onSend: (overrideText?: string) => Promise<void>
  onDirectSteer: (text: string) => Promise<void>
  onSteerQueued: (item: QueuedMessage) => Promise<void>
  onRemoveQueued: (id: number) => void
  onAbort: () => Promise<void>
  onOpenKnowledgePreview: (next: Omit<DocumentViewerTarget, 'navigationSeq'>) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  onPreviewImg: (img: { url: string; title: string }) => void
  onOpenEnvironment: (tab: 'skills' | 'mcp') => void
  onRefreshWorkspaceSkills?: () => void
  onOpenWorkspaceSkills?: () => void
  onCompact: () => Promise<void>
  onFork: () => Promise<void>
  onClone: () => Promise<void>
  onOpenRename: () => void
  onExport: () => void
  onCreateNewSession?: () => Promise<void>
  onPatchConfig: (patch: {
    model_id?: string
    thinking_level?: string
    permission_mode?: PermissionMode
    target_machine_code?: string | null
    target_work_dir?: string | null
  }) => Promise<void>
  onRefreshBootstrap?: () => void
}) {
  const fileInputRef = useRef<HTMLInputElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const fileDragDepth = useRef(0)
  const lastTextareaWidthRef = useRef(0)

  const [slashDismissed, setSlashDismissed] = useState(false)
  const [slashIndex, setSlashIndex] = useState(0)
  const [fileDragOver, setFileDragOver] = useState(false)
  const [mentionCategory, setMentionCategory] = useState<MentionCategory>('knowledge')

  const maxTextareaHeight = isDock ? COMPOSER_MAX_HEIGHT_DOCK_PX : COMPOSER_MAX_HEIGHT_FULL_PX

  const syncTextareaHeight = useCallback(() => {
    const el = textareaRef.current
    if (!el) return
    const wasOverflowing = el.style.overflowY === 'auto'
    const prevScrollTop = el.scrollTop
    const atEnd =
      document.activeElement === el &&
      el.selectionStart === el.value.length &&
      el.selectionEnd === el.value.length
    el.style.height = '0px'
    const layout = computeComposerTextareaLayout(
      el.scrollHeight,
      COMPOSER_MIN_HEIGHT_PX,
      maxTextareaHeight,
    )
    el.style.height = `${layout.height}px`
    el.style.overflowY = layout.overflowY
    if (layout.overflowY === 'auto') {
      el.scrollTop = !wasOverflowing || atEnd ? el.scrollHeight : prevScrollTop
    }
  }, [maxTextareaHeight])

  useLayoutEffect(() => {
    syncTextareaHeight()
  }, [input, sessionId, syncTextareaHeight])

  useEffect(() => {
    const el = textareaRef.current
    if (!el || typeof ResizeObserver === 'undefined') return
    lastTextareaWidthRef.current = Math.round(el.getBoundingClientRect().width)
    const ro = new ResizeObserver((entries) => {
      const width = Math.round(entries[0]?.contentRect.width ?? 0)
      if (width > 0 && width !== lastTextareaWidthRef.current) {
        lastTextareaWidthRef.current = width
        syncTextareaHeight()
      }
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [syncTextareaHeight])

  const slashItems = useMemo(
    () => buildSlashCommands(activeSkills, { hasSessionId: Boolean(sessionId) }),
    [activeSkills, sessionId],
  )
  const slashTrigger = useMemo(() => matchSlashTrigger(input, cursorPos), [input, cursorPos])
  const filteredSlash = useMemo(
    () => filterSlashCommands(slashItems, input, cursorPos),
    [slashItems, input, cursorPos],
  )
  const slashOpen = !archived && !running && !slashDismissed && Boolean(slashTrigger) && filteredSlash.length > 0

  const handleSelectSlash = (item: SlashCommandItem) => {
    setSlashDismissed(false)
    setSlashIndex(0)
    if (item.action.type === 'insert') {
      if (slashTrigger) {
        const prefix = input.slice(0, slashTrigger.start)
        const suffix = input.slice(slashTrigger.end)
        const nextVal = `${prefix}${item.action.text}${suffix}`
        const nextCur = prefix.length + item.action.text.length
        setInput(nextVal)
        setCursorPos(nextCur)
        requestAnimationFrame(() => {
          textareaRef.current?.focus()
          textareaRef.current?.setSelectionRange(nextCur, nextCur)
        })
      } else {
        setInput(item.action.text)
      }
      return
    }
    if (slashTrigger) {
      const nextVal = `${input.slice(0, slashTrigger.start)}${input.slice(slashTrigger.end)}`.trim()
      setInput(nextVal)
      setCursorPos(nextVal.length)
    } else {
      setInput('')
    }
    switch (item.action.name) {
      case 'compact':
        void onCompact()
        break
      case 'fork':
        void onFork()
        break
      case 'clone':
        void onClone()
        break
      case 'rename':
        onOpenRename()
        break
      case 'export':
        onExport()
        break
      case 'new':
        void onCreateNewSession?.()
        break
    }
  }

  const hasFileTransfer = (dt: DataTransfer) => Array.from(dt.types || []).includes('Files')

  const handleDragEnter = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!hasFileTransfer(e.dataTransfer)) return
    e.preventDefault()
    fileDragDepth.current += 1
    setFileDragOver(true)
  }
  const handleDragOver = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!hasFileTransfer(e.dataTransfer)) return
    e.preventDefault()
    e.dataTransfer.dropEffect = 'copy'
    setFileDragOver(true)
  }
  const handleDragLeave = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!hasFileTransfer(e.dataTransfer)) return
    e.preventDefault()
    fileDragDepth.current = Math.max(0, fileDragDepth.current - 1)
    if (fileDragDepth.current === 0) setFileDragOver(false)
  }
  const handleDrop = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!hasFileTransfer(e.dataTransfer)) return
    e.preventDefault()
    fileDragDepth.current = 0
    setFileDragOver(false)
    if (e.dataTransfer.files?.length) void onUploadFiles(e.dataTransfer.files)
  }
  const handlePaste = (e: ReactClipboardEvent<HTMLTextAreaElement>) => {
    const files = e.clipboardData?.files
    if (files && files.length > 0) {
      e.preventDefault()
      void onUploadFiles(files)
    }
  }

  return (
    <div className={cn('mx-auto w-full shrink-0 pt-1 pb-4', isDock ? 'px-3' : 'max-w-3xl px-5')}>
      {sessionId &&
        pendingAsks.map((req) => (
          <AskUserCard key={req.request_id} sessionId={sessionId} request={req} onResolved={onResolveAsk} />
        ))}

      {isDock && pageContext && (
        <div className="mb-2 flex items-center" data-testid="dock-page-context-bar">
          {!contextDismissed ? (
            <div
              key={`${pageContext.route}:${pageContext.title}`}
              data-testid="dock-page-context-chip"
              className="tx-ctx-swap inline-flex max-w-full items-center gap-1.5 rounded-lg bg-muted/85 px-2.5 py-1 text-xs text-foreground/85 ring-1 ring-border"
            >
              <Compass className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="shrink-0 text-muted-foreground">当前页面</span>
              <span className="truncate font-medium" title={pageContext.summary || pageContext.route}>
                {pageContext.title}
              </span>
              <button
                type="button"
                aria-label="取消附带当前页面上下文"
                onClick={dismissPageContext}
                className="ml-0.5 rounded p-0.5 text-muted-foreground transition-colors hover:bg-background hover:text-foreground"
              >
                <X className="size-3" />
              </button>
            </div>
          ) : (
            <button
              type="button"
              onClick={restorePageContext}
              className="inline-flex max-w-full items-center gap-1 rounded-md px-2 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            >
              <Compass className="size-3 shrink-0" />
              <span className="truncate">+ 附带当前页面：{pageContext.title}</span>
            </button>
          )}
        </div>
      )}

      <div className="relative">
        {slashOpen && (
          <SlashCommandMenu
            items={filteredSlash}
            activeIndex={Math.min(slashIndex, Math.max(0, filteredSlash.length - 1))}
            onSelect={handleSelectSlash}
            onHover={setSlashIndex}
          />
        )}

        <div
          className={cn(
            !hasMessages && !archived && 'rounded-2xl border border-border/80 bg-muted/45 p-1',
          )}
          data-testid={!hasMessages && !archived ? 'composer-target-tray' : undefined}
        >
          {!hasMessages && !archived && (
            <ComposerTargetBar
              targetMachineCode={targetMachineCode}
              targetWorkDir={targetWorkDir}
              disabled={running || sending}
              workspaceSkills={workspaceSkills}
              refreshingWorkspaceSkills={refreshingWorkspaceSkills}
              onSelectTarget={(next) => void onPatchConfig(next)}
              onRefreshWorkspaceSkills={onRefreshWorkspaceSkills}
              onOpenWorkspaceSkills={onOpenWorkspaceSkills}
            />
          )}

          <div
            data-testid="workspace-composer"
            onDragEnter={handleDragEnter}
            onDragOver={handleDragOver}
            onDragLeave={handleDragLeave}
            onDrop={handleDrop}
            className={cn(
              'ws-composer relative overflow-hidden rounded-xl',
              archived && 'opacity-60',
              fileDragOver && 'ring-2 ring-primary/40 ring-offset-2 ring-offset-background',
            )}
          >
          {fileDragOver && (
            <div className="pointer-events-none absolute inset-1 z-20 flex items-center justify-center rounded-lg border-2 border-dashed border-primary bg-background/90 text-sm font-medium text-primary">
              松开以上传附件
            </div>
          )}

          <ContextMentionPicker
            open={scopePickerOpen && !slashOpen}
            initialCategory={mentionCategory}
            kbChips={kbScopeChips}
            mentions={contextMentions}
            onOpenChange={setScopePickerOpen}
            onChangeKbChips={setKbScopeChips}
            onChangeMentions={setContextMentions}
            onReturnFocus={() => textareaRef.current?.focus()}
            onPreviewDoc={(doc) =>
              onOpenKnowledgePreview({
                docId: doc.id,
                title: doc.file_name,
                initialTab: 'preview',
              })
            }
          />

          <ComposerQueueBar
            queuedSteers={queuedSteers}
            queue={queue}
            queuePaused={queuePaused}
            running={running}
            sending={sending}
            archived={archived}
            steeringId={steeringId}
            onSteerQueued={(item) => void onSteerQueued(item)}
            onRemoveQueued={onRemoveQueued}
            onResumeQueue={() => setQueuePaused(false)}
          />

          <ContextMentionChips
            kbChips={kbScopeChips}
            mentions={contextMentions}
            onRemoveKb={(kind, id) =>
              setKbScopeChips((prev) => prev.filter((c) => !(c.kind === kind && c.id === id)))
            }
            onRemoveMention={(kind, id) =>
              setContextMentions((prev) => prev.filter((m) => !(m.kind === kind && m.id === id)))
            }
            onPreviewDoc={(chip) =>
              onOpenKnowledgePreview({
                docId: chip.id,
                title: chip.label,
                initialTab: 'preview',
              })
            }
            onPreviewCodeFile={
              onOpenFile
                ? (chip) => {
                    if (!chip.kbId || !chip.path) return
                    onOpenFile(
                      makeCodeKbFileTarget({
                        kbId: chip.kbId,
                        kbName: chip.sublabel,
                        path: chip.path,
                      }),
                    )
                  }
                : undefined
            }
          />

          {pendingAttachments.length > 0 && (
            <div className="flex flex-wrap items-center gap-2 px-3 pt-2.5" data-testid="composer-pending-attachments">
              {pendingAttachments.map((att) =>
                att.kind === 'image' ? (
                  <div
                    key={att.id}
                    className="group relative size-14 shrink-0 overflow-hidden rounded-lg border bg-muted/30"
                    title={att.filename}
                  >
                    <button
                      type="button"
                      aria-label={`预览 ${att.filename}`}
                      className="block size-full cursor-zoom-in"
                      onClick={() =>
                        onPreviewImg({
                          url: authBlobUrl(`/api/v1/ai/workspace/attachments/${encodeURIComponent(att.id)}/content`),
                          title: att.filename,
                        })
                      }
                    >
                      <img
                        src={authBlobUrl(`/api/v1/ai/workspace/attachments/${encodeURIComponent(att.id)}/content`)}
                        alt={att.filename}
                        className="size-full object-cover"
                      />
                    </button>
                    <button
                      type="button"
                      aria-label={`移除 ${att.filename}`}
                      className="absolute top-0.5 right-0.5 flex size-4 items-center justify-center rounded-full bg-background/85 text-foreground shadow-xs transition-colors hover:bg-destructive hover:text-destructive-foreground"
                      onClick={() => setPendingAttachments((prev) => prev.filter((x) => x.id !== att.id))}
                    >
                      <X className="size-2.5" />
                    </button>
                  </div>
                ) : (
                  <Badge key={att.id} variant="secondary" className="gap-1.5 pr-1 text-xs font-normal">
                    <FileIcon fileName={att.filename} className="size-3.5 shrink-0" />
                    <span className="max-w-36 truncate">{att.filename}</span>
                    <button
                      type="button"
                      className="ml-0.5 rounded hover:bg-background"
                      onClick={() => setPendingAttachments((prev) => prev.filter((x) => x.id !== att.id))}
                    >
                      <X className="size-3" />
                    </button>
                  </Badge>
                ),
              )}
            </div>
          )}

          <div className={cn('pt-2.5 pb-1.5', isDock ? 'px-3.5' : 'px-4')}>
            <input
              ref={fileInputRef}
              type="file"
              className="hidden"
              multiple
              onChange={(e) => {
                if (e.target.files) void onUploadFiles(e.target.files)
                e.target.value = ''
              }}
            />
            <Textarea
              ref={textareaRef}
              aria-label="消息"
              data-testid="composer-textarea"
              value={input}
              disabled={archived}
              onChange={(e) => {
                const value = e.target.value
                const sel = e.target.selectionStart ?? value.length
                const typedAt =
                  !archived &&
                  sel > 0 &&
                  value[sel - 1] === '@' &&
                  value.length === input.length + 1 &&
                  (sel === 1 || /[\s\n([（【，。、]/.test(value[sel - 2]))
                if (typedAt) {
                  const stripped = `${value.slice(0, sel - 1)}${value.slice(sel)}`
                  setInput(stripped)
                  setCursorPos(sel - 1)
                  setScopePickerOpen(true)
                } else {
                  setInput(value)
                  setCursorPos(sel)
                }
                setSlashDismissed(false)
                setSlashIndex(0)
              }}
              onPaste={handlePaste}
              onClick={(e) => setCursorPos(e.currentTarget.selectionStart)}
              onSelect={(e) => setCursorPos(e.currentTarget.selectionStart)}
              onKeyDown={(e) => {
                if (scopePickerOpen && e.key === 'Escape') {
                  e.preventDefault()
                  setScopePickerOpen(false)
                  return
                }
                if (slashOpen) {
                  if (e.key === 'ArrowDown') {
                    e.preventDefault()
                    setSlashIndex((p) => (p + 1) % filteredSlash.length)
                    return
                  }
                  if (e.key === 'ArrowUp') {
                    e.preventDefault()
                    setSlashIndex((p) => (p - 1 + filteredSlash.length) % filteredSlash.length)
                    return
                  }
                  if (e.key === 'Escape') {
                    e.preventDefault()
                    setSlashDismissed(true)
                    return
                  }
                  if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                    const target = filteredSlash[Math.min(slashIndex, filteredSlash.length - 1)]
                    if (target) {
                      e.preventDefault()
                      handleSelectSlash(target)
                      return
                    }
                  }
                }
                if (e.key === 'Enter' && e.altKey && !e.shiftKey && !e.nativeEvent.isComposing && running) {
                  e.preventDefault()
                  void onDirectSteer(input)
                  return
                }
                if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault()
                  void onSend()
                }
              }}
              placeholder={
                archived
                  ? '会话已归档，取消归档后才能继续'
                  : running
                    ? '输入下一条消息排队发送（Alt+Enter 直接引导，或入队后点击「引导」）…'
                    : '想完成什么？输入 @ 引用知识库/项目/任务/机器，输入 / 使用命令'
              }
              rows={2}
              style={{ minHeight: COMPOSER_MIN_HEIGHT_PX, maxHeight: maxTextareaHeight }}
              className="block w-full resize-none rounded-none border-0 bg-transparent px-0 py-1 pr-1 text-[14px] font-normal leading-[1.6] shadow-none [field-sizing:fixed] placeholder:text-muted-foreground/70 focus-visible:ring-0 disabled:bg-transparent disabled:opacity-100 md:text-[14px] dark:bg-transparent dark:disabled:bg-transparent"
            />
          </div>

          <ComposerToolbar
            isDock={isDock}
            sessionId={sessionId}
            archived={archived}
            running={running}
            uploading={uploading}
            compacting={compacting}
            pendingAttachmentCount={pendingAttachments.length}
            contextMentionCount={contextMentions.length}
            kbScopeCount={kbScopeChips.length}
            activeMcpCount={activeMcpCount}
            activeSkillCount={activeSkills.length}
            contextUsage={contextUsage}
            liveContextTokens={liveContextTokens}
            permissionMode={permissionMode}
            models={models}
            effectiveModelId={effectiveModelId}
            effectiveModel={effectiveModel}
            effectiveModelName={effectiveModelName}
            effectiveThinking={effectiveThinking}
            thinkingLevel={thinkingLevel}
            fileInputRef={fileInputRef}
            onOpenScopePicker={(cat) => {
              setMentionCategory(cat)
              requestAnimationFrame(() => setScopePickerOpen(true))
            }}
            onTriggerSlash={() => {
              requestAnimationFrame(() => {
                const base = input
                const nextVal = !base.trim()
                  ? '/'
                  : base.endsWith(' ') || base.endsWith('\n')
                    ? `${base}/`
                    : `${base} /`
                setInput(nextVal)
                setCursorPos(nextVal.length)
                setSlashDismissed(false)
                setSlashIndex(0)
                requestAnimationFrame(() => {
                  textareaRef.current?.focus()
                  textareaRef.current?.setSelectionRange(nextVal.length, nextVal.length)
                })
              })
            }}
            onOpenEnvironment={onOpenEnvironment}
            onCompact={() => void onCompact()}
            onPatchConfig={onPatchConfig}
            onRefreshBootstrap={onRefreshBootstrap}
            trailingActions={
              <div className="flex shrink-0 items-center gap-1.5">
                {running && (
                  <Button
                    type="button"
                    size="icon"
                    className="ws-press size-7 rounded-full bg-foreground p-0 text-background hover:bg-foreground/85"
                    aria-label="停止生成"
                    title="停止生成"
                    disabled={stopping}
                    onClick={() => void onAbort()}
                  >
                    <Square className="size-2.5 fill-current" />
                  </Button>
                )}
                <Button
                  type="button"
                  size="icon"
                  data-testid="composer-send-btn"
                  className="ws-press size-7 rounded-full p-0 disabled:bg-muted disabled:text-muted-foreground disabled:opacity-100"
                  aria-label={running ? '加入排队' : '发送'}
                  title={running ? '加入待发送队列（当前回复结束后自动发送，也可点「引导」立即插话）' : '发送'}
                  disabled={(!input.trim() && !pendingAttachments.length) || archived || uploading}
                  onClick={() => void onSend()}
                >
                  <ArrowUp className="size-3.5" />
                </Button>
              </div>
            }
          />
          </div>
        </div>
      </div>
    </div>
  )
}
