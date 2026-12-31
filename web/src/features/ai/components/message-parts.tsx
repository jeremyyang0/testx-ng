import { createContext, memo, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { ChevronRight, Puzzle } from 'lucide-react'
import ReactMarkdown, { defaultUrlTransform, type Components, type UrlTransform } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { FileIcon } from '@/features/knowledge/file-icon'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import { cn } from '@/lib/utils'
import { ToolGlyph, ToolLine, type ToolView } from '@/shared/tool-line'
import {
  makeRemoteFileTarget,
  parseMachineFileHref,
  type FileViewerTarget,
} from '../file-viewer-utils'
import { ToolResultPanel } from './tool-result'

export type ActivityItem = {
  id: string
  role: 'thinking' | 'tool'
  title?: string
  text: string
  args?: string
  toolName?: string
  rawArgs?: unknown
  details?: Record<string, unknown>
  pending?: boolean
  startedAt?: number
  durationMs?: number
  tool?: ToolView
}

export type SkillLoadedInfo = {
  name: string
  file?: string
  description?: string
}

type RevealChunk = { end: number; at: number; start: number; step: number; finish: number }
type HastNode = {
  type: string
  tagName?: string
  value?: string
  properties?: Record<string, unknown>
  children?: HastNode[]
  position?: { start?: { offset?: number } }
}

const MAX_REVEAL_CHUNKS = 400
const REVEAL_STAGGER_MS = 30
const REVEAL_SPREAD_MS = 360
const REVEAL_CHAR_MS = 120
const REVEAL_MAX_LAG_MS = 300
const REVEAL_MOUNT_MAX = 80

function scheduleChunk(prev: RevealChunk | undefined, end: number, length: number, at: number): RevealChunk {
  const begin = Math.max(at, prev && prev.at > 0 ? prev.finish + (prev.step || REVEAL_STAGGER_MS) : at)
  const lag = begin - at
  const budget = Math.max(REVEAL_SPREAD_MS - lag, 60)
  const step = Math.min(REVEAL_STAGGER_MS, budget / Math.max(length, 1))
  const start = Math.min(begin, at + REVEAL_MAX_LAG_MS)
  return { end, at, start, step, finish: start + step * Math.max(length - 1, 0) }
}

function revealChars(text: string, first: number, chunk: RevealChunk): HastNode[] {
  return Array.from(text).map((char, index) =>
    /\s/.test(char)
      ? { type: 'text', value: char }
      : {
          type: 'element',
          tagName: 'span',
          properties: {
            className: ['ws-char'],
            style: `--d:${Math.round(chunk.start - chunk.at + (first + index) * chunk.step)}ms`,
          },
          children: [{ type: 'text', value: char }],
        },
  )
}

function rehypeReveal(chunks: RevealChunk[], now: number) {
  const split = (node: HastNode, offset: number): HastNode[] => {
    const text = node.value ?? ''
    const out: HastNode[] = []
    let covered = 0
    let prevEnd = 0
    for (const chunk of chunks) {
      const chunkStart = prevEnd
      const from = Math.max(prevEnd, offset)
      const to = Math.min(chunk.end, offset + text.length)
      prevEnd = chunk.end
      if (to <= from) continue
      const value = text.slice(from - offset, to - offset)
      covered += value.length
      const live = chunk.at > 0 && now < chunk.finish + REVEAL_CHAR_MS + 80
      out.push(
        live
          ? {
              type: 'element',
              tagName: 'span',
              properties: { className: ['ws-reveal'] },
              children: revealChars(value, from - chunkStart, chunk),
            }
          : { type: 'element', tagName: 'span', properties: {}, children: [{ type: 'text', value }] },
      )
    }
    if (covered < text.length) out.push({ type: 'text', value: text.slice(covered) })
    return out
  }
  const walk = (node: HastNode, inPre: boolean) => {
    if (!node.children) return
    const next: HastNode[] = []
    for (const child of node.children) {
      const offset = child.position?.start?.offset
      if (child.type === 'text' && !inPre && typeof offset === 'number' && child.value?.trim()) {
        next.push(...split(child, offset))
        continue
      }
      walk(child, inPre || child.tagName === 'pre')
      next.push(child)
    }
    node.children = next
  }
  return () => (tree: HastNode) => walk(tree, false)
}

function useRevealChunks(content: string, enabled: boolean) {
  const [chunks, setChunks] = useState<RevealChunk[]>(() => [
    enabled && content.length <= REVEAL_MOUNT_MAX
      ? scheduleChunk(undefined, content.length, content.length, Date.now())
      : { end: content.length, at: 0, start: 0, step: 0, finish: 0 },
  ])
  const tail = chunks[chunks.length - 1]
  if (enabled && content.length !== tail.end) {
    if (content.length < tail.end) setChunks([{ end: content.length, at: 0, start: 0, step: 0, finish: 0 }])
    else if (chunks.length >= MAX_REVEAL_CHUNKS)
      setChunks([...chunks.slice(0, -1), { ...tail, end: content.length }])
    else setChunks([...chunks, scheduleChunk(tail, content.length, content.length - tail.end, Date.now())])
  }
  return chunks
}

type LinkHandler = (href: string) => void
type EvidenceContext = { claimText?: string; messageHint?: string }
type EvidenceHandler = (ev: KbEvidenceItem, ctx?: EvidenceContext) => void
type OpenFileHandler = (target: Omit<FileViewerTarget, 'navigationSeq'>) => void

const messageUrlTransform: UrlTransform = (url, key, node) => {
  if (key === 'href' && node.tagName === 'a' && /^machine:\/\//i.test(url)) {
    return url
  }
  return defaultUrlTransform(url)
}

function readBlockTextWithoutEvidenceBadges(el: Element | null | undefined): string {
  if (!el) return ''
  const clone = el.cloneNode(true) as Element
  clone.querySelectorAll('[data-evidence-ref]').forEach((btn) => btn.remove())
  return (clone.textContent || '').replace(/\s+/g, ' ').trim()
}

function markdownComponents(
  linkRef: { current?: LinkHandler },
  evidencesRef: { current?: Record<string, KbEvidenceItem> },
  evidenceClickRef: { current?: EvidenceHandler },
  openFileRef: { current?: OpenFileHandler },
  defaultWorkDirRef: { current?: string | null },
): Components {
  return {
    p: ({ children, id }) => <p id={id} className="mb-3 last:mb-0">{children}</p>,
    h1: ({ children, id }) => <h1 id={id} className="mt-5 mb-2.5 text-[17px] font-semibold leading-[1.4] tracking-[-0.015em] first:mt-0">{children}</h1>,
    h2: ({ children, id }) => <h2 id={id} className="mt-4 mb-2 text-[15.5px] font-semibold leading-[1.45] tracking-[-0.01em] first:mt-0">{children}</h2>,
    h3: ({ children, id }) => <h3 id={id} className="mt-3.5 mb-1.5 text-[14px] font-semibold leading-[1.5] first:mt-0">{children}</h3>,
    strong: ({ children, id }) => <strong id={id} className="font-semibold text-foreground">{children}</strong>,
    ul: ({ children, id }) => <ul id={id} className="mb-3 flex list-disc flex-col gap-1.5 pl-5 last:mb-0">{children}</ul>,
    ol: ({ children, id }) => <ol id={id} className="mb-3 flex list-decimal flex-col gap-1.5 pl-5 last:mb-0">{children}</ol>,
    blockquote: ({ children, id }) => (
      <blockquote id={id} className="my-3 border-l-2 border-border pl-3.5 text-muted-foreground">{children}</blockquote>
    ),
    hr: ({ id }) => <hr id={id} className="my-4 border-border" />,
    a: ({ children, href, id, title }) => {
      if (href?.startsWith('#evidence:')) {
        const refId = href.slice('#evidence:'.length)
        const ev = evidencesRef.current?.[refId]
        if (!ev) {
          // 降级防幻觉：未在当前会话证据池中查到的引用不渲染为坏链接
          return <span className="text-muted-foreground">{children}</span>
        }
        const isCodeEv = refId.startsWith('code:') || ev.doc_id.startsWith('code:')
        const tip = isCodeEv
          ? [ev.kb_name, ev.relative_path || ev.file_name, ev.heading_path || `L${ev.chunk_index}`]
              .filter(Boolean)
              .join(' · ')
          : [ev.kb_name, ev.relative_path || ev.file_name, ev.heading_path, `分块 #${ev.chunk_index}`]
              .filter(Boolean)
              .join(' · ')
        return (
          <button
            type="button"
            id={id}
            title={tip}
            data-evidence-ref={refId}
            className="mx-0.5 inline-flex cursor-pointer items-center gap-1 rounded-md border border-primary/25 bg-primary/8 px-1.5 py-0.5 align-baseline text-[11px] font-medium text-primary transition-colors hover:bg-primary/15"
            onClick={(event) => {
              const claimEl = event.currentTarget.closest('li, p, td, th, blockquote')
              const claimText = readBlockTextWithoutEvidenceBadges(claimEl).slice(0, 400)
              const proseRoot = event.currentTarget.closest('.ws-prose')
              const firstBlock = proseRoot?.querySelector('h1, h2, h3, p')
              const messageHint = readBlockTextWithoutEvidenceBadges(firstBlock).slice(0, 240)
              evidenceClickRef.current?.(ev, { claimText, messageHint })
            }}
          >
            <FileIcon fileName={ev.file_name} className="size-3.5 shrink-0" />
            <span className="max-w-44 truncate">{children}</span>
          </button>
        )
      }
      if (href && /^machine:\/\//i.test(href)) {
        const parsed = parseMachineFileHref(href, defaultWorkDirRef.current)
        if (parsed) {
          const lineSuffix =
            parsed.lineStart !== undefined
              ? parsed.lineEnd && parsed.lineEnd > parsed.lineStart
                ? `:L${parsed.lineStart}-L${parsed.lineEnd}`
                : `:L${parsed.lineStart}`
              : ''
          const openFile = openFileRef.current
          if (!openFile) {
            return (
              <span
                id={id}
                title={`[${parsed.machineCode}] ${parsed.path}${lineSuffix}（公开分享页面不支持预览远端测试机文件）`}
                data-machine-file-readonly="true"
                className="mx-0.5 inline-flex max-w-full items-center gap-1 rounded-md border border-border/70 bg-muted/40 px-1.5 py-0.5 align-baseline font-mono text-[12px] text-muted-foreground"
              >
                <FileIcon fileName={parsed.filename} className="size-3.5 shrink-0 opacity-75" />
                <span className="max-w-56 truncate">{children}</span>
              </span>
            )
          }
          return (
            <button
              type="button"
              id={id}
              title={`[${parsed.machineCode}] ${parsed.path}${lineSuffix} · 点击在右侧预览`}
              data-machine-file-link={`${parsed.machineCode}:${parsed.path}`}
              onClick={() =>
                openFileRef.current?.(
                  makeRemoteFileTarget({
                    machineCode: parsed.machineCode,
                    path: parsed.path,
                    filename: parsed.filename,
                    lineStart: parsed.lineStart,
                    lineEnd: parsed.lineEnd,
                  }),
                )
              }
              className="mx-0.5 inline-flex max-w-full cursor-pointer items-center gap-1 rounded-md border border-border/75 bg-muted/45 px-1.5 py-0.5 align-baseline font-mono text-[12px] font-medium text-foreground/90 transition-colors hover:border-primary/40 hover:bg-muted/85 hover:text-foreground"
            >
              <FileIcon fileName={parsed.filename} className="size-3.5 shrink-0" />
              <span className="max-w-56 truncate">{children}</span>
            </button>
          )
        }
      }
      return (
        <a
          className="cursor-pointer text-primary underline underline-offset-2"
          href={href}
          id={id}
          title={title}
          target={linkRef.current ? undefined : '_blank'}
          rel={linkRef.current ? undefined : 'noreferrer'}
          onClick={(event) => {
            const onLinkClick = linkRef.current
            if (onLinkClick && href) {
              event.preventDefault()
              onLinkClick(href)
            }
          }}
        >
          {children}
        </a>
      )
    },
    pre: ({ children, id }) => (
      <pre id={id} className="my-3 overflow-x-auto rounded-lg border border-border/70 bg-muted/55 px-3.5 py-3 font-mono text-[12.5px] font-normal leading-[1.6]">{children}</pre>
    ),
    code: ({ children, className, id }) => (
      <code id={id} className={className}>
        {children}
      </code>
    ),
    table: ({ children, id }) => (
      <div className="my-3 overflow-x-auto">
        <table id={id} className="w-full border-collapse text-[13px] leading-[1.5]">{children}</table>
      </div>
    ),
    th: ({ children, id }) => <th id={id} className="border border-border bg-muted/60 px-2.5 py-1.5 text-left font-medium">{children}</th>,
    td: ({ children, id }) => <td id={id} className="border border-border px-2.5 py-1.5 align-top">{children}</td>,
  }
}

const REMARK_PLUGINS = [remarkGfm]

export const MarkdownMessage = memo(function MarkdownMessage({
  content,
  onLinkClick,
  evidences,
  onEvidenceClick,
  onOpenFile,
  defaultWorkDir,
  streaming = false,
}: {
  content: string
  onLinkClick?: LinkHandler
  evidences?: Record<string, KbEvidenceItem>
  onEvidenceClick?: EvidenceHandler
  onOpenFile?: OpenFileHandler
  defaultWorkDir?: string | null
  streaming?: boolean
}) {
  const chunks = useRevealChunks(content, streaming)
  const rehypePlugins = useMemo(
    () => (streaming ? [rehypeReveal(chunks, Date.now()) as never] : []),
    [streaming, chunks],
  )
  const linkRef = useRef(onLinkClick)
  const evidencesRef = useRef(evidences)
  const evidenceClickRef = useRef(onEvidenceClick)
  const openFileRef = useRef(onOpenFile)
  const defaultWorkDirRef = useRef(defaultWorkDir)
  useEffect(() => {
    linkRef.current = onLinkClick
    evidencesRef.current = evidences
    evidenceClickRef.current = onEvidenceClick
    openFileRef.current = onOpenFile
    defaultWorkDirRef.current = defaultWorkDir
  })
  const [components] = useState(() =>
    markdownComponents(linkRef, evidencesRef, evidenceClickRef, openFileRef, defaultWorkDirRef),
  )
  return (
    <div className="ws-prose">
      <ReactMarkdown
        remarkPlugins={REMARK_PLUGINS}
        rehypePlugins={rehypePlugins}
        urlTransform={messageUrlTransform}
        components={components}
      >
        {content}
      </ReactMarkdown>
    </div>
  )
})

export function TurnStatus({ failed, text }: { failed: boolean; text: string }) {
  return (
    <div className={failed ? 'text-sm text-destructive [overflow-wrap:anywhere]' : 'text-sm text-muted-foreground'}>
      {text}
    </div>
  )
}

const CollapsibleStateContext = createContext({ open: false })
const useCollapsibleState = () => useContext(CollapsibleStateContext)
export const ScrollHoldContext = createContext<(trigger: HTMLElement) => void>(() => {})

function SmoothContent({ className, children }: { className?: string; children: ReactNode }) {
  const { open } = useCollapsibleState()
  const [mounted, setMounted] = useState(open)
  if (open && !mounted) setMounted(true)
  return (
    <CollapsibleContent forceMount className="ws-collapse" aria-hidden={!open}>
      <div>{mounted && <div className={className}>{children}</div>}</div>
    </CollapsibleContent>
  )
}

function SmoothCollapsible({
  open,
  onOpenChange,
  children,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  children: ReactNode
}) {
  const hold = useContext(ScrollHoldContext)
  const rootRef = useRef<HTMLDivElement>(null)
  const toggle = (next: boolean) => {
    if (rootRef.current) hold(rootRef.current)
    onOpenChange(next)
  }
  return (
    <Collapsible ref={rootRef} open={open} onOpenChange={toggle} className="min-w-0 max-w-full">
      <CollapsibleStateContext.Provider value={{ open }}>{children}</CollapsibleStateContext.Provider>
    </Collapsible>
  )
}

export function ActivityBlock({
  item,
  clockOffsetMs = 0,
  onOpenMachine,
  onOpenFile,
}: {
  item: ActivityItem
  clockOffsetMs?: number
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: OpenFileHandler
}) {
  const [expanded, setExpanded] = useState(false)
  const isTool = item.role === 'tool'
  const rawOutput = item.text || ''
  const argsText = isTool && item.args ? item.args.trim() : ''
  const title = item.title || (isTool ? '工具执行结果' : '思考过程')
  const hasOutput = Boolean(rawOutput.trim())
  const hasArgs = Boolean(argsText || (item.rawArgs && typeof item.rawArgs === 'object' && Object.keys(item.rawArgs as Record<string, unknown>).length > 0))
  const hasDetails = Boolean(item.details && Object.keys(item.details).length > 0)
  const hasDetail = hasOutput || hasArgs || hasDetails || (isTool && Boolean(item.pending))
  return (
    <SmoothCollapsible open={expanded} onOpenChange={setExpanded}>
      <CollapsibleTrigger
        disabled={!hasDetail}
        className="group inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-sm py-0.5 text-left text-[13.5px] font-normal leading-[1.55] text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:hover:text-muted-foreground"
      >
        {item.tool ? (
          <ToolLine tool={item.tool} onOpenMachine={onOpenMachine} />
        ) : (
          <span className="min-w-0 [overflow-wrap:anywhere]">{title}</span>
        )}
        {isTool && item.pending ? (
          <Elapsed startedAt={item.startedAt} clockOffsetMs={clockOffsetMs} />
        ) : isTool && typeof item.durationMs === 'number' && item.durationMs >= 0 ? (
          <span className="shrink-0 font-mono text-[11px] font-normal tabular-nums text-muted-foreground/65">
            {formatDuration(item.durationMs)}
          </span>
        ) : null}
        {hasDetail && (
          <ChevronRight
            aria-hidden="true"
            className="size-3.5 shrink-0 opacity-50 transition duration-200 group-hover:opacity-100 group-focus-visible:opacity-100 group-data-[state=open]:rotate-90 group-data-[state=open]:opacity-100"
          />
        )}
      </CollapsibleTrigger>
      {hasDetail && (
        <SmoothContent className="pt-1 pb-1.5 text-xs leading-relaxed text-muted-foreground">
          {isTool ? (
            <ToolResultPanel
              toolName={item.toolName}
              rawArgs={item.rawArgs}
              argsText={argsText}
              rawOutput={rawOutput}
              details={item.details}
              pending={Boolean(item.pending)}
              isError={item.tool?.state === 'failed'}
              onOpenMachine={onOpenMachine}
              onOpenFile={onOpenFile}
            />
          ) : (
            <div className="pt-1 text-[13px] leading-[1.65] whitespace-pre-wrap [overflow-wrap:anywhere] [text-wrap:pretty]">
              {item.text}
            </div>
          )}
        </SmoothContent>
      )}
    </SmoothCollapsible>
  )
}

function formatSeconds(totalSeconds: number): string {
  const seconds = Math.max(0, totalSeconds)
  if (seconds < 60) return `${seconds}s`
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`
  const hours = Math.floor(seconds / 3600)
  const mins = Math.floor((seconds % 3600) / 60)
  return `${hours}h ${mins}m`
}

export function formatDuration(ms: number): string {
  const safe = Math.max(0, ms)
  if (safe < 1000) return `${Math.round(safe)}ms`
  if (safe < 10_000) return `${(safe / 1000).toFixed(1)}s`
  return formatSeconds(Math.floor(safe / 1000))
}

export function Elapsed({ startedAt, clockOffsetMs = 0 }: { startedAt?: number; clockOffsetMs?: number }) {
  const fallbackRef = useRef<number>(0)
  if (fallbackRef.current === 0) {
    fallbackRef.current = Date.now()
  }
  const effectiveStart =
    typeof startedAt === 'number' && Number.isFinite(startedAt) && startedAt > 0
      ? startedAt
      : fallbackRef.current
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    setNow(Date.now())
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [effectiveStart])
  const offset =
    typeof startedAt === 'number' && Number.isFinite(startedAt) && startedAt > 0 ? clockOffsetMs : 0
  const seconds = Math.max(0, Math.floor((now + offset - effectiveStart) / 1000))
  return (
    <span className="shrink-0 font-mono text-[11px] font-normal tabular-nums text-muted-foreground/70">
      {formatSeconds(seconds)}
    </span>
  )
}

export function SkillLoadedMarker({ skill }: { skill: SkillLoadedInfo }) {
  const [expanded, setExpanded] = useState(false)
  const extraFile = skill.file && skill.file !== 'SKILL.md' ? skill.file : null
  const hasDesc = Boolean(skill.description)
  return (
    <SmoothCollapsible open={expanded} onOpenChange={setExpanded}>
      <div className="inline-flex max-w-full items-center">
        <CollapsibleTrigger
          disabled={!hasDesc}
          title={skill.description || skill.name}
          className={cn(
            'group inline-flex max-w-full items-center gap-1.5 rounded-full border border-primary/20 bg-primary/[0.06] px-2.5 py-0.5 text-xs text-foreground/85 transition-colors',
            hasDesc
              ? 'cursor-pointer hover:border-primary/35 hover:bg-primary/[0.1] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring'
              : 'cursor-default',
          )}
        >
          <Puzzle aria-hidden="true" className="size-3.5 shrink-0 text-primary" />
          <span className="shrink-0 text-muted-foreground">已加载技能</span>
          <span className="min-w-0 truncate font-medium text-foreground">{skill.name}</span>
          {extraFile && (
            <span className="shrink-0 rounded bg-background/70 px-1 font-mono text-[10px] text-muted-foreground">
              {extraFile}
            </span>
          )}
          {hasDesc && (
            <ChevronRight
              aria-hidden="true"
              className="size-3 shrink-0 text-muted-foreground/70 transition duration-200 group-data-[state=open]:rotate-90"
            />
          )}
        </CollapsibleTrigger>
      </div>
      {hasDesc && (
        <SmoothContent className="pt-1.5 pl-1 text-xs leading-relaxed text-muted-foreground">
          <div className="max-w-xl rounded-md bg-muted/55 px-3 py-2">{skill.description}</div>
        </SmoothContent>
      )}
    </SmoothCollapsible>
  )
}

const THINKING_TITLE = '正在思考…'

export function ThinkingIndicator() {
  return (
    <span role="status" aria-label="正在思考" className="ws-thinking inline-flex items-center text-foreground/70">
      <svg viewBox="0 0 24 24" width="18" height="18" fill="none" aria-hidden="true">
        <rect
          className="ws-thinking-star"
          x="8.6"
          y="8.6"
          width="6.8"
          height="6.8"
          rx="2.2"
          fill="currentColor"
        />
        <g className="ws-thinking-orbit">
          <circle className="ws-thinking-dot" cx="12" cy="2.2" r="1.35" fill="currentColor" />
          <circle className="ws-thinking-dot" cx="20.1" cy="16.2" r="1.15" fill="currentColor" />
          <circle className="ws-thinking-dot" cx="3.9" cy="16.2" r="0.95" fill="currentColor" />
        </g>
      </svg>
    </span>
  )
}

export function ActivityGroup({
  items,
  pending = false,
  placeholder,
  startedAt,
  durationMs,
  clockOffsetMs = 0,
  onOpenMachine,
  onOpenFile,
}: {
  items: ActivityItem[]
  pending?: boolean
  placeholder?: string
  startedAt?: number
  durationMs?: number
  clockOffsetMs?: number
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: OpenFileHandler
}) {
  const [expanded, setExpanded] = useState(false)
  const tools = items.filter((item) => item.role === 'tool').length
  const hasOnlyThinking = items.length > 0 && tools === 0 && items.every((item) => item.role === 'thinking')
  const hasExpandableContent = hasOnlyThinking
    ? items.some((item) => Boolean(item.text.trim()))
    : items.length > 0
  const current = items.filter((item) => item.pending).at(-1)
  const lastTool = items.filter((item) => item.role === 'tool').at(-1)
  const title = pending
    ? (lastTool?.title?.replace(/…$/, '') ?? current?.title ?? placeholder ?? THINKING_TITLE)
    : tools > 0
      ? `已调用 ${tools} 个工具`
      : '思考过程'

  return (
    <SmoothCollapsible open={expanded} onOpenChange={setExpanded}>
      <CollapsibleTrigger
        disabled={!hasExpandableContent}
        className="group inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-sm py-0.5 text-left text-[13.5px] font-normal leading-[1.55] text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default"
      >
        {pending && title === THINKING_TITLE ? (
          <span key={title} className="ws-swap pointer-events-none inline-flex">
            <ThinkingIndicator />
          </span>
        ) : (
          <span key={title} className="pointer-events-none inline-flex min-w-0 items-center gap-1.5">
            {pending && lastTool?.tool && <ToolGlyph icon={lastTool.tool.icon} className="ws-swap" />}
            <span title={title} className={cn('min-w-0 truncate', pending && 'ws-swap ws-shimmer')}>
              {title}
            </span>
          </span>
        )}
        {pending ? (
          <Elapsed startedAt={startedAt} clockOffsetMs={clockOffsetMs} />
        ) : typeof durationMs === 'number' && durationMs >= 0 ? (
          <span className="shrink-0 font-mono text-[11px] font-normal tabular-nums text-muted-foreground/65">
            {formatDuration(durationMs)}
          </span>
        ) : null}
        {hasExpandableContent && (
          <ChevronRight
            aria-hidden="true"
            className="pointer-events-none size-3.5 shrink-0 opacity-60 transition duration-200 group-data-[state=open]:rotate-90 group-data-[state=open]:opacity-100"
          />
        )}
      </CollapsibleTrigger>
      {hasExpandableContent && (
        <SmoothContent className="mt-1.5 flex flex-col gap-1 border-l border-border pl-3">
          {hasOnlyThinking ? (
            <div className="flex flex-col gap-3 py-0.5 text-[13px] font-normal leading-[1.65] text-muted-foreground">
              {items.map((item) =>
                item.text.trim() ? (
                  <div
                    key={item.id}
                    className="whitespace-pre-wrap [overflow-wrap:anywhere] [text-wrap:pretty]"
                  >
                    {item.text}
                  </div>
                ) : null,
              )}
            </div>
          ) : (
            items.map((item) => (
              <ActivityBlock
                key={item.id}
                item={item}
                clockOffsetMs={clockOffsetMs}
                onOpenMachine={onOpenMachine}
                onOpenFile={onOpenFile}
              />
            ))
          )}
        </SmoothContent>
      )}
    </SmoothCollapsible>
  )
}
