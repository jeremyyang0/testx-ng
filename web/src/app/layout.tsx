import { Suspense, lazy, useEffect, useMemo, useRef, useState, type ComponentType } from 'react'
import { Link, Outlet, useLocation, useNavigate } from 'react-router-dom'
import {
  AlertTriangle,
  Blocks,
  BookOpen,
  BrainCircuit,
  CalendarClock,
  ChevronLeft,
  ClipboardList,
  FolderKanban,
  LayoutDashboard,
  LogIn,
  LogOut,
  Monitor,
  Moon,
  Package,
  PanelLeft,
  PlayCircle,
  ServerCog,
  Settings2,
  ShieldCheck,
  Sun,
  UserCog,
  Users,
} from 'lucide-react'
import { SidebarProvider, useSidebar } from '@/components/ui/sidebar'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import { ProfileDialog } from '@/features/account/profile-dialog'
import { AlertsBell } from '@/features/alerts/alerts-bell'
import { CompanionDock } from '@/features/ai/companion-dock'
import { WorkspaceShellProvider, isAgentPath } from '@/features/ai/dock-context'
import { PagePet } from '@/features/ai/page-pet'
import { useAiStatus } from '@/features/ai/status'
import { ConsoleTabBar } from '@/features/machines/console-tab-bar'
import { ConsoleTabsProvider, useConsoleTabs } from '@/features/machines/console-tabs-context'
import { AiMarkIcon } from '@/shared/ai-icons'
import { useTheme } from './theme'
import { useAuth } from './auth'

const LazyMachineConsoleView = lazy(() =>
  import('@/features/machines/machine-console-page').then((m) => ({ default: m.MachineConsoleView })),
)
const LazyMachineTerminalView = lazy(() =>
  import('@/features/machines/machine-terminal-view').then((m) => ({ default: m.MachineTerminalView })),
)

type CategoryId = 'exec' | 'agent' | 'knowledge' | 'asset' | 'config'
type NavIcon = ComponentType<{ className?: string }>

interface SecondaryNavItem {
  id: string
  to: string
  permPath: string
  title: string
  icon: NavIcon
  requireAi?: boolean
}

interface PrimaryCategoryDef {
  id: CategoryId
  position: 'top' | 'bottom'
  shortLabel: string
  title: string
  icon: NavIcon
  dedicatedPanel?: boolean
  defaultPath?: string
  requireAi?: boolean
  disallowGuest?: boolean
  items: SecondaryNavItem[]
  quickViews?: {
    label: string
    items: SecondaryNavItem[]
  }
}

const PRIMARY_CATEGORIES: PrimaryCategoryDef[] = [
  {
    id: 'exec',
    position: 'top',
    shortLabel: '执行',
    title: '执行中心',
    icon: LayoutDashboard,
    items: [
      { id: 'workbench', to: '/workbench', permPath: '/workbench', title: '工作台', icon: LayoutDashboard },
      { id: 'execution', to: '/test/execution', permPath: '/test/execution', title: '任务执行', icon: ClipboardList },
      {
        id: 'templates',
        to: '/test/templates',
        permPath: '/test/templates',
        title: '任务模板',
        icon: CalendarClock,
      },
    ],
    quickViews: {
      label: '快捷视图',
      items: [
        {
          id: 'exec-running',
          to: '/test/execution?status=running',
          permPath: '/test/execution',
          title: '进行中任务',
          icon: PlayCircle,
        },
        {
          id: 'exec-failed',
          to: '/test/execution?failure_status=pending_handle',
          permPath: '/test/execution',
          title: '待处理失败',
          icon: AlertTriangle,
        },
      ],
    },
  },
  {
    id: 'agent',
    position: 'top',
    shortLabel: '智测',
    title: '智测对话',
    icon: AiMarkIcon,
    dedicatedPanel: true,
    defaultPath: '/agent',
    requireAi: true,
    disallowGuest: true,
    items: [],
  },
  {
    id: 'knowledge',
    position: 'top',
    shortLabel: '知识',
    title: '知识库',
    icon: BookOpen,
    dedicatedPanel: true,
    defaultPath: '/knowledge',
    requireAi: true,
    disallowGuest: true,
    items: [],
  },
  {
    id: 'asset',
    position: 'top',
    shortLabel: '资产',
    title: '资产与调度',
    icon: Monitor,
    items: [
      { id: 'machines', to: '/test/machines', permPath: '/test/machines', title: '测试机池', icon: Monitor },
      { id: 'framework', to: '/test/framework', permPath: '/test/framework', title: '框架管理', icon: Blocks },
      { id: 'projects', to: '/project/management', permPath: '/project/management', title: '项目管理', icon: FolderKanban },
    ],
  },
  {
    id: 'config',
    position: 'bottom',
    shortLabel: '配置',
    title: '平台配置',
    icon: Settings2,
    items: [
      { id: 'hci', to: '/system/hci-clusters', permPath: '/system/hci-clusters', title: '超融合集群', icon: ServerCog },
      { id: 'agent-releases', to: '/system/agent-releases', permPath: '/system/agent-releases', title: 'Agent 版本', icon: Package },
      { id: 'settings', to: '/system/settings', permPath: '/system/settings', title: '凭据与通知', icon: Settings2 },
      { id: 'ai-config', to: '/system/ai-config', permPath: '/system/ai-config', title: 'AI 配置', icon: BrainCircuit, requireAi: true },
      { id: 'users', to: '/system/users', permPath: '/system/users', title: '用户管理', icon: Users },
      { id: 'roles', to: '/system/roles', permPath: '/system/roles', title: '角色与权限', icon: ShieldCheck },
    ],
  },
]

const TITLES: Record<string, string> = {
  '/workbench': '工作台',
  '/agent': '智测对话',
  '/knowledge': '知识库',
  '/test/execution': '任务执行',
  '/test/templates': '任务模板',
  '/test/machines': '测试机池',
  '/test/framework': '框架管理',
  '/project/management': '项目管理',
  '/system/hci-clusters': '超融合集群',
  '/system/agent-releases': 'Agent 版本',
  '/system/settings': '凭据与通知',
  '/system/ai-config': 'AI 配置',
  '/system/users': '用户管理',
  '/system/roles': '角色与权限',
}

const SECONDARY_OPEN_KEY = 'testx:secondary-nav-open'

function readInitialSecondaryOpen(): boolean {
  try {
    const raw = localStorage.getItem(SECONDARY_OPEN_KEY)
    if (raw === '0' || raw === 'false') return false
  } catch {
    // ignore
  }
  return true
}

export function isKnowledgePath(pathname: string): boolean {
  return pathname === '/knowledge' || pathname.startsWith('/knowledge/')
}

function resolveCategoryId(pathname: string): CategoryId {
  if (isAgentPath(pathname)) return 'agent'
  if (isKnowledgePath(pathname)) return 'knowledge'
  if (
    pathname.startsWith('/test/machines') ||
    pathname.startsWith('/test/framework') ||
    pathname.startsWith('/project/')
  ) {
    return 'asset'
  }
  if (pathname.startsWith('/system/')) return 'config'
  return 'exec'
}

function resolvePageTitle(pathname: string, search: string): string {
  if (pathname.startsWith('/test/execution/')) return '任务执行详情'
  if (pathname === '/test/execution') {
    const params = new URLSearchParams(search)
    if (params.get('status') === 'running') return '进行中任务'
    if (params.get('failure_status') === 'pending_handle') return '待处理失败'
    return '任务执行'
  }
  if (pathname.startsWith('/agent/')) return '智测对话'
  return TITLES[pathname] || 'TestX NG'
}

function isSubItemActive(item: SecondaryNavItem, pathname: string, search: string): boolean {
  const params = new URLSearchParams(search)
  const status = params.get('status')
  const failureStatus = params.get('failure_status')

  if (item.id === 'exec-running') {
    return pathname === '/test/execution' && status === 'running'
  }
  if (item.id === 'exec-failed') {
    return pathname === '/test/execution' && failureStatus === 'pending_handle'
  }
  if (item.id === 'execution') {
    return (
      (pathname === '/test/execution' &&
        status !== 'running' &&
        failureStatus !== 'pending_handle') ||
      pathname.startsWith('/test/execution/')
    )
  }
  return pathname === item.permPath || pathname.startsWith(item.permPath + '/')
}

function SecondaryNavContent({
  category,
  pathname,
  search,
  roleBadge,
  onNavigate,
  onCollapse,
  showCollapse,
}: {
  category: PrimaryCategoryDef
  pathname: string
  search: string
  roleBadge: string
  onNavigate?: () => void
  onCollapse?: () => void
  showCollapse?: boolean
}) {
  return (
    <div className="flex h-full flex-col overflow-hidden">
      <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-sidebar-border px-3.5">
        <span className="truncate text-sm font-semibold tracking-tight text-foreground">{category.title}</span>
        {showCollapse && onCollapse && (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={onCollapse}
            aria-label="收起功能栏"
            title="收起功能栏"
          >
            <ChevronLeft className="size-4" />
          </Button>
        )}
      </div>

      <nav className="flex-1 space-y-1 overflow-y-auto p-2" aria-label={`${category.title}功能列表`}>
        <div className="space-y-0.5">
          {category.items.map((item) => {
            const Icon = item.icon
            const active = isSubItemActive(item, pathname, search)
            return (
              <Link
                key={item.id}
                to={item.to}
                data-active={active}
                data-testid={`secondary-nav-${item.id}`}
                onClick={onNavigate}
                className={cn(
                  'tx-sub-item flex h-9 items-center gap-2.5 rounded-lg px-2.5 text-[13px]',
                  active
                    ? 'text-foreground'
                    : 'text-muted-foreground hover:bg-sidebar-accent/70 hover:text-foreground',
                )}
              >
                <Icon className={cn('size-4 shrink-0', active ? 'text-foreground' : 'text-muted-foreground')} />
                <span className="truncate">{item.title}</span>
              </Link>
            )
          })}
        </div>

        {category.quickViews && category.quickViews.items.length > 0 && (
          <div className="mt-3 border-t border-sidebar-border pt-2.5">
            <div className="px-2.5 pb-1 text-[11px] font-medium text-muted-foreground/85">
              {category.quickViews.label}
            </div>
            <div className="space-y-0.5">
              {category.quickViews.items.map((item) => {
                const Icon = item.icon
                const active = isSubItemActive(item, pathname, search)
                return (
                  <Link
                    key={item.id}
                    to={item.to}
                    data-active={active}
                    data-testid={`secondary-nav-${item.id}`}
                    onClick={onNavigate}
                    className={cn(
                      'tx-sub-item flex h-8 items-center gap-2.5 rounded-lg px-2.5 text-xs',
                      active
                        ? 'text-foreground'
                        : 'text-muted-foreground hover:bg-sidebar-accent/70 hover:text-foreground',
                    )}
                  >
                    <Icon className={cn('size-3.5 shrink-0', active ? 'text-foreground' : 'text-muted-foreground')} />
                    <span className="truncate">{item.title}</span>
                  </Link>
                )
              })}
            </div>
          </div>
        )}
      </nav>

      <div className="flex shrink-0 items-center justify-between gap-2 border-t border-sidebar-border px-3.5 py-2 text-[11px] text-muted-foreground">
        <span className="truncate font-medium">TestX NG</span>
        <Badge variant="secondary" className="h-4 px-1.5 text-[10px] font-normal">
          {roleBadge}
        </Badge>
      </div>
    </div>
  )
}

function ShellInner() {
  const location = useLocation()
  const navigate = useNavigate()
  const { resolved, setTheme } = useTheme()
  const { me, hasToken, canMenu, logout } = useAuth()
  const aiStatus = useAiStatus()
  const { open, setOpen, openMobile, setOpenMobile, toggleSidebar, isMobile } = useSidebar()
  const {
    tabs: consoleTabs,
    activeTabId,
    openTab: openConsoleTab,
    openTerminalTab,
    activateTab,
    closeTab,
    updateTabMeta,
  } = useConsoleTabs()
  const [profileOpen, setProfileOpen] = useState(false)
  const lastPathByCategoryRef = useRef<Partial<Record<CategoryId, string>>>({})
  const prevRouteRef = useRef<string>(`${location.pathname}${location.search}`)

  const agentMode = isAgentPath(location.pathname)
  const knowledgeMode = isKnowledgePath(location.pathname)
  const fullBleedMode = agentMode || knowledgeMode

  const activeCategoryId = resolveCategoryId(location.pathname)
  const pageTitle = resolvePageTitle(location.pathname, location.search)

  // 支持 ?open_console=<code> 与 ?open_terminal=<code> 直达多标签控制台/终端；正常路由切换时自动切回业务工作区页签（后台保活已开连接）
  useEffect(() => {
    const params = new URLSearchParams(location.search)
    const openCode = params.get('open_console')?.trim()
    const openTermCode = params.get('open_terminal')?.trim()
    if (openCode || openTermCode) {
      if (openCode) {
        openConsoleTab({ machineCode: openCode })
        params.delete('open_console')
      }
      if (openTermCode) {
        openTerminalTab({ machineCode: openTermCode })
        params.delete('open_terminal')
      }
      const cleaned = params.toString()
      const nextUrl = `${location.pathname}${cleaned ? `?${cleaned}` : ''}`
      prevRouteRef.current = nextUrl
      navigate(nextUrl, { replace: true })
      return
    }
    const currentFull = `${location.pathname}${location.search}`
    lastPathByCategoryRef.current[activeCategoryId] = currentFull
    if (prevRouteRef.current !== currentFull) {
      prevRouteRef.current = currentFull
      activateTab(null)
    }
  }, [activeCategoryId, location.pathname, location.search, navigate, openConsoleTab, openTerminalTab, activateTab])

  const visibleCategories = useMemo<PrimaryCategoryDef[]>(() => {
    return PRIMARY_CATEGORIES.map((cat) => {
      if (cat.requireAi && !aiStatus.enabled) return null
      if (cat.disallowGuest && me.guest) return null
      if (cat.dedicatedPanel) return cat

      const items = cat.items.filter((item) => {
        if (item.requireAi && !aiStatus.enabled) return false
        return canMenu(item.permPath)
      })
      const quickItems = cat.quickViews
        ? cat.quickViews.items.filter((item) => {
            if (item.requireAi && !aiStatus.enabled) return false
            return canMenu(item.permPath)
          })
        : []

      if (items.length === 0) return null
      return {
        ...cat,
        items,
        quickViews:
          cat.quickViews && quickItems.length > 0
            ? { label: cat.quickViews.label, items: quickItems }
            : undefined,
      }
    }).filter((c): c is PrimaryCategoryDef => c !== null)
  }, [aiStatus.enabled, canMenu, me.guest])

  const topCategories = useMemo(
    () => visibleCategories.filter((c) => c.position === 'top'),
    [visibleCategories],
  )
  const bottomCategories = useMemo(
    () => visibleCategories.filter((c) => c.position === 'bottom'),
    [visibleCategories],
  )

  const activeCategory = useMemo(
    () => visibleCategories.find((c) => c.id === activeCategoryId) ?? visibleCategories[0],
    [visibleCategories, activeCategoryId],
  )

  const roleBadge = me.guest
    ? '游客只读'
    : me.is_superuser
      ? !me.auth_enabled && !hasToken
        ? '开放模式'
        : '超级管理员'
      : me.user?.roles?.[0]?.name || me.role || '成员'

  const userDisplayName = me.user?.display_name || me.username || '用户'
  const userInitial = Array.from(userDisplayName.trim())[0]?.toUpperCase() || 'U'
  const showCompanion = aiStatus.enabled && !me.guest && !agentMode

  const handleCategoryClick = (cat: PrimaryCategoryDef) => {
    activateTab(null)
    if (cat.id === activeCategoryId) {
      if (isMobile) {
        if (!cat.dedicatedPanel) setOpenMobile(!openMobile)
      } else if (!open) {
        setOpen(true)
      }
      return
    }
    if (!isMobile && !open) {
      setOpen(true)
    }
    const remembered = lastPathByCategoryRef.current[cat.id]
    const fallback = cat.defaultPath || cat.items[0]?.to || '/workbench'
    navigate(remembered || fallback)
  }

  const renderRailButton = (cat: PrimaryCategoryDef) => {
    const Icon = cat.icon
    const active = cat.id === activeCategoryId
    return (
      <Tooltip key={cat.id}>
        <TooltipTrigger asChild>
          <button
            type="button"
            data-active={active}
            data-testid={`primary-rail-${cat.id}`}
            onClick={() => handleCategoryClick(cat)}
            className={cn(
              'tx-rail-item flex w-full flex-col items-center justify-center gap-1 rounded-xl px-1 py-2 text-xs',
              active
                ? 'font-medium text-foreground'
                : 'text-muted-foreground hover:bg-black/[0.045] hover:text-foreground dark:hover:bg-white/[0.06]',
            )}
          >
            <Icon className="size-[19px] shrink-0" />
            <span className="leading-none text-[11px]">{cat.shortLabel}</span>
          </button>
        </TooltipTrigger>
        <TooltipContent side="right" sideOffset={8}>
          {cat.title}
        </TooltipContent>
      </Tooltip>
    )
  }

  return (
    <>
      {/* 1. 最左侧大分类窄栏（Primary Rail） */}
      <aside
        data-testid="primary-nav-rail"
        aria-label="一级分类导航"
        className="tx-primary-rail z-20 flex h-full flex-col items-center py-2.5 select-none"
      >
        <Tooltip>
          <TooltipTrigger asChild>
            <Link
              to="/workbench"
              onClick={() => activateTab(null)}
              aria-label="TestX NG 工作台"
              className="mb-3 flex size-9 shrink-0 items-center justify-center rounded-xl bg-primary text-xs font-semibold tracking-tight text-primary-foreground shadow-xs transition-opacity hover:opacity-90"
            >
              TX
            </Link>
          </TooltipTrigger>
          <TooltipContent side="right" sideOffset={8}>
            TestX NG · 智能测试平台
          </TooltipContent>
        </Tooltip>

        {/* 上方核心业务大类 */}
        <nav className="flex w-full flex-1 flex-col items-center gap-1 overflow-y-auto px-1.5" aria-label="业务大类">
          {topCategories.map(renderRailButton)}
        </nav>

        {/* 下方配置大类 + 告警/主题/账户/折叠 */}
        <div className="mt-2 flex w-full shrink-0 flex-col items-center gap-1.5 px-1.5">
          {bottomCategories.length > 0 && (
            <div className="flex w-full flex-col items-center gap-1 pb-1" data-testid="primary-rail-bottom-categories">
              {bottomCategories.map(renderRailButton)}
            </div>
          )}

          <div className="my-0.5 w-8 border-t border-sidebar-border" />

          {me.guest && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className="size-9 rounded-xl text-muted-foreground hover:bg-black/[0.045] hover:text-foreground dark:hover:bg-white/[0.06]"
                  onClick={() => navigate('/login')}
                  aria-label="登录账号"
                >
                  <LogIn className="size-4" />
                </Button>
              </TooltipTrigger>
              <TooltipContent side="right" sideOffset={8}>
                登录账号
              </TooltipContent>
            </Tooltip>
          )}

          <AlertsBell
            side="right"
            align="end"
            triggerClassName="size-9 rounded-xl text-muted-foreground hover:bg-black/[0.045] hover:text-foreground dark:hover:bg-white/[0.06]"
          />

          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-9 rounded-xl text-muted-foreground hover:bg-black/[0.045] hover:text-foreground dark:hover:bg-white/[0.06]"
                onClick={() => setTheme(resolved === 'dark' ? 'light' : 'dark')}
                aria-label="切换明暗主题"
              >
                {resolved === 'dark' ? <Sun className="size-4" /> : <Moon className="size-4" />}
              </Button>
            </TooltipTrigger>
            <TooltipContent side="right" sideOffset={8}>
              切换为{resolved === 'dark' ? '浅色主题' : '深色主题'}
            </TooltipContent>
          </Tooltip>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                data-testid="rail-user-menu"
                title={`${userDisplayName}（${roleBadge}）`}
                aria-label="账号与设置"
                className="flex size-8 items-center justify-center rounded-full border border-border bg-card text-xs font-semibold text-foreground shadow-2xs transition-colors hover:bg-accent"
              >
                {userInitial}
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" side="right" sideOffset={10} className="w-56">
              <DropdownMenuLabel className="flex items-center justify-between gap-2 text-xs font-normal">
                <span className="truncate font-medium text-foreground">
                  {me.guest ? '游客只读视图' : userDisplayName}
                </span>
                <Badge variant="secondary" className="shrink-0 text-[10px]">
                  {roleBadge}
                </Badge>
              </DropdownMenuLabel>
              <DropdownMenuSeparator />
              {!me.guest && (
                <DropdownMenuItem onClick={() => setProfileOpen(true)}>
                  <UserCog className="mr-2 size-4" />
                  个人资料与密码
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onClick={() => setTheme(resolved === 'dark' ? 'light' : 'dark')}>
                {resolved === 'dark' ? <Sun className="mr-2 size-4" /> : <Moon className="mr-2 size-4" />}
                切换为{resolved === 'dark' ? '浅色主题' : '深色主题'}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => navigate('/login')}>
                <LogIn className="mr-2 size-4" />
                {me.guest ? '登录账号' : '切换账号'}
              </DropdownMenuItem>
              {!me.guest && (me.auth_enabled || hasToken) && (
                <DropdownMenuItem
                  onClick={async () => {
                    await logout()
                    if (me.auth_enabled && !me.guest_read_enabled) {
                      navigate('/login')
                    }
                  }}
                >
                  <LogOut className="mr-2 size-4" />
                  退出登录
                </DropdownMenuItem>
              )}
            </DropdownMenuContent>
          </DropdownMenu>

          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                data-testid="toggle-secondary-sidebar"
                className="size-9 rounded-xl text-muted-foreground hover:bg-black/[0.045] hover:text-foreground dark:hover:bg-white/[0.06]"
                onClick={toggleSidebar}
                aria-label={open ? '收起左侧功能栏' : '展开左侧功能栏'}
              >
                <PanelLeft className="size-4" />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="right" sideOffset={8}>
              {open ? '收起左侧功能栏 (Ctrl+B)' : '展开左侧功能栏 (Ctrl+B)'}
            </TooltipContent>
          </Tooltip>
        </div>
      </aside>

      {/* 2. 左侧二级功能面板（普通分类在此渲染；智测与知识库由页面自身左侧栏直接承接，杜绝三层侧栏） */}
      {activeCategory && !activeCategory.dedicatedPanel && (
        <>
          <aside
            data-testid="secondary-nav-panel"
            data-collapsed={!open}
            aria-label={activeCategory.title}
            className="tx-secondary-panel hidden h-full flex-col overflow-hidden md:flex"
          >
            <SecondaryNavContent
              category={activeCategory}
              pathname={location.pathname}
              search={location.search}
              roleBadge={roleBadge}
              showCollapse
              onNavigate={() => activateTab(null)}
              onCollapse={() => setOpen(false)}
            />
          </aside>

          <Sheet open={openMobile} onOpenChange={setOpenMobile}>
            <SheetContent side="left" className="w-64 bg-[var(--secondary-bg)] p-0">
              <SheetHeader className="sr-only">
                <SheetTitle>{activeCategory.title}</SheetTitle>
                <SheetDescription>分类下的功能页面导航</SheetDescription>
              </SheetHeader>
              <SecondaryNavContent
                category={activeCategory}
                pathname={location.pathname}
                search={location.search}
                roleBadge={roleBadge}
                onNavigate={() => {
                  activateTab(null)
                  setOpenMobile(false)
                }}
              />
            </SheetContent>
          </Sheet>
        </>
      )}

      {/* 3. 中间功能页面主区 + 顶部多机器控制台 Tab 栏 + 可选右侧伴随智测面板 */}
      <div className="tx-workspace-row">
        <div className="app-body">
          <ConsoleTabBar workspaceTitle={pageTitle} />

          <main
            id="main-content"
            className={cn(
              fullBleedMode ? 'app-content !overflow-hidden' : 'app-content p-5 md:p-6',
              activeTabId && 'hidden',
            )}
          >
            <Outlet />
          </main>

          {consoleTabs.map((tab) => {
            const isTabActive = activeTabId === tab.id
            const isTerminal = tab.kind === 'terminal'
            return (
              <div
                key={tab.id}
                data-testid={
                  isTerminal
                    ? `terminal-pane-${tab.machineCode}-${tab.terminalIndex ?? 1}`
                    : `console-pane-${tab.machineCode}`
                }
                className={cn(
                  'min-h-0 flex-1 flex-col overflow-hidden',
                  isTabActive ? 'flex' : 'hidden',
                )}
              >
                <Suspense
                  fallback={
                    <div className="flex h-full items-center justify-center bg-zinc-950 text-xs text-zinc-400">
                      {isTerminal ? '正在加载交互式远程终端…' : '正在加载远程控制台…'}
                    </div>
                  }
                >
                  {isTerminal ? (
                    <LazyMachineTerminalView
                      machineCode={tab.machineCode}
                      machineLabel={tab.label}
                      osType={tab.osType}
                      initialShell={tab.initialShell}
                      initialCwd={tab.initialCwd}
                      active={isTabActive}
                      onStatusChange={(meta) => updateTabMeta(tab.id, meta)}
                      onOpenNewTerminal={() =>
                        openTerminalTab({
                          machineCode: tab.machineCode,
                          label: tab.label,
                          osType: tab.osType,
                          shell: tab.shell || tab.initialShell,
                          forceNew: true,
                        })
                      }
                      onClose={() => closeTab(tab.id)}
                    />
                  ) : (
                    <LazyMachineConsoleView
                      machineCode={tab.machineCode}
                      embedded
                      active={isTabActive}
                      onStatusChange={(meta) => updateTabMeta(tab.id, meta)}
                      onClose={() => closeTab(tab.id)}
                    />
                  )}
                </Suspense>
              </div>
            )
          })}
        </div>

        <CompanionDock enabled={showCompanion} />
      </div>

      <PagePet visible={showCompanion && !activeTabId} />
      <ProfileDialog open={profileOpen} onOpenChange={setProfileOpen} />
    </>
  )
}

function UnifiedShell() {
  const [secondaryOpen, setSecondaryOpen] = useState(readInitialSecondaryOpen)

  const handleOpenChange = (next: boolean) => {
    setSecondaryOpen(next)
    try {
      localStorage.setItem(SECONDARY_OPEN_KEY, next ? '1' : '0')
    } catch {
      // ignore
    }
  }

  return (
    <SidebarProvider open={secondaryOpen} onOpenChange={handleOpenChange} className="app-layout">
      <ShellInner />
    </SidebarProvider>
  )
}

export function AppLayout() {
  return (
    <WorkspaceShellProvider>
      <ConsoleTabsProvider>
        <UnifiedShell />
      </ConsoleTabsProvider>
    </WorkspaceShellProvider>
  )
}
