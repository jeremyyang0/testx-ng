import { useEffect, useMemo, useRef } from 'react'
import {
  Copy,
  Download,
  GitBranch,
  MessageSquarePlus,
  Minimize2,
  Pencil,
  Puzzle,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import type { SkillRecord } from '../types'

export type SlashRunAction = 'compact' | 'fork' | 'clone' | 'rename' | 'export' | 'new'

export type SlashCommandItem = {
  id: string
  command: string
  label: string
  description: string
  category: 'skill' | 'session'
  badge?: string
  keywords?: string[]
  action: { type: 'insert'; text: string } | { type: 'run'; name: SlashRunAction }
}

const SESSION_COMMANDS: SlashCommandItem[] = [
  {
    id: 'cmd-compact',
    command: '/compact',
    label: '压缩会话上下文',
    description: '将较早的历史对话摘要压缩为检查点，释放上下文窗口',
    category: 'session',
    keywords: ['summary', 'summarize', '压缩', '摘要'],
    action: { type: 'run', name: 'compact' },
  },
  {
    id: 'cmd-fork',
    command: '/fork',
    label: '分叉当前会话',
    description: '从当前对话节点创建新的分支会话，保留上下文独立探索',
    category: 'session',
    keywords: ['branch', '分叉', '分支'],
    action: { type: 'run', name: 'fork' },
  },
  {
    id: 'cmd-clone',
    command: '/clone',
    label: '克隆当前会话',
    description: '将当前对话完整复制为一个新的独立会话',
    category: 'session',
    keywords: ['copy', '克隆', '复制'],
    action: { type: 'run', name: 'clone' },
  },
  {
    id: 'cmd-rename',
    command: '/rename',
    label: '重命名当前会话',
    description: '修改当前对话在左侧历史列表中的显示标题',
    category: 'session',
    keywords: ['title', '重命名', '标题'],
    action: { type: 'run', name: 'rename' },
  },
  {
    id: 'cmd-export',
    command: '/export',
    label: '导出会话记录',
    description: '将当前会话完整导出为离线记录文件',
    category: 'session',
    keywords: ['download', 'markdown', '导出'],
    action: { type: 'run', name: 'export' },
  },
  {
    id: 'cmd-new',
    command: '/new',
    label: '新建空白会话',
    description: '开启一个新的空白智测对话',
    category: 'session',
    keywords: ['create', 'clear', '新建', '清空'],
    action: { type: 'run', name: 'new' },
  },
]

export function buildSlashCommands(
  skills: SkillRecord[],
  options: { hasSessionId?: boolean } = {},
): SlashCommandItem[] {
  const { hasSessionId = false } = options
  const skillItems: SlashCommandItem[] = skills.map((skill) => ({
    id: `skill-${skill.id}`,
    command: `/${skill.slug}`,
    label: skill.name,
    description: skill.description || '加载并遵循该技能规范执行任务',
    category: 'skill',
    badge: skill.scope === 'user' ? '个人' : skill.is_builtin ? '内置' : '共享',
    action: {
      type: 'insert',
      text: `/${skill.slug} `,
    },
  }))
  const sessionItems = hasSessionId
    ? SESSION_COMMANDS
    : SESSION_COMMANDS.filter((item) => item.id === 'cmd-new')
  return [...skillItems, ...sessionItems]
}

export type SlashTriggerMatch = {
  start: number
  end: number
  keyword: string
}

export function matchSlashTrigger(text: string, cursorPosition?: number | null): SlashTriggerMatch | null {
  const end =
    typeof cursorPosition === 'number' && cursorPosition >= 0 && cursorPosition <= text.length
      ? cursorPosition
      : text.length
  const beforeCursor = text.slice(0, end)
  const match = /(?:^|\s)\/([^\s]*)$/.exec(beforeCursor)
  if (!match) return null
  const keyword = match[1] ?? ''
  const start = end - keyword.length - 1
  return { start, end, keyword: keyword.toLowerCase() }
}

export function filterSlashCommands(
  items: SlashCommandItem[],
  query: string,
  cursorPosition?: number | null,
): SlashCommandItem[] {
  const match = matchSlashTrigger(query, cursorPosition)
  if (!match) return []
  const { keyword } = match
  if (!keyword) return items
  return items.filter(
    (item) =>
      item.command.toLowerCase().includes(keyword) ||
      item.label.toLowerCase().includes(keyword) ||
      item.description.toLowerCase().includes(keyword) ||
      (item.keywords || []).some((k) => k.toLowerCase().includes(keyword)),
  )
}

function CommandIcon({ item }: { item: SlashCommandItem }) {
  if (item.category === 'skill') return <Puzzle className="size-4 text-primary" />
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
                  <Badge variant="outline" className="shrink-0 text-[10px]">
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
