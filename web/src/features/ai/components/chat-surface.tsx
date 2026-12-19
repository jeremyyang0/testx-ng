import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type DragEvent as ReactDragEvent,
  type ReactNode,
} from 'react'
import { useNavigate } from 'react-router-dom'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowUp,
  Camera,
  Check,
  ChevronDown,
  ChevronRight,
  Compass,
  Copy,
  Download,
  FileText,
  Gauge,
  GitBranch,
  Image as ImageIcon,
  LoaderCircle,
  Maximize2,
  MessageSquarePlus,
  Minimize2,
  MoreHorizontal,
  Paperclip,
  Pencil,
  Plug,
  Puzzle,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Square,
  X,
  Zap,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuPortal,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyContent, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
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
import { Separator } from '@/components/ui/separator'
import { SidebarTrigger } from '@/components/ui/sidebar'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'
import { AiMarkIcon } from '@/shared/ai-icons'
import { describeWorkspaceTool, toolTitle } from '@/shared/tool-summary'
import { aiApi, authBlobUrl, subscribeSessionEvents } from '../api'
import { useWorkspaceShell } from '../dock-context'
import { clearSessionDraft, getSessionDraft, setSessionDraft } from '../draft-cache'
import { PetAvatar } from '../page-pet'
import {
  PERMISSION_MODE_META,
  THINKING_LEVEL_META,
  formatThinkingShort,
  normalizeDefaultThinkingLevel,
  normalizePermissionMode,
  normalizeThinkingLevels,
  resolveThinkingForModel,
  type ThinkingLevelKey,
} from '../thinking'
import type {
  ActionAuditRecord,
  ActionCardPayload,
  AiModelRecord,
  AiSessionRecord,
  AskUserRequestPayload,
  AttachmentRecord,
  DataViewPayload,
  DisplayMessage,
  McpServerRecord,
  PermissionMode,
  ScreenshotCardPayload,
  SkillRecord,
  UserWorkspacePrefs,
} from '../types'
import { ActionApprovalCard } from './action-approval-card'
import { AskUserCard } from './ask-user-card'
import { DataViewCard } from './data-view-card'
import { MessageActions } from './message-actions'
import {
  ActivityGroup,
  MarkdownMessage,
  ScrollHoldContext,
  SkillLoadedMarker,
  TurnStatus,
  type ActivityItem,
  type SkillLoadedInfo,
} from './message-parts'
import { McpDialog, SkillsDialog } from './skills-mcp-modals'
import {
  SlashCommandMenu,
  buildSlashCommands,
  filterSlashCommands,
  matchSlashTrigger,
  type SlashCommandItem,
} from './slash-menu'

const COMPOSER_TOOL =
  'ws-press h-7 gap-1.5 rounded-md border-transparent bg-transparent px-2.5 text-xs font-normal text-foreground/70 shadow-none hover:bg-muted hover:text-foreground dark:border-transparent dark:bg-transparent dark:hover:bg-muted'

const COLLAPSE_HOLD_MS = 320

function providerAccent(provider?: string): string {
  switch ((provider || '').toLowerCase()) {
    case 'openai':
      return 'text-emerald-600 dark:text-emerald-400'
    case 'deepseek':
      return 'text-blue-600 dark:text-blue-400'
    case 'qwen':
    case 'vllm':
      return 'text-violet-600 dark:text-violet-400'
    case 'zhipu':
      return 'text-indigo-600 dark:text-indigo-400'
    case 'openrouter':
      return 'text-amber-600 dark:text-amber-400'
    default:
      return 'text-primary'
  }
}

function FollowOnSend({ signal }: { signal: number }) {
  const { scrollToEnd } = useMessageScroller()
  useEffect(() => {
    if (signal > 0) scrollToEnd({ behavior: 'smooth' })
  }, [signal, scrollToEnd])
  return null
}

type RenderedBlock =
  | { kind: 'user'; id: string; text: string; entryId?: string }
  | { kind: 'activity'; id: string; items: ActivityItem[]; pending?: boolean }
  | { kind: 'skill'; id: string; skill: SkillLoadedInfo }
  | { kind: 'action'; id: string; card: ActionCardPayload }
  | { kind: 'data_view'; id: string; data: DataViewPayload }
  | { kind: 'screenshot'; id: string; shot: ScreenshotCardPayload }
  | { kind: 'assistant'; id: string; text: string; entryId?: string; streaming?: boolean; isTurnEnd?: boolean }
  | { kind: 'compaction'; id: string; text: string }
  | { kind: 'status'; id: string; text: string; failed?: boolean }

function extractAuditFromDetails(details: Record<string, unknown>): ActionAuditRecord | null {
  const raw = details.audit
  if (!raw || typeof raw !== 'object') return null
  const rec = raw as Record<string, unknown>
  if (typeof rec.id !== 'string' || !rec.id.trim()) return null
  return raw as ActionAuditRecord
}

function extractDataViewFromDetails(
  idFallback: string,
  details: Record<string, unknown>,
): DataViewPayload | null {
  const nested = details.data_view
  if (nested && typeof nested === 'object') {
    const dv = nested as Record<string, unknown>
    if (Array.isArray(dv.columns) && Array.isArray(dv.rows)) {
      return {
        id: typeof dv.id === 'string' && dv.id ? dv.id : idFallback,
        title: typeof dv.title === 'string' && dv.title ? dv.title : '统计分析结果',
        dataset: typeof dv.dataset === 'string' ? dv.dataset : '',
        columns: dv.columns as DataViewPayload['columns'],
        rows: dv.rows as DataViewPayload['rows'],
        truncated: Boolean(dv.truncated),
        chart_hint: typeof dv.chart_hint === 'string' ? dv.chart_hint : undefined,
      }
    }
  }
  if (Array.isArray(details.columns) && Array.isArray(details.rows)) {
    return {
      id: idFallback,
      title: typeof details.title === 'string' && details.title ? details.title : '统计分析结果',
      dataset: typeof details.dataset === 'string' ? details.dataset : '',
      columns: details.columns as DataViewPayload['columns'],
      rows: details.rows as DataViewPayload['rows'],
      truncated: Boolean(details.truncated),
      chart_hint: typeof details.chart_hint === 'string' ? details.chart_hint : undefined,
    }
  }
  return null
}

function extractScreenshotFromDetails(details: Record<string, unknown>): ScreenshotCardPayload | null {
  if (typeof details.machine_code !== 'string' || !details.machine_code.trim()) return null
  if (!details.image_url && !details.attachment_id) return null
  return {
    machine_code: details.machine_code,
    width: Number(details.width || 0),
    height: Number(details.height || 0),
    backend: typeof details.backend === 'string' ? details.backend : 'unknown',
    attachment_id: typeof details.attachment_id === 'string' ? details.attachment_id : undefined,
    image_url: typeof details.image_url === 'string' ? details.image_url : null,
    compressed_bytes: typeof details.compressed_bytes === 'number' ? details.compressed_bytes : undefined,
  }
}

function buildRenderedBlocks(
  messages: DisplayMessage[],
  live: {
    running: boolean
    optimisticUser: string | null
    thinking: string
    text: string
    tools: ActivityItem[]
    skills: SkillLoadedInfo[]
    actions: ActionCardPayload[]
    dataViews: DataViewPayload[]
    screenshots: ScreenshotCardPayload[]
  },
  persisted: {
    audits: ActionAuditRecord[]
    cards: Array<{ type: string; data: unknown; timestamp: number }>
  },
): RenderedBlock[] {
  const blocks: RenderedBlock[] = []
  let pendingActivity: ActivityItem[] = []
  let pendingCards: Array<
    | { kind: 'action'; id: string; card: ActionCardPayload }
    | { kind: 'data_view'; id: string; data: DataViewPayload }
    | { kind: 'screenshot'; id: string; shot: ScreenshotCardPayload }
  > = []

  const auditsById = new Map<string, ActionAuditRecord>()
  for (const a of persisted.audits) {
    if (a?.id) auditsById.set(a.id, a)
  }
  const liveActionsById = new Map<string, ActionCardPayload>()
  for (const c of live.actions) {
    if (c?.audit?.id) liveActionsById.set(c.audit.id, c)
  }

  const placedAuditIds = new Set<string>()
  const placedDataViewIds = new Set<string>()
  const placedShotKeys = new Set<string>()

  const flushActivity = (keyPrefix: string) => {
    if (pendingActivity.length > 0) {
      blocks.push({ kind: 'activity', id: `${keyPrefix}-act-${blocks.length}`, items: pendingActivity })
      pendingActivity = []
    }
    if (pendingCards.length > 0) {
      blocks.push(...pendingCards)
      pendingCards = []
    }
  }

  for (let i = 0; i < messages.length; i += 1) {
    const m = messages[i]
    if (m.role === 'user') {
      flushActivity(m.id)
      blocks.push({ kind: 'user', id: m.id, text: m.text, entryId: m.id })
    } else if (m.role === 'tool') {
      const details = (m.details && typeof m.details === 'object' ? m.details : {}) as Record<string, unknown>
      const summary = describeWorkspaceTool(m.tool_name || 'tool')
      const state = m.is_error ? 'failed' : 'done'
      if (m.tool_name === 'load_skill' && !m.is_error) {
        flushActivity(m.id)
        const skillName =
          (typeof details.name === 'string' && details.name.trim()) ||
          (typeof details.slug === 'string' && details.slug.trim()) ||
          summary.target ||
          '业务技能'
        const skillFile = typeof details.file === 'string' && details.file.trim() ? details.file.trim() : undefined
        const skillDesc =
          (typeof details.description === 'string' && details.description.trim()) ||
          m.text?.slice(0, 240)
        blocks.push({
          kind: 'skill',
          id: `skill-${m.id}`,
          skill: { name: skillName, file: skillFile, description: skillDesc },
        })
      } else {
        pendingActivity.push({
          id: m.id,
          role: 'tool',
          title: toolTitle(summary, state),
          text: m.text || '',
          tool: { ...summary, state },
        })

        // 将工具产出的审批卡片、数据图表、测试机截屏内联插入到该轮工具活动下方，不再堆叠在会话底部
        if (!m.is_error && m.tool_name === 'capability_invoke') {
          const detailAudit = extractAuditFromDetails(details)
          if (detailAudit && !placedAuditIds.has(detailAudit.id)) {
            placedAuditIds.add(detailAudit.id)
            const liveCard = liveActionsById.get(detailAudit.id)
            const latestAudit = auditsById.get(detailAudit.id) ?? liveCard?.audit ?? detailAudit
            const autoExec = Boolean(
              liveCard?.auto_executed ??
                details.auto_executed ??
                (typeof m.text === 'string' && m.text.startsWith('Bypass 模式已')),
            )
            const card: ActionCardPayload = {
              audit: latestAudit,
              spec: liveCard?.spec ?? (details.spec as ActionCardPayload['spec']),
              previews: liveCard?.previews ?? (details.previews as ActionCardPayload['previews']),
              errors: liveCard?.errors ?? (details.errors as ActionCardPayload['errors']),
              auto_executed: autoExec || undefined,
            }
            pendingCards.push({ kind: 'action', id: `action-${detailAudit.id}`, card })
          }

          const shot = extractScreenshotFromDetails(details)
          if (shot) {
            const shotKey = shot.attachment_id || `${shot.machine_code}-${m.id}`
            if (!placedShotKeys.has(shotKey)) {
              placedShotKeys.add(shotKey)
              pendingCards.push({ kind: 'screenshot', id: `shot-${m.id}`, shot })
            }
          }
        } else if (!m.is_error && m.tool_name === 'analytics_query') {
          const dv = extractDataViewFromDetails(`dv-${m.id}`, details)
          if (dv && !placedDataViewIds.has(dv.id)) {
            placedDataViewIds.add(dv.id)
            pendingCards.push({ kind: 'data_view', id: `dv-${dv.id}`, data: dv })
          }
        }
      }
    } else if (m.role === 'platform_action') {
      flushActivity(m.id)
      blocks.push({ kind: 'status', id: m.id, text: m.text, failed: Boolean(m.is_error) })
    } else if (m.role === 'compaction') {
      flushActivity(m.id)
      blocks.push({ kind: 'compaction', id: m.id, text: m.text })
    } else if (m.role === 'assistant') {
      if (pendingCards.length > 0) {
        flushActivity(`${m.id}-pre`)
      }
      if (m.thinking?.trim()) {
        pendingActivity.push({
          id: `${m.id}-think`,
          role: 'thinking',
          title: '思考过程',
          text: m.thinking,
        })
      }
      if (m.tool_calls?.length) {
        for (const tc of m.tool_calls) {
          const summary = describeWorkspaceTool(tc.name, tc.arguments)
          // 仅做参数补充，真正工具结果行由后续 role=tool 提供；若紧跟没有结果行则仍保留摘要
          const hasResultLater = messages.slice(i + 1, i + 8).some((x) => x.role === 'tool' && x.tool_name === tc.name)
          if (!hasResultLater) {
            pendingActivity.push({
              id: `${m.id}-tc-${tc.id}`,
              role: 'tool',
              title: toolTitle(summary, 'done'),
              text: typeof tc.arguments === 'string' ? tc.arguments : JSON.stringify(tc.arguments ?? {}, null, 2),
              tool: { ...summary, state: 'done' },
            })
          }
        }
      }
      if (m.text?.trim()) {
        flushActivity(m.id)
        blocks.push({
          kind: 'assistant',
          id: m.id,
          text: m.text,
          entryId: m.id,
          streaming: false,
        })
      }
    }
  }
  flushActivity('hist-tail')

  // 标记每轮最后一条助手消息（显示分叉按钮）
  for (let i = 0; i < blocks.length; i += 1) {
    if (blocks[i].kind === 'assistant') {
      const nextUser = blocks.slice(i + 1).findIndex((b) => b.kind === 'user')
      const rest = nextUser === -1 ? blocks.slice(i + 1) : blocks.slice(i + 1, i + 1 + nextUser)
      if (!rest.some((b) => b.kind === 'assistant')) {
        ;(blocks[i] as Extract<RenderedBlock, { kind: 'assistant' }>).isTurnEnd = true
      }
    }
  }

  // 进行中的实时草稿块（包含当前轮刚生成的审批卡片、图表与截图）
  if (live.running) {
    const lastHistUser = [...messages].reverse().find((m) => m.role === 'user')
    if (live.optimisticUser && lastHistUser?.text !== live.optimisticUser) {
      blocks.push({ kind: 'user', id: '__draft_user__', text: live.optimisticUser })
    }
    const liveItems: ActivityItem[] = []
    if (live.thinking) {
      liveItems.push({
        id: '__draft_think__',
        role: 'thinking',
        title: '思考过程',
        text: live.thinking,
        pending: !live.text && live.tools.length === 0,
      })
    }
    liveItems.push(...live.tools)
    if (
      liveItems.length > 0 ||
      (!live.text && live.skills.length === 0 && live.actions.length === 0 && live.dataViews.length === 0)
    ) {
      blocks.push({
        kind: 'activity',
        id: '__draft_activity__',
        items: liveItems,
        pending: !live.text,
      })
    }
    for (let idx = 0; idx < live.skills.length; idx += 1) {
      blocks.push({
        kind: 'skill',
        id: `__draft_skill_${idx}__`,
        skill: live.skills[idx],
      })
    }
    for (const card of live.actions) {
      if (!card?.audit?.id || placedAuditIds.has(card.audit.id)) continue
      placedAuditIds.add(card.audit.id)
      blocks.push({ kind: 'action', id: `action-${card.audit.id}`, card })
    }
    for (const shot of live.screenshots) {
      const key = shot.attachment_id || shot.machine_code
      if (placedShotKeys.has(key)) continue
      placedShotKeys.add(key)
      blocks.push({ kind: 'screenshot', id: `__draft_shot_${key}`, shot })
    }
    for (const dv of live.dataViews) {
      if (!dv?.id || placedDataViewIds.has(dv.id)) continue
      placedDataViewIds.add(dv.id)
      blocks.push({ kind: 'data_view', id: `dv-${dv.id}`, data: dv })
    }
    if (live.text) {
      blocks.push({
        kind: 'assistant',
        id: '__draft_assistant__',
        text: live.text,
        streaming: true,
      })
    }
  }

  // 兜底：若存在未能匹配到历史工具条目的孤立卡片（如压缩后或旧版本会话），仍按原时间保底展示
  for (const card of persisted.cards) {
    if (card.type === 'data_view') {
      const dv = card.data as DataViewPayload
      if (dv?.id && !placedDataViewIds.has(dv.id)) {
        placedDataViewIds.add(dv.id)
        blocks.push({ kind: 'data_view', id: `dv-${dv.id}`, data: dv })
      }
    } else if (card.type === 'screenshot_captured') {
      const shot = card.data as ScreenshotCardPayload
      const key = shot?.attachment_id || shot?.machine_code
      if (key && !placedShotKeys.has(key)) {
        placedShotKeys.add(key)
        blocks.push({ kind: 'screenshot', id: `shot-orphan-${key}`, shot })
      }
    }
  }
  for (const audit of persisted.audits) {
    if (!audit?.id || placedAuditIds.has(audit.id)) continue
    placedAuditIds.add(audit.id)
    const liveCard = liveActionsById.get(audit.id)
    blocks.push({
      kind: 'action',
      id: `action-${audit.id}`,
      card: liveCard ? { ...liveCard, audit } : { audit },
    })
  }
  for (const card of live.actions) {
    if (!card?.audit?.id || placedAuditIds.has(card.audit.id)) continue
    placedAuditIds.add(card.audit.id)
    blocks.push({ kind: 'action', id: `action-${card.audit.id}`, card })
  }

  return blocks
}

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

  const viewportRef = useRef<HTMLDivElement>(null)
  const fileInputRef = useRef<HTMLInputElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const holdFrame = useRef(0)
  const fileDragDepth = useRef(0)

  const [input, setInputState] = useState(() => getSessionDraft(sessionId))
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
  useEffect(() => {
    setInputState(getSessionDraft(sessionId))
  }, [sessionId])
  const [cursorPos, setCursorPos] = useState<number | null>(null)
  const [slashDismissed, setSlashDismissed] = useState(false)
  const [slashIndex, setSlashIndex] = useState(0)
  const [modelId, setModelId] = useState<string>(defaultModelId || '')
  const [thinkingLevel, setThinkingLevel] = useState<string>(defaultThinking || 'medium')
  const [permissionMode, setPermissionMode] = useState<PermissionMode>(
    normalizePermissionMode(defaultPermissionMode),
  )
  const [modelPickerOpen, setModelPickerOpen] = useState(false)
  const [compacting, setCompacting] = useState(false)
  const [renameOpen, setRenameOpen] = useState(false)
  const [renameValue, setRenameValue] = useState('')
  const [pendingAttachments, setPendingAttachments] = useState<AttachmentRecord[]>([])
  const [uploading, setUploading] = useState(false)
  const [fileDragOver, setFileDragOver] = useState(false)
  const [sendTick, setSendTick] = useState(0)
  const [environmentOpen, setEnvironmentOpen] = useState<'skills' | 'mcp' | null>(null)
  const [previewImg, setPreviewImg] = useState<{ url: string; title: string } | null>(null)

  // 流式瞬态状态
  const [running, setRunning] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [optimisticUser, setOptimisticUser] = useState<string | null>(null)
  const [streamThinking, setStreamThinking] = useState('')
  const [streamText, setStreamText] = useState('')
  const [liveTools, setLiveTools] = useState<ActivityItem[]>([])
  const [liveSkills, setLiveSkills] = useState<SkillLoadedInfo[]>([])
  const [liveActions, setLiveActions] = useState<ActionCardPayload[]>([])
  const [liveDataViews, setLiveDataViews] = useState<DataViewPayload[]>([])
  const [liveScreenshots, setLiveScreenshots] = useState<ScreenshotCardPayload[]>([])
  const [pendingAsks, setPendingAsks] = useState<AskUserRequestPayload[]>([])
  const [queuedSteers, setQueuedSteers] = useState<string[]>([])
  const [streamError, setStreamError] = useState<string | null>(null)

  const detailQuery = useQuery({
    queryKey: ['ai-session-detail', sessionId],
    queryFn: () => aiApi.getSession(sessionId!),
    enabled: Boolean(sessionId),
  })

  const sessionMeta = detailQuery.data?.session || sessions.find((s) => s.id === sessionId) || null
  const archived = Boolean(sessionMeta?.is_archived)

  useEffect(() => {
    if (detailQuery.data) {
      setRunning(detailQuery.data.running)
      if (detailQuery.data.session.model_id) setModelId(detailQuery.data.session.model_id)
      if (detailQuery.data.session.thinking_level) setThinkingLevel(detailQuery.data.session.thinking_level)
      if (detailQuery.data.session.permission_mode) {
        setPermissionMode(normalizePermissionMode(detailQuery.data.session.permission_mode))
      }
    }
  }, [detailQuery.data])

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

  // 切换会话时重置瞬态流式状态并订阅 SSE
  useEffect(() => {
    setOptimisticUser(null)
    setStreamThinking('')
    setStreamText('')
    setLiveTools([])
    setLiveSkills([])
    setLiveActions([])
    setLiveDataViews([])
    setLiveScreenshots([])
    setPendingAsks([])
    setQueuedSteers([])
    setStreamError(null)
    if (!sessionId) return

    const unsub = subscribeSessionEvents(sessionId, 0, (ev, data) => {
      const payload = (data && typeof data === 'object' ? data : {}) as Record<string, unknown>
      switch (ev) {
        case 'agent_start':
        case 'turn_start':
          setRunning(true)
          setStreamError(null)
          break
        case 'thinking_delta':
          setStreamThinking((prev) => prev + String(payload.delta || ''))
          break
        case 'text_delta':
          setStreamText((prev) => prev + String(payload.delta || ''))
          break
        case 'tool_start': {
          const toolName = String(payload.tool_name || 'tool')
          const summary = describeWorkspaceTool(toolName, payload.args ?? payload.arguments)
          const id = String(payload.tool_call_id || `live-tool-${Date.now()}-${Math.random()}`)
          setLiveTools((prev) => [
            ...prev,
            {
              id,
              role: 'tool',
              title: toolTitle(summary, 'running'),
              text: '',
              pending: true,
              tool: { ...summary, state: 'running' },
            },
          ])
          break
        }
        case 'tool_end': {
          const toolName = String(payload.tool_name || 'tool')
          const callId = payload.tool_call_id ? String(payload.tool_call_id) : null
          const isErr = Boolean(payload.is_error)
          setLiveTools((prev) => {
            const idx = callId
              ? prev.findIndex((t) => t.id === callId)
              : [...prev].reverse().findIndex((t) => t.pending)
            const targetIdx = callId ? idx : idx === -1 ? -1 : prev.length - 1 - idx
            if (targetIdx === -1) return prev
            // load_skill 成功时由独立 SkillLoadedMarker 胶囊呈现，避免工具列表重复展示
            if (toolName === 'load_skill' && !isErr) {
              return [...prev.slice(0, targetIdx), ...prev.slice(targetIdx + 1)]
            }
            const cur = prev[targetIdx]
            const summary = cur.tool ?? describeWorkspaceTool(toolName)
            const nextState = isErr ? 'failed' : 'done'
            const updated: ActivityItem = {
              ...cur,
              pending: false,
              title: toolTitle(summary, nextState),
              text: typeof payload.preview === 'string' ? payload.preview : cur.text,
              tool: { ...summary, state: nextState },
            }
            return [...prev.slice(0, targetIdx), updated, ...prev.slice(targetIdx + 1)]
          })
          break
        }
        case 'skill_loaded': {
          const skillName =
            (typeof payload.name === 'string' && payload.name.trim()) ||
            (typeof payload.slug === 'string' && payload.slug.trim()) ||
            '业务技能'
          const skillFile = typeof payload.file === 'string' && payload.file.trim() ? payload.file.trim() : undefined
          const skillDesc =
            typeof payload.description === 'string' && payload.description.trim()
              ? payload.description.trim()
              : undefined
          setLiveSkills((prev) => {
            if (prev.some((s) => s.name === skillName && s.file === skillFile)) return prev
            return [...prev, { name: skillName, file: skillFile, description: skillDesc }]
          })
          break
        }
        case 'action_card':
          setLiveActions((prev) => {
            const card = data as ActionCardPayload
            const idx = prev.findIndex((x) => x.audit.id === card.audit.id)
            if (idx >= 0) return [...prev.slice(0, idx), card, ...prev.slice(idx + 1)]
            return [...prev, card]
          })
          break
        case 'session_compacted':
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          break
        case 'data_view':
          setLiveDataViews((prev) => [...prev, data as DataViewPayload])
          break
        case 'screenshot_captured':
          setLiveScreenshots((prev) => [...prev, data as ScreenshotCardPayload])
          break
        case 'ui_request':
          setPendingAsks((prev) => [...prev, data as AskUserRequestPayload])
          break
        case 'ui_resolved':
          setPendingAsks((prev) => prev.filter((x) => x.request_id !== payload.request_id))
          break
        case 'steer_enqueued':
          if (typeof payload.text === 'string') {
            setQueuedSteers((prev) => [...prev, payload.text as string])
          }
          break
        case 'action_updated':
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          break
        case 'run_completed':
        case 'aborted':
          setRunning(false)
          setOptimisticUser(null)
          setStreamThinking('')
          setStreamText('')
          setLiveTools([])
          setLiveSkills([])
          setLiveDataViews([])
          setLiveScreenshots([])
          setQueuedSteers([])
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
          break
        case 'run_error':
          setRunning(false)
          setStreamError(String(payload.message || '执行出错'))
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          break
      }
    })
    return unsub
  }, [sessionId, qc])

  const effectiveModelId = useMemo(() => {
    if (modelId && models.some((m) => m.id === modelId)) return modelId
    if (defaultModelId && models.some((m) => m.id === defaultModelId)) return defaultModelId
    return models.find((m) => m.is_default)?.id || models[0]?.id || ''
  }, [modelId, defaultModelId, models])
  const effectiveModel = useMemo(
    () => models.find((m) => m.id === effectiveModelId) ?? null,
    [models, effectiveModelId],
  )
  const effectiveModelName = effectiveModel?.name || '系统默认模型'
  const effectiveThinking: ThinkingLevelKey = useMemo(
    () => resolveThinkingForModel(thinkingLevel, effectiveModel),
    [thinkingLevel, effectiveModel],
  )

  const activePageContext = isDock && !contextDismissed ? pageContext : null

  const disabledSkillSet = useMemo(() => new Set(prefs.disabled_skill_ids || []), [prefs.disabled_skill_ids])
  const disabledMcpSet = useMemo(() => new Set(prefs.disabled_mcp_ids || []), [prefs.disabled_mcp_ids])
  const activeSkills = useMemo(
    () => [...skills.global, ...skills.user].filter((s) => s.is_enabled && !disabledSkillSet.has(s.id)),
    [skills, disabledSkillSet],
  )
  const activeMcpCount = useMemo(
    () => [...mcpServers.global, ...mcpServers.user].filter((m) => m.is_enabled && !disabledMcpSet.has(m.id)).length,
    [mcpServers, disabledMcpSet],
  )

  const handleUploadFiles = async (files: FileList | File[]) => {
    const arr = Array.from(files)
    if (!arr.length || archived || running) return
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

  const handleSend = useCallback(
    async (overrideText?: string) => {
      const text = (overrideText ?? input).trim()
      if ((!text && pendingAttachments.length === 0) || archived) return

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

      if (running) {
        try {
          await aiApi.steer(sid, text)
          if (overrideText === undefined) {
            setInput('')
            clearSessionDraft(sid)
          }
          toast.info('已引导，模型将在下一步读取')
        } catch (e) {
          toast.error((e as Error).message)
        }
        return
      }

      if (overrideText === undefined) {
        setInput('')
        clearSessionDraft(sid)
        setCursorPos(0)
      }
      const attIds = pendingAttachments.map((a) => a.id)
      setPendingAttachments([])
      setOptimisticUser(text || '请分析我上传的附件')
      setStreamThinking('')
      setStreamText('')
      setLiveTools([])
      setLiveSkills([])
      setStreamError(null)
      setRunning(true)
      setSendTick((n) => n + 1)

      try {
        await aiApi.prompt(sid, {
          text: text || '请分析我上传的附件',
          attachment_ids: attIds,
          page_context: activePageContext ? { ...activePageContext } : undefined,
          model_id: effectiveModelId || undefined,
          thinking_level: effectiveThinking,
          permission_mode: permissionMode,
        })
        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      } catch (e) {
        setRunning(false)
        setOptimisticUser(null)
        if (overrideText === undefined) setInput(text)
        toast.error((e as Error).message)
      }
    },
    [
      input,
      pendingAttachments,
      archived,
      sessionId,
      onEnsureSession,
      running,
      activePageContext,
      effectiveModelId,
      effectiveThinking,
      permissionMode,
      qc,
      setInput,
    ],
  )

  // 伴随面板快捷提问自动触发
  useEffect(() => {
    if (!isDock || !pendingDockPrompt || !sessionId || running || archived) return
    const req = consumeDockPrompt()
    if (req?.text) void handleSend(req.text)
  }, [isDock, pendingDockPrompt, sessionId, running, archived, consumeDockPrompt, handleSend])

  const handleAbort = async () => {
    if (!sessionId || stopping) return
    setStopping(true)
    try {
      const res = await aiApi.abort(sessionId)
      setRunning(false)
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
  }

  const handlePatchConfig = async (patch: {
    model_id?: string
    thinking_level?: string
    permission_mode?: PermissionMode
  }) => {
    const nextPatch: { model_id?: string; thinking_level?: string; permission_mode?: PermissionMode } = { ...patch }
    if (patch.model_id !== undefined) {
      setModelId(patch.model_id)
      const targetModel = models.find((m) => m.id === patch.model_id)
      if (targetModel && patch.thinking_level === undefined) {
        const resolved = resolveThinkingForModel(thinkingLevel, targetModel)
        setThinkingLevel(resolved)
        nextPatch.thinking_level = resolved
      }
    }
    if (patch.thinking_level !== undefined) setThinkingLevel(patch.thinking_level)
    if (patch.permission_mode !== undefined) setPermissionMode(patch.permission_mode)
    if (sessionId && !running && !archived) {
      try {
        await aiApi.patchSession(sessionId, nextPatch)
        void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      } catch (e) {
        toast.error((e as Error).message)
      }
    }
  }

  const handleCompact = async () => {
    if (!sessionId || running || compacting) return
    setCompacting(true)
    const tid = toast.loading('正在压缩较早的会话上下文…')
    try {
      const res = await aiApi.compactSession(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      toast.success(res.message || '上下文压缩完成', { id: tid })
    } catch (e) {
      toast.error((e as Error).message, { id: tid })
    } finally {
      setCompacting(false)
    }
  }

  const handleRewind = async (entryId: string, originalText: string) => {
    if (!sessionId) return
    await aiApi.rewind(sessionId, entryId)
    setInput(originalText)
    void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
    toast.success('已回退到该消息节点，可修改后重新发送')
  }

  const handleFork = async (entryId?: string | null) => {
    if (!sessionId) return
    try {
      const forked = await aiApi.fork(sessionId, entryId ?? detailQuery.data?.active_leaf_id ?? undefined)
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      toast.success('已分叉为新会话')
      if (isDock) onSelectSession?.(forked.id)
      else navigate(`/agent/${forked.id}`)
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const handleClone = async () => {
    if (!sessionId) return
    try {
      const cloned = await aiApi.clone(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      toast.success('已克隆当前会话')
      if (isDock) onSelectSession?.(cloned.id)
      else navigate(`/agent/${cloned.id}`)
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const handleExport = () => {
    if (!sessionId) return
    window.open(
      authBlobUrl(`/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/export?format=html`),
      '_blank',
    )
  }

  // Slash 命令菜单
  const messages = detailQuery.data?.messages || []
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
        void handleCompact()
        break
      case 'fork':
        void handleFork()
        break
      case 'clone':
        void handleClone()
        break
      case 'rename':
        setRenameValue(sessionMeta?.title || '')
        setRenameOpen(true)
        break
      case 'export':
        handleExport()
        break
      case 'new':
        void onCreateNewSession?.()
        break
    }
  }

  const persistedCards = detailQuery.data?.cards || []
  const persistedAudits = detailQuery.data?.audits || []

  const blocks = useMemo(
    () =>
      buildRenderedBlocks(
        messages,
        {
          running,
          optimisticUser,
          thinking: streamThinking,
          text: streamText,
          tools: liveTools,
          skills: liveSkills,
          actions: liveActions,
          dataViews: liveDataViews,
          screenshots: liveScreenshots,
        },
        {
          audits: persistedAudits,
          cards: persistedCards,
        },
      ),
    [
      messages,
      running,
      optimisticUser,
      streamThinking,
      streamText,
      liveTools,
      liveSkills,
      liveActions,
      liveDataViews,
      liveScreenshots,
      persistedAudits,
      persistedCards,
    ],
  )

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
    if (e.dataTransfer.files?.length) void handleUploadFiles(e.dataTransfer.files)
  }
  const handlePaste = (e: ReactClipboardEvent<HTMLTextAreaElement>) => {
    const files = e.clipboardData?.files
    if (files && files.length > 0) {
      e.preventDefault()
      void handleUploadFiles(files)
    }
  }

  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col bg-background">
      {/* 顶部栏：伴随 Dock 模式 vs 全屏智测模式 */}
      {isDock ? (
        <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b px-3" data-testid="dock-header">
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <PetAvatar className="size-6 shrink-0" />
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label="切换伴随会话"
                  className="flex min-w-0 items-center gap-1 rounded-md px-1.5 py-1 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted"
                >
                  <span className="truncate">{sessionMeta?.title || '伴随智测'}</span>
                  <ChevronDown className="size-3 shrink-0 text-muted-foreground" />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="w-60 p-1">
                <DropdownMenuItem onSelect={() => void onCreateNewSession?.()}>
                  <MessageSquarePlus className="size-3.5" />
                  <span>新建会话</span>
                </DropdownMenuItem>
                <DropdownMenuLabel className="px-2 py-1 text-[11px] font-normal text-muted-foreground">
                  最近对话
                </DropdownMenuLabel>
                {sessions.slice(0, 8).map((item) => (
                  <DropdownMenuItem
                    key={item.id}
                    onSelect={() => onSelectSession?.(item.id)}
                    className="flex items-center justify-between gap-2 text-xs"
                  >
                    <span className="truncate">{item.title}</span>
                    {item.id === sessionId && <Check className="size-3.5 shrink-0 text-primary" />}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label="全屏展开会话"
              title="全屏展开会话"
              onClick={() => {
                closeDock()
                if (sessionId) navigate(`/agent/${sessionId}`)
                else navigate('/agent')
              }}
            >
              <Maximize2 className="size-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label="收起伴随智测"
              title="收起伴随智测"
              onClick={closeDock}
            >
              <X className="size-4" />
            </Button>
          </div>
        </header>
      ) : (
        <header className="app-header justify-between border-b">
          <div className="flex min-w-0 flex-1 items-center gap-2.5">
            <SidebarTrigger aria-label="切换侧栏" />
            {mobileSessionsTrigger}
            <Separator orientation="vertical" className="self-center data-[orientation=vertical]:h-4" />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <h1 className="truncate text-sm font-semibold">{sessionMeta?.title || '智测会话'}</h1>
                <span className="hidden truncate text-xs text-muted-foreground sm:inline">
                  {agentName}
                  {effectiveModelName ? ` · ${effectiveModelName}` : ''}
                  {sessionMeta?.parent_session_id ? ' · 分叉自其他会话' : ''}
                </span>
              </div>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {archived && <Badge variant="secondary">已归档</Badge>}
            {sessionId && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="ghost" size="icon-sm" aria-label="会话操作">
                    <MoreHorizontal className="size-4" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="w-44">
                  <DropdownMenuItem
                    onSelect={() => {
                      setRenameValue(sessionMeta?.title || '')
                      setRenameOpen(true)
                    }}
                  >
                    <Pencil className="size-3.5" />
                    重命名会话
                  </DropdownMenuItem>
                  <DropdownMenuItem disabled={running || compacting} onSelect={() => void handleCompact()}>
                    <Minimize2 className="size-3.5" />
                    压缩上下文
                  </DropdownMenuItem>
                  <DropdownMenuItem disabled={running} onSelect={() => void handleFork()}>
                    <GitBranch className="size-3.5" />
                    分叉当前会话
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => void handleClone()}>
                    <Copy className="size-3.5" />
                    克隆当前会话
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={handleExport}>
                    <Download className="size-3.5" />
                    导出会话记录
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
        </header>
      )}

      {/* 消息滚动区 */}
      <MessageScrollerProvider key={sessionId || 'new'} autoScroll defaultScrollPosition="end">
        <MessageScroller className={cn('min-h-0 flex-1', isDock ? 'px-3 py-3' : 'px-5 py-5')}>
          <MessageScrollerViewport ref={viewportRef} className="[overflow-anchor:none]">
            <ScrollHoldContext.Provider value={holdScroll}>
              <FollowOnSend signal={sendTick} />
              <MessageScrollerContent className={cn('mx-auto w-full gap-5', isDock ? 'max-w-none' : 'max-w-3xl')}>
                {!blocks.length && !running && !detailQuery.isLoading && (
                  <MessageScrollerItem messageId="empty">
                    <Empty className="border-0 py-14">
                      <EmptyHeader>
                        <EmptyMedia variant="icon">
                          <AiMarkIcon />
                        </EmptyMedia>
                        <EmptyTitle>今天需要处理什么？</EmptyTitle>
                      </EmptyHeader>
                      <EmptyContent className="flex flex-wrap justify-center gap-2">
                        {!archived &&
                          [
                            '查看最近失败的测试任务并分析原因',
                            '统计近 14 天各项目任务通过率趋势',
                            '检查当前在线测试机并截屏查看桌面',
                          ].map((prompt) => (
                            <Button
                              key={prompt}
                              variant="secondary"
                              size="sm"
                              className="ws-press font-normal text-foreground/80"
                              onClick={() => void handleSend(prompt)}
                            >
                              {prompt}
                            </Button>
                          ))}
                      </EmptyContent>
                    </Empty>
                  </MessageScrollerItem>
                )}

                {blocks.map((block) => {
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
                  if (block.kind === 'screenshot') {
                    const shot = block.shot
                    const url = shot.image_url ? authBlobUrl(shot.image_url) : ''
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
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
                      </MessageScrollerItem>
                    )
                  }
                  return (
                    <MessageScrollerItem
                      key={block.id}
                      messageId={block.id}
                      className={cn((block.kind === 'activity' || block.kind === 'skill') && '-mt-3.5')}
                    >
                      <Message align={block.kind === 'user' ? 'end' : 'start'}>
                        <MessageContent>
                          {block.kind === 'status' ? (
                            <TurnStatus failed={Boolean(block.failed)} text={block.text} />
                          ) : block.kind === 'compaction' ? (
                            <div className="my-1 rounded-xl border border-dashed bg-muted/40 px-3.5 py-2.5 text-xs text-muted-foreground">
                              <div className="mb-1 flex items-center gap-1.5 font-medium text-foreground/80">
                                <Minimize2 className="size-3.5" />
                                <span>较早对话已压缩为上下文摘要</span>
                              </div>
                              <p className="line-clamp-4 whitespace-pre-wrap leading-relaxed">{block.text}</p>
                            </div>
                          ) : block.kind === 'skill' ? (
                            <SkillLoadedMarker skill={block.skill} />
                          ) : block.kind === 'activity' ? (
                            <ActivityGroup items={block.items} pending={block.pending} />
                          ) : (
                            <>
                              <Bubble
                                variant={block.kind === 'user' ? 'muted' : 'ghost'}
                                className={cn(block.kind === 'user' && '*:data-[slot=bubble-content]:rounded-2xl')}
                              >
                                <BubbleContent className="[overflow-wrap:anywhere]">
                                  {block.kind === 'assistant' ? (
                                    <MarkdownMessage
                                      content={block.text}
                                      streaming={block.streaming}
                                      onLinkClick={(href) => {
                                        if (href.startsWith('/')) navigate(href)
                                        else window.open(href, '_blank', 'noopener,noreferrer')
                                      }}
                                    />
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
                                  onRewind={() => handleRewind(block.entryId!, block.text)}
                                />
                              ) : block.kind === 'assistant' && block.entryId && block.isTurnEnd ? (
                                <MessageActions
                                  role="assistant"
                                  text={block.text}
                                  disabled={running || archived}
                                  onFork={() => handleFork(block.entryId!)}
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

                {detailQuery.isLoading && (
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

      {/* 错误提示 */}
      {streamError && (
        <div className={cn('mx-auto w-full shrink-0', isDock ? 'px-3' : 'max-w-3xl px-5')}>
          <div className="mb-2.5 rounded-lg bg-destructive/8 px-3 py-2 text-sm text-destructive">{streamError}</div>
        </div>
      )}

      {/* 底部输入区：严格复刻老版 TestX .ws-composer */}
      <div className={cn('mx-auto w-full shrink-0 pt-1 pb-4', isDock ? 'px-3' : 'max-w-3xl px-5')}>
        {/* askUser 内联卡片浮于输入框上方 */}
        {sessionId &&
          pendingAsks.map((req) => (
            <AskUserCard
              key={req.request_id}
              sessionId={sessionId}
              request={req}
              onResolved={(rid) => setPendingAsks((prev) => prev.filter((x) => x.request_id !== rid))}
            />
          ))}

        {/* 伴随模式当前页面上下文条 */}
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
            data-testid="workspace-composer"
            onDragEnter={handleDragEnter}
            onDragOver={handleDragOver}
            onDragLeave={handleDragLeave}
            onDrop={handleDrop}
            className={cn(
              'ws-composer overflow-hidden rounded-xl',
              archived && 'opacity-60',
              fileDragOver && 'ring-2 ring-primary/40 ring-offset-2 ring-offset-background',
            )}
          >
            {fileDragOver && (
              <div className="pointer-events-none absolute inset-1 z-20 flex items-center justify-center rounded-lg border-2 border-dashed border-primary bg-background/90 text-sm font-medium text-primary">
                松开以上传附件
              </div>
            )}

            {queuedSteers.length > 0 && (
              <div className="bg-muted/70 px-3 py-1.5 text-xs text-muted-foreground">
                已引导 {queuedSteers.length} 条，模型将在下一步读取
              </div>
            )}

            {pendingAttachments.length > 0 && (
              <div className="flex flex-wrap gap-1.5 px-3 pt-2.5">
                {pendingAttachments.map((att) => (
                  <Badge key={att.id} variant="secondary" className="gap-1 pr-1 text-xs font-normal">
                    {att.kind === 'image' ? <ImageIcon className="size-3" /> : <FileText className="size-3" />}
                    <span className="max-w-36 truncate">{att.filename}</span>
                    <button
                      type="button"
                      className="ml-0.5 rounded hover:bg-background"
                      onClick={() => setPendingAttachments((prev) => prev.filter((x) => x.id !== att.id))}
                    >
                      <X className="size-3" />
                    </button>
                  </Badge>
                ))}
              </div>
            )}

            <div className="flex items-start gap-2 py-2 pr-2 pl-4">
              <input
                ref={fileInputRef}
                type="file"
                className="hidden"
                multiple
                onChange={(e) => {
                  if (e.target.files) void handleUploadFiles(e.target.files)
                  e.target.value = ''
                }}
              />
              <Textarea
                ref={textareaRef}
                aria-label="消息"
                value={input}
                disabled={archived}
                onChange={(e) => {
                  setInput(e.target.value)
                  setCursorPos(e.target.selectionStart)
                  setSlashDismissed(false)
                  setSlashIndex(0)
                }}
                onPaste={handlePaste}
                onClick={(e) => setCursorPos(e.currentTarget.selectionStart)}
                onSelect={(e) => setCursorPos(e.currentTarget.selectionStart)}
                onKeyDown={(e) => {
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
                  if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                    e.preventDefault()
                    void handleSend()
                  }
                }}
                placeholder={
                  archived
                    ? '会话已归档，取消归档后才能继续'
                    : running
                      ? '补充要求，立即引导模型调整方向…'
                      : '想完成什么？输入 / 使用命令'
                }
                rows={1}
                className="max-h-48 min-h-8 flex-1 resize-none rounded-none border-0 bg-transparent px-0 py-1 text-sm leading-6 shadow-none placeholder:text-muted-foreground/70 focus-visible:ring-0 disabled:bg-transparent disabled:opacity-100 md:text-sm dark:bg-transparent dark:disabled:bg-transparent"
              />
              <div className="flex shrink-0 items-center gap-1.5">
                {running && (
                  <Button
                    type="button"
                    size="icon"
                    className="ws-press size-8 rounded-lg bg-foreground p-0 text-background hover:bg-foreground/85"
                    aria-label="停止生成"
                    title="停止生成"
                    disabled={stopping}
                    onClick={() => void handleAbort()}
                  >
                    <Square className="size-3 fill-current" />
                  </Button>
                )}
                <Button
                  type="button"
                  size="icon"
                  className="ws-press size-8 rounded-lg p-0 disabled:bg-muted disabled:text-muted-foreground disabled:opacity-100"
                  aria-label={running ? '引导' : '发送'}
                  title={running ? '插入引导指令' : '发送'}
                  disabled={(!input.trim() && !pendingAttachments.length) || archived || uploading}
                  onClick={() => void handleSend()}
                >
                  <ArrowUp className="size-4" />
                </Button>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-1 px-2 pb-1.5" data-testid="workspace-toolbar">
              <Button
                type="button"
                variant="outline"
                size="xs"
                aria-label="上传附件"
                title="上传附件（支持拖拽和粘贴）"
                disabled={running || archived || uploading}
                onClick={() => fileInputRef.current?.click()}
                className={cn(COMPOSER_TOOL, 'shrink-0')}
              >
                {uploading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Paperclip className="size-3.5" />}
                <span>附件</span>
              </Button>
              <Button
                type="button"
                variant="outline"
                size="xs"
                aria-label="配置 MCP"
                onClick={() => setEnvironmentOpen('mcp')}
                className={COMPOSER_TOOL}
              >
                <Plug className="size-3.5" />
                <span>MCP</span>
                {activeMcpCount > 0 && (
                  <span className="font-mono text-[11px] tabular-nums text-muted-foreground">{activeMcpCount}</span>
                )}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="xs"
                aria-label="配置技能"
                onClick={() => setEnvironmentOpen('skills')}
                className={COMPOSER_TOOL}
              >
                <Puzzle className="size-3.5" />
                <span>Skills</span>
                {activeSkills.length > 0 && (
                  <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                    {activeSkills.length}
                  </span>
                )}
              </Button>

              <div className="flex-1" />

              {/* Agent 权限模式切换：Request Review / Bypass */}
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    type="button"
                    variant="outline"
                    size="xs"
                    disabled={running || archived}
                    aria-label="切换 Agent 权限模式"
                    data-testid="permission-mode-trigger"
                    className={cn(
                      COMPOSER_TOOL,
                      'shrink-0',
                      permissionMode === 'bypass' &&
                        'bg-amber-500/12 font-medium text-amber-800 hover:bg-amber-500/20 hover:text-amber-900 dark:bg-amber-500/18 dark:text-amber-300 dark:hover:bg-amber-500/25',
                    )}
                  >
                    {permissionMode === 'bypass' ? (
                      <Zap className="size-3.5 text-amber-600 dark:text-amber-400" />
                    ) : (
                      <ShieldCheck className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                    )}
                    <span>{PERMISSION_MODE_META[permissionMode].label}</span>
                    <ChevronDown className="size-3 opacity-60" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent side="top" align="end" className="w-72 rounded-xl p-1.5" data-testid="permission-mode-menu">
                  <DropdownMenuLabel className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                    Agent 执行权限
                  </DropdownMenuLabel>
                  {(['request_review', 'bypass'] as PermissionMode[]).map((mode) => {
                    const meta = PERMISSION_MODE_META[mode]
                    const active = permissionMode === mode
                    return (
                      <DropdownMenuItem
                        key={mode}
                        className={cn(
                          'flex items-start gap-2.5 rounded-lg px-2.5 py-2 text-xs',
                          active && 'bg-accent/70',
                        )}
                        onSelect={() => {
                          if (mode === permissionMode) return
                          void handlePatchConfig({ permission_mode: mode })
                          if (mode === 'bypass') {
                            toast.warning('已切换为 Bypass 模式：写操作与测试机命令将免审批直接执行')
                          } else {
                            toast.success('已切换为 Request Review 模式：写操作将弹出审批卡片')
                          }
                        }}
                      >
                        {mode === 'bypass' ? (
                          <Zap className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
                        ) : (
                          <ShieldCheck className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                        )}
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span className="font-medium text-foreground">{meta.label}</span>
                            <Badge variant={mode === 'bypass' ? 'secondary' : 'outline'} className="h-4 px-1 text-[10px] font-normal">
                              {meta.badge}
                            </Badge>
                          </div>
                          <p className="mt-0.5 whitespace-normal text-[11px] leading-snug text-muted-foreground">
                            {meta.description}
                          </p>
                        </div>
                        {active && <Check className="mt-0.5 size-3.5 shrink-0 text-primary" />}
                      </DropdownMenuItem>
                    )
                  })}
                </DropdownMenuContent>
              </DropdownMenu>

              {/* AGY 风格聚合模型 + 思考强度级联选择器 */}
              <DropdownMenu open={modelPickerOpen} onOpenChange={setModelPickerOpen}>
                <DropdownMenuTrigger asChild>
                  <Button
                    type="button"
                    variant="outline"
                    size="xs"
                    disabled={running || archived}
                    aria-label="切换模型与思考强度"
                    data-testid="unified-model-thinking-trigger"
                    className={cn(COMPOSER_TOOL, 'min-w-0 gap-1.5')}
                  >
                    <Sparkles className={cn('size-3.5 shrink-0', providerAccent(effectiveModel?.provider))} />
                    <span className="max-w-36 truncate font-medium text-foreground">{effectiveModelName}</span>
                    {effectiveModel?.supports_reasoning !== false && (
                      <span className="shrink-0 text-muted-foreground">
                        {formatThinkingShort(effectiveThinking)}
                      </span>
                    )}
                    <ChevronDown className="size-3 shrink-0 opacity-60" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent
                  side="top"
                  align="end"
                  className="w-72 rounded-xl p-1.5"
                  data-testid="unified-model-thinking-menu"
                >
                  <div className="flex items-center justify-between px-2.5 py-1.5">
                    <span className="text-xs font-medium text-muted-foreground">模型</span>
                    <button
                      type="button"
                      aria-label="刷新模型列表"
                      title="刷新模型列表"
                      onClick={(e) => {
                        e.preventDefault()
                        e.stopPropagation()
                        onRefreshBootstrap?.()
                        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
                      }}
                      className="rounded p-1 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                    >
                      <RefreshCw className="size-3.5" />
                    </button>
                  </div>

                  {models.length === 0 && (
                    <DropdownMenuItem
                      className="px-2.5 py-2 text-xs text-muted-foreground"
                      onSelect={() => navigate('/system/ai-config')}
                    >
                      尚未配置对话模型，前往配置…
                    </DropdownMenuItem>
                  )}

                  {models.map((m) => {
                    const activeModel = m.id === effectiveModelId
                    const allowedLevels = normalizeThinkingLevels(m.thinking_levels, m.supports_reasoning)
                    const modelDefaultThinking = normalizeDefaultThinkingLevel(
                      m.default_thinking_level,
                      allowedLevels,
                      m.supports_reasoning,
                    )
                    const shownThinking = activeModel ? effectiveThinking : modelDefaultThinking
                    const hasThinkingSubmenu = m.supports_reasoning && allowedLevels.length > 1

                    if (!hasThinkingSubmenu) {
                      const soleLevel = allowedLevels[0] ?? 'off'
                      return (
                        <DropdownMenuItem
                          key={m.id}
                          className={cn(
                            'flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs',
                            activeModel && 'bg-accent/70',
                          )}
                          onSelect={() => void handlePatchConfig({ model_id: m.id, thinking_level: soleLevel })}
                        >
                          <Sparkles className={cn('size-3.5 shrink-0', providerAccent(m.provider))} />
                          <span className="truncate font-medium text-foreground">{m.name}</span>
                          {m.supports_reasoning && (
                            <span className="shrink-0 text-muted-foreground">
                              {formatThinkingShort(soleLevel)}
                            </span>
                          )}
                          {m.is_default && (
                            <Badge variant="secondary" className="h-4 shrink-0 px-1 text-[10px] font-normal">
                              默认
                            </Badge>
                          )}
                          {activeModel && <Check className="ml-auto size-3.5 shrink-0 text-primary" />}
                        </DropdownMenuItem>
                      )
                    }

                    return (
                      <DropdownMenuSub key={m.id}>
                        <DropdownMenuSubTrigger
                          className={cn(
                            'flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs',
                            activeModel && 'bg-accent/70',
                          )}
                          onClick={(e) => {
                            e.preventDefault()
                            const nextThinking = activeModel
                              ? effectiveThinking
                              : resolveThinkingForModel(thinkingLevel, m)
                            void handlePatchConfig({ model_id: m.id, thinking_level: nextThinking })
                            setModelPickerOpen(false)
                          }}
                        >
                          <Sparkles className={cn('size-3.5 shrink-0', providerAccent(m.provider))} />
                          <span className="min-w-0 truncate font-medium text-foreground">{m.name}</span>
                          <span className="shrink-0 text-muted-foreground">
                            {formatThinkingShort(shownThinking)}
                          </span>
                          {m.is_default && (
                            <Badge variant="secondary" className="h-4 shrink-0 px-1 text-[10px] font-normal">
                              默认
                            </Badge>
                          )}
                        </DropdownMenuSubTrigger>
                        <DropdownMenuPortal>
                          <DropdownMenuSubContent
                            sideOffset={6}
                            className="w-48 rounded-xl p-1.5"
                            data-testid={`thinking-submenu-${m.id}`}
                          >
                            <DropdownMenuLabel className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                              思考强度
                            </DropdownMenuLabel>
                            {allowedLevels.map((lvl) => {
                              const meta = THINKING_LEVEL_META[lvl]
                              const selected = activeModel && effectiveThinking === lvl
                              return (
                                <DropdownMenuItem
                                  key={lvl}
                                  className={cn(
                                    'flex items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-xs',
                                    selected && 'bg-accent/70',
                                  )}
                                  onSelect={() => {
                                    void handlePatchConfig({ model_id: m.id, thinking_level: lvl })
                                    setModelPickerOpen(false)
                                  }}
                                >
                                  <div className="flex min-w-0 items-center gap-1.5">
                                    <span className="font-medium text-foreground">{meta.compactLabel}</span>
                                    <span className="text-[11px] text-muted-foreground">{meta.label}</span>
                                  </div>
                                  {selected && <Check className="size-3.5 shrink-0 text-primary" />}
                                </DropdownMenuItem>
                              )
                            })}
                          </DropdownMenuSubContent>
                        </DropdownMenuPortal>
                      </DropdownMenuSub>
                    )
                  })}

                  <DropdownMenuSeparator className="my-1.5" />
                  <DropdownMenuItem
                    className="flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs text-muted-foreground hover:text-foreground"
                    onSelect={() => navigate('/system/ai-config')}
                  >
                    <Gauge className="size-3.5 shrink-0" />
                    <span>模型与思考配置</span>
                    <ChevronRight className="ml-auto size-3.5 opacity-60" />
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          </div>
        </div>
      </div>

      {/* 截图放大灯箱 */}
      <Dialog open={Boolean(previewImg)} onOpenChange={(v) => !v && setPreviewImg(null)}>
        <DialogContent className="max-w-4xl">
          <DialogHeader>
            <DialogTitle className="text-sm">{previewImg?.title}</DialogTitle>
          </DialogHeader>
          {previewImg && (
            <img src={previewImg.url} alt={previewImg.title} className="max-h-[75vh] w-full rounded object-contain" />
          )}
        </DialogContent>
      </Dialog>

      {/* 重命名会话弹窗（/rename 快捷命令与顶部菜单共用） */}
      <Dialog open={renameOpen} onOpenChange={setRenameOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>重命名会话</DialogTitle>
            <DialogDescription className="sr-only">输入新的会话标题</DialogDescription>
          </DialogHeader>
          <form
            className="space-y-4"
            onSubmit={async (e) => {
              e.preventDefault()
              if (!sessionId || !renameValue.trim()) return
              try {
                await aiApi.patchSession(sessionId, { title: renameValue.trim() })
                setRenameOpen(false)
                void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
                toast.success('会话名称已更新')
              } catch (err) {
                toast.error((err as Error).message)
              }
            }}
          >
            <Input
              autoFocus
              maxLength={200}
              value={renameValue}
              onChange={(e) => setRenameValue(e.target.value)}
              placeholder="输入新的会话标题"
            />
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setRenameOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={!renameValue.trim()}>
                保存
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      <SkillsDialog
        open={environmentOpen === 'skills'}
        onOpenChange={(o) => setEnvironmentOpen(o ? 'skills' : null)}
        skills={skills}
        prefs={prefs}
        allowUserSkills={allowUserSkills}
        onChanged={() => {
          onRefreshBootstrap?.()
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        }}
      />
      <McpDialog
        open={environmentOpen === 'mcp'}
        onOpenChange={(o) => setEnvironmentOpen(o ? 'mcp' : null)}
        servers={mcpServers}
        prefs={prefs}
        allowUserMcp={allowUserMcp}
        onChanged={() => {
          onRefreshBootstrap?.()
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        }}
      />
    </div>
  )
}
