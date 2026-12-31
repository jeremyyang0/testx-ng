import { useCallback, useEffect, useRef, useState, type Dispatch, type MutableRefObject, type SetStateAction } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { buildKnowledgeScopePayload } from '@/features/knowledge/scope-picker'
import type { KbScopeChip } from '@/features/knowledge/types'
import { aiApi } from '../../api'
import { clearSessionDraft } from '../../draft-cache'
import type { ThinkingLevelKey } from '../../thinking'
import type {
  AttachmentRecord,
  ContextMention,
  PermissionMode,
  UserContextTag,
  UserMessageAttachment,
  UserMessageImage,
} from '../../types'
import type { LiveStreamBlock } from '../live-stream'
import type { OptimisticUserMessage, PendingSteerItem, QueuedMessage } from './render-blocks'

export function useMessageQueue({
  sessionId,
  isDock,
  archived,
  running,
  detailLoading,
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
  activePageContext,
  pendingDockPrompt,
  consumeDockPrompt,
  effectiveModelId,
  effectiveThinking,
  permissionMode,
  targetMachineCode,
  targetWorkDir,
  onEnsureSession,
  sendingRef,
  setRunning,
  setRunStartedAt,
  setOptimisticUser,
  setLiveBlocks,
  setStreamError,
  setSendTick,
  setQueuedSteers,
}: {
  sessionId: string | null
  isDock: boolean
  archived: boolean
  running: boolean
  detailLoading: boolean
  uploading: boolean
  input: string
  setInput: (next: string | ((prev: string) => string)) => void
  setCursorPos: Dispatch<SetStateAction<number | null>>
  pendingAttachments: AttachmentRecord[]
  setPendingAttachments: Dispatch<SetStateAction<AttachmentRecord[]>>
  kbScopeChips: KbScopeChip[]
  setKbScopeChips: Dispatch<SetStateAction<KbScopeChip[]>>
  contextMentions: ContextMention[]
  setContextMentions: Dispatch<SetStateAction<ContextMention[]>>
  setScopePickerOpen: Dispatch<SetStateAction<boolean>>
  activePageContext: Record<string, unknown> | null
  pendingDockPrompt: { text: string } | null
  consumeDockPrompt: () => { text: string } | null
  effectiveModelId: string
  effectiveThinking: ThinkingLevelKey
  permissionMode: PermissionMode
  targetMachineCode?: string | null
  targetWorkDir?: string | null
  onEnsureSession?: () => Promise<string>
  sendingRef: MutableRefObject<boolean>
  setRunning: Dispatch<SetStateAction<boolean>>
  setRunStartedAt: Dispatch<SetStateAction<number | null>>
  setOptimisticUser: Dispatch<SetStateAction<OptimisticUserMessage | null>>
  setLiveBlocks: Dispatch<SetStateAction<LiveStreamBlock[]>>
  setStreamError: Dispatch<SetStateAction<string | null>>
  setSendTick: Dispatch<SetStateAction<number>>
  setQueuedSteers: Dispatch<SetStateAction<PendingSteerItem[]>>
}) {
  const qc = useQueryClient()
  const [sending, setSending] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [queue, setQueue] = useState<QueuedMessage[]>([])
  const [queuePaused, setQueuePaused] = useState(false)
  const [steeringId, setSteeringId] = useState<number | null>(null)

  const queueSeqRef = useRef(0)
  const sessionIdRef = useRef(sessionId)
  const inputRef = useRef(input)
  useEffect(() => {
    sessionIdRef.current = sessionId
    inputRef.current = input
  })

  useEffect(() => {
    sendingRef.current = false
    setSending(false)
    setQueue([])
    setQueuePaused(false)
    setSteeringId(null)
  }, [sessionId, sendingRef])

  const prependReclaimedSteers = useCallback((texts: string[]) => {
    const reclaimedItems: QueuedMessage[] = texts.map((t) => ({
      id: ++queueSeqRef.current,
      text: t,
      kbScopeChips: [],
      contextMentions: [],
      attachments: [],
      pageContext: null,
    }))
    if (reclaimedItems.length > 0) {
      setQueue((prev) => [...reclaimedItems, ...prev])
    }
  }, [])

  const sendNow = useCallback(
    async (sid: string, item: Omit<QueuedMessage, 'id'> & { id?: number }, fromQueue: boolean) => {
      const attIds = item.attachments.map((a) => a.id)
      const optimisticImages: UserMessageImage[] = item.attachments
        .filter((a) => a.kind === 'image')
        .map((a, idx) => ({
          index: idx,
          mime_type: a.mime_type,
          url: `/api/v1/ai/workspace/attachments/${encodeURIComponent(a.id)}/content`,
          filename: a.filename,
        }))
      const optimisticAttachments: UserMessageAttachment[] = item.attachments
        .filter((a) => a.kind !== 'image')
        .map((a) => {
          const contentUrl = `/api/v1/ai/workspace/attachments/${encodeURIComponent(a.id)}/content`
          return {
            attachment_id: a.id,
            filename: a.filename,
            kind: a.kind,
            size_bytes: a.size_bytes,
            content_url: contentUrl,
            download_url: `${contentUrl}?download=1`,
          }
        })
      const kbScopePayload = buildKnowledgeScopePayload(item.kbScopeChips)
      const mentionsPayload = item.contextMentions.length > 0 ? item.contextMentions : undefined
      const optimisticTags: UserContextTag[] = [
        ...item.kbScopeChips.map((c) => ({
          kind: 'knowledge' as const,
          id: c.id,
          label: `${c.kind === 'space' ? '空间' : c.kind === 'kb' ? '知识库' : c.kind === 'code_path' ? '代码' : '文件'}：${c.label}`,
        })),
        ...item.contextMentions.map((m) => ({
          kind: m.kind,
          id: m.id,
          label: m.label,
          subtitle: m.subtitle,
          route: m.route,
        })),
      ]
      const finalText = item.text || '请分析我上传的附件'

      sendingRef.current = true
      setSending(true)
      setOptimisticUser({
        text: finalText,
        contextTags: optimisticTags.length > 0 ? optimisticTags : undefined,
        images: optimisticImages.length > 0 ? optimisticImages : undefined,
        attachments: optimisticAttachments.length > 0 ? optimisticAttachments : undefined,
      })
      setLiveBlocks([])
      setStreamError(null)
      setRunStartedAt(Date.now())
      setRunning(true)
      setSendTick((n) => n + 1)

      try {
        await aiApi.prompt(sid, {
          text: finalText,
          attachment_ids: attIds,
          page_context: item.pageContext ? { ...item.pageContext } : undefined,
          knowledge_scope: kbScopePayload,
          context_mentions: mentionsPayload,
          model_id: effectiveModelId || undefined,
          thinking_level: effectiveThinking,
          permission_mode: permissionMode,
          target_machine_code: targetMachineCode ?? '',
          target_work_dir: targetMachineCode ? (targetWorkDir ?? '') : '',
        })
        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      } catch (e) {
        if (sessionIdRef.current !== sid) return
        setRunning(false)
        setRunStartedAt(null)
        setOptimisticUser(null)
        if (
          fromQueue ||
          item.attachments.length > 0 ||
          item.kbScopeChips.length > 0 ||
          item.contextMentions.length > 0 ||
          inputRef.current.trim()
        ) {
          const restored: QueuedMessage = {
            id: item.id ?? ++queueSeqRef.current,
            text: item.text,
            kbScopeChips: item.kbScopeChips,
            contextMentions: item.contextMentions,
            attachments: item.attachments,
            pageContext: item.pageContext,
          }
          setQueue((prev) => [restored, ...prev])
          setQueuePaused(true)
        } else {
          setInput(item.text)
        }
        toast.error((e as Error).message)
      } finally {
        if (sessionIdRef.current === sid) {
          sendingRef.current = false
          setSending(false)
        }
      }
    },
    [
      effectiveModelId,
      effectiveThinking,
      permissionMode,
      targetMachineCode,
      targetWorkDir,
      qc,
      setInput,
      sendingRef,
      setOptimisticUser,
      setLiveBlocks,
      setStreamError,
      setRunStartedAt,
      setRunning,
      setSendTick,
    ],
  )

  const handleDirectSteer = useCallback(
    async (text: string) => {
      const trimmed = text.trim()
      if (!trimmed || !sessionId || archived || sending) return
      if (pendingAttachments.length > 0 || kbScopeChips.length > 0 || contextMentions.length > 0) {
        toast.info('带知识范围、平台引用或附件的消息不能中途引导，请直接回车加入排队发送')
        return
      }
      try {
        const res = await aiApi.steer(sessionId, trimmed)
        setInput('')
        clearSessionDraft(sessionId)
        setCursorPos(0)
        if (res.steered !== false && res.ok) {
          const id = res.entry_id || `steer-${Date.now()}-${trimmed}`
          setQueuedSteers((prev) => (prev.some((x) => x.id === id) ? prev : [...prev, { id, text: trimmed }]))
          toast.info('已引导，模型将在下一步读取')
        } else {
          await sendNow(
            sessionId,
            {
              text: trimmed,
              kbScopeChips: [],
              contextMentions: [],
              attachments: [],
              pageContext: activePageContext ? { ...activePageContext } : null,
            },
            false,
          )
        }
      } catch (e) {
        toast.error((e as Error).message)
      }
    },
    [
      sessionId,
      archived,
      sending,
      pendingAttachments,
      kbScopeChips,
      contextMentions,
      setInput,
      setCursorPos,
      setQueuedSteers,
      sendNow,
      activePageContext,
    ],
  )

  const handleSend = useCallback(
    async (overrideText?: string) => {
      const text = (overrideText ?? input).trim()
      if ((!text && pendingAttachments.length === 0) || archived || uploading) return

      let sid = sessionId
      if (!sid && onEnsureSession) {
        try {
          sid = await onEnsureSession()
        } catch (e) {
          toast.error((e as Error).message)
          return
        }
      }
      if (!sid) return

      const snapshot: QueuedMessage = {
        id: ++queueSeqRef.current,
        text,
        kbScopeChips: [...kbScopeChips],
        contextMentions: [...contextMentions],
        attachments: [...pendingAttachments],
        pageContext: activePageContext ? { ...activePageContext } : null,
      }

      if (overrideText === undefined) {
        setInput('')
        clearSessionDraft(sid)
        if (sessionId !== sid) clearSessionDraft(sessionId)
        setCursorPos(0)
      }
      setPendingAttachments([])
      setKbScopeChips([])
      setContextMentions([])
      setScopePickerOpen(false)

      if (!running && !sending) setQueuePaused(false)
      if (running || sending || queue.length > 0) {
        setQueue((prev) => [...prev, snapshot])
        return
      }

      await sendNow(sid, snapshot, false)
    },
    [
      input,
      pendingAttachments,
      kbScopeChips,
      contextMentions,
      archived,
      uploading,
      sessionId,
      onEnsureSession,
      running,
      sending,
      queue.length,
      activePageContext,
      setInput,
      setCursorPos,
      setPendingAttachments,
      setKbScopeChips,
      setContextMentions,
      setScopePickerOpen,
      sendNow,
    ],
  )

  const queueHead = queue[0]
  const canDrainQueue =
    Boolean(queueHead) &&
    !running &&
    !sending &&
    !queuePaused &&
    Boolean(sessionId) &&
    !archived &&
    !detailLoading
  useEffect(() => {
    if (!canDrainQueue || !queueHead || !sessionId) return
    setQueue((prev) => prev.filter((item) => item.id !== queueHead.id))
    void sendNow(sessionId, queueHead, true)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canDrainQueue, queueHead])

  useEffect(() => {
    if (!isDock || !pendingDockPrompt || !sessionId || running || archived) return
    const req = consumeDockPrompt()
    if (req?.text) void handleSend(req.text)
  }, [isDock, pendingDockPrompt, sessionId, running, archived, consumeDockPrompt, handleSend])

  const removeQueued = useCallback((id: number) => {
    setQueue((prev) => prev.filter((item) => item.id !== id))
  }, [])

  const handleSteerQueued = useCallback(
    async (item: QueuedMessage) => {
      if (!sessionId || steeringId !== null || sending || archived) return
      const hasExtras =
        item.attachments.length > 0 || item.kbScopeChips.length > 0 || item.contextMentions.length > 0
      if (hasExtras && running) {
        toast.info('带知识范围、平台引用或附件的消息不能中途引导，请等待当前回复结束后按顺序发送')
        return
      }
      if (!running) {
        removeQueued(item.id)
        setQueuePaused(false)
        await sendNow(sessionId, item, true)
        return
      }
      setSteeringId(item.id)
      try {
        const res = await aiApi.steer(sessionId, item.text)
        if (res.steered !== false && res.ok) {
          removeQueued(item.id)
          const id = res.entry_id || `steer-${Date.now()}-${item.id}`
          setQueuedSteers((prev) => (prev.some((x) => x.id === id) ? prev : [...prev, { id, text: item.text }]))
          toast.info('已引导，模型将在下一步读取')
        } else {
          removeQueued(item.id)
          await sendNow(sessionId, item, true)
        }
      } catch (e) {
        toast.error((e as Error).message)
      } finally {
        setSteeringId(null)
      }
    },
    [sessionId, steeringId, sending, archived, running, removeQueued, sendNow, setQueuedSteers],
  )

  const handleAbort = useCallback(async () => {
    if (!sessionId || stopping) return
    setStopping(true)
    if (queue.length > 0) setQueuePaused(true)
    try {
      const res = await aiApi.abort(sessionId)
      setRunning(false)
      setRunStartedAt(null)
      if (res.reclaimed_steer?.length) {
        setInput((prev) => [prev, ...res.reclaimed_steer].filter(Boolean).join('\n'))
        toast.info('已中止运行，未送达的引导已退回输入框')
      } else {
        toast.info('已停止生成')
      }
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setStopping(false)
    }
  }, [sessionId, stopping, queue.length, setRunning, setRunStartedAt, setInput])

  return {
    sending,
    stopping,
    queue,
    queuePaused,
    setQueuePaused,
    steeringId,
    prependReclaimedSteers,
    handleSend,
    handleDirectSteer,
    handleSteerQueued,
    removeQueued,
    handleAbort,
  }
}
