import {
  Bot,
  Camera,
  ChartColumn,
  Compass,
  Database,
  FilePen,
  FilePlus2,
  FileSearch,
  FileText,
  FolderOpen,
  Library,
  MessageCircleQuestion,
  Monitor,
  Paperclip,
  Play,
  Plug,
  Puzzle,
  Search,
  SquareTerminal,
  Wrench,
  type LucideIcon,
} from 'lucide-react'
import { cn } from '@/lib/utils'
import type { ToolIcon, ToolSummary } from './tool-summary'

export type ToolState = 'running' | 'done' | 'failed'
export type ToolView = ToolSummary & { state: ToolState }

const TOOL_ICONS: Record<ToolIcon, LucideIcon> = {
  read: FileText,
  write: FilePlus2,
  edit: FilePen,
  bash: SquareTerminal,
  search: Search,
  find: FileSearch,
  list: FolderOpen,
  agent: Bot,
  capability: Compass,
  invoke: Play,
  data: Database,
  chart: ChartColumn,
  knowledge: Library,
  attachment: Paperclip,
  skill: Puzzle,
  ask: MessageCircleQuestion,
  mcp: Plug,
  camera: Camera,
  tool: Wrench,
}

export function ToolGlyph({ icon, className }: { icon: ToolIcon; className?: string }) {
  const Icon = TOOL_ICONS[icon] ?? Wrench
  return <Icon aria-hidden="true" strokeWidth={1.75} className={cn('size-[1em] shrink-0', className)} />
}

export function ToolLine({
  tool,
  onOpenMachine,
}: {
  tool: ToolView
  onOpenMachine?: (machineCode: string) => void
}) {
  const failed = tool.state === 'failed'
  const showMachinePill = Boolean(tool.machineCode && onOpenMachine)
  const hideDuplicateNote = showMachinePill && tool.note === tool.machineCode
  const hideDuplicateTarget = showMachinePill && tool.target === tool.machineCode
  return (
    <span className={cn('inline-flex min-w-0 max-w-full items-center gap-1.5', failed && 'text-destructive')}>
      <ToolGlyph icon={tool.icon} />
      <span className={cn(tool.target || showMachinePill ? 'shrink-0' : 'min-w-0 truncate')}>{tool.verb}</span>
      {tool.target && !hideDuplicateTarget && (
        <span
          title={tool.full ?? tool.target}
          className={cn(
            'min-w-0 truncate',
            tool.code ? 'font-mono text-[0.9em] font-normal' : 'underline decoration-current/30 underline-offset-[3px]',
            !failed && 'text-foreground/78',
          )}
        >
          {tool.target}
        </span>
      )}
      {tool.added != null && tool.added > 0 && <span className="shrink-0 tabular-nums text-success">+{tool.added}</span>}
      {tool.removed != null && tool.removed > 0 && <span className="shrink-0 tabular-nums text-destructive">-{tool.removed}</span>}
      {tool.note && !hideDuplicateNote && (
        <span className={cn('shrink-0 text-muted-foreground/80', tool.warn && 'text-warning')}>{tool.note}</span>
      )}
      {showMachinePill && tool.machineCode && (
        <span
          role="button"
          tabIndex={0}
          data-testid="tool-machine-pill"
          title={`点击在右侧分栏预览测试机 ${tool.machineCode}`}
          onClick={(e) => {
            e.preventDefault()
            e.stopPropagation()
            onOpenMachine?.(tool.machineCode!)
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault()
              e.stopPropagation()
              onOpenMachine?.(tool.machineCode!)
            }
          }}
          className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border/80 bg-muted/65 px-1.5 py-0 font-mono text-[11px] font-normal leading-[1.45] text-foreground/80 transition-colors hover:border-primary/45 hover:bg-primary/10 hover:text-primary"
        >
          <Monitor className="size-3 shrink-0 opacity-75" />
          <span>{tool.machineCode}</span>
        </span>
      )}
      {tool.state === 'running' && <span className="shrink-0">…</span>}
      {failed && <span className="shrink-0">失败</span>}
    </span>
  )
}
