import { Navigate, Route, Routes, useLocation } from 'react-router-dom'
import { useAuth } from '@/app/auth'
import { AppLayout } from '@/app/layout'
import LoginPage from '@/features/account/login-page'
import DashboardPage from '@/features/dashboard/page'
import ExecutionListPage from '@/features/execution/page'
import ExecutionDetailPage from '@/features/execution/detail'
import FailuresPage from '@/features/failures/page'
import TemplatesPage from '@/features/templates/page'
import MachinesPage from '@/features/machines/page'
import FrameworksPage from '@/features/frameworks/page'
import ProjectsPage from '@/features/projects/page'
import SettingsPage from '@/features/system/settings-page'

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
  if (me.auth_enabled && !me.authenticated) {
    return <Navigate to="/login" replace />
  }

  return (
    <Routes>
      <Route element={<AppLayout />}>
        <Route path="/" element={<Navigate to="/workbench" replace />} />
        <Route path="/workbench" element={<DashboardPage />} />
        <Route path="/test/execution" element={<ExecutionListPage />} />
        <Route path="/test/execution/:taskId" element={<ExecutionDetailPage />} />
        <Route path="/test/failures" element={<FailuresPage />} />
        <Route path="/test/templates" element={<TemplatesPage />} />
        <Route path="/test/machines" element={<MachinesPage />} />
        <Route path="/test/framework" element={<FrameworksPage />} />
        <Route path="/project/management" element={<ProjectsPage />} />
        <Route path="/system/settings" element={<SettingsPage />} />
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
