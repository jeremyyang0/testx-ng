import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type DragEvent as ReactDragEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react'
import { useNavigate } from 'react-router-dom'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowUp,
  AtSign,
  BookOpen,
  Camera,
  Check,
  ChevronDown,
  ChevronRight,
  Compass,
  Copy,
  CornerDownRight,
  Download,
  ExternalLink,
  FileText,
  Gauge,
  GitBranch,
  Globe,
  Link2Off,
  ListEnd,
  LoaderCircle,
  Maximize2,
  MessageSquarePlus,
  Minimize2,
  MoreHorizontal,
  Paperclip,
  Pencil,
  Plug,
  Plus,
  Puzzle,
  RefreshCw,
  Share2,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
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
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { AiMarkIcon } from '@/shared/ai-icons'
import { ImageLightboxDialog } from '@/shared/image-lightbox'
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
  ContextMention,
  DataViewPayload,
  DisplayMessage,
  GeneratedFileCardPayload,
  McpServerRecord,
  PermissionMode,
  ScreenshotCardPayload,
  SkillRecord,
  UserContextTag,
  UserMessageImage,
  UserWorkspacePrefs,
} from '../types'
import { ActionApprovalCard } from './action-approval-card'
import { AskUserCard } from './ask-user-card'
import {
  ContextMentionChips,
  ContextMentionPicker,
  UserMessageContextTags,
  type MentionCategory,
} from './context-mention-picker'
import { DataViewCard } from './data-view-card'
import { GeneratedFileCard } from './generated-file-card'
import {
  appendLiveDataView,
  appendLiveGeneratedFile,
  appendLiveScreenshot,
  appendLiveSkill,
  appendLiveSteerUser,
  appendLiveText,
  appendLiveThinking,
  closeLiveTurn,
  finishLiveTool,
  startLiveTool,
  updateLiveTool,
  upsertLiveAction,
  type LiveStreamBlock,
} from './live-stream'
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
import { buildKnowledgeScopePayload } from '@/features/knowledge/scope-picker'
import type { KbEvidenceItem, KbScopeChip } from '@/features/knowledge/types'
import {
  DocumentSidePane,
  DocumentViewerDialog,
  type DocumentViewerTarget,
} from '@/features/knowledge/viewer-dialog'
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

export type RenderedBlock =
  | {
      kind: 'user'
      id: string
      text: string
      entryId?: string
      contextTags?: UserContextTag[]
      images?: UserMessageImage[]
    }
  | { kind: 'activity'; id: string; items: ActivityItem[]; pending?: boolean }
  | { kind: 'skill'; id: string; skill: SkillLoadedInfo }
  | { kind: 'action'; id: string; card: ActionCardPayload }
  | { kind: 'data_view'; id: string; data: DataViewPayload }
  | { kind: 'screenshot'; id: string; shot: ScreenshotCardPayload }
  | { kind: 'generated_file'; id: string; file: GeneratedFileCardPayload }
  | { kind: 'assistant'; id: string; text: string; entryId?: string; streaming?: boolean; isTurnEnd?: boolean }
  | { kind: 'compaction'; id: string; text: string; tokensBefore?: number }
  | { kind: 'status'; id: string; text: string; failed?: boolean }

function formatToolArgs(raw: unknown): string | undefined {
  if (raw == null) return undefined
  if (typeof raw === 'string') {
    const trimmed = raw.trim()
    if (!trimmed || trimmed === '{}') return undefined
    return trimmed.slice(0, 2000)
  }
  if (typeof raw === 'object') {
    if (!Array.isArray(raw) && Object.keys(raw as Record<string, unknown>).length === 0) {
      return undefined
    }
    try {
      const serialized = JSON.stringify(raw, null, 2)
      return serialized && serialized !== '{}' ? serialized.slice(0, 2000) : undefined
    } catch {
      return undefined
    }
  }
  return String(raw).slice(0, 2000)
}

function formatCompactTokens(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return '0'
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`
  if (tokens >= 10_000) return `${Math.round(tokens / 1000)}k`
  if (tokens >= 1_000) return `${(tokens / 1000).toFixed(1)}k`
  return String(Math.round(tokens))
}

function ContextRing({ percent, className }: { percent: number; className?: string }) {
  const clamped = Math.max(0, Math.min(100, percent))
  const r = 5
  const c = 2 * Math.PI * r
  const offset = c * (1 - clamped / 100)
  return (
    <svg viewBox="0 0 14 14" className={cn('size-3.5 shrink-0 -rotate-90', className)} aria-hidden="true">
      <circle cx="7" cy="7" r={r} fill="none" stroke="currentColor" strokeOpacity="0.2" strokeWidth="1.6" />
      <circle
        cx="7"
        cy="7"
        r={r}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeDasharray={c}
        strokeDashoffset={offset}
      />
    </svg>
  )
}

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
            <span className="text-[11px] text-muted-foreground">
              共 {cleanText.length.toLocaleString()} 字
            </span>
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
  if (details.show_to_user === false) return null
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

function extractGeneratedFileFromDetails(
  details: Record<string, unknown>,
): GeneratedFileCardPayload | null {
  const raw =
    details.file_card && typeof details.file_card === 'object'
      ? (details.file_card as Record<string, unknown>)
      : details
  const aid = typeof raw.attachment_id === 'string' ? raw.attachment_id.trim() : ''
  const filename = typeof raw.filename === 'string' ? raw.filename.trim() : ''
  if (!aid || !filename) return null
  return {
    attachment_id: aid,
    filename,
    description: typeof raw.description === 'string' ? raw.description : undefined,
    mime_type: typeof raw.mime_type === 'string' ? raw.mime_type : undefined,
    extension: typeof raw.extension === 'string' ? raw.extension : undefined,
    size_bytes: Number(raw.size_bytes || 0),
    line_count: Number(raw.line_count || 0),
    preview: typeof raw.preview === 'string' ? raw.preview : undefined,
    preview_truncated: Boolean(raw.preview_truncated),
    content_url: typeof raw.content_url === 'string' ? raw.content_url : undefined,
    download_url: typeof raw.download_url === 'string' ? raw.download_url : undefined,
    expires_at: typeof raw.expires_at === 'string' ? raw.expires_at : undefined,
  }
}

interface QueuedMessage {
  id: number
  text: string
  kbScopeChips: KbScopeChip[]
  contextMentions: ContextMention[]
  attachments: AttachmentRecord[]
  pageContext: Record<string, unknown> | null
}

interface PendingSteerItem {
  id: string
  text: string
}

export function buildRenderedBlocks(
  messages: DisplayMessage[],
  live: {
    running: boolean
    optimisticUser: {
      text: string
      contextTags?: UserContextTag[]
      images?: UserMessageImage[]
    } | null
    blocks: LiveStreamBlock[]
    actions: ActionCardPayload[]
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
    | { kind: 'generated_file'; id: string; file: GeneratedFileCardPayload }
  > = []

  const auditsById = new Map<string, ActionAuditRecord>()
  for (const a of persisted.audits) {
    if (a?.id) auditsById.set(a.id, a)
  }
  const liveActionsById = new Map<string, ActionCardPayload>()
  for (const c of live.actions) {
    if (c?.audit?.id) liveActionsById.set(c.audit.id, c)
  }
  const toolCallArgsById = new Map<string, unknown>()
  for (const m of messages) {
    if (m.role === 'assistant' && m.tool_calls?.length) {
      for (const tc of m.tool_calls) {
        if (tc.id) toolCallArgsById.set(tc.id, tc.arguments)
      }
    }
  }

  const placedAuditIds = new Set<string>()
  const placedDataViewIds = new Set<string>()
  const placedShotKeys = new Set<string>()
  const placedFileIds = new Set<string>()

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
      blocks.push({
        kind: 'user',
        id: m.id,
        text: m.text,
        entryId: m.id,
        contextTags: m.context_tags,
        images: m.images,
      })
    } else if (m.role === 'tool') {
      const details = (m.details && typeof m.details === 'object' ? m.details : {}) as Record<string, unknown>
      const matchedArgs = m.tool_call_id ? toolCallArgsById.get(m.tool_call_id) : undefined
      const summary = describeWorkspaceTool(m.tool_name || 'tool', matchedArgs)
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
          args: formatToolArgs(matchedArgs),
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
        } else if (!m.is_error && m.tool_name === 'create_downloadable_file') {
          const fileCard = extractGeneratedFileFromDetails(details)
          if (fileCard && !placedFileIds.has(fileCard.attachment_id)) {
            placedFileIds.add(fileCard.attachment_id)
            pendingCards.push({
              kind: 'generated_file',
              id: `file-${fileCard.attachment_id}`,
              file: fileCard,
            })
          }
        }
      }
    } else if (m.role === 'platform_action') {
      flushActivity(m.id)
      blocks.push({ kind: 'status', id: m.id, text: m.text, failed: Boolean(m.is_error) })
    } else if (m.role === 'compaction') {
      flushActivity(m.id)
      const tokensBefore =
        typeof m.data?.tokens_before === 'number' && Number.isFinite(m.data.tokens_before)
          ? m.data.tokens_before
          : undefined
      blocks.push({ kind: 'compaction', id: m.id, text: m.text, tokensBefore })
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
          const hasResultLater = messages
            .slice(i + 1, i + 16)
            .some(
              (x) =>
                x.role === 'tool' &&
                ((x.tool_call_id && x.tool_call_id === tc.id) || x.tool_name === tc.name),
            )
          if (!hasResultLater) {
            pendingActivity.push({
              id: `${m.id}-tc-${tc.id}`,
              role: 'tool',
              title: toolTitle(summary, 'done'),
              text: '',
              args: formatToolArgs(tc.arguments),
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

  // 进行中的实时流式块：严格按 SSE 事件到达时间顺序渲染（思考 / 工具调用 / 技能 / 卡片 / 正文 / 中途引导）
  if (live.running) {
    const lastHistUser = [...messages].reverse().find((m) => m.role === 'user')
    if (live.optimisticUser && lastHistUser?.text !== live.optimisticUser.text) {
      blocks.push({
        kind: 'user',
        id: '__draft_user__',
        text: live.optimisticUser.text,
        contextTags: live.optimisticUser.contextTags,
        images: live.optimisticUser.images,
      })
    }
    if (live.blocks.length === 0) {
      blocks.push({
        kind: 'activity',
        id: '__draft_activity__',
        items: [],
        pending: true,
      })
    } else {
      for (let i = 0; i < live.blocks.length; i += 1) {
        const blk = live.blocks[i]
        const isTail = i === live.blocks.length - 1
        switch (blk.kind) {
          case 'activity': {
            const hasPendingItem = blk.items.some((x) => x.pending)
            blocks.push({
              kind: 'activity',
              id: blk.id,
              items: blk.items,
              pending: hasPendingItem || isTail,
            })
            break
          }
          case 'skill':
            blocks.push({ kind: 'skill', id: blk.id, skill: blk.skill })
            break
          case 'action': {
            if (placedAuditIds.has(blk.auditId)) break
            placedAuditIds.add(blk.auditId)
            const latestCard = liveActionsById.get(blk.auditId) ?? blk.card
            const latestAudit = auditsById.get(blk.auditId) ?? latestCard.audit
            blocks.push({
              kind: 'action',
              id: blk.id,
              card: { ...latestCard, audit: latestAudit },
            })
            break
          }
          case 'screenshot':
            if (placedShotKeys.has(blk.shotKey)) break
            placedShotKeys.add(blk.shotKey)
            blocks.push({ kind: 'screenshot', id: blk.id, shot: blk.shot })
            break
          case 'data_view':
            if (placedDataViewIds.has(blk.data.id)) break
            placedDataViewIds.add(blk.data.id)
            blocks.push({ kind: 'data_view', id: blk.id, data: blk.data })
            break
          case 'generated_file':
            if (placedFileIds.has(blk.file.attachment_id)) break
            placedFileIds.add(blk.file.attachment_id)
            blocks.push({ kind: 'generated_file', id: blk.id, file: blk.file })
            break
          case 'assistant':
            blocks.push({
              kind: 'assistant',
              id: blk.id,
              text: blk.text,
              streaming: isTail,
            })
            break
          case 'user':
            blocks.push({ kind: 'user', id: blk.id, text: blk.text })
            break
        }
      }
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
  const [liveContextTokens, setLiveContextTokens] = useState<number | null>(null)
  const [renameOpen, setRenameOpen] = useState(false)
  const [renameValue, setRenameValue] = useState('')
  const [shareOpen, setShareOpen] = useState(false)
  const [shareLoading, setShareLoading] = useState(false)
  const [shareCopied, setShareCopied] = useState(false)
  const shareInputRef = useRef<HTMLInputElement>(null)
  const [pendingAttachments, setPendingAttachments] = useState<AttachmentRecord[]>([])
  const [uploading, setUploading] = useState(false)
  const [fileDragOver, setFileDragOver] = useState(false)
  const [sendTick, setSendTick] = useState(0)
  const [environmentOpen, setEnvironmentOpen] = useState<'skills' | 'mcp' | null>(null)
  const [previewImg, setPreviewImg] = useState<{ url: string; title: string } | null>(null)
  const [kbScopeChips, setKbScopeChips] = useState<KbScopeChip[]>([])
  const [contextMentions, setContextMentions] = useState<ContextMention[]>([])
  const [scopePickerOpen, setScopePickerOpen] = useState(false)
  const [mentionCategory, setMentionCategory] = useState<MentionCategory>('knowledge')
  const [addMenuOpen, setAddMenuOpen] = useState(false)
  const [liveEvidences, setLiveEvidences] = useState<Record<string, KbEvidenceItem>>({})
  const [kbViewerTarget, setKbViewerTarget] = useState<DocumentViewerTarget | null>(null)
  const [sidePaneRatio, setSidePaneRatio] = useState(42) // 右侧文档预览栏宽度百分比（28%~62%）
  const splitContainerRef = useRef<HTMLDivElement>(null)
  const [draggingSplit, setDraggingSplit] = useState(false)

  // 流式瞬态状态与待发送队列（复刻老版 TestX：运行中默认排队，单条可一键「引导」插话或删除）
  const [running, setRunning] = useState(false)
  const [sending, setSending] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [optimisticUser, setOptimisticUser] = useState<{
    text: string
    contextTags?: UserContextTag[]
    images?: UserMessageImage[]
  } | null>(null)
  const [liveBlocks, setLiveBlocks] = useState<LiveStreamBlock[]>([])
  const [liveActions, setLiveActions] = useState<ActionCardPayload[]>([])
  const [pendingAsks, setPendingAsks] = useState<AskUserRequestPayload[]>([])
  const [queuedSteers, setQueuedSteers] = useState<PendingSteerItem[]>([])
  const [queue, setQueue] = useState<QueuedMessage[]>([])
  // 用户手动停止回复或排队消息发送失败后暂停自动出队，避免意外触发后续消息
  const [queuePaused, setQueuePaused] = useState(false)
  const [steeringId, setSteeringId] = useState<number | null>(null)
  const [streamError, setStreamError] = useState<string | null>(null)
  const queueSeqRef = useRef(0)
  const liveBlockSeqRef = useRef(0)
  const sendingRef = useRef(false)
  const sessionIdRef = useRef(sessionId)
  const inputRef = useRef(input)
  useEffect(() => {
    sessionIdRef.current = sessionId
    inputRef.current = input
  })

  const detailQuery = useQuery({
    queryKey: ['ai-session-detail', sessionId],
    queryFn: () => aiApi.getSession(sessionId!),
    enabled: Boolean(sessionId),
  })

  const sessionMeta = detailQuery.data?.session || sessions.find((s) => s.id === sessionId) || null
  const archived = Boolean(sessionMeta?.is_archived)

  useEffect(() => {
    if (detailQuery.data) {
      // 发送刚启动、prompt 请求仍在途时，避免旧的 detailQuery 回包把 running 误置回 false
      if (!sendingRef.current) {
        setRunning(detailQuery.data.running)
      }
      if (detailQuery.data.running && Array.isArray(detailQuery.data.pending_steers)) {
        const serverSteers = detailQuery.data.pending_steers
          .filter((s) => s && typeof s.text === 'string' && s.text.trim())
          .map((s) => ({ id: s.entry_id || s.text, text: s.text }))
        if (serverSteers.length > 0) {
          setQueuedSteers((prev) => {
            const seen = new Set(prev.map((x) => x.id))
            const merged = [...prev]
            for (const s of serverSteers) {
              if (!seen.has(s.id)) {
                seen.add(s.id)
                merged.push(s)
              }
            }
            return merged
          })
        }
      }
      if (detailQuery.data.session.model_id) setModelId(detailQuery.data.session.model_id)
      if (detailQuery.data.session.thinking_level) setThinkingLevel(detailQuery.data.session.thinking_level)
      if (detailQuery.data.session.permission_mode) {
        setPermissionMode(normalizePermissionMode(detailQuery.data.session.permission_mode))
      }
      if (!detailQuery.data.running) {
        setLiveContextTokens(null)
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

  // 切换会话时重置瞬态流式状态、待发送队列并订阅 SSE
  useEffect(() => {
    sendingRef.current = false
    setSending(false)
    setOptimisticUser(null)
    setLiveBlocks([])
    setLiveActions([])
    setLiveEvidences({})
    setKbViewerTarget(null)
    setKbScopeChips([])
    setContextMentions([])
    setScopePickerOpen(false)
    setPendingAsks([])
    setQueuedSteers([])
    setQueue([])
    setQueuePaused(false)
    setSteeringId(null)
    setStreamError(null)
    setLiveContextTokens(null)
    if (!sessionId) return

    const nextLiveId = (prefix: string) => `__draft_${prefix}_${++liveBlockSeqRef.current}__`

    const unsub = subscribeSessionEvents(sessionId, 0, (ev, data) => {
      const payload = (data && typeof data === 'object' ? data : {}) as Record<string, unknown>
      switch (ev) {
        case 'agent_start':
        case 'turn_start':
          setRunning(true)
          setStreamError(null)
          setLiveBlocks((prev) => closeLiveTurn(prev))
          break
        case 'turn_end': {
          setLiveBlocks((prev) => closeLiveTurn(prev))
          const u = payload.usage as { context_tokens?: number; input?: number } | undefined
          const ctxTok =
            typeof u?.context_tokens === 'number' && u.context_tokens > 0
              ? u.context_tokens
              : typeof u?.input === 'number' && u.input > 0
                ? u.input
                : null
          if (ctxTok !== null) {
            setLiveContextTokens(ctxTok)
          }
          break
        }
        case 'thinking_delta': {
          const delta = String(payload.delta || '')
          if (delta) setLiveBlocks((prev) => appendLiveThinking(prev, delta, nextLiveId))
          break
        }
        case 'text_delta': {
          const delta = String(payload.delta || '')
          if (delta) setLiveBlocks((prev) => appendLiveText(prev, delta, nextLiveId))
          break
        }
        case 'tool_start': {
          const toolName = String(payload.tool_name || 'tool')
          const rawArgs = payload.args ?? payload.arguments
          const summary = describeWorkspaceTool(toolName, rawArgs)
          const id = String(payload.tool_call_id || nextLiveId('tool'))
          setLiveBlocks((prev) =>
            startLiveTool(
              prev,
              {
                id,
                role: 'tool',
                title: toolTitle(summary, 'running'),
                text: '',
                args: formatToolArgs(rawArgs),
                pending: true,
                tool: { ...summary, state: 'running' },
              },
              nextLiveId,
            ),
          )
          break
        }
        case 'tool_update': {
          const callId = payload.tool_call_id ? String(payload.tool_call_id) : null
          const preview = typeof payload.preview === 'string' ? payload.preview : ''
          if (preview) {
            setLiveBlocks((prev) =>
              updateLiveTool(prev, callId, (cur) => ({
                ...cur,
                text: preview,
              })),
            )
          }
          break
        }
        case 'tool_end': {
          const toolName = String(payload.tool_name || 'tool')
          const callId = payload.tool_call_id ? String(payload.tool_call_id) : null
          const isErr = Boolean(payload.is_error)
          setLiveBlocks((prev) =>
            finishLiveTool(prev, callId, toolName, isErr, (cur) => {
              const summary = cur.tool ?? describeWorkspaceTool(toolName)
              const nextState = isErr ? 'failed' : 'done'
              const preview = typeof payload.preview === 'string' ? payload.preview : ''
              return {
                ...cur,
                pending: false,
                title: toolTitle(summary, nextState),
                text: preview || cur.text,
                tool: { ...summary, state: nextState },
              }
            }),
          )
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
          setLiveBlocks((prev) =>
            appendLiveSkill(prev, { name: skillName, file: skillFile, description: skillDesc }, nextLiveId),
          )
          break
        }
        case 'action_card': {
          const card = data as ActionCardPayload
          setLiveActions((prev) => {
            const idx = prev.findIndex((x) => x.audit.id === card.audit.id)
            if (idx >= 0) return [...prev.slice(0, idx), card, ...prev.slice(idx + 1)]
            return [...prev, card]
          })
          setLiveBlocks((prev) => upsertLiveAction(prev, card))
          break
        }
        case 'session_compacted':
          setLiveContextTokens(null)
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          break
        case 'data_view':
          setLiveBlocks((prev) => appendLiveDataView(prev, data as DataViewPayload))
          break
        case 'screenshot_captured':
          setLiveBlocks((prev) => appendLiveScreenshot(prev, data as ScreenshotCardPayload))
          break
        case 'file_generated':
          setLiveBlocks((prev) => appendLiveGeneratedFile(prev, data as GeneratedFileCardPayload))
          break
        case 'knowledge_evidences': {
          const arr = Array.isArray(payload.evidences) ? (payload.evidences as KbEvidenceItem[]) : []
          if (arr.length > 0) {
            setLiveEvidences((prev) => {
              const next = { ...prev }
              for (const ev of arr) {
                if (ev?.ref) next[ev.ref] = ev
              }
              return next
            })
          }
          break
        }
        case 'ui_request':
          setPendingAsks((prev) => [...prev, data as AskUserRequestPayload])
          break
        case 'ui_resolved':
          setPendingAsks((prev) => prev.filter((x) => x.request_id !== payload.request_id))
          break
        case 'steer_enqueued': {
          const text = typeof payload.text === 'string' ? payload.text.trim() : ''
          const id = typeof payload.entry_id === 'string' && payload.entry_id ? payload.entry_id : `steer-${Date.now()}-${text}`
          if (text) {
            setQueuedSteers((prev) => (prev.some((x) => x.id === id) ? prev : [...prev, { id, text }]))
          }
          break
        }
        case 'steer_delivered': {
          const text = typeof payload.text === 'string' ? payload.text.trim() : ''
          const id = typeof payload.entry_id === 'string' && payload.entry_id ? payload.entry_id : ''
          setQueuedSteers((prev) => {
            if (id) {
              const idx = prev.findIndex((x) => x.id === id)
              if (idx >= 0) return [...prev.slice(0, idx), ...prev.slice(idx + 1)]
            }
            if (text) {
              const idx = prev.findIndex((x) => x.text === text)
              if (idx >= 0) return [...prev.slice(0, idx), ...prev.slice(idx + 1)]
            }
            return prev.slice(1)
          })
          if (text) {
            setLiveBlocks((prev) =>
              appendLiveSteerUser(prev, id ? `__draft_steer_user_${id}__` : nextLiveId('steer_user'), text),
            )
            setSendTick((n) => n + 1)
          }
          break
        }
        case 'action_updated':
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          break
        case 'run_completed':
        case 'aborted': {
          setRunning(false)
          setOptimisticUser(null)
          setLiveBlocks([])
          setQueuedSteers([])
          // 回合结束竞态窗口内落入但未被本轮消费的 steer 自动补回队首，确保绝不丢消息
          if (ev === 'run_completed' && Array.isArray(payload.reclaimed_steer) && payload.reclaimed_steer.length > 0) {
            const reclaimedItems: QueuedMessage[] = (payload.reclaimed_steer as unknown[])
              .filter((x): x is string => typeof x === 'string' && Boolean(x.trim()))
              .map((t) => ({
                id: ++queueSeqRef.current,
                text: t.trim(),
                kbScopeChips: [],
                contextMentions: [],
                attachments: [],
                pageContext: null,
              }))
            if (reclaimedItems.length > 0) {
              setQueue((prev) => [...reclaimedItems, ...prev])
            }
          }
          void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
          break
        }
        case 'run_error':
          setRunning(false)
          setOptimisticUser(null)
          setLiveBlocks([])
          setQueuedSteers([])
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
      const kbScopePayload = buildKnowledgeScopePayload(item.kbScopeChips)
      const mentionsPayload = item.contextMentions.length > 0 ? item.contextMentions : undefined
      const optimisticTags: UserContextTag[] = [
        ...item.kbScopeChips.map((c) => ({
          kind: 'knowledge' as const,
          id: c.id,
          label: `${c.kind === 'space' ? '空间' : c.kind === 'kb' ? '知识库' : '文件'}：${c.label}`,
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
      })
      setLiveBlocks([])
      setStreamError(null)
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
        })
        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      } catch (e) {
        if (sessionIdRef.current !== sid) return
        setRunning(false)
        setOptimisticUser(null)
        // 队列消息或含附件/引用的消息发送失败时退回队首并暂停自动出队，避免丢失上下文快照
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
    [effectiveModelId, effectiveThinking, permissionMode, qc, setInput],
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
    [sessionId, archived, sending, pendingAttachments, kbScopeChips, contextMentions, setInput, sendNow, activePageContext],
  )

  /** 回复进行中时消息自动进入待发送队列，当前轮结束后按顺序发送；也可在队列内一键点击「引导」插话。 */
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
        setCursorPos(0)
      }
      setPendingAttachments([])
      setKbScopeChips([])
      setContextMentions([])
      setScopePickerOpen(false)

      // 空闲时主动发送视为恢复自动出队，已暂停的待发送消息先按顺序发出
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
      sendNow,
    ],
  )

  // 当前回复结束后自动按顺序发送队首排队消息（服务端已先将 running 置为 false 再推送 run_completed）
  const queueHead = queue[0]
  const canDrainQueue =
    Boolean(queueHead) &&
    !running &&
    !sending &&
    !queuePaused &&
    Boolean(sessionId) &&
    !archived &&
    !detailQuery.isLoading
  useEffect(() => {
    if (!canDrainQueue || !queueHead || !sessionId) return
    setQueue((prev) => prev.filter((item) => item.id !== queueHead.id))
    void sendNow(sessionId, queueHead, true)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canDrainQueue, queueHead])

  const removeQueued = useCallback((id: number) => {
    setQueue((prev) => prev.filter((item) => item.id !== id))
  }, [])

  /** 队列单条引导：运行中立即插入当前轮让模型下一步读取；空闲时直接作为新消息发出。 */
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
          // 回复刚好结束：无缝按新消息立即发出
          removeQueued(item.id)
          await sendNow(sessionId, item, true)
        }
      } catch (e) {
        toast.error((e as Error).message)
      } finally {
        setSteeringId(null)
      }
    },
    [sessionId, steeringId, sending, archived, running, removeQueued, sendNow],
  )

  const evidencesMap = useMemo(() => {
    const map: Record<string, KbEvidenceItem> = {}
    for (const m of detailQuery.data?.messages || []) {
      if (m.role === 'tool' && m.details && Array.isArray(m.details.evidences)) {
        for (const ev of m.details.evidences as KbEvidenceItem[]) {
          if (ev?.ref) map[ev.ref] = ev
        }
      }
    }
    return { ...map, ...liveEvidences }
  }, [detailQuery.data?.messages, liveEvidences])

  const openKnowledgePreview = useCallback((next: Omit<DocumentViewerTarget, 'navigationSeq'>) => {
    setKbViewerTarget((prev) => ({
      ...next,
      initialTab: next.initialTab ?? 'preview',
      navigationSeq: (prev?.navigationSeq ?? 0) + 1,
    }))
  }, [])

  const startSplitResize = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault()
    const container = splitContainerRef.current
    if (!container) return
    setDraggingSplit(true)
    const onMove = (ev: PointerEvent) => {
      const rect = container.getBoundingClientRect()
      if (rect.width <= 0) return
      const rightPct = ((rect.right - ev.clientX) / rect.width) * 100
      setSidePaneRatio(Math.min(62, Math.max(28, Math.round(rightPct * 10) / 10)))
    }
    const onUp = () => {
      setDraggingSplit(false)
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }, [])

  const renderMarkdownBlock = (blockText: string, streaming?: boolean) => (
    <MarkdownMessage
      content={blockText}
      streaming={streaming}
      evidences={evidencesMap}
      onEvidenceClick={(ev) =>
        openKnowledgePreview({
          docId: ev.doc_id,
          chunkIndex: ev.chunk_index,
          pageNo: ev.page_no,
          charStart: ev.char_start,
          charEnd: ev.char_end,
          quote: ev.snippet,
          headingPath: ev.heading_path,
          evidenceRef: ev.ref,
          initialTab: 'preview',
          title: ev.file_name,
        })
      }
      onLinkClick={(href) => {
        if (href.startsWith('/')) navigate(href)
        else window.open(href, '_blank', 'noopener,noreferrer')
      }}
    />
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
    if (queue.length > 0) setQueuePaused(true)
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
          blocks: liveBlocks,
          actions: liveActions,
        },
        {
          audits: persistedAudits,
          cards: persistedCards,
        },
      ),
    [messages, running, optimisticUser, liveBlocks, liveActions, persistedAudits, persistedCards],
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

  const shareToken = sessionMeta?.share_token || null
  const shareUrl = shareToken ? `${window.location.origin}/share/ai/${encodeURIComponent(shareToken)}` : ''

  const handleCopyShareUrl = async (urlToCopy: string, silentError = false): Promise<boolean> => {
    if (!urlToCopy) return false
    try {
      await copyTextToClipboard(urlToCopy)
      setShareCopied(true)
      toast.success('已复制免登录分享链接')
      window.setTimeout(() => setShareCopied(false), 1800)
      return true
    } catch {
      const inputEl = shareInputRef.current
      if (inputEl) {
        inputEl.focus()
        inputEl.select()
        inputEl.setSelectionRange(0, urlToCopy.length)
      }
      if (!silentError) {
        toast.error('复制失败，已自动选中链接，请按 Ctrl+C 复制')
      }
      return false
    }
  }

  const handleCreateOrRegenerateShare = async (regenerate = false) => {
    if (!sessionId || shareLoading) return
    setShareLoading(true)
    try {
      const res = await aiApi.createShare(sessionId, regenerate)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      onRefreshBootstrap?.()
      const fullUrl = `${window.location.origin}${res.share_path}`
      const copied = await handleCopyShareUrl(fullUrl, true)
      if (!copied) {
        toast.success(regenerate ? '已重置分享链接，请点击「复制链接」' : '已生成分享链接，请点击「复制链接」')
      }
    } catch (err) {
      toast.error((err as Error).message || '生成分享链接失败')
    } finally {
      setShareLoading(false)
    }
  }

  const handleRevokeShare = async () => {
    if (!sessionId || shareLoading) return
    setShareLoading(true)
    try {
      await aiApi.revokeShare(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      onRefreshBootstrap?.()
      toast.success('已停止分享，原链接立即失效')
    } catch (err) {
      toast.error((err as Error).message || '取消分享失败')
    } finally {
      setShareLoading(false)
    }
  }

  const showRightPane = !isDock && Boolean(kbViewerTarget)

  return (
    <div
      ref={splitContainerRef}
      className={cn(
        'relative flex h-full min-h-0 min-w-0 overflow-hidden bg-background',
        draggingSplit && 'select-none',
      )}
    >
      <div className="flex h-full min-h-0 min-w-0 flex-1 flex-col">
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
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-7 gap-1.5 px-2.5 text-xs"
                onClick={() => setShareOpen(true)}
                data-testid="session-share-button"
              >
                <Share2 className="size-3.5" />
                <span>分享</span>
                {shareToken && (
                  <span className="size-1.5 rounded-full bg-emerald-500" title="当前已开启免登录分享" />
                )}
              </Button>
            )}
            {sessionId && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="ghost" size="icon-sm" aria-label="会话操作">
                    <MoreHorizontal className="size-4" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="w-44">
                  <DropdownMenuItem onSelect={() => setShareOpen(true)}>
                    <Share2 className="size-3.5" />
                    分享对话链接
                  </DropdownMenuItem>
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
                  if (block.kind === 'generated_file') {
                    return (
                      <MessageScrollerItem key={block.id} messageId={block.id} className="-mt-2">
                        <GeneratedFileCard file={block.file} />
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
                            <CompactionSummaryCard text={block.text} tokensBefore={block.tokensBefore} />
                          ) : block.kind === 'skill' ? (
                            <SkillLoadedMarker skill={block.skill} />
                          ) : block.kind === 'activity' ? (
                            <ActivityGroup items={block.items} pending={block.pending} />
                          ) : (
                            <>
                              {block.kind === 'user' && (
                                <UserMessageContextTags
                                  tags={block.contextTags}
                                  onNavigate={(route) => navigate(route)}
                                />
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
                                        onClick={() => setPreviewImg({ url: imgUrl, title: imgTitle })}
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
                                <BubbleContent className="[overflow-wrap:anywhere]">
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
                openKnowledgePreview({
                  docId: doc.id,
                  title: doc.file_name,
                  initialTab: 'preview',
                })
              }
            />

            {(queuedSteers.length > 0 || queue.length > 0) && (
              <div className="border-b bg-muted/60 text-xs" data-testid="workspace-activity">
                {queuedSteers.length > 0 && (
                  <div
                    role="status"
                    data-testid="workspace-steer-status"
                    className="flex h-8 items-center gap-2 px-3 text-muted-foreground"
                  >
                    <CornerDownRight className="size-3.5 shrink-0 text-primary" />
                    <span className="truncate">
                      已引导 {queuedSteers.length} 条，模型将在下一步读取
                      {queuedSteers[0]?.text ? `：${queuedSteers[0].text}` : ''}
                    </span>
                  </div>
                )}
                {queue.length > 0 && (
                  <ol aria-label="待发送消息" data-testid="workspace-queue-list" className="py-1">
                    {queue.map((item, index) => {
                      const hasExtras =
                        item.attachments.length > 0 ||
                        item.kbScopeChips.length > 0 ||
                        item.contextMentions.length > 0
                      const refCount = item.kbScopeChips.length + item.contextMentions.length
                      return (
                        <li
                          key={item.id}
                          data-testid="workspace-queued-message"
                          className="group flex h-8 items-center gap-2 pr-1.5 pl-3"
                        >
                          <ListEnd className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="w-4 shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                            {index + 1}
                          </span>
                          <span className="min-w-0 flex-1 truncate text-foreground/90" title={item.text}>
                            {item.text || '附件消息'}
                          </span>
                          {refCount > 0 && (
                            <span className="shrink-0 rounded bg-background/70 px-1.5 py-0.5 text-[10px] text-muted-foreground">
                              {refCount} 个引用
                            </span>
                          )}
                          {item.attachments.length > 0 && (
                            <span
                              className="shrink-0 rounded bg-background/70 px-1.5 py-0.5 text-[10px] text-muted-foreground"
                              title={item.attachments.map((f) => f.filename).join('、')}
                            >
                              {item.attachments.length} 个附件
                            </span>
                          )}
                          <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            data-testid="queued-steer-btn"
                            className="h-6 gap-1 px-1.5 text-xs font-normal text-muted-foreground hover:text-foreground"
                            disabled={steeringId !== null || sending || archived || (running && hasExtras)}
                            onClick={() => void handleSteerQueued(item)}
                            aria-label={`${running ? '引导' : '立即发送'}：${item.text || '附件消息'}`}
                            title={
                              running
                                ? hasExtras
                                  ? '带知识范围、平台引用或附件的消息不能中途引导，将在当前回复结束后按顺序发送'
                                  : '插入到当前回复，模型在下一步之前读取'
                                : '立即发送'
                            }
                          >
                            {steeringId === item.id ? (
                              <LoaderCircle className="size-3.5 animate-spin" />
                            ) : (
                              <CornerDownRight className="size-3.5" />
                            )}
                            {running ? '引导' : '立即发送'}
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-xs"
                            data-testid="queued-delete-btn"
                            className="text-muted-foreground hover:text-destructive"
                            disabled={steeringId === item.id}
                            onClick={() => removeQueued(item.id)}
                            aria-label={`删除：${item.text || '附件消息'}`}
                            title="删除"
                          >
                            <Trash2 className="size-3.5" />
                          </Button>
                        </li>
                      )
                    })}
                    {queuePaused && !running && (
                      <li
                        data-testid="workspace-queue-paused"
                        className="flex h-7 items-center gap-2 pr-1.5 pl-3 text-muted-foreground"
                      >
                        <span className="flex-1">已暂停自动发送</span>
                        <Button
                          type="button"
                          variant="ghost"
                          size="xs"
                          data-testid="queue-resume-btn"
                          className="h-6 px-1.5 text-xs font-normal text-primary hover:text-primary"
                          onClick={() => setQueuePaused(false)}
                        >
                          继续发送
                        </Button>
                      </li>
                    )}
                  </ol>
                )}
              </div>
            )}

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
                openKnowledgePreview({
                  docId: chip.id,
                  title: chip.label,
                  initialTab: 'preview',
                })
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
                          setPreviewImg({
                            url: authBlobUrl(
                              `/api/v1/ai/workspace/attachments/${encodeURIComponent(att.id)}/content`,
                            ),
                            title: att.filename,
                          })
                        }
                      >
                        <img
                          src={authBlobUrl(
                            `/api/v1/ai/workspace/attachments/${encodeURIComponent(att.id)}/content`,
                          )}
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
                    <Badge key={att.id} variant="secondary" className="gap-1 pr-1 text-xs font-normal">
                      <FileText className="size-3" />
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
                  const value = e.target.value
                  const sel = e.target.selectionStart ?? value.length
                  // 与老版 TestX 对齐：输入独立 `@`（行首或空白/括号后，避免误触发邮箱）立即移除 `@` 并弹出三级联知识范围选择器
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
                    void handleDirectSteer(input)
                    return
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
                      ? '输入下一条消息排队发送（Alt+Enter 直接引导，或入队后点击「引导」）…'
                      : '想完成什么？输入 @ 引用知识库/项目/任务/机器，输入 / 使用命令'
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
                  data-testid="composer-send-btn"
                  className="ws-press size-8 rounded-lg p-0 disabled:bg-muted disabled:text-muted-foreground disabled:opacity-100"
                  aria-label={running ? '加入排队' : '发送'}
                  title={running ? '加入待发送队列（当前回复结束后自动发送，也可点「引导」立即插话）' : '发送'}
                  disabled={(!input.trim() && !pendingAttachments.length) || archived || uploading}
                  onClick={() => void handleSend()}
                >
                  <ArrowUp className="size-4" />
                </Button>
              </div>
            </div>

            <div className="flex items-center gap-1.5 px-2.5 pb-2" data-testid="workspace-toolbar">
              {/* AGY 风格左下角圆形 + 号向上呼出上下文与工具菜单 */}
              <DropdownMenu open={addMenuOpen} onOpenChange={setAddMenuOpen}>
                <DropdownMenuTrigger asChild>
                  <button
                    type="button"
                    aria-label="添加上下文与工具"
                    title="添加上下文、上传附件或配置 MCP / Skills"
                    disabled={archived}
                    data-testid="composer-add-menu-trigger"
                    className={cn(
                      'ws-press relative flex size-7 shrink-0 items-center justify-center rounded-full bg-muted/80 text-foreground/80 transition-colors hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50',
                      addMenuOpen && 'bg-muted text-foreground',
                    )}
                  >
                    {uploading ? (
                      <LoaderCircle className="size-3.5 animate-spin" />
                    ) : (
                      <Plus className={cn('size-4 transition-transform duration-150', addMenuOpen && 'rotate-45')} />
                    )}
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent
                  side="top"
                  align="start"
                  sideOffset={10}
                  onCloseAutoFocus={(e) => e.preventDefault()}
                  className="w-60 rounded-2xl p-1.5 shadow-xl"
                  data-testid="composer-add-menu"
                >
                  <DropdownMenuLabel className="px-2.5 py-1.5 text-xs font-medium text-muted-foreground">
                    添加上下文
                  </DropdownMenuLabel>

                  <DropdownMenuItem
                    disabled={archived || uploading}
                    data-testid="composer-add-upload"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      requestAnimationFrame(() => fileInputRef.current?.click())
                    }}
                  >
                    <Paperclip className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">上传文件</span>
                    <span className="text-[11px] text-muted-foreground">
                      {pendingAttachments.length > 0 ? `已选 ${pendingAttachments.length}` : '拖拽/粘贴'}
                    </span>
                  </DropdownMenuItem>

                  <DropdownMenuItem
                    disabled={archived}
                    data-testid="composer-add-mentions"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      setMentionCategory('project')
                      requestAnimationFrame(() => setScopePickerOpen(true))
                    }}
                  >
                    <AtSign className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">引用平台对象</span>
                    <span
                      className={cn(
                        'text-[11px]',
                        contextMentions.length > 0 ? 'font-medium text-primary' : 'text-muted-foreground',
                      )}
                    >
                      {contextMentions.length > 0 ? `已选 ${contextMentions.length}` : '项目/任务/机器'}
                    </span>
                  </DropdownMenuItem>

                  <DropdownMenuItem
                    disabled={archived}
                    data-testid="composer-add-kb"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      setMentionCategory('knowledge')
                      requestAnimationFrame(() => setScopePickerOpen(true))
                    }}
                  >
                    <BookOpen className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">知识库</span>
                    <span
                      className={cn(
                        'text-[11px]',
                        kbScopeChips.length > 0 ? 'font-medium text-primary' : 'text-muted-foreground',
                      )}
                    >
                      {kbScopeChips.length > 0 ? `已选 ${kbScopeChips.length}` : '空间/文档'}
                    </span>
                  </DropdownMenuItem>

                  <DropdownMenuItem
                    disabled={running || archived}
                    data-testid="composer-add-slash"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      requestAnimationFrame(() => {
                        const base = input
                        const nextVal = !base.trim() ? '/' : base.endsWith(' ') || base.endsWith('\n') ? `${base}/` : `${base} /`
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
                  >
                    <Terminal className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">快捷命令</span>
                    <span className="font-mono text-[11px] text-muted-foreground">/</span>
                  </DropdownMenuItem>

                  <DropdownMenuSeparator className="my-1.5" />

                  <DropdownMenuItem
                    data-testid="composer-add-mcp"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      requestAnimationFrame(() => setEnvironmentOpen('mcp'))
                    }}
                  >
                    <Plug className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">MCP 工具</span>
                    {activeMcpCount > 0 ? (
                      <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                        已启用 {activeMcpCount}
                      </span>
                    ) : (
                      <span className="text-xs font-medium text-primary">去配置</span>
                    )}
                  </DropdownMenuItem>

                  <DropdownMenuItem
                    data-testid="composer-add-skills"
                    className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
                    onSelect={() => {
                      requestAnimationFrame(() => setEnvironmentOpen('skills'))
                    }}
                  >
                    <Puzzle className="size-4 shrink-0 text-foreground/75" />
                    <span className="flex-1">业务技能</span>
                    {activeSkills.length > 0 ? (
                      <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                        已启用 {activeSkills.length}
                      </span>
                    ) : (
                      <span className="text-xs font-medium text-primary">去配置</span>
                    )}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>

              <div className="flex-1" />

              {/* 活跃上下文占用指示器（超过阈值前可随时一键 /compact） */}
              {(() => {
                const cu = detailQuery.data?.context_usage
                const ctxWindow = effectiveModel?.context_window || cu?.context_window || 0
                const usedTokens = liveContextTokens ?? cu?.used_tokens ?? 0
                if (!sessionId || ctxWindow <= 0 || usedTokens <= 0) return null
                const percent = Math.min(100, Math.round((usedTokens / ctxWindow) * 1000) / 10)
                const threshold = cu?.compaction_threshold || Math.max(0, Math.round(ctxWindow * 0.78))
                const isDanger = percent >= 78
                const isWarning = !isDanger && percent >= 60
                return (
                  <DropdownMenu>
                    <DropdownMenuTrigger asChild>
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        aria-label="查看上下文窗口占用"
                        data-testid="context-usage-trigger"
                        className={cn(
                          COMPOSER_TOOL,
                          'shrink-0 gap-1.5 font-mono tabular-nums',
                          isDanger &&
                            'border-red-500/30 bg-red-500/10 text-red-700 hover:bg-red-500/15 hover:text-red-800 dark:text-red-400 dark:hover:text-red-300',
                          isWarning &&
                            'border-amber-500/30 bg-amber-500/10 text-amber-800 hover:bg-amber-500/15 hover:text-amber-900 dark:text-amber-300 dark:hover:text-amber-200',
                        )}
                      >
                        <ContextRing percent={percent} />
                        <span>
                          {isDock
                            ? `${Math.round(percent)}%`
                            : `${formatCompactTokens(usedTokens)} / ${formatCompactTokens(ctxWindow)}`}
                        </span>
                      </Button>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent
                      side="top"
                      align="end"
                      className="w-64 rounded-xl p-2"
                      data-testid="context-usage-menu"
                    >
                      <div className="space-y-2 px-1.5 py-1">
                        <div className="flex items-center justify-between text-xs">
                          <span className="font-medium text-foreground">上下文窗口</span>
                          <span className="font-mono tabular-nums text-muted-foreground">{percent.toFixed(1)}%</span>
                        </div>
                        <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                          <div
                            className={cn(
                              'h-full rounded-full transition-all',
                              isDanger
                                ? 'bg-red-500'
                                : isWarning
                                  ? 'bg-amber-500'
                                  : 'bg-foreground/70',
                            )}
                            style={{ width: `${Math.max(2, Math.min(100, percent))}%` }}
                          />
                        </div>
                        <div className="space-y-1 text-[11px] text-muted-foreground">
                          <div className="flex items-center justify-between font-mono tabular-nums">
                            <span>当前活跃</span>
                            <span className="text-foreground">
                              {usedTokens.toLocaleString()} / {ctxWindow.toLocaleString()}
                            </span>
                          </div>
                          <div className="flex items-center justify-between font-mono tabular-nums">
                            <span>自动压缩线</span>
                            <span>约 {threshold.toLocaleString()}</span>
                          </div>
                        </div>
                      </div>
                      <DropdownMenuSeparator className="my-1.5" />
                      <DropdownMenuItem
                        disabled={running || compacting || archived}
                        className="flex items-center gap-2 rounded-lg px-2 py-1.5 text-xs"
                        onSelect={() => void handleCompact()}
                      >
                        <Minimize2 className="size-3.5 shrink-0" />
                        <span>{compacting ? '正在压缩上下文…' : '立即压缩上下文 (/compact)'}</span>
                      </DropdownMenuItem>
                    </DropdownMenuContent>
                  </DropdownMenu>
                )
              })()}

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
      </div>

      {/* 右侧可拖拽证据与正文预览分栏（对齐老版 TestX，全屏对话启用） */}
      {showRightPane && kbViewerTarget && (
        <>
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label="调整右侧文档预览宽度"
            onPointerDown={startSplitResize}
            className={cn(
              'hidden w-1.5 shrink-0 cursor-col-resize items-center justify-center bg-border/60 transition-colors hover:bg-primary/40 md:flex',
              draggingSplit && 'bg-primary/60',
            )}
          >
            <span className="h-8 w-0.5 rounded-full bg-muted-foreground/40" />
          </div>
          <div
            className="h-full min-h-0 shrink-0 max-md:absolute max-md:inset-y-0 max-md:right-0 max-md:z-30 max-md:w-[min(92vw,42rem)] max-md:shadow-2xl"
            style={{ width: `${sidePaneRatio}%` }}
          >
            <DocumentSidePane target={kbViewerTarget} onClose={() => setKbViewerTarget(null)} />
          </div>
        </>
      )}

      {/* 图片/截图近全屏缩放灯箱 */}
      <ImageLightboxDialog
        open={Boolean(previewImg)}
        src={previewImg?.url ?? ''}
        title={previewImg?.title}
        downloadName={previewImg?.title}
        testId="chat-image-lightbox"
        onOpenChange={(v) => !v && setPreviewImg(null)}
      />

      {/* 分享对话弹窗（免登录公开只读链接） */}
      <Dialog open={shareOpen} onOpenChange={setShareOpen}>
        <DialogContent className="sm:max-w-lg" data-testid="share-session-dialog">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <Globe className="size-4 text-primary" />
              分享 AI 对话
            </DialogTitle>
            <DialogDescription>
              开启公开链接后，任何拿到该链接的人都无需登录即可只读查看本次对话内容（含思考/工具过程、图表、截图与生成的可下载文件），可随时重置或停止分享。
            </DialogDescription>
          </DialogHeader>
          {shareToken ? (
            <div className="space-y-4">
              <div className="flex items-center gap-2">
                <Input
                  ref={shareInputRef}
                  readOnly
                  value={shareUrl}
                  onFocus={(e) => e.currentTarget.select()}
                  className="font-mono text-xs"
                  data-testid="share-session-url-input"
                />
                <Button
                  type="button"
                  size="sm"
                  className="shrink-0 gap-1.5"
                  onClick={() => void handleCopyShareUrl(shareUrl)}
                >
                  {shareCopied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
                  <span>{shareCopied ? '已复制' : '复制链接'}</span>
                </Button>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <div className="flex items-center gap-1.5">
                  <span className="size-2 rounded-full bg-emerald-500" />
                  <span>公开分享已开启（免鉴权只读）</span>
                </div>
                <div className="flex items-center gap-1.5">
                  <Button type="button" variant="ghost" size="sm" className="h-7 gap-1 px-2 text-xs" asChild>
                    <a href={shareUrl} target="_blank" rel="noreferrer">
                      <ExternalLink className="size-3.5" />
                      新窗口预览
                    </a>
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1 px-2 text-xs"
                    disabled={shareLoading}
                    onClick={() => void handleCreateOrRegenerateShare(true)}
                  >
                    <RefreshCw className={cn('size-3.5', shareLoading && 'animate-spin')} />
                    重置链接
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1 px-2 text-xs text-destructive hover:text-destructive"
                    disabled={shareLoading}
                    onClick={() => void handleRevokeShare()}
                  >
                    <Link2Off className="size-3.5" />
                    停止分享
                  </Button>
                </div>
              </div>
            </div>
          ) : (
            <div className="flex flex-col gap-3 rounded-lg border border-dashed bg-muted/30 p-4 text-xs text-muted-foreground">
              <p>当前会话仅你自己可见。点击下方按钮生成一条免登录只读分享链接并自动复制到剪贴板。</p>
              <div className="flex justify-end gap-2">
                <Button type="button" variant="outline" size="sm" onClick={() => setShareOpen(false)}>
                  取消
                </Button>
                <Button
                  type="button"
                  size="sm"
                  className="gap-1.5"
                  disabled={shareLoading}
                  onClick={() => void handleCreateOrRegenerateShare(false)}
                >
                  {shareLoading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Share2 className="size-3.5" />}
                  <span>生成并复制分享链接</span>
                </Button>
              </div>
            </div>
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
      {isDock && (
        <DocumentViewerDialog target={kbViewerTarget} onClose={() => setKbViewerTarget(null)} />
      )}
    </div>
  )
}
