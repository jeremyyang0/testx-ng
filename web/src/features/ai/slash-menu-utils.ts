import type { SkillRecord } from './types'

export type SlashRunAction = 'compact' | 'fork' | 'clone' | 'rename' | 'export' | 'new'

export type SlashCommandItem = {
  id: string
  command: string
  label: string
  description: string
  category: 'skill' | 'session'
  skillScope?: 'workspace' | 'user' | 'global'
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
  // 目录技能置顶展示，其余保持原序
  const orderedSkills = [
    ...skills.filter((s) => s.scope === 'workspace'),
    ...skills.filter((s) => s.scope !== 'workspace'),
  ]
  const skillItems: SlashCommandItem[] = orderedSkills.map((skill) => {
    const isWorkspace = skill.scope === 'workspace'
    return {
      id: `skill-${skill.id}`,
      command: `/${skill.slug}`,
      label: skill.name,
      description: skill.description || '加载并遵循该技能规范执行任务',
      category: 'skill',
      skillScope: isWorkspace ? 'workspace' : skill.scope === 'user' ? 'user' : 'global',
      badge: isWorkspace
        ? '目录'
        : skill.scope === 'user'
          ? '个人'
          : skill.is_builtin
            ? '内置'
            : '共享',
      keywords: isWorkspace
        ? ['workspace', '目录', skill.workspace?.relative_dir || ''].filter(Boolean)
        : undefined,
      action: {
        type: 'insert',
        text: `/${skill.slug} `,
      },
    }
  })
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
