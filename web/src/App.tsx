import { Suspense, lazy, type ReactNode } from 'react'
import { Navigate, Route, Routes, useLocation, useNavigate } from 'react-router-dom'
import { ShieldOff } from 'lucide-react'
import { useAuth } from '@/app/auth'
import { AppLayout } from '@/app/layout'
import { Button } from '@/components/ui/button'

const LoginPage = lazy(() => import('@/features/account/login-page'))
const DashboardPage = lazy(() => import('@/features/dashboard/page'))
const ExecutionListPage = lazy(() => import('@/features/execution/page'))
const ExecutionDetailPage = lazy(() => import('@/features/execution/detail'))
const TemplatesPage = lazy(() => import('@/features/templates/page'))
const MachinesPage = lazy(() => import('@/features/machines/page'))
const MachineConsolePage = lazy(() => import('@/features/machines/machine-console-page'))
const FrameworksPage = lazy(() => import('@/features/frameworks/page'))
const ProjectsPage = lazy(() => import('@/features/projects/page'))
const HciClustersPage = lazy(() => import('@/features/system/hci-clusters-page'))
const AgentReleasesPage = lazy(() => import('@/features/system/agent-releases-page'))
const SettingsPage = lazy(() => import('@/features/system/settings-page'))
const AiConfigPage = lazy(() => import('@/features/system/ai-config-page'))
const AiWorkspacePage = lazy(() => import('@/features/ai/workspace-page'))
const SharedAiSessionPage = lazy(() => import('@/features/ai/shared-session-page'))
const KnowledgePage = lazy(() => import('@/features/knowledge/page'))
const UsersPage = lazy(() => import('@/features/system/users-page'))
const RolesPage = lazy(() => import('@/features/system/roles-page'))

function RouteFallback() {
  return <div className="py-12 text-center text-sm text-muted-foreground">正在加载页面...</div>
}

function RequireMenu({ path, children }: { path: string; children: ReactNode }) {
  const { canMenu, me } = useAuth()
  const navigate = useNavigate()
  if (canMenu(path)) return <Suspense fallback={<RouteFallback />}>{children}</Suspense>
  return (
    <div className="mx-auto flex max-w-md flex-col items-center justify-center gap-3 py-24 text-center">
      <ShieldOff className="size-10 text-muted-foreground" />
      <h2 className="text-lg font-semibold">无权访问当前页面</h2>
      <div className="flex items-center gap-2">
        <Button variant="outline" onClick={() => navigate('/workbench')}>
          返回工作台
        </Button>
        {me.guest && <Button onClick={() => navigate('/login')}>登录账号</Button>}
      </div>
    </div>
  )
}

export default function App() {
  const { loading, me } = useAuth()
  const location = useLocation()

  if (location.pathname.startsWith('/share/ai/')) {
    return (
      <Routes>
        <Route
          path="/share/ai/:token"
          element={
            <Suspense fallback={<RouteFallback />}>
              <SharedAiSessionPage />
            </Suspense>
          }
        />
      </Routes>
    )
  }
  if (location.pathname === '/login') {
    return (
      <Suspense fallback={<RouteFallback />}>
        <LoginPage />
      </Suspense>
    )
  }
  if (loading) {
    return (
      <div className="flex min-h-screen items-center justify-center text-sm text-muted-foreground">
        正在加载 TestX NG...
      </div>
    )
  }
  if (me.auth_enabled && !me.authenticated && !me.guest_read_enabled) {
    return <Navigate to="/login" replace />
  }

  return (
    <Routes>
      {/* 独立全屏超融合远程控制台路由（不套侧边导航栏） */}
      <Route
        path="/test/machines/:machineCode/console"
        element={
          <Suspense fallback={<RouteFallback />}>
            <MachineConsolePage />
          </Suspense>
        }
      />
      <Route element={<AppLayout />}>
        <Route path="/" element={<Navigate to="/workbench" replace />} />
        <Route
          path="/workbench"
          element={
            <RequireMenu path="/workbench">
              <DashboardPage />
            </RequireMenu>
          }
        />
        <Route
          path="/agent"
          element={
            <Suspense fallback={<RouteFallback />}>
              <AiWorkspacePage />
            </Suspense>
          }
        />
        <Route
          path="/agent/:sessionId"
          element={
            <Suspense fallback={<RouteFallback />}>
              <AiWorkspacePage />
            </Suspense>
          }
        />
        <Route
          path="/knowledge"
          element={
            <Suspense fallback={<RouteFallback />}>
              <KnowledgePage />
            </Suspense>
          }
        />
        <Route
          path="/test/execution"
          element={
            <RequireMenu path="/test/execution">
              <ExecutionListPage />
            </RequireMenu>
          }
        />
        <Route
          path="/test/execution/:taskId"
          element={
            <RequireMenu path="/test/execution">
              <ExecutionDetailPage />
            </RequireMenu>
          }
        />
        <Route path="/test/failures" element={<Navigate to="/test/execution?failure_status=pending_handle" replace />} />
        <Route
          path="/test/templates"
          element={
            <RequireMenu path="/test/templates">
              <TemplatesPage />
            </RequireMenu>
          }
        />
        <Route
          path="/test/machines"
          element={
            <RequireMenu path="/test/machines">
              <MachinesPage />
            </RequireMenu>
          }
        />
        <Route
          path="/test/framework"
          element={
            <RequireMenu path="/test/framework">
              <FrameworksPage />
            </RequireMenu>
          }
        />
        <Route
          path="/project/management"
          element={
            <RequireMenu path="/project/management">
              <ProjectsPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/hci-clusters"
          element={
            <RequireMenu path="/system/hci-clusters">
              <HciClustersPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/agent-releases"
          element={
            <RequireMenu path="/system/agent-releases">
              <AgentReleasesPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/settings"
          element={
            <RequireMenu path="/system/settings">
              <SettingsPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/ai-config"
          element={
            <RequireMenu path="/system/ai-config">
              <AiConfigPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/users"
          element={
            <RequireMenu path="/system/users">
              <UsersPage />
            </RequireMenu>
          }
        />
        <Route
          path="/system/roles"
          element={
            <RequireMenu path="/system/roles">
              <RolesPage />
            </RequireMenu>
          }
        />
        {/* 兼容短路径别名 */}
        <Route path="/tasks" element={<Navigate to="/test/execution" replace />} />
        <Route path="/machines" element={<Navigate to="/test/machines" replace />} />
        <Route path="/frameworks" element={<Navigate to="/test/framework" replace />} />
        <Route path="/projects" element={<Navigate to="/project/management" replace />} />
        <Route path="*" element={<Navigate to="/workbench" replace />} />
      </Route>
    </Routes>
  )
}
