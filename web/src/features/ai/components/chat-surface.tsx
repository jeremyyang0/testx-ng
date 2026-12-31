import { useCallback, useEffect, useMemo, useRef, useState, type Dispatch, type ReactNode, type SetStateAction } from 'react'
import { useNavigate } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { cn } from '@/lib/utils'
import type { KbEvidenceItem, KbScopeChip } from '@/features/knowledge/types'
import { makeCodeKbFileTarget, parseCodeEvidenceRef } from '../file-viewer-utils'
import { aiApi } from '../api'
import { useWorkspaceShell } from '../dock-context'
import {
  getSessionDraftState,
  setSessionDraft,
  setSessionDraftKbChips,
  setSessionDraftMentions,
} from '../draft-cache'
import type {
  AiModelRecord,
  AiSessionRecord,
  AttachmentRecord,
  ContextMention,
  McpServerRecord,
  PermissionMode,
  SessionDetailResponse,
  SkillRecord,
  SubagentRunRecord,
  UserWorkspacePrefs,
} from '../types'
import { mergeActiveSkillsForSession } from '../workspace-skills'
import { ChatComposer } from './chat/chat-composer'
import { ChatHeader } from './chat/chat-header'
import { ChatMessageList } from './chat/chat-message-list'
import { buildRenderedBlocks, type RenderedBlock } from './chat/render-blocks'
import { SessionDialogs } from './chat/session-dialogs'
import { WorkspaceRightSplitPane } from './chat/subagent-side-pane'
import { useMessageQueue } from './chat/use-message-queue'
import { useSessionActions } from './chat/use-session-actions'
import { useSessionStream } from './chat/use-session-stream'
import { useSplitPane } from './chat/use-split-pane'

export { CompactionSummaryCard } from './chat/compaction-summary-card'
export { buildRenderedBlocks, type RenderedBlock }

export function ChatSurface({
  variant = 'full',
  sessionId,
  sessions = [],
  agentName = '小测',
  models,
  skills = { global: [], user: [] },
  mcpServers = { global: [], user: [] },
  prefs = { preferred_model_id: null, disabled_skill_ids: [], disabled_mcp_ids: [] },
  allowUserSkills = true,
  allowUserMcp = true,
  defaultModelId,
  defaultThinking,
  defaultPermissionMode,
  mobileSessionsTrigger,
  onSelectSession,
  onEnsureSession,
  onCreateNewSession,
  onRefreshBootstrap,
}: {
  variant?: 'full' | 'dock'
  sessionId: string | null
  sessions?: AiSessionRecord[]
  agentName?: string
  models: AiModelRecord[]
  skills?: { global: SkillRecord[]; user: SkillRecord[] }
  mcpServers?: { global: McpServerRecord[]; user: McpServerRecord[] }
  prefs?: UserWorkspacePrefs
  allowUserSkills?: boolean
  allowUserMcp?: boolean
  defaultModelId?: string | null
  defaultThinking?: string
  defaultPermissionMode?: PermissionMode
  mobileSessionsTrigger?: ReactNode
  onSelectSession?: (id: string) => void
  onEnsureSession?: () => Promise<string>
  onCreateNewSession?: () => Promise<void>
  onRefreshBootstrap?: () => void
}) {
  const isDock = variant === 'dock'
  const navigate = useNavigate()
  const qc = useQueryClient()
  const {
    closeDock,
    pageContext,
    contextDismissed,
    dismissPageContext,
    restorePageContext,
    pendingDockPrompt,
    consumeDockPrompt,
  } = useWorkspaceShell()

  const sendingRef = useRef(false)
  const reclaimedHandlerRef = useRef<(texts: string[]) => void>(() => {})

  const [input, setInputState] = useState(() => getSessionDraftState(sessionId).text)
  const setInput = useCallback(
    (next: string | ((prev: string) => string)) => {
      setInputState((prev) => {
        const val = typeof next === 'function' ? next(prev) : next
        setSessionDraft(sessionId, val)
        return val
      })
    },
    [sessionId],
  )

  const [cursorPos, setCursorPos] = useState<number | null>(null)
  const [pendingAttachments, setPendingAttachments] = useState<AttachmentRecord[]>([])
  const [uploading, setUploading] = useState(false)
  const [kbScopeChips, setKbScopeChipsState] = useState<KbScopeChip[]>(
    () => getSessionDraftState(sessionId).kbScopeChips,
  )
  const setKbScopeChips = useCallback<Dispatch<SetStateAction<KbScopeChip[]>>>(
    (next) => {
      setKbScopeChipsState((prev) => {
        const val = typeof next === 'function' ? next(prev) : next
        setSessionDraftKbChips(sessionId, val)
        return val
      })
    },
    [sessionId],
  )
  const [contextMentions, setContextMentionsState] = useState<ContextMention[]>(
    () => getSessionDraftState(sessionId).contextMentions,
  )
  const setContextMentions = useCallback<Dispatch<SetStateAction<ContextMention[]>>>(
    (next) => {
      setContextMentionsState((prev) => {
        const val = typeof next === 'function' ? next(prev) : next
        setSessionDraftMentions(sessionId, val)
        return val
      })
    },
    [sessionId],
  )
  const [scopePickerOpen, setScopePickerOpen] = useState(false)
  const [renameOpen, setRenameOpen] = useState(false)
  const [renameValue, setRenameValue] = useState('')
  const [shareOpen, setShareOpen] = useState(false)
  const [environmentOpen, setEnvironmentOpen] = useState<'skills' | 'mcp' | null>(null)
  const [skillsInitialFilter, setSkillsInitialFilter] = useState<'all' | 'workspace' | 'user' | 'global'>('all')
  const [refreshingWorkspaceSkills, setRefreshingWorkspaceSkills] = useState(false)
  const [previewImg, setPreviewImg] = useState<{ url: string; title: string } | null>(null)

  useEffect(() => {
    const draft = getSessionDraftState(sessionId)
    setInputState(draft.text)
    setKbScopeChipsState(draft.kbScopeChips)
    setContextMentionsState(draft.contextMentions)
    setScopePickerOpen(false)
  }, [sessionId])

  const stream = useSessionStream({
    sessionId,
    sendingRef,
    onReclaimedSteers: (texts) => reclaimedHandlerRef.current(texts),
  })

  const sessionMeta = stream.detailQuery.data?.session || sessions.find((s) => s.id === sessionId) || null
  const archived = Boolean(sessionMeta?.is_archived)
  const activePageContext = isDock && !contextDismissed ? pageContext : null

  const actions = useSessionActions({
    sessionId,
    sessionDetail: sessionMeta,
    activeLeafId: stream.detailQuery.data?.active_leaf_id ?? null,
    models,
    defaultModelId,
    defaultThinking,
    defaultPermissionMode,
    running: stream.running,
    archived,
    isDock,
    onSelectSession,
    setInput,
  })

  const mq = useMessageQueue({
    sessionId,
    isDock,
    archived,
    running: stream.running,
    detailLoading: stream.detailQuery.isLoading,
    uploading,
    input,
    setInput,
    setCursorPos,
    pendingAttachments,
    setPendingAttachments,
    kbScopeChips,
    setKbScopeChips,
    contextMentions,
    setContextMentions,
    setScopePickerOpen,
    activePageContext: activePageContext ? { ...activePageContext } : null,
    pendingDockPrompt,
    consumeDockPrompt,
    effectiveModelId: actions.effectiveModelId,
    effectiveThinking: actions.effectiveThinking,
    permissionMode: actions.permissionMode,
    targetMachineCode: actions.targetMachineCode,
    targetWorkDir: actions.targetWorkDir,
    onEnsureSession,
    sendingRef,
    setRunning: stream.setRunning,
    setRunStartedAt: stream.setRunStartedAt,
    setOptimisticUser: stream.setOptimisticUser,
    setLiveBlocks: stream.setLiveBlocks,
    setStreamError: stream.setStreamError,
    setSendTick: stream.setSendTick,
    setQueuedSteers: stream.setQueuedSteers,
  })
  useEffect(() => {
    reclaimedHandlerRef.current = mq.prependReclaimedSteers
  }, [mq.prependReclaimedSteers])

  const split = useSplitPane(sessionId)

  const workspaceSkillsSnapshot = stream.detailQuery.data?.workspace_skills ?? null
  const disabledMcpSet = useMemo(() => new Set(prefs.disabled_mcp_ids || []), [prefs.disabled_mcp_ids])
  const { activeSkills } = useMemo(
    () => mergeActiveSkillsForSession(skills, prefs.disabled_skill_ids, workspaceSkillsSnapshot),
    [skills, prefs.disabled_skill_ids, workspaceSkillsSnapshot],
  )
  const activeMcpCount = useMemo(
    () => [...mcpServers.global, ...mcpServers.user].filter((m) => m.is_enabled && !disabledMcpSet.has(m.id)).length,
    [mcpServers, disabledMcpSet],
  )

  const handleRefreshWorkspaceSkills = useCallback(async () => {
    if (!sessionId || refreshingWorkspaceSkills) return
    setRefreshingWorkspaceSkills(true)
    try {
      const snap = await aiApi.refreshSessionWorkspaceSkills(sessionId)
      qc.setQueryData<SessionDetailResponse | undefined>(['ai-session-detail', sessionId], (prev) =>
        prev ? { ...prev, workspace_skills: snap } : prev,
      )
      void qc.invalidateQueries({ queryKey: ['ai-workspace-skill-preview', sessionId] })
      if (snap.error) {
        toast.error(snap.error)
      } else {
        toast.success(
          snap.skills.length > 0
            ? `已刷新目录技能，共发现 ${snap.skills.length} 个`
            : '刷新完成，当前工作目录下未发现技能',
        )
      }
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setRefreshingWorkspaceSkills(false)
    }
  }, [sessionId, refreshingWorkspaceSkills, qc])

  const handleToggleWorkspaceSkill = useCallback(
    async (skillId: string, enable: boolean) => {
      if (!sessionId) return
      const curDisabled = new Set(workspaceSkillsSnapshot?.disabled_skill_ids || [])
      if (enable) curDisabled.delete(skillId)
      else curDisabled.add(skillId)
      const snap = await aiApi.saveSessionWorkspaceSkillPrefs(sessionId, Array.from(curDisabled))
      qc.setQueryData<SessionDetailResponse | undefined>(['ai-session-detail', sessionId], (prev) =>
        prev ? { ...prev, workspace_skills: snap } : prev,
      )
    },
    [sessionId, workspaceSkillsSnapshot?.disabled_skill_ids, qc],
  )

  const handleUploadFiles = async (files: FileList | File[]) => {
    const arr = Array.from(files)
    if (!arr.length || archived) return
    setUploading(true)
    try {
      let sid = sessionId
      if (!sid && onEnsureSession) sid = await onEnsureSession()
      for (const f of arr) {
        const rec = await aiApi.uploadAttachment(f, sid || '')
        setPendingAttachments((prev) => [...prev, rec])
      }
      toast.success(`已上传 ${arr.length} 个附件`)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setUploading(false)
    }
  }

  const messages = stream.detailQuery.data?.messages || []
  const persistedCards = stream.detailQuery.data?.cards || []
  const persistedAudits = stream.detailQuery.data?.audits || []

  const blocks = useMemo(
    () =>
      buildRenderedBlocks(
        messages,
        {
          running: stream.running,
          optimisticUser: stream.optimisticUser,
          blocks: stream.liveBlocks,
          actions: stream.liveActions,
          resynced: stream.streamResynced,
          runBaseMessageCount: stream.runBaseMessageCount,
          detailRunning: Boolean(stream.detailQuery.data?.running),
        },
        {
          audits: persistedAudits,
          cards: persistedCards,
        },
        {
          toolTimings: stream.toolTimings,
          runStartedAt: stream.runStartedAt,
          subagentRuns: stream.subagentRuns,
        },
      ),
    [
      messages,
      stream.running,
      stream.optimisticUser,
      stream.liveBlocks,
      stream.liveActions,
      stream.streamResynced,
      stream.runBaseMessageCount,
      stream.detailQuery.data?.running,
      persistedAudits,
      persistedCards,
      stream.toolTimings,
      stream.runStartedAt,
      stream.subagentRuns,
    ],
  )

  const subagentRunsById = useMemo(() => {
    const map: Record<string, SubagentRunRecord> = { ...stream.subagentRuns }
    for (const blk of blocks) {
      if (blk.kind === 'subagent_group') {
        for (const r of blk.runs) {
          map[r.tool_call_id] = r
        }
      }
    }
    return map
  }, [blocks, stream.subagentRuns])

  const hasMessages = blocks.length > 0 || (sessionMeta?.message_count ?? 0) > 0
  const shareToken = sessionMeta?.share_token || null
  const showRightPane = !isDock && split.hasRightPane
  const activeDockSubagent =
    isDock && split.activeSubagentId ? subagentRunsById[split.activeSubagentId] ?? null : null
  const activeDockMachineCode = isDock ? split.activeMachineCode : null
  const activeDockFile = isDock ? split.activeFileTarget : null

  const handleSubagentLinkClick = useCallback(
    (href: string) => {
      if (href.startsWith('/')) navigate(href)
      else window.open(href, '_blank', 'noopener,noreferrer')
    },
    [navigate],
  )

  const handleOpenEvidence = useCallback(
    (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => {
      const codeParsed = parseCodeEvidenceRef(ev.ref)
      if (codeParsed || ev.doc_id.startsWith('code:')) {
        split.openFile(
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
      split.openKnowledgePreview({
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
    [split],
  )

  const openRenameDialog = () => {
    setRenameValue(sessionMeta?.title || '')
    setRenameOpen(true)
  }

  return (
    <div
      ref={split.splitContainerRef}
      className={cn(
        'relative flex h-full min-h-0 min-w-0 overflow-hidden bg-background',
        split.draggingSplit && 'select-none',
      )}
    >
      <div className="ws-chat flex h-full min-h-0 min-w-0 flex-1 flex-col">
        <ChatHeader
          isDock={isDock}
          sessionId={sessionId}
          sessionMeta={sessionMeta}
          sessions={sessions}
          agentName={agentName}
          effectiveModelName={actions.effectiveModelName}
          archived={archived}
          running={stream.running}
          compacting={actions.compacting}
          shareToken={shareToken}
          activeMachineCode={split.activeMachineCode}
          mobileSessionsTrigger={mobileSessionsTrigger}
          closeDock={closeDock}
          onSelectSession={onSelectSession}
          onCreateNewSession={onCreateNewSession}
          onOpenMachine={split.openMachine}
          onOpenShare={() => setShareOpen(true)}
          onOpenRename={openRenameDialog}
          onCompact={() => void actions.handleCompact()}
          onFork={() => void actions.handleFork()}
          onClone={() => void actions.handleClone()}
          onExport={actions.handleExport}
        />

        <ChatMessageList
          isDock={isDock}
          sessionId={sessionId}
          blocks={blocks}
          running={stream.running}
          clockOffsetMs={stream.clockOffsetMs}
          activeSubagentId={split.activeSubagentId}
          activeFileId={split.activeFileId}
          targetMachineCode={actions.targetMachineCode}
          targetWorkDir={actions.targetWorkDir}
          archived={archived}
          detailLoading={stream.detailQuery.isLoading}
          sendTick={stream.sendTick}
          streamError={stream.streamError}
          evidencesMap={stream.evidencesMap}
          setLiveActions={stream.setLiveActions}
          onPreviewImg={setPreviewImg}
          onOpenKnowledgePreview={split.openKnowledgePreview}
          onOpenSubagent={split.openSubagent}
          onOpenMachine={split.openMachine}
          onOpenFile={split.openFile}
          onSendPrompt={(text) => void mq.handleSend(text)}
          onRewind={actions.handleRewind}
          onFork={actions.handleFork}
        />

        <ChatComposer
          isDock={isDock}
          sessionId={sessionId}
          hasMessages={hasMessages}
          archived={archived}
          running={stream.running}
          sending={mq.sending}
          stopping={mq.stopping}
          uploading={uploading}
          compacting={actions.compacting}
          input={input}
          setInput={setInput}
          cursorPos={cursorPos}
          setCursorPos={setCursorPos}
          pendingAsks={stream.pendingAsks}
          onResolveAsk={(rid) => stream.setPendingAsks((prev) => prev.filter((x) => x.request_id !== rid))}
          pageContext={pageContext}
          contextDismissed={contextDismissed}
          dismissPageContext={dismissPageContext}
          restorePageContext={restorePageContext}
          kbScopeChips={kbScopeChips}
          setKbScopeChips={setKbScopeChips}
          contextMentions={contextMentions}
          setContextMentions={setContextMentions}
          scopePickerOpen={scopePickerOpen}
          setScopePickerOpen={setScopePickerOpen}
          pendingAttachments={pendingAttachments}
          setPendingAttachments={setPendingAttachments}
          queuedSteers={stream.queuedSteers}
          queue={mq.queue}
          queuePaused={mq.queuePaused}
          setQueuePaused={mq.setQueuePaused}
          steeringId={mq.steeringId}
          activeSkills={activeSkills}
          activeMcpCount={activeMcpCount}
          contextUsage={stream.detailQuery.data?.context_usage}
          liveContextTokens={stream.liveContextTokens}
          permissionMode={actions.permissionMode}
          targetMachineCode={actions.targetMachineCode}
          targetWorkDir={actions.targetWorkDir}
          workspaceSkills={workspaceSkillsSnapshot}
          refreshingWorkspaceSkills={refreshingWorkspaceSkills || actions.patchingTarget}
          models={models}
          effectiveModelId={actions.effectiveModelId}
          effectiveModel={actions.effectiveModel}
          effectiveModelName={actions.effectiveModelName}
          effectiveThinking={actions.effectiveThinking}
          thinkingLevel={actions.thinkingLevel}
          onUploadFiles={handleUploadFiles}
          onSend={mq.handleSend}
          onDirectSteer={mq.handleDirectSteer}
          onSteerQueued={mq.handleSteerQueued}
          onRemoveQueued={mq.removeQueued}
          onAbort={mq.handleAbort}
          onOpenKnowledgePreview={split.openKnowledgePreview}
          onOpenFile={split.openFile}
          onPreviewImg={setPreviewImg}
          onOpenEnvironment={(tab) => {
            if (tab === 'skills') setSkillsInitialFilter('all')
            setEnvironmentOpen(tab)
          }}
          onRefreshWorkspaceSkills={() => void handleRefreshWorkspaceSkills()}
          onOpenWorkspaceSkills={() => {
            setSkillsInitialFilter('workspace')
            setEnvironmentOpen('skills')
          }}
          onCompact={actions.handleCompact}
          onFork={() => actions.handleFork()}
          onClone={actions.handleClone}
          onOpenRename={openRenameDialog}
          onExport={actions.handleExport}
          onCreateNewSession={onCreateNewSession}
          onPatchConfig={actions.handlePatchConfig}
          onRefreshBootstrap={onRefreshBootstrap}
        />
      </div>

      {showRightPane && (
        <>
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label="调整右侧分栏宽度"
            onPointerDown={split.startSplitResize}
            className={cn(
              'hidden w-1.5 shrink-0 cursor-col-resize items-center justify-center bg-border/60 transition-colors hover:bg-primary/40 md:flex',
              split.draggingSplit && 'bg-primary/60',
            )}
          >
            <span className="h-8 w-0.5 rounded-full bg-muted-foreground/40" />
          </div>
          <div
            className={cn(
              'h-full min-h-0 shrink-0 max-md:absolute max-md:inset-y-0 max-md:right-0 max-md:z-30 max-md:shadow-2xl',
              split.activePaneTab?.kind === 'machine'
                ? 'max-md:w-[min(96vw,56rem)]'
                : 'max-md:w-[min(92vw,42rem)]',
            )}
            style={{ width: `${split.sidePaneRatio}%` }}
          >
            <WorkspaceRightSplitPane
              activePaneTab={split.activePaneTab}
              openSubagentIds={split.openSubagentIds}
              openMachineCodes={split.openMachineCodes}
              openFiles={split.openFiles}
              subagentRunsById={subagentRunsById}
              kbViewerTarget={split.kbViewerTarget}
              clockOffsetMs={stream.clockOffsetMs}
              evidences={stream.evidencesMap}
              defaultWorkDir={actions.targetWorkDir}
              onEvidenceClick={handleOpenEvidence}
              onSelectSubagentTab={split.selectSubagentTab}
              onCloseSubagentTab={split.closeSubagent}
              onSelectMachineTab={split.selectMachineTab}
              onCloseMachineTab={split.closeMachine}
              onOpenMachine={split.openMachine}
              onSelectFileTab={split.selectFileTab}
              onCloseFileTab={split.closeFile}
              onOpenFile={split.openFile}
              onSelectKbTab={split.selectKbTab}
              onCloseKbTab={split.closeKbTab}
              onClosePane={split.closeRightPane}
              onLinkClick={handleSubagentLinkClick}
            />
          </div>
        </>
      )}

      <SessionDialogs
        isDock={isDock}
        sessionId={sessionId}
        shareToken={shareToken}
        shareOpen={shareOpen}
        onShareOpenChange={setShareOpen}
        renameOpen={renameOpen}
        onRenameOpenChange={setRenameOpen}
        renameValue={renameValue}
        onRenameValueChange={setRenameValue}
        previewImg={previewImg}
        onClosePreviewImg={() => setPreviewImg(null)}
        environmentOpen={environmentOpen}
        onEnvironmentOpenChange={setEnvironmentOpen}
        skillsInitialFilter={skillsInitialFilter}
        skills={skills}
        workspaceSkills={workspaceSkillsSnapshot}
        refreshingWorkspaceSkills={refreshingWorkspaceSkills || actions.patchingTarget}
        mcpServers={mcpServers}
        prefs={prefs}
        allowUserSkills={allowUserSkills}
        allowUserMcp={allowUserMcp}
        onRefreshWorkspaceSkills={() => void handleRefreshWorkspaceSkills()}
        onToggleWorkspaceSkill={handleToggleWorkspaceSkill}
        kbViewerTarget={split.kbViewerTarget}
        onCloseKbViewer={split.closeKbTab}
        activeDockSubagent={activeDockSubagent}
        activeDockMachineCode={activeDockMachineCode}
        activeDockFile={activeDockFile}
        defaultWorkDir={actions.targetWorkDir}
        clockOffsetMs={stream.clockOffsetMs}
        evidences={stream.evidencesMap}
        onEvidenceClick={handleOpenEvidence}
        onCloseDockSubagent={() => split.activeSubagentId && split.closeSubagent(split.activeSubagentId)}
        onCloseDockMachine={() => split.activeMachineCode && split.closeMachine(split.activeMachineCode)}
        onCloseDockFile={() => split.activeFileId && split.closeFile(split.activeFileId)}
        onOpenMachine={split.openMachine}
        onOpenFile={split.openFile}
        onLinkClick={handleSubagentLinkClick}
        onRefreshBootstrap={onRefreshBootstrap}
      />
    </div>
  )
}
