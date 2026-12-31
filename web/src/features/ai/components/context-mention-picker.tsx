import { useEffect, useMemo, useRef, useState, type ComponentType } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useVirtualizer } from '@tanstack/react-virtual'
import {
  BookOpen,
  ChevronRight,
  Clock,
  Code2,
  FileCode2,
  FolderKanban,
  Layers,
  ListChecks,
  LoaderCircle,
  Monitor,
  Search,
  Server,
  X,
} from 'lucide-react'
import { toast } from 'sonner'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Popover, PopoverAnchor, PopoverContent } from '@/components/ui/popover'
import { FileIcon, FolderIcon } from '@/features/knowledge/file-icon'
import { computeCasePassRate, isTaskExecutionFailed } from '@/features/execution/pass-rate'
import { KnowledgeScopeCards } from '@/features/knowledge/scope-picker'
import type { KbDocumentRecord, KbScopeChip } from '@/features/knowledge/types'
import { api } from '@/lib/api'
import type { Framework, HCICluster, Machine, Project, Task, TaskTemplate } from '@/lib/types'
import { cn } from '@/lib/utils'
import type { ContextMention, ContextMentionKind, UserContextTag } from '../types'

export type MentionCategory = 'knowledge' | ContextMentionKind

const MAX_PLATFORM_MENTIONS = 20
const ENTITY_ROW_HEIGHT = 48

interface CategoryDef {
  key: MentionCategory
  label: string
  shortPrefix: string
  menuPath?: string
  placeholder: string
  icon: ComponentType<{ className?: string }>
  accent: string
  chipBg: string
}

const CATEGORIES: CategoryDef[] = [
  {
    key: 'knowledge',
    label: '知识库',
    shortPrefix: '知识',
    placeholder: '搜索知识空间、知识库或文件',
    icon: BookOpen,
    accent: 'text-primary',
    chipBg: 'bg-muted/70 border-border',
  },
  {
    key: 'project',
    label: '项目',
    shortPrefix: '项目',
    menuPath: '/project/management',
    placeholder: '搜索项目名称、框架或 ID',
    icon: FolderKanban,
    accent: 'text-blue-600 dark:text-blue-400',
    chipBg: 'bg-blue-500/8 border-blue-500/20',
  },
  {
    key: 'task',
    label: '测试任务',
    shortPrefix: '任务',
    menuPath: '/test/execution',
    placeholder: '搜索任务名称、分支或 ID',
    icon: ListChecks,
    accent: 'text-emerald-600 dark:text-emerald-400',
    chipBg: 'bg-emerald-500/8 border-emerald-500/20',
  },
  {
    key: 'machine',
    label: '测试机',
    shortPrefix: '机器',
    menuPath: '/test/machines',
    placeholder: '搜索机器名称、编码、IP 或系统',
    icon: Monitor,
    accent: 'text-cyan-600 dark:text-cyan-400',
    chipBg: 'bg-cyan-500/8 border-cyan-500/20',
  },
  {
    key: 'template',
    label: '任务模板',
    shortPrefix: '模板',
    menuPath: '/test/templates',
    placeholder: '搜索模板名称、分支或 Cron',
    icon: FileCode2,
    accent: 'text-violet-600 dark:text-violet-400',
    chipBg: 'bg-violet-500/8 border-violet-500/20',
  },
  {
    key: 'framework',
    label: '测试框架',
    shortPrefix: '框架',
    menuPath: '/test/framework',
    placeholder: '搜索测试框架名称',
    icon: Layers,
    accent: 'text-amber-600 dark:text-amber-400',
    chipBg: 'bg-amber-500/8 border-amber-500/20',
  },
  {
    key: 'hci_cluster',
    label: '超融合集群',
    shortPrefix: '集群',
    menuPath: '/system/hci-clusters',
    placeholder: '搜索超融合集群名称或类型',
    icon: Server,
    accent: 'text-orange-600 dark:text-orange-400',
    chipBg: 'bg-orange-500/8 border-orange-500/20',
  },
]

const CATEGORY_MAP = new Map<string, CategoryDef>(CATEGORIES.map((c) => [c.key, c]))

const KB_PREFIX: Record<KbScopeChip['kind'], string> = {
  space: '空间',
  kb: '知识库',
  doc: '文件',
  code_path: '代码',
}

interface EntityOptionRow {
  mention: ContextMention
  searchText: string
  statusDot?: 'green' | 'blue' | 'amber' | 'red' | 'gray'
  statusLabel?: string
  secondary: string
  tooltip: string
}

function formatTaskStatus(task: Task): { dot: EntityOptionRow['statusDot']; label: string } {
  const st = (task.status || '').toLowerCase()
  const res = (task.result || '').toLowerCase()
  if (st === 'running' || st === 'collecting' || st === 'aggregating' || st === 'dispatched') {
    return { dot: 'blue', label: '运行中' }
  }
  if (st === 'pending' || st === 'queued') {
    return { dot: 'amber', label: '排队中' }
  }
  if (st === 'cancelled' || st === 'canceled') {
    return { dot: 'gray', label: '已取消' }
  }
  if (isTaskExecutionFailed(task)) {
    return { dot: 'red', label: '执行异常' }
  }
  if (st === 'completed' || st === 'passed' || st === 'success' || res === 'passed') {
    const rate = computeCasePassRate(task)
    if (rate !== null) {
      if ((task.failed_cases || 0) > 0 || (task.error_cases || 0) > 0) {
        return { dot: 'amber', label: `${rate.toFixed(1)}%` }
      }
      return { dot: 'green', label: `${rate.toFixed(1)}%` }
    }
    return { dot: 'green', label: '已完成' }
  }
  return { dot: 'gray', label: task.status || '未知' }
}

function StatusDot({ color }: { color?: EntityOptionRow['statusDot'] }) {
  if (!color) return null
  return (
    <span
      className={cn(
        'inline-block size-2 shrink-0 rounded-full',
        color === 'green' && 'bg-emerald-500',
        color === 'blue' && 'animate-pulse bg-blue-500',
        color === 'amber' && 'bg-amber-500',
        color === 'red' && 'bg-rose-500',
        color === 'gray' && 'bg-muted-foreground/45',
      )}
    />
  )
}

function togglePlatformMention(selected: ContextMention[], item: ContextMention): ContextMention[] {
  const exists = selected.some((m) => m.kind === item.kind && m.id === item.id)
  if (exists) {
    return selected.filter((m) => !(m.kind === item.kind && m.id === item.id))
  }
  if (selected.length >= MAX_PLATFORM_MENTIONS) {
    toast.warning(`单次最多引用 ${MAX_PLATFORM_MENTIONS} 个平台对象`)
    return selected
  }
  return [...selected, item]
}

function useDebouncedValue<T>(value: T, delayMs: number): T {
  const [debounced, setDebounced] = useState(value)
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(value), delayMs)
    return () => window.clearTimeout(timer)
  }, [value, delayMs])
  return debounced
}

function PlatformEntityPanel({
  kind,
  selected,
  onToggle,
}: {
  kind: ContextMentionKind
  selected: ContextMention[]
  onToggle: (item: ContextMention) => void
}) {
  const def = CATEGORY_MAP.get(kind)!
  const [search, setSearch] = useState('')
  const debouncedSearch = useDebouncedValue(search.trim(), 220)
  const scrollRef = useRef<HTMLDivElement>(null)
  const inputRef = useRef<HTMLInputElement>(null)

  // 切换分类时清空搜索词并自动聚焦搜索框
  useEffect(() => {
    setSearch('')
    requestAnimationFrame(() => inputRef.current?.focus())
  }, [kind])

  // 项目名称映射（用于任务与模板副标题展示，失败静默忽略）
  const projectsRefQ = useQuery({
    queryKey: ['mention-picker-projects'],
    queryFn: api.listProjects,
    enabled: kind === 'project' || kind === 'task' || kind === 'template',
    staleTime: 20_000,
    retry: false,
  })
  const projectNameById = useMemo(() => {
    const map = new Map<string, string>()
    for (const p of projectsRefQ.data ?? []) {
      map.set(p.id, p.name)
    }
    return map
  }, [projectsRefQ.data])

  const tasksQ = useQuery({
    queryKey: ['mention-picker-tasks', debouncedSearch],
    queryFn: () =>
      api.listTasksPage({
        page: 1,
        page_size: 60,
        keyword: debouncedSearch || undefined,
        compact: true,
      }),
    enabled: kind === 'task',
    staleTime: 10_000,
    retry: false,
  })

  const machinesQ = useQuery({
    queryKey: ['mention-picker-machines'],
    queryFn: api.listMachines,
    enabled: kind === 'machine',
    staleTime: 15_000,
    retry: false,
  })

  const templatesQ = useQuery({
    queryKey: ['mention-picker-templates'],
    queryFn: api.listTemplates,
    enabled: kind === 'template',
    staleTime: 20_000,
    retry: false,
  })

  const frameworksQ = useQuery({
    queryKey: ['mention-picker-frameworks'],
    queryFn: api.listFrameworks,
    enabled: kind === 'framework',
    staleTime: 30_000,
    retry: false,
  })

  const hciQ = useQuery({
    queryKey: ['mention-picker-hci'],
    queryFn: api.listHCIClusters,
    enabled: kind === 'hci_cluster',
    staleTime: 30_000,
    retry: false,
  })

  const activeQuery =
    kind === 'project'
      ? projectsRefQ
      : kind === 'task'
        ? tasksQ
        : kind === 'machine'
          ? machinesQ
          : kind === 'template'
            ? templatesQ
            : kind === 'framework'
              ? frameworksQ
              : hciQ

  const rows: EntityOptionRow[] = useMemo(() => {
    if (kind === 'project') {
      const list: Project[] = projectsRefQ.data ?? []
      return list.map((p) => {
        const secondaryParts = [
          p.framework_name,
          p.support_distributed ? '分布式' : null,
          p.machine_codes?.length ? `${p.machine_codes.length} 台机器` : null,
        ].filter(Boolean)
        return {
          mention: {
            kind: 'project',
            id: p.id,
            label: p.name,
            subtitle: p.framework_name,
            route: '/project/management',
            meta: {
              project_id: p.id,
              name: p.name,
              framework_name: p.framework_name,
              support_distributed: p.support_distributed,
              repository: p.repository || undefined,
              machine_codes: p.machine_codes || undefined,
            },
          },
          searchText: `${p.name} ${p.id} ${p.framework_name} ${p.description || ''} ${p.repository || ''}`.toLowerCase(),
          secondary: secondaryParts.join(' · ') || p.id.slice(0, 8),
          tooltip: `${p.name}\nID: ${p.id}\n框架: ${p.framework_name}${p.description ? `\n说明: ${p.description}` : ''}`,
        }
      })
    }

    if (kind === 'task') {
      const list: Task[] = tasksQ.data?.items ?? []
      return list.map((t) => {
        const st = formatTaskStatus(t)
        const projName = projectNameById.get(t.project_id)
        const caseSummary =
          t.total_cases > 0 ? `${t.passed_cases}/${t.total_cases} 通过` : t.framework_name
        const secondaryParts = [projName, caseSummary, t.branch ? `@${t.branch}` : null].filter(Boolean)
        return {
          mention: {
            kind: 'task',
            id: t.id,
            label: t.name,
            subtitle: st.label,
            route: `/test/execution/${encodeURIComponent(t.id)}`,
            meta: {
              task_id: t.id,
              name: t.name,
              project_id: t.project_id,
              project_name: projName,
              framework_name: t.framework_name,
              status: t.status,
              result: t.result,
              branch: t.branch,
              total_cases: t.total_cases,
              passed_cases: t.passed_cases,
              failed_cases: t.failed_cases,
              error_cases: t.error_cases,
            },
          },
          searchText: `${t.name} ${t.id} ${projName || ''} ${t.framework_name} ${t.branch || ''} ${t.status}`.toLowerCase(),
          statusDot: st.dot,
          statusLabel: st.label,
          secondary: secondaryParts.join(' · ') || t.id.slice(0, 8),
          tooltip: `${t.name}\n任务 ID: ${t.id}\n状态: ${st.label}${projName ? `\n项目: ${projName}` : ''}\n框架: ${t.framework_name}`,
        }
      })
    }

    if (kind === 'machine') {
      const list: Machine[] = machinesQ.data ?? []
      // 在线机器优先排序
      const sorted = [...list].sort((a, b) => {
        const ao = a.agent_status === 'online' ? 0 : 1
        const bo = b.agent_status === 'online' ? 0 : 1
        if (ao !== bo) return ao - bo
        return (a.name || a.machine_code).localeCompare(b.name || b.machine_code)
      })
      return sorted.map((m) => {
        const online = m.agent_status === 'online'
        const deleting = m.execution_status === 'deleting'
        const busy = m.execution_status === 'busy' || Boolean(m.current_task_id)
        const displayLabel = m.name && m.name !== m.machine_code ? `${m.name} (${m.machine_code})` : m.machine_code
        const statusText = deleting ? '删除中' : online ? (busy ? '执行中' : '在线') : '离线'
        const secondaryParts = [
          m.os_type || m.agent_os_family,
          m.advertise_host || m.hostname,
          m.hci_cluster_name ? `HCI:${m.hci_cluster_name}` : null,
        ].filter(Boolean)
        return {
          mention: {
            kind: 'machine',
            id: m.machine_code,
            label: displayLabel,
            subtitle: statusText,
            route: '/test/machines',
            meta: {
              machine_code: m.machine_code,
              name: m.name,
              hostname: m.hostname,
              os_type: m.os_type,
              arch: m.arch,
              advertise_host: m.advertise_host,
              agent_status: m.agent_status,
              execution_status: m.execution_status,
              screen_available: m.screen_available,
            },
          },
          searchText:
            `${m.machine_code} ${m.name || ''} ${m.hostname || ''} ${m.advertise_host || ''} ${m.os_type || ''} ${m.description || ''}`.toLowerCase(),
          statusDot: deleting ? 'red' : online ? (busy ? 'blue' : 'green') : 'gray',
          statusLabel: statusText,
          secondary: secondaryParts.join(' · ') || m.machine_code,
          tooltip: `${displayLabel}\n编号: ${m.machine_code}\n状态: ${deleting ? '删除中' : online ? '在线' : '离线'} / ${m.execution_status}\n地址: ${m.advertise_host || m.hostname || '-'} (${m.os_type || '-'})`,
        }
      })
    }

    if (kind === 'template') {
      const list: TaskTemplate[] = templatesQ.data ?? []
      return list.map((tpl) => {
        const projName = projectNameById.get(tpl.project_id)
        const sched =
          tpl.cron_enabled && tpl.schedule_type && tpl.schedule_type !== 'none'
            ? tpl.schedule_type === 'cron'
              ? `定时 ${tpl.cron_expr || ''}`
              : `每 ${tpl.interval_minutes || '?'} 分钟`
            : null
        const secondaryParts = [projName, tpl.branch ? `@${tpl.branch}` : null, sched].filter(Boolean)
        return {
          mention: {
            kind: 'template',
            id: tpl.id,
            label: tpl.name,
            subtitle: sched || tpl.branch || undefined,
            route: '/test/templates',
            meta: {
              template_id: tpl.id,
              name: tpl.name,
              project_id: tpl.project_id,
              project_name: projName,
              branch: tpl.branch,
              parallelism: tpl.parallelism,
              cron_enabled: tpl.cron_enabled,
              schedule_type: tpl.schedule_type,
              cron_expr: tpl.cron_expr,
            },
          },
          searchText: `${tpl.name} ${tpl.id} ${projName || ''} ${tpl.branch || ''} ${tpl.description || ''} ${tpl.cron_expr || ''}`.toLowerCase(),
          statusDot: tpl.cron_enabled ? 'green' : undefined,
          statusLabel: tpl.cron_enabled ? '定时' : undefined,
          secondary: secondaryParts.join(' · ') || tpl.id.slice(0, 8),
          tooltip: `${tpl.name}\n模板 ID: ${tpl.id}${projName ? `\n项目: ${projName}` : ''}${tpl.description ? `\n说明: ${tpl.description}` : ''}`,
        }
      })
    }

    if (kind === 'framework') {
      const list: Framework[] = frameworksQ.data ?? []
      return list.map((fw) => ({
        mention: {
          kind: 'framework',
          id: fw.name,
          label: fw.display_name || fw.name,
          subtitle: fw.name,
          route: '/test/framework',
          meta: {
            framework_name: fw.name,
            display_name: fw.display_name,
            is_active: fw.is_active,
          },
        },
        searchText: `${fw.name} ${fw.display_name} ${fw.description || ''}`.toLowerCase(),
        statusDot: fw.is_active ? 'green' : 'gray',
        statusLabel: fw.is_active ? '启用' : '停用',
        secondary: `${fw.name}${fw.description ? ` · ${fw.description}` : ''}`,
        tooltip: `${fw.display_name || fw.name}\n标识: ${fw.name}${fw.description ? `\n说明: ${fw.description}` : ''}`,
      }))
    }

    const list: HCICluster[] = hciQ.data ?? []
    return list.map((c) => ({
      mention: {
        kind: 'hci_cluster',
        id: c.id,
        label: c.name,
        subtitle: c.provider_type,
        route: '/system/hci-clusters',
        meta: {
          cluster_id: c.id,
          name: c.name,
          provider_type: c.provider_type,
          enabled: c.enabled,
          auto_schedule_enabled: c.auto_schedule_enabled,
        },
      },
      searchText: `${c.name} ${c.id} ${c.provider_type} ${c.base_url || ''} ${c.description || ''}`.toLowerCase(),
      statusDot: c.enabled ? 'green' : 'gray',
      statusLabel: c.enabled ? '启用' : '禁用',
      secondary: `${c.provider_type}${c.base_url ? ` · ${c.base_url}` : ''}`,
      tooltip: `${c.name}\n集群 ID: ${c.id}\n类型: ${c.provider_type}`,
    }))
  }, [kind, projectsRefQ.data, tasksQ.data, machinesQ.data, templatesQ.data, frameworksQ.data, hciQ.data, projectNameById])

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return rows
    return rows.filter((r) => r.searchText.includes(q))
  }, [rows, search])

  const selectedIds = useMemo(
    () => new Set(selected.filter((m) => m.kind === kind).map((m) => m.id)),
    [selected, kind],
  )

  const virtualizer = useVirtualizer({
    count: filtered.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ENTITY_ROW_HEIGHT,
    overscan: 8,
    getItemKey: (idx) => filtered[idx].mention.id,
  })

  const Icon = def.icon

  return (
    <section
      aria-label={def.label}
      data-testid="context-mention-entity-panel"
      data-category={kind}
      className="flex h-80 w-80 shrink-0 flex-col overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg"
    >
      <div className="flex items-center justify-between gap-2 border-b px-2.5 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Icon className={cn('size-3.5 shrink-0', def.accent)} />
          <span className="truncate text-xs font-medium text-foreground">{def.label}</span>
        </div>
        {!activeQuery.isPending && !activeQuery.isError && (
          <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
            {filtered.length} 项
          </span>
        )}
      </div>

      <div className="border-b p-2">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            ref={inputRef}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={def.placeholder}
            aria-label={def.placeholder}
            data-testid="context-mention-search"
            className="h-7 pl-7 text-xs"
          />
        </div>
      </div>

      <div className="min-h-0 flex-1">
        {activeQuery.isPending ? (
          <div className="flex h-full items-center justify-center gap-1.5 text-xs text-muted-foreground">
            <LoaderCircle className="size-3.5 animate-spin" />
            加载{def.label}…
          </div>
        ) : activeQuery.isError ? (
          <div className="flex h-full flex-col items-center justify-center gap-1 px-4 text-center text-xs text-muted-foreground">
            <p className="text-destructive/90">无法加载{def.label}</p>
            <p className="text-[11px] opacity-80">
              {(activeQuery.error as Error)?.message || '当前账号可能无权查看该资源'}
            </p>
          </div>
        ) : !filtered.length ? (
          <p className="px-3 py-10 text-center text-xs text-muted-foreground">
            {search.trim() ? `没有匹配的${def.label}` : `暂无${def.label}`}
          </p>
        ) : (
          <div ref={scrollRef} className="h-full overflow-auto p-1">
            <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
              {virtualizer.getVirtualItems().map((vRow) => {
                const row = filtered[vRow.index]
                const checked = selectedIds.has(row.mention.id)
                return (
                  <div
                    key={vRow.key}
                    className="absolute inset-x-0 top-0"
                    style={{ transform: `translateY(${vRow.start}px)` }}
                  >
                    <label
                      title={row.tooltip}
                      data-testid={`mention-option-${kind}-${row.mention.id}`}
                      className={cn(
                        'flex h-11 cursor-pointer items-center gap-2 rounded-lg px-2 transition-colors hover:bg-accent',
                        checked && 'bg-accent/65',
                      )}
                    >
                      <Checkbox
                        checked={checked}
                        onCheckedChange={() => onToggle(row.mention)}
                        aria-label={row.mention.label}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5">
                          <StatusDot color={row.statusDot} />
                          <span className="min-w-0 flex-1 truncate text-xs font-medium text-foreground">
                            {row.mention.label}
                          </span>
                          {row.statusLabel && (
                            <span className="shrink-0 rounded bg-muted px-1.5 py-0.2 text-[10px] text-muted-foreground">
                              {row.statusLabel}
                            </span>
                          )}
                        </div>
                        <div className="truncate text-[11px] text-muted-foreground">{row.secondary}</div>
                      </div>
                    </label>
                  </div>
                )
              })}
            </div>
          </div>
        )}
      </div>
    </section>
  )
}

/**
 * 统一多实体 `@` 上下文引用选择器：
 * - 左侧分类导航：知识库（空间→知识库→文件三级联，含 VS Code 图标与右侧预览）、项目、测试任务、测试机、任务模板、测试框架、超融合集群
 * - 自动按当前用户 RBAC 菜单权限过滤可见分类
 * - 复选框多选不关闭弹层，支持跨分类组合引用
 */
export function ContextMentionPicker({
  open,
  initialCategory = 'knowledge',
  kbChips,
  mentions,
  onOpenChange,
  onChangeKbChips,
  onChangeMentions,
  onReturnFocus,
  onPreviewDoc,
}: {
  open: boolean
  initialCategory?: MentionCategory
  kbChips: KbScopeChip[]
  mentions: ContextMention[]
  onOpenChange: (open: boolean) => void
  onChangeKbChips: (next: KbScopeChip[]) => void
  onChangeMentions: (next: ContextMention[]) => void
  onReturnFocus?: () => void
  onPreviewDoc?: (doc: KbDocumentRecord) => void
}) {
  const { canMenu } = useAuth()
  const visibleCategories = useMemo(
    () => CATEGORIES.filter((cat) => !cat.menuPath || canMenu(cat.menuPath)),
    [canMenu],
  )
  const [activeCategory, setActiveCategory] = useState<MentionCategory>(initialCategory)

  useEffect(() => {
    if (open) {
      const valid = visibleCategories.some((c) => c.key === initialCategory)
      setActiveCategory(valid ? initialCategory : visibleCategories[0]?.key ?? 'knowledge')
    }
  }, [open, initialCategory, visibleCategories])

  const close = () => {
    onOpenChange(false)
    requestAnimationFrame(() => onReturnFocus?.())
  }

  const totalSelected = kbChips.length + mentions.length

  const countFor = (cat: MentionCategory): number => {
    if (cat === 'knowledge') return kbChips.length
    return mentions.filter((m) => m.kind === cat).length
  }

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        onOpenChange(next)
        if (!next) requestAnimationFrame(() => onReturnFocus?.())
      }}
    >
      <PopoverAnchor className="pointer-events-none absolute inset-x-0 top-0 h-0" />
      <PopoverContent
        side="top"
        align="start"
        sideOffset={8}
        data-testid="context-mention-picker"
        onCloseAutoFocus={(e) => e.preventDefault()}
        className="w-auto max-w-[calc(100vw-2rem)] border-0 bg-transparent p-0 shadow-none ring-0"
      >
        {open && (
          <div className="flex items-end gap-2 overflow-x-auto pb-0.5">
            {/* 左侧分类列 */}
            <section
              aria-label="引用上下文分类"
              data-testid="context-mention-categories"
              className="flex h-80 w-44 shrink-0 flex-col overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg"
            >
              <div className="flex items-center justify-between border-b px-2.5 py-2">
                <span className="text-xs font-medium text-muted-foreground">@ 引用上下文</span>
              </div>
              <div className="min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1.5">
                {visibleCategories.map((cat) => {
                  const Icon = cat.icon
                  const active = activeCategory === cat.key
                  const count = countFor(cat.key)
                  return (
                    <button
                      key={cat.key}
                      type="button"
                      data-testid={`mention-cat-${cat.key}`}
                      onClick={() => setActiveCategory(cat.key)}
                      className={cn(
                        'flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent',
                        active && 'bg-accent font-medium text-foreground',
                      )}
                    >
                      <Icon className={cn('size-3.5 shrink-0', cat.accent)} />
                      <span className="min-w-0 flex-1 truncate">{cat.label}</span>
                      {count > 0 && (
                        <span className="rounded-full bg-primary/15 px-1.5 py-0.2 font-mono text-[10px] font-medium tabular-nums text-primary">
                          {count}
                        </span>
                      )}
                      <ChevronRight
                        className={cn(
                          'size-3 shrink-0 text-muted-foreground/60',
                          active && 'text-foreground',
                        )}
                      />
                    </button>
                  )
                })}
              </div>
              <div className="flex items-center justify-between gap-1.5 border-t px-2.5 py-1.5 text-xs">
                <span className="truncate text-[11px] text-muted-foreground">
                  {totalSelected > 0 ? `已选 ${totalSelected} 项` : '支持多选'}
                </span>
                <div className="flex shrink-0 items-center gap-1">
                  {totalSelected > 0 && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      className="h-6 px-1.5 text-[11px]"
                      onClick={() => {
                        onChangeKbChips([])
                        onChangeMentions([])
                      }}
                    >
                      清空
                    </Button>
                  )}
                  <Button type="button" size="xs" className="h-6 px-2 text-[11px]" onClick={close}>
                    完成
                  </Button>
                </div>
              </div>
            </section>

            {/* 右侧动态面板：知识库三级联 OR 平台对象虚拟滚动列表 */}
            {activeCategory === 'knowledge' ? (
              <KnowledgeScopeCards
                embedded
                selected={kbChips}
                onChange={onChangeKbChips}
                onClose={close}
                onPreviewDoc={(doc) => {
                  onOpenChange(false)
                  onPreviewDoc?.(doc)
                }}
              />
            ) : (
              <PlatformEntityPanel
                kind={activeCategory}
                selected={mentions}
                onToggle={(item) => onChangeMentions(togglePlatformMention(mentions, item))}
              />
            )}
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}

/** 输入框上方统一的已选上下文标签条（合并知识库范围与平台实体 @ 引用） */
export function ContextMentionChips({
  kbChips,
  mentions,
  onRemoveKb,
  onRemoveMention,
  onPreviewDoc,
  onPreviewCodeFile,
}: {
  kbChips: KbScopeChip[]
  mentions: ContextMention[]
  onRemoveKb: (kind: KbScopeChip['kind'], id: string) => void
  onRemoveMention: (kind: ContextMentionKind, id: string) => void
  onPreviewDoc?: (chip: KbScopeChip) => void
  onPreviewCodeFile?: (chip: KbScopeChip) => void
}) {
  if (!kbChips.length && !mentions.length) return null
  return (
    <div
      className="flex flex-wrap items-center gap-1.5 px-3 pt-2"
      aria-label="已引用上下文"
      data-testid="context-mention-chips"
    >
      {kbChips.map((chip) => {
        const displayText = `${KB_PREFIX[chip.kind]}：${chip.label}`
        return (
          <span
            key={`kb:${chip.kind}:${chip.id}`}
            data-testid="knowledge-scope-chip"
            className="inline-flex max-w-full items-center gap-1.5 rounded-md border bg-muted/70 py-0.5 pr-1 pl-2 text-xs text-foreground/90"
          >
            {chip.kind === 'space' ? (
              <FolderKanban className="size-3.5 shrink-0 text-primary/80" />
            ) : chip.kind === 'kb' ? (
              chip.kbKind === 'code_repo' ? (
                <Code2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
              ) : (
                <BookOpen className="size-3.5 shrink-0 text-primary/80" />
              )
            ) : chip.kind === 'code_path' ? (
              chip.isDir ? (
                <FolderIcon name={chip.path?.split('/').pop() || chip.label} className="size-3.5 shrink-0" />
              ) : (
                <FileIcon fileName={chip.path?.split('/').pop() || chip.label} className="size-3.5 shrink-0" />
              )
            ) : (
              <FileIcon fileName={chip.label} fileExt={chip.fileExt} className="size-3.5 shrink-0" />
            )}
            {chip.kind === 'doc' && onPreviewDoc ? (
              <button
                type="button"
                className="max-w-52 truncate text-left hover:text-primary hover:underline"
                title={`点击预览 ${chip.label}`}
                onClick={() => onPreviewDoc(chip)}
              >
                {displayText}
              </button>
            ) : chip.kind === 'code_path' && !chip.isDir && chip.kbId && chip.path && onPreviewCodeFile ? (
              <button
                type="button"
                className="max-w-52 truncate text-left hover:text-primary hover:underline"
                title={`点击预览源码 ${chip.path}`}
                onClick={() => onPreviewCodeFile(chip)}
              >
                {displayText}
              </button>
            ) : (
              <span className="max-w-52 truncate" title={displayText}>
                {displayText}
              </span>
            )}
            <button
              type="button"
              aria-label={`移除 ${displayText}`}
              className="rounded p-0.5 text-muted-foreground transition-colors hover:bg-background hover:text-foreground"
              onClick={() => onRemoveKb(chip.kind, chip.id)}
            >
              <X className="size-3" />
            </button>
          </span>
        )
      })}

      {mentions.map((m) => {
        const def = CATEGORY_MAP.get(m.kind)
        const Icon = def?.icon ?? Clock
        const prefix = def?.shortPrefix ?? m.kind
        const displayText = `${prefix}：${m.label}`
        const tip = `${displayText}${m.subtitle ? ` (${m.subtitle})` : ''}\nID: ${m.id}`
        return (
          <span
            key={`mention:${m.kind}:${m.id}`}
            data-testid="context-mention-chip"
            data-kind={m.kind}
            className={cn(
              'inline-flex max-w-full items-center gap-1.5 rounded-md border py-0.5 pr-1 pl-2 text-xs text-foreground/90',
              def?.chipBg ?? 'border-border bg-muted/70',
            )}
          >
            <Icon className={cn('size-3.5 shrink-0', def?.accent ?? 'text-muted-foreground')} />
            <span className="max-w-52 truncate" title={tip}>
              {displayText}
            </span>
            <button
              type="button"
              aria-label={`移除 ${displayText}`}
              className="rounded p-0.5 text-muted-foreground transition-colors hover:bg-background hover:text-foreground"
              onClick={() => onRemoveMention(m.kind, m.id)}
            >
              <X className="size-3" />
            </button>
          </span>
        )
      })}
    </div>
  )
}

/** 历史消息中用户气泡上的只读上下文引用胶囊（测试机默认在右侧分栏预览，其余支持跳转平台详情页） */
export function UserMessageContextTags({
  tags,
  onNavigate,
  onOpenMachine,
}: {
  tags?: UserContextTag[]
  onNavigate?: (route: string) => void
  onOpenMachine?: (machineCode: string) => void
}) {
  if (!tags?.length) return null
  return (
    <div className="mb-1.5 flex flex-wrap justify-end gap-1" data-testid="user-message-context-tags">
      {tags.map((t, idx) => {
        const def = CATEGORY_MAP.get(t.kind)
        const Icon = def?.icon ?? BookOpen
        const label = t.kind === 'knowledge' ? t.label : `${def?.shortPrefix ?? t.kind}：${t.label}`
        const isClickableMachine = t.kind === 'machine' && Boolean(t.id && onOpenMachine)
        const isClickableRoute = !isClickableMachine && Boolean(t.route && onNavigate)
        const cls = cn(
          'inline-flex max-w-56 items-center gap-1 rounded-md border px-1.5 py-0.5 text-[11px] text-foreground/80',
          def?.chipBg ?? 'border-border bg-muted/60',
          (isClickableMachine || isClickableRoute) &&
            'cursor-pointer transition-colors hover:border-primary/40 hover:text-foreground',
        )
        if (isClickableMachine && t.id) {
          return (
            <button
              key={`${t.kind}-${t.id || idx}`}
              type="button"
              data-testid="mention-machine-tag"
              className={cls}
              title={`${label} (编号: ${t.id}) — 点击在右侧分栏预览画面/终端`}
              onClick={() => onOpenMachine?.(t.id!)}
            >
              <Icon className={cn('size-3 shrink-0', def?.accent ?? 'text-primary/80')} />
              <span className="truncate">{label}</span>
            </button>
          )
        }
        if (isClickableRoute && t.route) {
          return (
            <button
              key={`${t.kind}-${t.id || idx}`}
              type="button"
              className={cls}
              title={t.id ? `${label} (ID: ${t.id}) — 点击前往` : label}
              onClick={() => onNavigate?.(t.route!)}
            >
              <Icon className={cn('size-3 shrink-0', def?.accent ?? 'text-primary/80')} />
              <span className="truncate">{label}</span>
            </button>
          )
        }
        return (
          <span key={`${t.kind}-${t.id || idx}`} className={cls} title={t.id ? `${label} (ID: ${t.id})` : label}>
            <Icon className={cn('size-3 shrink-0', def?.accent ?? 'text-primary/80')} />
            <span className="truncate">{label}</span>
          </span>
        )
      })}
    </div>
  )
}
