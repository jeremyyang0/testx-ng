import { useEffect, useMemo, useRef, useState } from 'react'
import {
  AlertCircle,
  Bot,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  CircleSlash,
  FileText,
  LoaderCircle,
  Monitor,
  Send,
  X,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { cn } from '@/lib/utils'
import { describeWorkspaceTool, toolTitle } from '@/shared/tool-summary'
import { FileIcon } from '@/features/knowledge/file-icon'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import { DocumentSidePane, type DocumentViewerTarget } from '@/features/knowledge/viewer-dialog'
import { MachineConsoleView } from '@/features/machines/machine-console-page'
import { makeRemoteFileTarget, type FileViewerTarget } from '../../file-viewer-utils'
import type { SubagentRunRecord, SubagentTraceBlock } from '../../types'
import { FileViewerPane } from '../file-viewer-pane'
import {
  ActivityGroup,
  Elapsed,
  MarkdownMessage,
  formatDuration,
  type ActivityItem,
} from '../message-parts'
import { formatToolArgs } from './render-blocks'
import type { RightPaneTab } from './use-split-pane'

type SubagentViewSection =
  | {
      kind: 'user'
      id: string
      text: string
      timestamp: number
    }
  | {
      kind: 'activity'
      id: string
      items: ActivityItem[]
      pending: boolean
      startedAt?: number
      durationMs?: number
    }
  | {
      kind: 'assistant'
      id: string
      text: string
      streaming: boolean
    }
  | {
      kind: 'report'
      id: string
      title?: string
      text: string
      status: string
      timestamp: number
    }

function buildSubagentSections(run: SubagentRunRecord): {
  sections: SubagentViewSection[]
  touchedMachines: string[]
} {
  const sections: SubagentViewSection[] = []
  const machineSet = new Set<string>()
  let pendingItems: ActivityItem[] = []
  let minStart: number | undefined
  let maxEnd: number | undefined

  const flushActivity = (keyPrefix: string, forcePending = false) => {
    if (pendingItems.length === 0) return
    const hasPendingItem = pendingItems.some((x) => x.pending)
    const pending = hasPendingItem || forcePending
    const durationMs =
      !pending && minStart !== undefined && maxEnd !== undefined && maxEnd >= minStart
        ? maxEnd - minStart
        : undefined
    sections.push({
      kind: 'activity',
      id: `${keyPrefix}-act-${sections.length}`,
      items: pendingItems,
      pending,
      startedAt: minStart,
      durationMs,
    })
    pendingItems = []
    minStart = undefined
    maxEnd = undefined
  }

  const recordRange = (start?: number, end?: number) => {
    if (typeof start === 'number' && start > 0) {
      minStart = minStart === undefined ? start : Math.min(minStart, start)
    }
    if (typeof end === 'number' && end > 0) {
      maxEnd = maxEnd === undefined ? end : Math.max(maxEnd, end)
    }
  }

  const blocks: SubagentTraceBlock[] = Array.isArray(run.blocks) ? run.blocks : []
  for (let i = 0; i < blocks.length; i += 1) {
    const blk = blocks[i]
    if (blk.kind === 'user') {
      flushActivity(`sub-${i}`)
      if (blk.text?.trim()) {
        sections.push({
          kind: 'user',
          id: blk.id,
          text: blk.text,
          timestamp: blk.timestamp,
        })
      }
    } else if (blk.kind === 'thinking') {
      recordRange(blk.started_at)
      pendingItems.push({
        id: blk.id,
        role: 'thinking',
        title: '思考过程',
        text: blk.text,
        pending: Boolean(blk.pending && run.status === 'running'),
        startedAt: blk.started_at,
      })
    } else if (blk.kind === 'tool') {
      const state: 'running' | 'done' | 'failed' =
        blk.status === 'running' && run.status === 'running'
          ? 'running'
          : blk.status === 'failed'
            ? 'failed'
            : 'done'
      const summary = describeWorkspaceTool(blk.name, blk.args)
      if (summary.machineCode) machineSet.add(summary.machineCode)
      const endTs =
        typeof blk.ended_at === 'number' && blk.ended_at > 0
          ? blk.ended_at
          : typeof blk.duration_ms === 'number' && blk.duration_ms >= 0 && blk.started_at > 0
            ? blk.started_at + blk.duration_ms
            : undefined
      recordRange(blk.started_at, endTs)
      pendingItems.push({
        id: blk.id,
        role: 'tool',
        title: toolTitle(summary, state),
        text: blk.preview || '',
        args: formatToolArgs(blk.args),
        toolName: blk.name,
        rawArgs: blk.args,
        pending: state === 'running',
        startedAt: blk.started_at,
        durationMs: blk.duration_ms,
        tool: { ...summary, state },
      })
    } else if (blk.kind === 'assistant') {
      flushActivity(`sub-${i}`)
      if (blk.text?.trim()) {
        sections.push({
          kind: 'assistant',
          id: blk.id,
          text: blk.text,
          streaming: run.status === 'running' && !blk.closed && i === blocks.length - 1,
        })
      }
    } else if (blk.kind === 'report') {
      flushActivity(`sub-${i}`)
      if (blk.text?.trim()) {
        sections.push({
          kind: 'report',
          id: blk.id,
          title: blk.title,
          text: blk.text,
          status: blk.status,
          timestamp: blk.timestamp,
        })
      }
    }
  }
  flushActivity('sub-tail', run.status === 'running')
  return { sections, touchedMachines: Array.from(machineSet) }
}

function SubagentStatusBadge({ run }: { run: SubagentRunRecord }) {
  if (run.status === 'running') {
    return (
      <Badge variant="secondary" className="status-badge status-info gap-1 px-2 py-0.5 text-[11px]">
        <LoaderCircle className="size-3 animate-spin" />
        运行中
      </Badge>
    )
  }
  if (run.status === 'failed') {
    return (
      <Badge variant="secondary" className="status-badge status-danger gap-1 px-2 py-0.5 text-[11px]">
        <AlertCircle className="size-3" />
        {run.status_label || '执行失败'}
      </Badge>
    )
  }
  if (run.status === 'aborted') {
    return (
      <Badge variant="secondary" className="status-badge status-warning gap-1 px-2 py-0.5 text-[11px]">
        <CircleSlash className="size-3" />
        {run.status_label || '已中止'}
      </Badge>
    )
  }
  return (
    <Badge variant="secondary" className="status-badge status-success gap-1 px-2 py-0.5 text-[11px]">
      <CheckCircle2 className="size-3" />
      {run.status_label || '已完成'}
    </Badge>
  )
}

function TaskPromptCard({ task, context }: { task: string; context?: string }) {
  const hasLongTask = task.length > 180 || task.includes('\n') || Boolean(context?.trim())
  const [expanded, setExpanded] = useState(!hasLongTask)
  if (!task.trim() && !context?.trim()) return null

  return (
    <div className="rounded-xl border border-border/80 bg-muted/45 px-3.5 py-2.5 text-[13.5px] leading-[1.6] text-foreground/90">
      <button
        type="button"
        onClick={() => hasLongTask && setExpanded((v) => !v)}
        className={cn(
          'flex w-full items-center justify-between gap-2 text-left text-[11.5px] font-medium text-muted-foreground',
          hasLongTask ? 'cursor-pointer hover:text-foreground' : 'cursor-default',
        )}
      >
        <span>委派任务</span>
        {hasLongTask && (
          <span className="inline-flex items-center gap-0.5 font-normal">
            {expanded ? '收起' : '展开全部'}
            {expanded ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          </span>
        )}
      </button>
      <div
        className={cn(
          'mt-1.5 whitespace-pre-wrap break-words font-normal text-foreground/90',
          !expanded && 'line-clamp-3',
        )}
      >
        {task}
      </div>
      {expanded && context?.trim() && (
        <div className="mt-2.5 border-t border-border/60 pt-2">
          <div className="mb-1 text-[11px] font-medium text-muted-foreground">补充上下文</div>
          <div className="whitespace-pre-wrap break-words text-[13px] leading-[1.6] text-muted-foreground">
            {context}
          </div>
        </div>
      )}
    </div>
  )
}

export function SubagentConversationView({
  run,
  clockOffsetMs = 0,
  evidences,
  onEvidenceClick,
  onLinkClick,
  onOpenMachine,
  onOpenFile,
  defaultWorkDir,
}: {
  run: SubagentRunRecord
  clockOffsetMs?: number
  evidences?: Record<string, KbEvidenceItem>
  onEvidenceClick?: (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => void
  onLinkClick?: (href: string) => void
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  defaultWorkDir?: string | null
}) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const stickBottomRef = useRef(true)
  const [stepsExpanded, setStepsExpanded] = useState(false)

  const { sections, touchedMachines } = useMemo(() => buildSubagentSections(run), [run])
  const isRunning = run.status === 'running'
  const showLegacyFallback = !isRunning && sections.length === 0

  useEffect(() => {
    const el = scrollRef.current
    if (!el || !stickBottomRef.current) return
    if (isRunning) {
      el.scrollTop = el.scrollHeight
    }
  }, [sections, isRunning, run.last_sub_seq])

  const handleScroll = () => {
    const el = scrollRef.current
    if (!el) return
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight
    stickBottomRef.current = dist < 64
  }

  return (
    <div className="ws-chat flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-background">
      {/* 子 Agent 标题与状态信息 */}
      <div className="shrink-0 border-b border-border/70 px-5 py-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="min-w-0 truncate text-[15px] font-semibold text-foreground" title={run.role}>
              {run.role}
            </h2>
            {run.child_session_id && (
              <span className="hidden shrink-0 rounded bg-muted/70 px-1.5 py-0.5 font-mono text-[10.5px] text-muted-foreground sm:inline">
                {run.child_session_id}
              </span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <SubagentStatusBadge run={run} />
            <Badge variant="outline" className="h-5 px-1.5 text-[10.5px] font-normal text-muted-foreground">
              {run.mode === 'full' ? '全权限' : '只读'}
            </Badge>
          </div>
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted-foreground">
          {run.turns > 0 && <span className="tabular-nums">{run.turns} 轮推理</span>}
          {run.tool_calls > 0 && <span className="tabular-nums">{run.tool_calls} 次工具调用</span>}
          {isRunning ? (
            <span className="inline-flex items-center gap-1">
              <span>已运行</span>
              <Elapsed startedAt={run.started_at} clockOffsetMs={clockOffsetMs} />
            </span>
          ) : typeof run.duration_ms === 'number' && run.duration_ms >= 0 ? (
            <span className="font-mono text-[11.5px] tabular-nums">已工作 {formatDuration(run.duration_ms)}</span>
          ) : null}
          {run.downgraded_from_full && (
            <span className="text-warning">主会话非 Bypass，已降级为只读</span>
          )}
          {onOpenMachine && touchedMachines.length > 0 && (
            <div className="flex flex-wrap items-center gap-1">
              {touchedMachines.map((code) => (
                <button
                  key={code}
                  type="button"
                  onClick={() => onOpenMachine(code)}
                  title={`切换到测试机 ${code} 的画面/终端标签`}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border/80 bg-muted/55 px-1.5 py-0 font-mono text-[11px] text-foreground/80 transition-colors hover:border-primary/45 hover:bg-primary/10 hover:text-primary"
                >
                  <Monitor className="size-3 shrink-0 opacity-75" />
                  <span>{code}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>

      {/* 子 Agent 对话时间线 */}
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="min-h-0 flex-1 overflow-y-auto px-5 py-4"
        data-testid="subagent-conversation-body"
      >
        <div className="mx-auto flex w-full max-w-2xl flex-col gap-4 pb-8">
          <TaskPromptCard task={run.task} context={run.context} />

          {sections.map((sec) => {
            if (sec.kind === 'user') {
              return (
                <div key={sec.id} className="flex justify-end">
                  <div className="max-w-[85%] rounded-2xl border border-border/70 bg-muted/65 px-3.5 py-2 text-[13.5px] leading-[1.6] text-foreground">
                    <div className="mb-1 text-[11px] font-medium text-muted-foreground">主 Agent 后续指令</div>
                    <div className="whitespace-pre-wrap break-words">{sec.text}</div>
                  </div>
                </div>
              )
            }
            if (sec.kind === 'activity') {
              return (
                <div key={sec.id}>
                  <ActivityGroup
                    items={sec.items}
                    pending={sec.pending}
                    startedAt={sec.startedAt}
                    durationMs={sec.durationMs}
                    clockOffsetMs={clockOffsetMs}
                    onOpenMachine={onOpenMachine}
                    onOpenFile={onOpenFile}
                  />
                </div>
              )
            }
            if (sec.kind === 'report') {
              return (
                <div
                  key={sec.id}
                  className="rounded-xl border border-primary/20 bg-primary/[0.035] px-4 py-3 text-[13.5px] leading-[1.65] text-foreground [overflow-wrap:anywhere]"
                >
                  <div className="mb-1.5 flex items-center gap-1.5 text-[11.5px] font-medium text-primary/85">
                    <Send className="size-3 shrink-0" />
                    <span>已通过邮箱回传主 Agent</span>
                    {sec.status === 'progress' && <span className="text-muted-foreground">· 阶段进展</span>}
                    {sec.status === 'blocked' && <span className="text-warning">· 需要协助</span>}
                  </div>
                  {sec.title && (
                    <div className="mb-1.5 text-[14.5px] font-semibold text-foreground">{sec.title}</div>
                  )}
                  <MarkdownMessage
                    content={sec.text}
                    evidences={evidences}
                    onEvidenceClick={onEvidenceClick}
                    onLinkClick={onLinkClick}
                    onOpenFile={onOpenFile}
                    defaultWorkDir={defaultWorkDir}
                  />
                </div>
              )
            }
            return (
              <div key={sec.id} className="text-[14px] font-normal leading-[1.7] text-foreground [overflow-wrap:anywhere]">
                <MarkdownMessage
                  content={sec.text}
                  streaming={sec.streaming}
                  evidences={evidences}
                  onEvidenceClick={onEvidenceClick}
                  onLinkClick={onLinkClick}
                  onOpenFile={onOpenFile}
                  defaultWorkDir={defaultWorkDir}
                />
              </div>
            )
          })}

          {isRunning && sections.length === 0 && (
            <ActivityGroup
              items={[]}
              pending
              startedAt={run.started_at}
              clockOffsetMs={clockOffsetMs}
            />
          )}

          {showLegacyFallback && (
            <>
              {run.steps_log && run.steps_log.length > 0 && (
                <div>
                  <button
                    type="button"
                    onClick={() => setStepsExpanded((v) => !v)}
                    className="group inline-flex items-center gap-1.5 py-0.5 text-[13.5px] font-normal text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <span>执行步骤记录（{run.steps_log.length} 条）</span>
                    <ChevronRight
                      className={cn('size-3.5 opacity-60 transition-transform', stepsExpanded && 'rotate-90')}
                    />
                  </button>
                  {stepsExpanded && (
                    <pre className="mt-1.5 max-h-60 overflow-auto rounded-lg border border-border/70 bg-muted/50 px-3 py-2.5 font-mono text-[12px] leading-[1.6] text-muted-foreground whitespace-pre-wrap">
                      {run.steps_log.join('\n')}
                    </pre>
                  )}
                </div>
              )}
              {run.fallback_text ? (
                <div className="text-[14px] font-normal leading-[1.7] text-foreground [overflow-wrap:anywhere]">
                  <MarkdownMessage
                    content={run.fallback_text}
                    evidences={evidences}
                    onEvidenceClick={onEvidenceClick}
                    onLinkClick={onLinkClick}
                    onOpenFile={onOpenFile}
                    defaultWorkDir={defaultWorkDir}
                  />
                </div>
              ) : !run.error ? (
                <div className="text-[13px] text-muted-foreground">该历史子 Agent 未保存详细对话记录。</div>
              ) : null}
            </>
          )}

          {run.error && (
            <div className="rounded-lg border border-destructive/25 bg-destructive/8 px-3.5 py-2.5 text-[13px] leading-[1.6] text-destructive">
              {run.error}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

/**
 * 智测对话右侧统一多标签分栏：
 * - 同时支持子 Agent 实时对话标签、测试机画面/终端标签（默认只读、有屏复用机器池预览布局、无屏直出交互终端）与知识库文档预览标签；
 * - 已打开的测试机标签在切换标签时保持挂载（CSS 显隐切换），避免频繁断连 VNC/PTY 会话；
 * - 仅打开知识库文档预览且无其他标签时，直接复用原 DocumentSidePane 布局，保持已有行为与 testid 不变。
 */
export function WorkspaceRightSplitPane({
  activePaneTab,
  openSubagentIds,
  openMachineCodes = [],
  openFiles = [],
  subagentRunsById,
  kbViewerTarget,
  clockOffsetMs = 0,
  evidences,
  defaultWorkDir,
  onEvidenceClick,
  onSelectSubagentTab,
  onCloseSubagentTab,
  onSelectMachineTab,
  onCloseMachineTab,
  onOpenMachine,
  onSelectFileTab,
  onCloseFileTab,
  onOpenFile,
  onSelectKbTab,
  onCloseKbTab,
  onClosePane,
  onLinkClick,
}: {
  activePaneTab: RightPaneTab | null
  openSubagentIds: string[]
  openMachineCodes?: string[]
  openFiles?: FileViewerTarget[]
  subagentRunsById: Record<string, SubagentRunRecord>
  kbViewerTarget: DocumentViewerTarget | null
  clockOffsetMs?: number
  evidences?: Record<string, KbEvidenceItem>
  defaultWorkDir?: string | null
  onEvidenceClick?: (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => void
  onSelectSubagentTab: (id: string) => void
  onCloseSubagentTab: (id: string) => void
  onSelectMachineTab?: (code: string) => void
  onCloseMachineTab?: (code: string) => void
  onOpenMachine?: (code: string) => void
  onSelectFileTab?: (id: string) => void
  onCloseFileTab?: (id: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  onSelectKbTab: () => void
  onCloseKbTab: () => void
  onClosePane: () => void
  onLinkClick?: (href: string) => void
}) {
  if (!activePaneTab) return null

  // 仅打开知识库预览且无子 Agent / 测试机 / 文件标签：保持原 DocumentSidePane 完整外观
  if (
    activePaneTab.kind === 'kb' &&
    openSubagentIds.length === 0 &&
    openMachineCodes.length === 0 &&
    openFiles.length === 0 &&
    kbViewerTarget
  ) {
    return <DocumentSidePane target={kbViewerTarget} onClose={onCloseKbTab} />
  }

  const activeRun =
    activePaneTab.kind === 'subagent' ? subagentRunsById[activePaneTab.id] : undefined
  const activeFile =
    activePaneTab.kind === 'file' ? openFiles.find((f) => f.id === activePaneTab.id) : undefined

  return (
    <aside
      aria-label="子 Agent 对话、测试机预览与文档侧栏"
      data-testid="subagent-side-pane"
      className="flex h-full min-h-0 min-w-0 flex-col border-l bg-background"
    >
      {/* AGY 风格顶部多标签栏 */}
      <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b bg-background/95 px-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          {kbViewerTarget && (
            <div
              role="tab"
              aria-selected={activePaneTab.kind === 'kb'}
              className={cn(
                'group/tab inline-flex h-7 max-w-44 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-[12.5px] font-normal transition-colors',
                activePaneTab.kind === 'kb'
                  ? 'bg-muted font-medium text-foreground'
                  : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground',
              )}
            >
              <button
                type="button"
                onClick={onSelectKbTab}
                className="inline-flex min-w-0 items-center gap-1.5 truncate"
                title={kbViewerTarget.title || '文档预览'}
              >
                <FileText className="size-3.5 shrink-0 text-primary/80" />
                <span className="truncate">{kbViewerTarget.title || '文档预览'}</span>
              </button>
              <button
                type="button"
                aria-label="关闭文档标签"
                data-testid="close-evidence-preview"
                onClick={onCloseKbTab}
                className="rounded-full p-0.5 text-muted-foreground/70 transition-colors hover:bg-background/80 hover:text-foreground"
              >
                <X className="size-3" />
              </button>
            </div>
          )}

          {openSubagentIds.map((id) => {
            const run = subagentRunsById[id]
            const isActive = activePaneTab.kind === 'subagent' && activePaneTab.id === id
            const running = run?.status === 'running'
            return (
              <div
                key={id}
                role="tab"
                data-testid="subagent-tab"
                data-active={isActive ? 'true' : undefined}
                aria-selected={isActive}
                className={cn(
                  'group/tab inline-flex h-7 max-w-56 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-[12.5px] font-normal transition-colors',
                  isActive
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground',
                )}
              >
                <button
                  type="button"
                  onClick={() => onSelectSubagentTab(id)}
                  className="inline-flex min-w-0 items-center gap-1.5 truncate"
                  title={run?.role || '子 Agent'}
                >
                  {running ? (
                    <LoaderCircle className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
                  ) : (
                    <Bot className="size-3.5 shrink-0 text-muted-foreground" />
                  )}
                  <span className="truncate">{run?.role || '子 Agent'}</span>
                </button>
                <button
                  type="button"
                  aria-label={`关闭 ${run?.role || '子 Agent'}`}
                  onClick={() => onCloseSubagentTab(id)}
                  className="rounded-full p-0.5 text-muted-foreground/70 transition-colors hover:bg-background/80 hover:text-foreground"
                >
                  <X className="size-3" />
                </button>
              </div>
            )
          })}

          {openFiles.map((file) => {
            const isActive = activePaneTab.kind === 'file' && activePaneTab.id === file.id
            const tabTitle =
              file.source === 'remote' && file.machineCode
                ? `[${file.machineCode}] ${file.path}`
                : file.description
                  ? `${file.filename} — ${file.description}`
                  : file.filename
            return (
              <div
                key={file.id}
                role="tab"
                data-testid="file-pane-tab"
                data-file-id={file.id}
                data-active={isActive ? 'true' : undefined}
                aria-selected={isActive}
                className={cn(
                  'group/tab inline-flex h-7 max-w-52 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-[12.5px] font-normal transition-colors',
                  isActive
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground',
                )}
              >
                <button
                  type="button"
                  onClick={() => onSelectFileTab?.(file.id)}
                  className="inline-flex min-w-0 items-center gap-1.5 truncate"
                  title={tabTitle}
                >
                  <FileIcon fileName={file.filename} className="size-3.5 shrink-0" />
                  <span className="truncate">{file.filename}</span>
                </button>
                <button
                  type="button"
                  aria-label={`关闭文件 ${file.filename}`}
                  onClick={() => onCloseFileTab?.(file.id)}
                  className="rounded-full p-0.5 text-muted-foreground/70 transition-colors hover:bg-background/80 hover:text-foreground"
                >
                  <X className="size-3" />
                </button>
              </div>
            )
          })}

          {openMachineCodes.map((code) => {
            const isActive = activePaneTab.kind === 'machine' && activePaneTab.code === code
            return (
              <div
                key={`machine-${code}`}
                role="tab"
                data-testid="machine-pane-tab"
                data-machine-code={code}
                data-active={isActive ? 'true' : undefined}
                aria-selected={isActive}
                className={cn(
                  'group/tab inline-flex h-7 max-w-52 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-[12.5px] font-normal transition-colors',
                  isActive
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground',
                )}
              >
                <button
                  type="button"
                  onClick={() => onSelectMachineTab?.(code)}
                  className="inline-flex min-w-0 items-center gap-1.5 truncate"
                  title={`测试机 ${code}`}
                >
                  <Monitor className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <span className="truncate font-mono text-[12px]">{code}</span>
                </button>
                <button
                  type="button"
                  aria-label={`关闭测试机 ${code}`}
                  onClick={() => onCloseMachineTab?.(code)}
                  className="rounded-full p-0.5 text-muted-foreground/70 transition-colors hover:bg-background/80 hover:text-foreground"
                >
                  <X className="size-3" />
                </button>
              </div>
            )
          })}
        </div>

        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label="关闭右侧面板"
          title="关闭右侧面板"
          data-testid="close-subagent-pane"
          onClick={onClosePane}
          className="shrink-0 text-muted-foreground hover:text-foreground"
        >
          <X className="size-4" />
        </Button>
      </div>

      {/* 面板内容：测试机标签保持挂载以维持 VNC / PTY 热连接，切换标签即时响应 */}
      <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
        {openMachineCodes.map((code) => {
          const isActive = activePaneTab.kind === 'machine' && activePaneTab.code === code
          return (
            <div
              key={`machine-view-${code}`}
              data-testid="machine-pane-body"
              className={cn('min-h-0 min-w-0 flex-1 overflow-hidden', isActive ? 'flex' : 'hidden')}
            >
              <MachineConsoleView
                machineCode={code}
                embedded
                active={isActive}
                defaultReadOnly
                autoDetectScreen
                onPreviewFile={
                  onOpenFile
                    ? (path, name, size) =>
                        onOpenFile(
                          makeRemoteFileTarget({
                            machineCode: code,
                            path,
                            filename: name,
                            sizeBytes: size,
                          }),
                        )
                    : undefined
                }
                onClose={() => onCloseMachineTab?.(code)}
              />
            </div>
          )
        })}

        {activePaneTab.kind === 'file' && activeFile ? (
          <FileViewerPane target={activeFile} onOpenMachine={onOpenMachine} />
        ) : activePaneTab.kind === 'kb' && kbViewerTarget ? (
          <DocumentSidePane target={kbViewerTarget} onClose={onCloseKbTab} hideBorder hideClose />
        ) : activePaneTab.kind === 'subagent' ? (
          activeRun ? (
            <SubagentConversationView
              run={activeRun}
              clockOffsetMs={clockOffsetMs}
              evidences={evidences}
              onEvidenceClick={onEvidenceClick}
              onLinkClick={onLinkClick}
              onOpenMachine={onOpenMachine}
              onOpenFile={onOpenFile}
              defaultWorkDir={defaultWorkDir}
            />
          ) : (
            <div className="flex flex-1 items-center justify-center p-6 text-sm text-muted-foreground">
              未找到该子 Agent 的对话记录
            </div>
          )
        ) : null}
      </div>
    </aside>
  )
}

/** 伴随 Dock 窄窗模式下使用宽弹窗展示子 Agent 对话 */
export function SubagentViewerDialog({
  run,
  clockOffsetMs = 0,
  evidences,
  onEvidenceClick,
  onClose,
  onLinkClick,
  onOpenMachine,
  onOpenFile,
  defaultWorkDir,
}: {
  run: SubagentRunRecord | null
  clockOffsetMs?: number
  evidences?: Record<string, KbEvidenceItem>
  onEvidenceClick?: (ev: KbEvidenceItem, ctx?: { claimText?: string; messageHint?: string }) => void
  onClose: () => void
  onLinkClick?: (href: string) => void
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  defaultWorkDir?: string | null
}) {
  return (
    <Dialog open={Boolean(run)} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="flex h-[82vh] max-w-3xl flex-col gap-0 overflow-hidden p-0 sm:max-w-3xl"
        data-testid="subagent-viewer-dialog"
      >
        <DialogHeader className="sr-only">
          <DialogTitle>{run?.role || '子 Agent 对话'}</DialogTitle>
          <DialogDescription>查看子 Agent 的独立推理与工具执行过程</DialogDescription>
        </DialogHeader>
        {run && (
          <SubagentConversationView
            run={run}
            clockOffsetMs={clockOffsetMs}
            evidences={evidences}
            onEvidenceClick={onEvidenceClick}
            onLinkClick={onLinkClick}
            onOpenMachine={onOpenMachine}
            onOpenFile={onOpenFile}
            defaultWorkDir={defaultWorkDir}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

/** 伴随 Dock 窄窗模式下使用宽弹窗预览测试机画面/终端（默认只读） */
export function MachineViewerDialog({
  machineCode,
  onClose,
}: {
  machineCode: string | null
  onClose: () => void
}) {
  return (
    <Dialog open={Boolean(machineCode)} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="flex h-[86vh] max-w-[min(94vw,1200px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(94vw,1200px)]"
        data-testid="machine-viewer-dialog"
      >
        <DialogHeader className="sr-only">
          <DialogTitle>测试机控制台 {machineCode || ''}</DialogTitle>
          <DialogDescription>在弹窗中只读预览测试机桌面或交互终端</DialogDescription>
        </DialogHeader>
        {machineCode && (
          <MachineConsoleView
            machineCode={machineCode}
            embedded
            active
            defaultReadOnly
            autoDetectScreen
            onClose={onClose}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
