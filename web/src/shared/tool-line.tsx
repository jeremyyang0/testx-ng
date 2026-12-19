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

export function ToolLine({ tool }: { tool: ToolView }) {
  const failed = tool.state === 'failed'
  return (
    <span className={cn('inline-flex min-w-0 max-w-full items-center gap-1.5', failed && 'text-destructive')}>
      <ToolGlyph icon={tool.icon} />
      <span className={cn(tool.target ? 'shrink-0' : 'min-w-0 truncate')}>{tool.verb}</span>
      {tool.target && (
        <span
          title={tool.full ?? tool.target}
          className={cn(
            'min-w-0 truncate',
            tool.code ? 'font-mono text-[0.92em]' : 'underline decoration-current/30 underline-offset-[3px]',
            !failed && 'text-foreground/80',
          )}
        >
          {tool.target}
        </span>
      )}
      {tool.added != null && tool.added > 0 && <span className="shrink-0 tabular-nums text-success">+{tool.added}</span>}
      {tool.removed != null && tool.removed > 0 && <span className="shrink-0 tabular-nums text-destructive">-{tool.removed}</span>}
      {tool.note && <span className={cn('shrink-0 text-muted-foreground/80', tool.warn && 'text-warning')}>{tool.note}</span>}
      {tool.state === 'running' && <span className="shrink-0">…</span>}
      {failed && <span className="shrink-0">失败</span>}
    </span>
  )
}
