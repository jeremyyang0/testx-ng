import { useEffect, useMemo, useState, type DragEvent } from 'react'
import { Link, NavLink, useNavigate, useParams } from 'react-router-dom'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  Archive,
  ArchiveRestore,
  Check,
  ChevronDown,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  MessageSquarePlus,
  MoreHorizontal,
  Pencil,
  Plus,
  Search,
  Share2,
  Trash2,
} from 'lucide-react'
import { toast } from 'sonner'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import {
  SidebarContent,
  SidebarGroup,
  SidebarGroupAction,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarMenu,
  SidebarMenuAction,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSub,
  useSidebar,
} from '@/components/ui/sidebar'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { AiMarkIcon } from '@/shared/ai-icons'
import { aiApi } from './api'
import { ChatSurface } from './components/chat-surface'
import { clearSessionDraft } from './draft-cache'
import { AiVersionNotice, useAiStatus } from './status'
import type { AiSessionRecord, WorkspaceProject } from './types'

const SESSION_DRAG_TYPE = 'application/x-testx-session'
const LAST_KEY = 'testx:agent:last-session'
const COLLAPSED_KEY = 'testx:agent:collapsed-projects'

const PROJECT_ROW_ACTION =
  'md:opacity-0 group-hover/project-row:opacity-100 group-has-[:focus-visible]/project-row:opacity-100 aria-expanded:opacity-100'
const SESSION_ROW_ACTION =
  'md:opacity-0 group-hover/session-row:opacity-100 group-has-[:focus-visible]/session-row:opacity-100 aria-expanded:opacity-100 peer-data-active/menu-button:text-sidebar-accent-foreground'

function readCollapsed(): string[] {
  try {
    const val = JSON.parse(localStorage.getItem(COLLAPSED_KEY) ?? '[]')
    return Array.isArray(val) ? val.filter((x): x is string => typeof x === 'string') : []
  } catch {
    return []
  }
}

function writeCollapsed(ids: string[]) {
  try {
    localStorage.setItem(COLLAPSED_KEY, JSON.stringify(ids))
  } catch {
    // ignore
  }
}

function SessionRow({
  session,
  activeId,
  projects,
  onNavigate,
  onRename,
  onShare,
  onArchive,
  onDelete,
  onMove,
  onCreateProjectFor,
}: {
  session: AiSessionRecord
  activeId?: string
  projects: WorkspaceProject[]
  onNavigate?: () => void
  onRename: (s: AiSessionRecord) => void
  onShare: (s: AiSessionRecord) => void
  onArchive: (s: AiSessionRecord, archived: boolean) => void
  onDelete: (s: AiSessionRecord) => void
  onMove: (s: AiSessionRecord, projectId: string | null) => void
  onCreateProjectFor: (s: AiSessionRecord) => void
}) {
  return (
    <SidebarMenuItem
      className="group/session-row"
      draggable
      onDragStart={(e: DragEvent) => {
        e.dataTransfer.setData(SESSION_DRAG_TYPE, session.id)
        e.dataTransfer.effectAllowed = 'move'
      }}
    >
      <SidebarMenuButton asChild isActive={session.id === activeId} tooltip={session.title}>
        <NavLink to={`/agent/${session.id}`} onClick={onNavigate} draggable={false}>
          <span className="truncate">{session.title || '新对话'}</span>
        </NavLink>
      </SidebarMenuButton>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <SidebarMenuAction className={SESSION_ROW_ACTION} aria-label={`${session.title} 的操作`}>
            <MoreHorizontal />
          </SidebarMenuAction>
        </DropdownMenuTrigger>
        <DropdownMenuContent side="right" align="start">
          <DropdownMenuItem onSelect={() => onShare(session)}>
            <Share2 />
            复制分享链接
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => onRename(session)}>
            <Pencil />
            重命名
          </DropdownMenuItem>
          <DropdownMenuSub>
            <DropdownMenuSubTrigger>
              <FolderInput />
              移动到分组
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
              {projects.map((p) => (
                <DropdownMenuItem
                  key={p.id}
                  disabled={session.project_id === p.id}
                  onSelect={() => onMove(session, p.id)}
                >
                  {session.project_id === p.id ? <Check /> : <Folder />}
                  <span className="truncate">{p.name}</span>
                </DropdownMenuItem>
              ))}
              {session.project_id && (
                <DropdownMenuItem onSelect={() => onMove(session, null)}>
                  <ArchiveRestore />
                  移出分组
                </DropdownMenuItem>
              )}
              {(projects.length > 0 || session.project_id) && <DropdownMenuSeparator />}
              <DropdownMenuItem onSelect={() => onCreateProjectFor(session)}>
                <FolderPlus />
                新建分组并移入
              </DropdownMenuItem>
            </DropdownMenuSubContent>
          </DropdownMenuSub>
          <DropdownMenuItem onSelect={() => onArchive(session, !session.is_archived)}>
            {session.is_archived ? <ArchiveRestore /> : <Archive />}
            {session.is_archived ? '取消归档' : '归档'}
          </DropdownMenuItem>
          <DropdownMenuItem variant="destructive" onSelect={() => onDelete(session)}>
            <Trash2 />
            删除
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </SidebarMenuItem>
  )
}

function AgentSessionsRail({
  activeId,
  projects,
  sessions,
  showArchived,
  onToggleArchived,
  onCreateSession,
  onRefresh,
  onNavigate,
}: {
  activeId?: string
  projects: WorkspaceProject[]
  sessions: AiSessionRecord[]
  showArchived: boolean
  onToggleArchived: () => void
  onCreateSession: (projectId?: string) => Promise<void>
  onRefresh: () => void
  onNavigate?: () => void
}) {
  const navigate = useNavigate()
  const [search, setSearch] = useState('')
  const [creating, setCreating] = useState(false)
  const [collapsed, setCollapsed] = useState<string[]>(readCollapsed)
  const [dropTarget, setDropTarget] = useState<string | 'loose' | null>(null)
  const [renaming, setRenaming] = useState<AiSessionRecord | null>(null)
  const [renameVal, setRenameVal] = useState('')
  const [deleting, setDeleting] = useState<AiSessionRecord | null>(null)
  const [newProjectModal, setNewProjectModal] = useState<{ open: boolean; moveSessionId?: string }>({ open: false })
  const [newProjectName, setNewProjectName] = useState('')
  const [deletingProject, setDeletingProject] = useState<WorkspaceProject | null>(null)

  const persistCollapsed = (next: string[]) => {
    writeCollapsed(next)
    return next
  }

  const toggleProject = (id: string, open: boolean) =>
    setCollapsed((cur) => persistCollapsed(open ? cur.filter((x) => x !== id) : [...new Set([...cur, id])]))

  const handleCreate = async (projectId?: string) => {
    setCreating(true)
    try {
      await onCreateSession(projectId)
      if (projectId) setCollapsed((cur) => persistCollapsed(cur.filter((x) => x !== projectId)))
      onNavigate?.()
    } finally {
      setCreating(false)
    }
  }

  const moveSession = async (sessionId: string, projectId: string | null) => {
    try {
      await aiApi.patchSession(sessionId, { project_id: projectId || '' })
      if (projectId) setCollapsed((cur) => persistCollapsed(cur.filter((x) => x !== projectId)))
      onRefresh()
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    return sessions.filter((s) => {
      if (showArchived ? !s.is_archived : s.is_archived) return false
      if (q && !(s.title || '').toLowerCase().includes(q)) return false
      return true
    })
  }, [sessions, showArchived, search])

  const searching = Boolean(search.trim())
  const projectIds = useMemo(() => new Set(projects.map((p) => p.id)), [projects])

  const grouped = useMemo(() => {
    const items = projects.map((project) => ({
      project,
      sessions: filtered.filter((s) => s.project_id === project.id),
    }))
    return searching ? items.filter((g) => g.sessions.length > 0) : items
  }, [projects, filtered, searching])

  const loose = useMemo(
    () => filtered.filter((s) => !s.project_id || !projectIds.has(s.project_id)),
    [filtered, projectIds],
  )

  const rowProps = {
    activeId,
    projects,
    onNavigate,
    onRename: (s: AiSessionRecord) => {
      setRenaming(s)
      setRenameVal(s.title)
    },
    onShare: async (s: AiSessionRecord) => {
      try {
        // 若该会话已开启分享，直接同步复制避免异步请求导致浏览器丢失用户手势激活
        if (s.share_token) {
          const fullUrl = `${window.location.origin}/share/ai/${encodeURIComponent(s.share_token)}`
          await copyTextToClipboard(fullUrl)
          toast.success('已复制免登录分享链接')
          return
        }
        const res = await aiApi.createShare(s.id, false)
        onRefresh()
        const fullUrl = `${window.location.origin}${res.share_path}`
        try {
          await copyTextToClipboard(fullUrl)
          toast.success('已复制免登录分享链接')
        } catch {
          toast.success('已开启分享，请点击会话顶部「分享」按钮复制链接')
        }
      } catch (e) {
        toast.error((e as Error).message || '生成分享链接失败')
      }
    },
    onArchive: async (s: AiSessionRecord, archived: boolean) => {
      try {
        await aiApi.patchSession(s.id, { is_archived: archived })
        onRefresh()
        if (activeId === s.id && archived) navigate('/agent')
      } catch (e) {
        toast.error((e as Error).message)
      }
    },
    onDelete: setDeleting,
    onMove: (s: AiSessionRecord, pid: string | null) => void moveSession(s.id, pid),
    onCreateProjectFor: (s: AiSessionRecord) => {
      setNewProjectName('')
      setNewProjectModal({ open: true, moveSessionId: s.id })
    },
  }

  return (
    <SidebarContent>
      <SidebarGroup>
        <SidebarGroupContent className="space-y-2">
          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索会话…"
              aria-label="搜索会话"
              className="h-8 pl-8 text-xs"
            />
          </div>
          <Button className="w-full min-w-0 justify-start" size="sm" disabled={creating} onClick={() => void handleCreate()}>
            <MessageSquarePlus data-icon="inline-start" />
            <span className="truncate">新建会话</span>
          </Button>
        </SidebarGroupContent>
      </SidebarGroup>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {showArchived ? (
          <SidebarGroup>
            <SidebarGroupLabel>已归档</SidebarGroupLabel>
            <SidebarGroupContent>
              <SidebarMenu>
                {filtered.length === 0 && (
                  <p className="px-2 py-1 text-xs text-muted-foreground">没有归档的会话</p>
                )}
                {filtered.map((s) => (
                  <SessionRow key={s.id} session={s} {...rowProps} />
                ))}
              </SidebarMenu>
            </SidebarGroupContent>
          </SidebarGroup>
        ) : (
          <>
            <SidebarGroup aria-label="会话分组">
              <SidebarGroupLabel>会话分组</SidebarGroupLabel>
              <SidebarGroupAction
                title="新建分组"
                aria-label="新建分组"
                onClick={() => {
                  setNewProjectName('')
                  setNewProjectModal({ open: true })
                }}
              >
                <FolderPlus />
              </SidebarGroupAction>
              <SidebarGroupContent>
                <SidebarMenu>
                  {grouped.length === 0 && (
                    <p className="px-2 py-1 text-xs text-muted-foreground">
                      {searching ? '没有匹配的分组会话' : '还没有会话分组'}
                    </p>
                  )}
                  {grouped.map(({ project, sessions: pSessions }) => {
                    const open = searching || !collapsed.includes(project.id)
                    const dropping = dropTarget === project.id
                    return (
                      <Collapsible key={project.id} open={open} onOpenChange={(v) => toggleProject(project.id, v)} asChild>
                        <SidebarMenuItem
                          data-dropping={dropping || undefined}
                          className="rounded-md data-[dropping]:bg-sidebar-accent data-[dropping]:ring-1 data-[dropping]:ring-primary"
                          onDragOver={(e: DragEvent) => {
                            if (!e.dataTransfer.types.includes(SESSION_DRAG_TYPE)) return
                            e.preventDefault()
                            e.dataTransfer.dropEffect = 'move'
                            setDropTarget(project.id)
                          }}
                          onDragLeave={() => setDropTarget((cur) => (cur === project.id ? null : cur))}
                          onDrop={(e: DragEvent) => {
                            e.preventDefault()
                            setDropTarget(null)
                            const sid = e.dataTransfer.getData(SESSION_DRAG_TYPE)
                            if (sid) void moveSession(sid, project.id)
                          }}
                        >
                          <div className="group/project-row relative">
                            <CollapsibleTrigger asChild>
                              <SidebarMenuButton tooltip={project.name} className="group-has-data-[sidebar=menu-action]/menu-item:pr-14">
                                <span className="relative size-4 shrink-0">
                                  {open ? (
                                    <FolderOpen className="absolute inset-0 group-hover/menu-button:hidden" />
                                  ) : (
                                    <Folder className="absolute inset-0 group-hover/menu-button:hidden" />
                                  )}
                                  <ChevronDown
                                    className={cn(
                                      'absolute inset-0 hidden text-muted-foreground group-hover/menu-button:block',
                                      !open && '-rotate-90',
                                    )}
                                  />
                                </span>
                                <span className="truncate">{project.name}</span>
                              </SidebarMenuButton>
                            </CollapsibleTrigger>
                            <DropdownMenu>
                              <DropdownMenuTrigger asChild>
                                <SidebarMenuAction className={cn(PROJECT_ROW_ACTION, 'right-7')} aria-label={`${project.name} 操作`}>
                                  <MoreHorizontal />
                                </SidebarMenuAction>
                              </DropdownMenuTrigger>
                              <DropdownMenuContent side="right" align="start">
                                <DropdownMenuItem variant="destructive" onSelect={() => setDeletingProject(project)}>
                                  <Trash2 />
                                  删除分组
                                </DropdownMenuItem>
                              </DropdownMenuContent>
                            </DropdownMenu>
                            <SidebarMenuAction
                              className={PROJECT_ROW_ACTION}
                              aria-label={`在 ${project.name} 中新建会话`}
                              disabled={creating}
                              onClick={() => void handleCreate(project.id)}
                            >
                              <Plus />
                            </SidebarMenuAction>
                          </div>
                          <CollapsibleContent>
                            <SidebarMenuSub>
                              {pSessions.length === 0 && (
                                <li className="px-2 py-1 text-xs text-muted-foreground">可把会话拖到这里</li>
                              )}
                              {pSessions.map((s) => (
                                <SessionRow key={s.id} session={s} {...rowProps} />
                              ))}
                            </SidebarMenuSub>
                          </CollapsibleContent>
                        </SidebarMenuItem>
                      </Collapsible>
                    )
                  })}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>

            <SidebarGroup
              aria-label="独立会话"
              data-dropping={dropTarget === 'loose' || undefined}
              className="rounded-md data-[dropping]:bg-sidebar-accent data-[dropping]:ring-1 data-[dropping]:ring-primary"
              onDragOver={(e: DragEvent) => {
                if (!e.dataTransfer.types.includes(SESSION_DRAG_TYPE)) return
                e.preventDefault()
                e.dataTransfer.dropEffect = 'move'
                setDropTarget('loose')
              }}
              onDragLeave={() => setDropTarget((cur) => (cur === 'loose' ? null : cur))}
              onDrop={(e: DragEvent) => {
                e.preventDefault()
                setDropTarget(null)
                const sid = e.dataTransfer.getData(SESSION_DRAG_TYPE)
                if (sid) void moveSession(sid, null)
              }}
            >
              <SidebarGroupLabel>独立会话</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu>
                  {loose.length === 0 && (
                    <p className="px-2 py-1 text-xs text-muted-foreground">
                      {searching ? '没有匹配会话' : '还没有会话'}
                    </p>
                  )}
                  {loose.map((s) => (
                    <SessionRow key={s.id} session={s} {...rowProps} />
                  ))}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          </>
        )}

        <div className="px-2 pb-2">
          <Button
            variant="ghost"
            size="xs"
            className="w-full justify-start text-muted-foreground"
            onClick={onToggleArchived}
          >
            <Archive data-icon="inline-start" />
            {showArchived ? '返回会话列表' : '查看已归档'}
          </Button>
        </div>
      </div>

      {/* 重命名会话弹窗 */}
      <Dialog open={Boolean(renaming)} onOpenChange={(o) => !o && setRenaming(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>重命名会话</DialogTitle>
            <DialogDescription className="sr-only">输入新的会话名称</DialogDescription>
          </DialogHeader>
          <form
            className="space-y-4"
            onSubmit={async (e) => {
              e.preventDefault()
              if (!renaming || !renameVal.trim()) return
              try {
                await aiApi.patchSession(renaming.id, { title: renameVal.trim() })
                setRenaming(null)
                onRefresh()
              } catch (err) {
                toast.error((err as Error).message)
              }
            }}
          >
            <Input autoFocus maxLength={200} value={renameVal} onChange={(e) => setRenameVal(e.target.value)} />
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setRenaming(null)}>
                取消
              </Button>
              <Button type="submit" disabled={!renameVal.trim()}>
                保存
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* 新建分组弹窗 */}
      <Dialog open={newProjectModal.open} onOpenChange={(o) => !o && setNewProjectModal({ open: false })}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>新建会话分组</DialogTitle>
            <DialogDescription className="sr-only">输入会话分组名称</DialogDescription>
          </DialogHeader>
          <form
            className="space-y-4"
            onSubmit={async (e) => {
              e.preventDefault()
              if (!newProjectName.trim()) return
              try {
                const created = await aiApi.createProject({ name: newProjectName.trim() })
                if (newProjectModal.moveSessionId) {
                  await aiApi.patchSession(newProjectModal.moveSessionId, { project_id: created.id })
                }
                setNewProjectModal({ open: false })
                onRefresh()
              } catch (err) {
                toast.error((err as Error).message)
              }
            }}
          >
            <Input
              autoFocus
              maxLength={100}
              placeholder="例如：夜间回归排查"
              value={newProjectName}
              onChange={(e) => setNewProjectName(e.target.value)}
            />
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setNewProjectModal({ open: false })}>
                取消
              </Button>
              <Button type="submit" disabled={!newProjectName.trim()}>
                创建
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* 删除会话确认 */}
      <AlertDialog open={Boolean(deleting)} onOpenChange={(o) => !o && setDeleting(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除会话</AlertDialogTitle>
            <AlertDialogDescription>确认删除“{deleting?.title}”？消息记录无法恢复。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <Button
              variant="destructive"
              onClick={async () => {
                if (!deleting) return
                try {
                  await aiApi.deleteSession(deleting.id)
                  clearSessionDraft(deleting.id)
                  const wasActive = activeId === deleting.id
                  setDeleting(null)
                  onRefresh()
                  if (wasActive) navigate('/agent')
                } catch (err) {
                  toast.error((err as Error).message)
                }
              }}
            >
              确认删除
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* 删除分组确认 */}
      <AlertDialog open={Boolean(deletingProject)} onOpenChange={(o) => !o && setDeletingProject(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除会话分组</AlertDialogTitle>
            <AlertDialogDescription>
              确认删除分组“{deletingProject?.name}”？其中的会话不会被删除，将移回独立会话。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <Button
              variant="destructive"
              onClick={async () => {
                if (!deletingProject) return
                try {
                  await aiApi.deleteProject(deletingProject.id)
                  setDeletingProject(null)
                  onRefresh()
                } catch (err) {
                  toast.error((err as Error).message)
                }
              }}
            >
              确认删除
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SidebarContent>
  )
}

export default function AiWorkspacePage() {
  const { sessionId } = useParams()
  const navigate = useNavigate()
  const qc = useQueryClient()
  const status = useAiStatus()

  const { open: railOpen, openMobile, setOpenMobile } = useSidebar()
  const [showArchived, setShowArchived] = useState(false)
  const [creating, setCreating] = useState(false)

  const bootstrapQ = useQuery({
    queryKey: ['ai-bootstrap'],
    queryFn: aiApi.bootstrap,
    enabled: status.enabled,
  })
  const archivedSessionsQ = useQuery({
    queryKey: ['ai-sessions-archived'],
    queryFn: () => aiApi.listSessions(true),
    enabled: status.enabled && showArchived,
  })

  const boot = bootstrapQ.data
  const sessions = showArchived ? archivedSessionsQ.data || boot?.sessions || [] : boot?.sessions || []
  const activeSessions = useMemo(() => (boot?.sessions || []).filter((s) => !s.is_archived), [boot?.sessions])

  useEffect(() => {
    if (sessionId) {
      try {
        localStorage.setItem(LAST_KEY, sessionId)
      } catch {
        // ignore
      }
    }
  }, [sessionId])

  useEffect(() => {
    if (sessionId || bootstrapQ.isPending || !activeSessions.length) return
    let remembered: string | null = null
    try {
      remembered = localStorage.getItem(LAST_KEY)
    } catch {
      // ignore
    }
    const target = activeSessions.find((s) => s.id === remembered) ?? activeSessions[0]
    if (target) navigate(`/agent/${target.id}`, { replace: true })
  }, [sessionId, bootstrapQ.isPending, activeSessions, navigate])

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
    if (showArchived) void qc.invalidateQueries({ queryKey: ['ai-sessions-archived'] })
  }

  const createNewSession = async (projectId?: string) => {
    if (creating) return
    // 已有空会话时不允许再新增空会话，直接跳到已有的空会话
    const existingEmpty =
      activeSessions.find(
        (s) => s.message_count === 0 && (projectId ? s.project_id === projectId : !s.project_id),
      ) ?? (!projectId ? activeSessions.find((s) => s.message_count === 0) : undefined)
    if (existingEmpty) {
      if (existingEmpty.id === sessionId) {
        toast.info('当前已是空白会话')
      } else {
        navigate(`/agent/${existingEmpty.id}`)
        toast.info('已跳转到现有的空白会话')
      }
      return
    }

    setCreating(true)
    try {
      const created = await aiApi.createSession({
        title: '新对话',
        project_id: projectId,
        model_id: boot?.prefs.preferred_model_id || boot?.agent.default_model_id || undefined,
        thinking_level: boot?.agent.thinking_level || 'medium',
        permission_mode: boot?.agent.default_permission_mode || 'request_review',
      })
      qc.setQueryData(['ai-bootstrap'], (prev: typeof boot) =>
        prev ? { ...prev, sessions: [created, ...prev.sessions.filter((s) => s.id !== created.id)] } : prev,
      )
      refresh()
      navigate(`/agent/${created.id}`)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setCreating(false)
    }
  }

  if (!status.loading && !status.enabled) {
    return (
      <Empty className="h-full border-0">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <AiMarkIcon />
          </EmptyMedia>
          <EmptyTitle>智测功能暂未启用</EmptyTitle>
          <EmptyDescription>请联系管理员启动 testx-ai Sidecar 并配置 TESTX_AI_URL。</EmptyDescription>
        </EmptyHeader>
        <Link className="text-sm text-primary underline" to="/workbench">
          返回工作台
        </Link>
      </Empty>
    )
  }

  return (
    <div className="flex h-full min-h-0 overflow-hidden" data-testid="agent-workspace">
      <aside
        aria-label="智测会话导航"
        data-testid="agent-session-rail"
        data-collapsed={!railOpen}
        style={railOpen ? { width: '15rem' } : undefined}
        className="tx-secondary-panel hidden h-full shrink-0 flex-col overflow-hidden md:flex"
      >
        <AgentSessionsRail
          activeId={sessionId}
          projects={boot?.projects || []}
          sessions={sessions}
          showArchived={showArchived}
          onToggleArchived={() => setShowArchived((v) => !v)}
          onCreateSession={createNewSession}
          onRefresh={refresh}
        />
      </aside>

      <Sheet open={openMobile} onOpenChange={setOpenMobile}>
        <SheetContent side="left" className="w-72 bg-[var(--secondary-bg)] p-0">
          <SheetHeader className="sr-only">
            <SheetTitle>智测会话导航</SheetTitle>
            <SheetDescription>会话列表与分组管理</SheetDescription>
          </SheetHeader>
          <div className="flex h-full flex-col">
            <AgentSessionsRail
              activeId={sessionId}
              projects={boot?.projects || []}
              sessions={sessions}
              showArchived={showArchived}
              onToggleArchived={() => setShowArchived((v) => !v)}
              onCreateSession={createNewSession}
              onRefresh={refresh}
              onNavigate={() => setOpenMobile(false)}
            />
          </div>
        </SheetContent>
      </Sheet>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <AiVersionNotice className="mx-4 mt-3" />
        <div className="min-h-0 flex-1 overflow-hidden">
          {sessionId ? (
            <ChatSurface
              key={sessionId}
              variant="full"
              sessionId={sessionId}
              sessions={activeSessions}
              agentName={boot?.agent.name || '小测'}
              models={boot?.models || []}
              skills={boot?.skills || { global: [], user: [] }}
              mcpServers={boot?.mcp_servers || { global: [], user: [] }}
              prefs={boot?.prefs}
              allowUserSkills={boot?.agent.allow_user_skills ?? true}
              allowUserMcp={boot?.agent.allow_user_mcp ?? true}
              defaultModelId={boot?.prefs.preferred_model_id || boot?.agent.default_model_id}
              defaultThinking={boot?.agent.thinking_level || 'medium'}
              defaultPermissionMode={boot?.agent.default_permission_mode || 'request_review'}
              onCreateNewSession={() => createNewSession()}
              onRefreshBootstrap={refresh}
            />
          ) : (
            <Empty className="h-full border-0">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <AiMarkIcon />
                </EmptyMedia>
                <EmptyTitle>开始一个新会话</EmptyTitle>
              </EmptyHeader>
              <EmptyContent>
                <Button onClick={() => void createNewSession()} disabled={creating}>
                  <MessageSquarePlus data-icon="inline-start" />
                  新建会话
                </Button>
              </EmptyContent>
            </Empty>
          )}
        </div>
      </div>
    </div>
  )
}
