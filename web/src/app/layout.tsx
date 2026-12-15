import { useMemo, useState } from 'react'
import { Link, Outlet, useLocation, useNavigate } from 'react-router-dom'
import {
  Blocks,
  ClipboardList,
  FileClock,
  FolderKanban,
  LayoutDashboard,
  LogIn,
  LogOut,
  Monitor,
  Moon,
  Package,
  ServerCog,
  Settings2,
  ShieldCheck,
  Sun,
  UserCog,
  UserRound,
  Users,
} from 'lucide-react'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarRail,
  SidebarTrigger,
} from '@/components/ui/sidebar'
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbList,
  BreadcrumbPage,
} from '@/components/ui/breadcrumb'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Separator } from '@/components/ui/separator'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { ProfileDialog } from '@/features/account/profile-dialog'
import { AlertsBell } from '@/features/alerts/alerts-bell'
import { useTheme } from './theme'
import { useAuth } from './auth'

const NAV_GROUPS = [
  {
    label: '执行中心',
    items: [
      { path: '/workbench', title: '工作台', icon: LayoutDashboard },
      { path: '/test/execution', title: '任务执行', icon: ClipboardList },
      { path: '/test/templates', title: '任务模板', icon: FileClock },
    ],
  },
  {
    label: '资产与调度',
    items: [
      { path: '/test/machines', title: '测试机池', icon: Monitor },
      { path: '/test/framework', title: '框架管理', icon: Blocks },
      { path: '/project/management', title: '项目管理', icon: FolderKanban },
    ],
  },
  {
    label: '平台配置',
    items: [
      { path: '/system/hci-clusters', title: '超融合集群', icon: ServerCog },
      { path: '/system/agent-releases', title: 'Agent 版本', icon: Package },
      { path: '/system/settings', title: '凭据与通知', icon: Settings2 },
      { path: '/system/users', title: '用户管理', icon: Users },
      { path: '/system/roles', title: '角色与权限', icon: ShieldCheck },
    ],
  },
]

const TITLES: Record<string, string> = {
  '/workbench': '工作台',
  '/test/execution': '任务执行',
  '/test/templates': '任务模板',
  '/test/machines': '测试机池',
  '/test/framework': '框架管理',
  '/project/management': '项目管理',
  '/system/hci-clusters': '超融合集群',
  '/system/agent-releases': 'Agent 版本',
  '/system/settings': '凭据与通知',
  '/system/users': '用户管理',
  '/system/roles': '角色与权限',
}

function resolvePageTitle(pathname: string): string {
  if (pathname.startsWith('/test/execution/')) return '任务执行详情'
  return TITLES[pathname] || 'TestX NG'
}

export function AppLayout() {
  const location = useLocation()
  const navigate = useNavigate()
  const { resolved, setTheme } = useTheme()
  const { me, hasToken, canMenu, logout } = useAuth()
  const [profileOpen, setProfileOpen] = useState(false)
  const title = resolvePageTitle(location.pathname)

  const visibleGroups = useMemo(
    () =>
      NAV_GROUPS.map((g) => ({
        ...g,
        items: g.items.filter((item) => canMenu(item.path)),
      })).filter((g) => g.items.length > 0),
    [canMenu],
  )

  const roleBadge = me.guest
    ? '游客只读'
    : me.is_superuser
      ? !me.auth_enabled && !hasToken
        ? '开放模式'
        : '超级管理员'
      : me.user?.roles?.[0]?.name || me.role || '成员'

  return (
    <SidebarProvider>
      <Sidebar collapsible="icon" variant="inset">
        <SidebarHeader className="px-3 py-3">
          <Link to="/workbench" className="flex items-center gap-2.5 overflow-hidden">
            <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary text-primary-foreground font-semibold text-sm">
              TX
            </div>
            <div className="flex min-w-0 flex-col group-data-[collapsible=icon]:hidden">
              <span className="truncate text-sm font-semibold tracking-tight">TestX NG</span>
              <span className="truncate text-[11px] text-muted-foreground">Open Run v1.3</span>
            </div>
          </Link>
        </SidebarHeader>

        <SidebarContent>
          {visibleGroups.map((group) => (
            <SidebarGroup key={group.label}>
              <SidebarGroupLabel>{group.label}</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu>
                  {group.items.map((item) => {
                    const Icon = item.icon
                    const active =
                      location.pathname === item.path ||
                      location.pathname.startsWith(item.path + '/')
                    return (
                      <SidebarMenuItem key={item.path}>
                        <SidebarMenuButton asChild isActive={active} tooltip={item.title}>
                          <Link to={item.path}>
                            <Icon />
                            <span>{item.title}</span>
                          </Link>
                        </SidebarMenuButton>
                      </SidebarMenuItem>
                    )
                  })}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          ))}
        </SidebarContent>

        <SidebarFooter className="border-t border-sidebar-border p-2">
          <div className="flex items-center justify-between gap-2 px-1 group-data-[collapsible=icon]:justify-center">
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="sm" className="h-8 w-full justify-start gap-2 px-2">
                  <UserRound className="size-4 shrink-0" />
                  <span className="truncate text-xs group-data-[collapsible=icon]:hidden">
                    {me.user?.display_name || me.username}
                  </span>
                  <Badge
                    variant="secondary"
                    className="ml-auto text-[10px] group-data-[collapsible=icon]:hidden"
                  >
                    {roleBadge}
                  </Badge>
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" side="top" className="w-52">
                <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
                  {me.guest ? '当前为游客只读视图' : `当前用户：${me.username}`}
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
          </div>
        </SidebarFooter>
        <SidebarRail />
      </Sidebar>

      <SidebarInset>
        <header className="sticky top-0 z-20 flex h-14 shrink-0 items-center gap-2 border-b bg-background/85 px-4 backdrop-blur">
          <SidebarTrigger className="-ml-1" />
          <Separator orientation="vertical" className="mr-2 h-4" />
          <Breadcrumb>
            <BreadcrumbList>
              <BreadcrumbItem>
                <BreadcrumbPage className="font-medium">{title}</BreadcrumbPage>
              </BreadcrumbItem>
            </BreadcrumbList>
          </Breadcrumb>
          <div className="ml-auto flex items-center gap-2">
            <AlertsBell />
            {me.guest && (
              <Button size="sm" variant="outline" onClick={() => navigate('/login')}>
                <LogIn className="mr-1.5 size-3.5" /> 登录
              </Button>
            )}
            <Button
              variant="ghost"
              size="icon"
              className="size-8"
              onClick={() => setTheme(resolved === 'dark' ? 'light' : 'dark')}
              aria-label="切换明暗主题"
            >
              {resolved === 'dark' ? <Sun className="size-4" /> : <Moon className="size-4" />}
            </Button>
          </div>
        </header>

        <main className="flex-1 p-5 md:p-6">
          <Outlet />
        </main>
      </SidebarInset>

      <ProfileDialog open={profileOpen} onOpenChange={setProfileOpen} />
    </SidebarProvider>
  )
}
