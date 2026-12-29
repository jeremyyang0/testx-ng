import { useEffect, useMemo, useRef } from 'react'
import {
  Copy,
  Download,
  FolderCode,
  GitBranch,
  MessageSquarePlus,
  Minimize2,
  Pencil,
  Puzzle,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import {
  buildSlashCommands,
  filterSlashCommands,
  matchSlashTrigger,
  type SlashCommandItem,
  type SlashRunAction,
  type SlashTriggerMatch,
} from '../slash-menu-utils'

export {
  buildSlashCommands,
  filterSlashCommands,
  matchSlashTrigger,
  type SlashCommandItem,
  type SlashRunAction,
  type SlashTriggerMatch,
}

function CommandIcon({ item }: { item: SlashCommandItem }) {
  if (item.category === 'skill') {
    if (item.skillScope === 'workspace') {
      return <FolderCode className="size-4 text-emerald-600 dark:text-emerald-400" />
    }
    return <Puzzle className="size-4 text-primary" />
  }
  switch (item.id) {
    case 'cmd-compact':
      return <Minimize2 className="size-4 text-muted-foreground" />
    case 'cmd-fork':
      return <GitBranch className="size-4 text-muted-foreground" />
    case 'cmd-clone':
      return <Copy className="size-4 text-muted-foreground" />
    case 'cmd-rename':
      return <Pencil className="size-4 text-muted-foreground" />
    case 'cmd-export':
      return <Download className="size-4 text-muted-foreground" />
    default:
      return <MessageSquarePlus className="size-4 text-muted-foreground" />
  }
}

const CATEGORY_ORDER: SlashCommandItem['category'][] = ['skill', 'session']
const CATEGORY_LABEL: Record<SlashCommandItem['category'], string> = {
  skill: '技能指令',
  session: '会话操作',
}

export function SlashCommandMenu({
  items,
  activeIndex,
  onSelect,
  onHover,
}: {
  items: SlashCommandItem[]
  activeIndex: number
  onSelect: (item: SlashCommandItem) => void
  onHover: (index: number) => void
}) {
  const grouped = useMemo(() => {
    const groups: Array<{
      category: SlashCommandItem['category']
      entries: Array<{ item: SlashCommandItem; flatIndex: number }>
    }> = []
    let index = 0
    for (const category of CATEGORY_ORDER) {
      const matching = items.filter((item) => item.category === category)
      if (!matching.length) continue
      groups.push({
        category,
        entries: matching.map((item) => ({ item, flatIndex: index++ })),
      })
    }
    return groups
  }, [items])

  const containerRef = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const container = containerRef.current
    if (!container) return
    if (activeIndex <= 0) {
      container.scrollTop = 0
      return
    }
    const active = container.querySelector<HTMLElement>('[data-active="true"]')
    active?.scrollIntoView?.({ block: 'nearest' })
  }, [activeIndex, items])

  if (!items.length) return null

  return (
    <div
      ref={containerRef}
      data-testid="workspace-slash-menu"
      className="absolute inset-x-0 bottom-full z-30 mb-2 max-h-80 overflow-y-auto rounded-[12px] border bg-popover p-1.5 text-popover-foreground shadow-lg"
    >
      <div className="flex items-center justify-between px-2.5 py-1 text-[11px] text-muted-foreground">
        <span>快捷命令与技能（↑↓ 选择，Enter 确认，Esc 关闭）</span>
        <span>共 {items.length} 项</span>
      </div>
      {grouped.map((group) => (
        <div key={group.category} className="mt-1 first:mt-0">
          <div className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
            {CATEGORY_LABEL[group.category]}
          </div>
          {group.entries.map(({ item, flatIndex }) => {
            const active = flatIndex === activeIndex
            const isWorkspaceSkill = item.skillScope === 'workspace'
            return (
              <button
                key={item.id}
                type="button"
                data-active={active}
                onMouseEnter={() => onHover(flatIndex)}
                onMouseDown={(event) => {
                  event.preventDefault()
                  onSelect(item)
                }}
                className={cn(
                  'flex w-full items-center justify-between gap-3 rounded-lg px-2.5 py-2 text-left text-xs transition-colors',
                  active ? 'bg-accent text-accent-foreground' : 'hover:bg-muted/60',
                )}
              >
                <div className="flex min-w-0 items-center gap-2.5">
                  <span className="flex size-7 shrink-0 items-center justify-center rounded-md border bg-background">
                    <CommandIcon item={item} />
                  </span>
                  <div className="min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="font-mono font-medium text-foreground">{item.command}</span>
                      <span className="truncate font-medium">{item.label}</span>
                    </div>
                    <p className="truncate text-[11px] text-muted-foreground">{item.description}</p>
                  </div>
                </div>
                {item.badge && (
                  <Badge
                    variant="outline"
                    className={cn(
                      'shrink-0 text-[10px]',
                      isWorkspaceSkill &&
                        'border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300',
                    )}
                  >
                    {item.badge}
                  </Badge>
                )}
              </button>
            )
          })}
        </div>
      ))}
    </div>
  )
}
