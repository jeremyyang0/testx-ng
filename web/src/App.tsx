import type { ReactNode } from 'react'
import { Navigate, Route, Routes, useLocation, useNavigate } from 'react-router-dom'
import { ShieldOff } from 'lucide-react'
import { useAuth } from '@/app/auth'
import { AppLayout } from '@/app/layout'
import { Button } from '@/components/ui/button'
import LoginPage from '@/features/account/login-page'
import DashboardPage from '@/features/dashboard/page'
import ExecutionListPage from '@/features/execution/page'
import ExecutionDetailPage from '@/features/execution/detail'
import TemplatesPage from '@/features/templates/page'
import MachinesPage from '@/features/machines/page'
import MachineConsolePage from '@/features/machines/machine-console-page'
import FrameworksPage from '@/features/frameworks/page'
import ProjectsPage from '@/features/projects/page'
import HciClustersPage from '@/features/system/hci-clusters-page'
import AgentReleasesPage from '@/features/system/agent-releases-page'
import SettingsPage from '@/features/system/settings-page'
import UsersPage from '@/features/system/users-page'
import RolesPage from '@/features/system/roles-page'

function RequireMenu({ path, children }: { path: string; children: ReactNode }) {
  const { canMenu, me } = useAuth()
  const navigate = useNavigate()
  if (canMenu(path)) return <>{children}</>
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

  if (location.pathname === '/login') {
    return <LoginPage />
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
      <Route path="/test/machines/:machineCode/console" element={<MachineConsolePage />} />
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
