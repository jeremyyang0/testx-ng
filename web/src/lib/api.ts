import {
  uploadMachineFileWithProgress,
  type MachineUploadResult,
  type UploadMachineFileOptions,
} from '@/features/machines/machine-file-upload'
import type {
  AgentFileList,
  AgentFileRoots,
  AgentRelease,
  AgentReleaseArtifact,
  AgentReleaseCatalog,
  Allocation,
  AnalyticsOverview,
  WorkbenchTimelineKind,
  WorkbenchTimelineResponse,
  WorkbenchTimelineWindow,
  AuthMe,
  BatchDeleteMachineResult,
  BatchEditMachineResult,
  CasePageResponse,
  CaseResult,
  CheckUpdatesResult,
  FailureAnalysis,
  FailureTriageItem,
  Framework,
  FrameworkParamDef,
  GitCredential,
  HCICapacitySnapshot,
  HCICloneLimits,
  HCICloneOperation,
  HCICluster,
  HCIPowerOperation,
  HCIProviderTypeOption,
  HCIReconcilePreview,
  HCIServerGroup,
  HCISyncResult,
  HCIVMItem,
  HCIVMSnapshot,
  HCIVmTemplate,
  LogBatch,
  LogPageResponse,
  Machine,
  MachineConsoleSession,
  MachineTerminalSession,
  ManagedUpgradeResult,
  NotificationWebhook,
  Project,
  ProjectBranchesResponse,
  RBACAPIRoute,
  RBACMenuItem,
  RBACRole,
  RBACRolePermissions,
  RBACUser,
  ShardMeta,
  SystemAlert,
  Task,
  TaskPageResponse,
  TaskTemplate,
} from './types'

const TOKEN_STORAGE_KEY = 'testx:access_token'

export function getAuthToken(): string {
  return localStorage.getItem(TOKEN_STORAGE_KEY) || ''
}

export function setAuthToken(token: string) {
  if (token) {
    localStorage.setItem(TOKEN_STORAGE_KEY, token)
  } else {
    localStorage.removeItem(TOKEN_STORAGE_KEY)
  }
}

export async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const token = getAuthToken()
  const headers = new Headers(init?.headers || {})
  if (token && !headers.has('Authorization')) {
    headers.set('Authorization', `Bearer ${token}`)
  }
  if (init?.body && !(init.body instanceof FormData) && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }
  const resp = await fetch(path, { ...init, headers })
  if (resp.status === 401 && path !== '/api/v1/auth/login') {
    setAuthToken('')
    if (window.location.pathname !== '/login' && !window.location.pathname.startsWith('/share/')) {
      window.location.href = '/login'
    }
    throw new Error('登录已失效，请重新登录')
  }
  if (!resp.ok) {
    let msg = `HTTP ${resp.status}`
    let fieldErrors: Record<string, string> | undefined
    try {
      const data = await resp.json()
      msg = data.detail || data.message || data.title || msg
      if (data.field_errors && typeof data.field_errors === 'object') {
        fieldErrors = data.field_errors as Record<string, string>
      }
    } catch {
      const txt = await resp.text()
      if (txt) msg = txt
    }
    const err = new Error(msg) as Error & { fieldErrors?: Record<string, string> }
    if (fieldErrors) err.fieldErrors = fieldErrors
    throw err
  }
  if (resp.status === 204) return undefined as T
  const text = await resp.text()
  return (text ? JSON.parse(text) : undefined) as T
}

export const api = {
  // Auth & Self-Service
  authMe: () => request<AuthMe>('/api/v1/auth/me'),
  login: (username: string, password: string) =>
    request<{
      access_token: string
      token_type: string
      user: { uid?: string; sub: string; role: string; is_superuser?: boolean }
      profile?: RBACUser
      menus?: string[]
      permissions?: string[]
    }>('/api/v1/auth/login', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    }),
  updateSelfProfile: (body: { display_name?: string; email?: string }) =>
    request<RBACUser>('/api/v1/auth/profile', { method: 'PUT', body: JSON.stringify(body) }),
  changeSelfPassword: (body: { old_password: string; new_password: string }) =>
    request<{ ok: boolean; message?: string }>('/api/v1/auth/password', {
      method: 'PUT',
      body: JSON.stringify(body),
    }),

  // RBAC Users, Roles & Catalogs
  listRBACUsers: () => request<{ items: RBACUser[] }>('/api/v1/rbac/users').then((r) => r.items || []),
  createRBACUser: (body: {
    username: string
    display_name?: string
    email?: string
    password: string
    is_active?: boolean
    is_superuser?: boolean
    role_ids?: string[]
  }) => request<RBACUser>('/api/v1/rbac/users', { method: 'POST', body: JSON.stringify(body) }),
  updateRBACUser: (
    id: string,
    body: {
      display_name?: string
      email?: string
      is_active: boolean
      is_superuser: boolean
      role_ids?: string[]
    },
  ) => request<RBACUser>(`/api/v1/rbac/users/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(body) }),
  resetRBACUserPassword: (id: string, new_password: string) =>
    request<{ ok: boolean; message?: string }>(`/api/v1/rbac/users/${encodeURIComponent(id)}/reset-password`, {
      method: 'POST',
      body: JSON.stringify({ new_password }),
    }),
  deleteRBACUser: (id: string) => request<void>(`/api/v1/rbac/users/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  listRBACRoles: () => request<{ items: RBACRole[] }>('/api/v1/rbac/roles').then((r) => r.items || []),
  createRBACRole: (body: { code: string; name: string; description?: string }) =>
    request<RBACRole>('/api/v1/rbac/roles', { method: 'POST', body: JSON.stringify(body) }),
  updateRBACRole: (id: string, body: { name: string; description?: string }) =>
    request<RBACRole>(`/api/v1/rbac/roles/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(body) }),
  deleteRBACRole: (id: string) => request<void>(`/api/v1/rbac/roles/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  getRBACRolePermissions: (id: string) =>
    request<RBACRolePermissions>(`/api/v1/rbac/roles/${encodeURIComponent(id)}/permissions`),
  setRBACRolePermissions: (id: string, body: { menu_keys: string[]; api_keys: string[] }) =>
    request<RBACRolePermissions>(`/api/v1/rbac/roles/${encodeURIComponent(id)}/permissions`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  listRBACMenus: () => request<{ items: RBACMenuItem[] }>('/api/v1/rbac/menus').then((r) => r.items || []),
  listRBACAPIs: () => request<{ items: RBACAPIRoute[] }>('/api/v1/rbac/apis').then((r) => r.items || []),
  syncRBACAPIs: () => request<{ synced: number }>('/api/v1/rbac/apis/sync', { method: 'POST' }),

  // Frameworks
  listFrameworks: () => request<{ items: Framework[] }>('/api/v1/frameworks').then((r) => r.items || []),
  createFramework: (fw: Framework) =>
    request<Framework>('/api/v1/frameworks', { method: 'POST', body: JSON.stringify(fw) }),
  updateFramework: (name: string, fw: Framework) =>
    request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}`, { method: 'PUT', body: JSON.stringify(fw) }),
  deleteFramework: (name: string) =>
    request<void>(`/api/v1/frameworks/${encodeURIComponent(name)}`, { method: 'DELETE' }),
  createFrameworkParam: (name: string, param: FrameworkParamDef) =>
    request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}/params`, {
      method: 'POST',
      body: JSON.stringify(param),
    }),
  updateFrameworkParam: (name: string, key: string, param: FrameworkParamDef) =>
    request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}/params/${encodeURIComponent(key)}`, {
      method: 'PUT',
      body: JSON.stringify(param),
    }),
  deleteFrameworkParam: (name: string, key: string) =>
    request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}/params/${encodeURIComponent(key)}`, {
      method: 'DELETE',
    }),

  // Projects
  listProjects: () => request<{ items: Project[] }>('/api/v1/projects').then((r) => r.items || []),
  listProjectBranches: (id: string, refresh = false) =>
    request<ProjectBranchesResponse>(
      `/api/v1/projects/${encodeURIComponent(id)}/branches${refresh ? '?refresh=true' : ''}`,
    ),
  createProject: (p: Omit<Project, 'id'>) =>
    request<Project>('/api/v1/projects', { method: 'POST', body: JSON.stringify(p) }),
  updateProject: (id: string, p: Omit<Project, 'id'>) =>
    request<Project>(`/api/v1/projects/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(p) }),
  deleteProject: (id: string) => request<void>(`/api/v1/projects/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  // Machines & Agent Ops Proxy
  listMachines: () => request<{ items: Machine[] }>('/api/v1/machines').then((r) => r.items || []),
  getMachine: (code: string) => request<Machine>(`/api/v1/machines/${encodeURIComponent(code)}`),
  updateMachine: (
    code: string,
    body: { name?: string; description?: string; hci_name_locked?: boolean; project_ids?: string[] },
  ) => request<Machine>(`/api/v1/machines/${encodeURIComponent(code)}`, { method: 'PUT', body: JSON.stringify(body) }),
  deleteMachine: (code: string) =>
    request<{ ok: boolean; message?: string }>(`/api/v1/machines/${encodeURIComponent(code)}`, { method: 'DELETE' }),
  batchDeleteMachines: (machine_codes: string[]) =>
    request<{ items: BatchDeleteMachineResult[] }>('/api/v1/machines/batch-delete', {
      method: 'POST',
      body: JSON.stringify({ machine_codes }),
    }).then((r) => r.items || []),
  listMachineTasks: (code: string, limit = 30) =>
    request<{ items: Task[] }>(`/api/v1/machines/${encodeURIComponent(code)}/tasks?limit=${limit}`).then(
      (r) => r.items || [],
    ),
  batchEditMachines: (body: {
    machine_codes: string[]
    project_mode?: 'keep' | 'append' | 'remove' | 'replace'
    project_ids?: string[]
    hci_power_policy?: string
    description?: string
    hci_name_locked?: boolean
  }) =>
    request<{ items: BatchEditMachineResult[] }>('/api/v1/machines/batch-edit', {
      method: 'POST',
      body: JSON.stringify(body),
    }).then((r) => r.items || []),
  listFavoriteMachines: () =>
    request<{ machine_codes: string[] }>('/api/v1/machines/favorites').then((r) => r.machine_codes || []),
  addFavoriteMachine: (code: string) =>
    request<{ ok: boolean }>(`/api/v1/machines/${encodeURIComponent(code)}/favorite`, { method: 'POST' }),
  removeFavoriteMachine: (code: string) =>
    request<{ ok: boolean }>(`/api/v1/machines/${encodeURIComponent(code)}/favorite`, { method: 'DELETE' }),
  setMachineMaintenance: (code: string, enabled: boolean, reason?: string) =>
    request<{ maintenance: boolean; reason?: string; active_operations: number }>(
      `/api/v1/machines/${encodeURIComponent(code)}/maintenance`,
      { method: 'POST', body: JSON.stringify({ enabled, reason }) },
    ),
  cancelDebugCommand: (code: string, execId: string) =>
    request<{ ok: boolean; cancelled: boolean }>(
      `/api/v1/machines/${encodeURIComponent(code)}/debug/commands/${encodeURIComponent(execId)}/cancel`,
      { method: 'POST' },
    ),
  listMachineFileRoots: (code: string) =>
    request<AgentFileRoots>(`/api/v1/machines/${encodeURIComponent(code)}/files/roots`),
  listMachineFiles: (code: string, path?: string) =>
    request<AgentFileList>(
      `/api/v1/machines/${encodeURIComponent(code)}/files/list${path ? `?path=${encodeURIComponent(path)}` : ''}`,
    ),
  mkdirMachineFile: (code: string, path: string) =>
    request<{ ok: boolean; message?: string }>(`/api/v1/machines/${encodeURIComponent(code)}/files/mkdir`, {
      method: 'POST',
      body: JSON.stringify({ path }),
    }),
  renameMachineFile: (code: string, body: { path: string; new_name?: string; target_path?: string; overwrite?: boolean }) =>
    request<{ ok: boolean; old_path: string; new_path: string }>(
      `/api/v1/machines/${encodeURIComponent(code)}/files/rename`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  deleteMachineFile: (code: string, path: string) =>
    request<{ ok: boolean; message?: string }>(
      `/api/v1/machines/${encodeURIComponent(code)}/files?path=${encodeURIComponent(path)}`,
      { method: 'DELETE' },
    ),

  // HCI Clusters (System Admin)
  listHCIProviderTypes: () =>
    request<{ items: HCIProviderTypeOption[] }>('/api/v1/system/hci-clusters/provider-types').then((r) => r.items || []),
  listHCIClusters: () => request<{ items: HCICluster[] }>('/api/v1/system/hci-clusters').then((r) => r.items || []),
  createHCICluster: (body: Record<string, unknown>) =>
    request<HCICluster>('/api/v1/system/hci-clusters', { method: 'POST', body: JSON.stringify(body) }),
  updateHCICluster: (id: string, body: Record<string, unknown>) =>
    request<HCICluster>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  deleteHCICluster: (id: string, force = false) =>
    request<{ ok: boolean; message?: string }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(id)}?force=${force ? 'true' : 'false'}`,
      { method: 'DELETE' },
    ),
  testHCICluster: (id: string) =>
    request<{
      health: {
        status: string
        cluster_name?: string
        provider_version?: string
        message?: string
        raw?: Record<string, unknown>
      }
      capacity?: HCICapacitySnapshot
    }>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/test`, { method: 'POST' }),
  getHCIClusterCapacity: (id: string, refresh = true) =>
    request<HCICapacitySnapshot>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(id)}/capacity?refresh=${refresh ? 'true' : 'false'}`,
    ),
  listHCIClusterGroups: (id: string) =>
    request<{ items: HCIServerGroup[] }>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/groups`).then(
      (r) => r.items || [],
    ),
  listHCIClusterVMs: (id: string) =>
    request<{ items: HCIVMItem[] }>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/vms`).then(
      (r) => r.items || [],
    ),
  syncHCICluster: (id: string, auto_bind = false, default_policy = '') =>
    request<HCISyncResult>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/sync`, {
      method: 'POST',
      body: JSON.stringify({ auto_bind, default_policy }),
    }),
  listHCIClusterOperations: (id: string, limit = 50) =>
    request<{ items: HCIPowerOperation[] }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(id)}/operations?limit=${limit}`,
    ).then((r) => r.items || []),
  previewHCIReconcile: (id: string) =>
    request<HCIReconcilePreview>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/reconcile-preview`, {
      method: 'POST',
    }),
  runHCIReconcile: (id: string) =>
    request<HCIReconcilePreview>(`/api/v1/system/hci-clusters/${encodeURIComponent(id)}/reconcile`, {
      method: 'POST',
    }),
  getHCICloneLimits: (id: string, refresh = false) =>
    request<HCICloneLimits>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(id)}/clone-limits?refresh=${refresh ? 'true' : 'false'}`,
    ),
  listHCIVMSnapshots: (clusterId: string, vmId: string) =>
    request<{ items: HCIVMSnapshot[] }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/vms/${encodeURIComponent(vmId)}/snapshots`,
    ).then((r) => r.items || []),
  listHCITemplates: (clusterId: string) =>
    request<{ items: HCIVmTemplate[] }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/templates`,
    ).then((r) => r.items || []),
  createHCITemplate: (clusterId: string, body: Record<string, unknown>) =>
    request<HCIVmTemplate>(`/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/templates`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateHCITemplate: (clusterId: string, templateId: string, body: Record<string, unknown>) =>
    request<HCIVmTemplate>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/templates/${encodeURIComponent(templateId)}`,
      { method: 'PUT', body: JSON.stringify(body) },
    ),
  deleteHCITemplate: (clusterId: string, templateId: string) =>
    request<{ ok: boolean; message?: string }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/templates/${encodeURIComponent(templateId)}`,
      { method: 'DELETE' },
    ),
  manualCloneFromTemplate: (
    clusterId: string,
    templateId: string,
    body: {
      count: number
      clone_type?: string
      name_prefix?: string
      project_ids?: string[]
      power_policy?: string
      reason?: string
    },
  ) =>
    request<{ items: HCICloneOperation[] }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/templates/${encodeURIComponent(templateId)}/clone`,
      { method: 'POST', body: JSON.stringify(body) },
    ).then((r) => r.items || []),
  listHCICloneOperations: (clusterId: string, limit = 50) =>
    request<{ items: HCICloneOperation[] }>(
      `/api/v1/system/hci-clusters/${encodeURIComponent(clusterId)}/clone-operations?limit=${limit}`,
    ).then((r) => r.items || []),

  // Machine-level HCI Binding, Power & Remote Console
  listMachineHCIClusters: () =>
    request<{ items: Array<{ id: string; name: string; provider_type: string; enabled: boolean; auto_schedule_enabled: boolean }> }>(
      '/api/v1/machines/hci/clusters',
    ).then((r) => r.items || []),
  listMachineHCIClusterVMs: (clusterId: string) =>
    request<{ items: HCIVMItem[] }>(`/api/v1/machines/hci/clusters/${encodeURIComponent(clusterId)}/vms`).then(
      (r) => r.items || [],
    ),
  updateMachineHCIBinding: (
    code: string,
    body: { cluster_id?: string; vm_id?: string; vm_name?: string; power_policy?: string; vcpu?: number; memory_mb?: number },
  ) =>
    request<Machine>(`/api/v1/machines/${encodeURIComponent(code)}/hci-binding`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  resizeMachineHCISpec: (code: string, body: { vcpu: number; memory_mb: number; reason?: string }) =>
    request<{ machine: Machine; operation: HCICloneOperation }>(
      `/api/v1/machines/${encodeURIComponent(code)}/hci-spec`,
      { method: 'PUT', body: JSON.stringify(body) },
    ),
  destroyMachineHCIClone: (code: string, force_delete = false, reason = '') => {
    const qs = new URLSearchParams({ force_delete: force_delete ? 'true' : 'false' })
    if (reason.trim()) qs.set('reason', reason.trim())
    return request<HCICloneOperation>(
      `/api/v1/machines/${encodeURIComponent(code)}/hci-clone?${qs.toString()}`,
      { method: 'DELETE' },
    )
  },
  powerOnMachine: (code: string, reason?: string) =>
    request<HCIPowerOperation>(`/api/v1/machines/${encodeURIComponent(code)}/power-on`, {
      method: 'POST',
      body: JSON.stringify({ reason }),
    }),
  powerOffMachine: (code: string, force = false, reason?: string) =>
    request<HCIPowerOperation>(`/api/v1/machines/${encodeURIComponent(code)}/power-off`, {
      method: 'POST',
      body: JSON.stringify({ force, reason }),
    }),
  rebootMachine: (code: string, force = false, reason?: string) =>
    request<HCIPowerOperation>(`/api/v1/machines/${encodeURIComponent(code)}/reboot`, {
      method: 'POST',
      body: JSON.stringify({ force, reason }),
    }),
  openMachineConsole: (code: string, body?: { auto_wake?: boolean; read_only?: boolean; channel?: 'auto' | 'hci' | 'agent' }) =>
    request<MachineConsoleSession>(`/api/v1/machines/${encodeURIComponent(code)}/console`, {
      method: 'POST',
      body: JSON.stringify({
        auto_wake: body?.auto_wake ?? true,
        read_only: body?.read_only,
        ...(body?.channel ? { channel: body.channel } : {}),
      }),
    }),
  heartbeatMachineConsole: (
    code: string,
    sessionId: string,
    read_only?: boolean,
    opts?: { refresh_frame?: boolean; wake_display?: boolean },
  ) =>
    request<{ ok: boolean }>(
      `/api/v1/machines/${encodeURIComponent(code)}/console/${encodeURIComponent(sessionId)}/heartbeat`,
      {
        method: 'POST',
        body: JSON.stringify({
          ...(read_only === undefined ? {} : { read_only }),
          ...(opts?.refresh_frame ? { refresh_frame: true } : {}),
          ...(opts?.wake_display ? { wake_display: true } : {}),
        }),
      },
    ),
  closeMachineConsole: (code: string, sessionId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/machines/${encodeURIComponent(code)}/console/${encodeURIComponent(sessionId)}`,
      { method: 'DELETE' },
    ),
  openMachineTerminal: (
    code: string,
    body?: { shell?: string; cwd?: string; cols?: number; rows?: number },
  ) =>
    request<MachineTerminalSession>(`/api/v1/machines/${encodeURIComponent(code)}/terminal`, {
      method: 'POST',
      body: JSON.stringify(body || {}),
    }),
  closeMachineTerminal: (code: string, sessionId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/machines/${encodeURIComponent(code)}/terminal/${encodeURIComponent(sessionId)}`,
      { method: 'DELETE' },
    ),

  // System Alerts
  listSystemAlerts: (status = '', source = '', limit = 50) => {
    const qs = new URLSearchParams({ limit: String(limit) })
    if (status) qs.set('status', status)
    if (source) qs.set('source', source)
    return request<{ items: SystemAlert[]; open_count: number }>(`/api/v1/alerts?${qs.toString()}`)
  },
  getOpenAlertsCount: () => request<{ open_count: number }>('/api/v1/alerts/unread-count'),
  resolveSystemAlert: (id: string) =>
    request<SystemAlert>(`/api/v1/alerts/${encodeURIComponent(id)}/resolve`, { method: 'POST' }),
  resolveSystemAlertsBatch: (ids: string[] = []) =>
    request<{ resolved: number }>('/api/v1/alerts/resolve-batch', {
      method: 'POST',
      body: JSON.stringify({ ids }),
    }),
  uploadMachineFile: (
    code: string,
    dir: string,
    file: File,
    options?: Omit<UploadMachineFileOptions, 'authToken' | 'onUnauthorized'>,
  ): Promise<MachineUploadResult> =>
    uploadMachineFileWithProgress(code, dir, file, {
      ...options,
      authToken: getAuthToken(),
      onUnauthorized: () => {
        setAuthToken('')
        if (window.location.pathname !== '/login' && !window.location.pathname.startsWith('/share/')) {
          window.location.href = '/login'
        }
      },
    }),
  readMachineFile: (
    code: string,
    params: {
      path: string
      offset_line?: number
      limit_lines?: number
      tail_lines?: number
      max_bytes?: number
    },
  ) => {
    const qs = new URLSearchParams({ path: params.path })
    if (params.offset_line !== undefined) qs.set('offset_line', String(params.offset_line))
    if (params.limit_lines !== undefined) qs.set('limit_lines', String(params.limit_lines))
    if (params.tail_lines !== undefined) qs.set('tail_lines', String(params.tail_lines))
    if (params.max_bytes !== undefined) qs.set('max_bytes', String(params.max_bytes))
    return request<{
      path: string
      size: number
      encoding: string
      is_binary: boolean
      total_lines: number
      start_line: number
      end_line: number
      truncated: boolean
      content: string
    }>(`/api/v1/machines/${encodeURIComponent(code)}/files/read?${qs.toString()}`)
  },
  machineFileDownloadUrl: (code: string, path: string) => {
    const tok = getAuthToken()
    const qs = new URLSearchParams({ path })
    if (tok) qs.set('token', tok)
    return `/api/v1/machines/${encodeURIComponent(code)}/files/download?${qs.toString()}`
  },
  selfUpdateMachine: (
    code: string,
    body: { download_url: string; sha256: string; target_version?: string; wait_idle_seconds?: number; auto_exit?: boolean },
  ) =>
    request<{ ok: boolean; message: string; restarted?: boolean }>(
      `/api/v1/machines/${encodeURIComponent(code)}/self-update`,
      {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  // Tasks
  listTasks: () => request<{ items: Task[] }>('/api/v1/tasks').then((r) => r.items || []),
  listTasksPage: (params: {
    page?: number
    page_size?: number
    project_id?: string
    template_id?: string
    status?: string
    failure_status?: string
    keyword?: string
    compact?: boolean
  }) => {
    const qs = new URLSearchParams()
    if (params.page) qs.set('page', String(params.page))
    if (params.page_size) qs.set('page_size', String(params.page_size))
    if (params.project_id && params.project_id !== '__all__') qs.set('project_id', params.project_id)
    if (params.template_id && params.template_id !== '__all__') qs.set('template_id', params.template_id)
    if (params.status && params.status !== '__all__') qs.set('status', params.status)
    if (params.failure_status && params.failure_status !== '__all__') qs.set('failure_status', params.failure_status)
    if (params.keyword?.trim()) qs.set('keyword', params.keyword.trim())
    if (params.compact !== false) qs.set('compact', 'true')
    return request<TaskPageResponse>(`/api/v1/tasks?${qs.toString()}`).then((r) => ({
      items: r.items || [],
      total: r.total ?? (r.items?.length || 0),
      page: r.page ?? params.page ?? 1,
      page_size: r.page_size ?? params.page_size ?? 20,
      active_count: r.active_count ?? 0,
      failure_analyses: r.failure_analyses || {},
    }))
  },
  getTask: (id: string) => request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}`),
  createTask: (body: {
    name: string
    description?: string
    template_id?: string
    project_id: string
    parallelism?: number
    preferred_machine_code?: string
    target_os_types?: string[]
    branch?: string
    params?: Record<string, unknown>
    extra_cli_args?: string
    template_pre_clone_script?: string
    template_pre_clone_shell?: string
    setup_script?: string
    setup_shell?: string
    setup_env?: Record<string, string>
    teardown_script?: string
    teardown_shell?: string
    teardown_env?: Record<string, string>
    timeout_seconds?: number
    priority?: number
  }) => request<Task>('/api/v1/tasks', { method: 'POST', body: JSON.stringify(body) }),
  deleteTask: (id: string) => request<void>(`/api/v1/tasks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  cancelTask: (id: string, reason = '用户在控制台手动取消') =>
    request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      body: JSON.stringify({ reason }),
    }),
  retryTaskCases: (id: string, case_keys: string[], mode?: 'full' | 'failed' | 'selected') =>
    request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}/retry`, {
      method: 'POST',
      body: JSON.stringify(mode ? { case_keys, mode } : { case_keys }),
    }),
  listTaskCases: (id: string) =>
    request<{ items: CaseResult[] }>(`/api/v1/tasks/${encodeURIComponent(id)}/cases`).then((r) => r.items || []),
  listTaskCasesPage: (
    id: string,
    params: { page?: number; page_size?: number; machine_code?: string; status?: string; keyword?: string },
  ) => {
    const qs = new URLSearchParams()
    if (params.page) qs.set('page', String(params.page))
    if (params.page_size) qs.set('page_size', String(params.page_size))
    if (params.machine_code && params.machine_code !== '__all__') qs.set('machine_code', params.machine_code)
    if (params.status && params.status !== '__all__') qs.set('status', params.status)
    if (params.keyword?.trim()) qs.set('keyword', params.keyword.trim())
    return request<CasePageResponse>(`/api/v1/tasks/${encodeURIComponent(id)}/cases?${qs.toString()}`).then((r) => ({
      items: r.items || [],
      total: r.total ?? (r.items?.length || 0),
      page: r.page ?? params.page ?? 1,
      page_size: r.page_size ?? params.page_size ?? 10,
      machine_codes: r.machine_codes || [],
    }))
  },
  listTaskAllocations: (id: string) =>
    request<{ items: Allocation[] }>(`/api/v1/tasks/${encodeURIComponent(id)}/allocations`).then((r) => r.items || []),
  listTaskLogs: (id: string) =>
    request<{ items: LogBatch[] }>(`/api/v1/tasks/${encodeURIComponent(id)}/logs`).then((r) => r.items || []),
  queryTaskLogs: (
    id: string,
    params?: { after_id?: number; before_id?: number; tail?: number; limit?: number; machine_code?: string },
  ) => {
    const qs = new URLSearchParams()
    if (params?.after_id != null) qs.set('after_id', String(params.after_id))
    if (params?.before_id != null) qs.set('before_id', String(params.before_id))
    if (params?.tail != null) qs.set('tail', String(params.tail))
    if (params?.limit != null) qs.set('limit', String(params.limit))
    if (params?.machine_code && params.machine_code !== '__all__') qs.set('machine_code', params.machine_code)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    return request<LogPageResponse>(`/api/v1/tasks/${encodeURIComponent(id)}/logs${suffix}`).then((r) => ({
      items: r.items || [],
      total_batches: r.total_batches ?? (r.items?.length || 0),
      first_id: r.first_id ?? null,
      last_id: r.last_id ?? null,
      has_more_before: Boolean(r.has_more_before),
      machine_codes: r.machine_codes || [],
    }))
  },
  taskLogsStreamUrl: (id: string, params?: { after_id?: number; machine_code?: string }) => {
    const qs = new URLSearchParams()
    if (params?.after_id != null && params.after_id > 0) qs.set('after_id', String(params.after_id))
    if (params?.machine_code && params.machine_code !== '__all__') qs.set('machine_code', params.machine_code)
    const tok = getAuthToken()
    if (tok) qs.set('token', tok)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    return `/api/v1/tasks/${encodeURIComponent(id)}/logs/stream${suffix}`
  },
  taskLogsDownloadUrl: (id: string, machineCode?: string) => {
    const qs = new URLSearchParams()
    if (machineCode && machineCode !== '__all__') qs.set('machine_code', machineCode)
    const tok = getAuthToken()
    if (tok) qs.set('token', tok)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    return `/api/v1/tasks/${encodeURIComponent(id)}/logs/download${suffix}`
  },
  listTaskShards: (id: string) =>
    request<{ items: ShardMeta[] }>(`/api/v1/tasks/${encodeURIComponent(id)}/shards`).then((r) => r.items || []),
  shardDownloadUrl: (taskId: string, shardId: string) => {
    const tok = getAuthToken()
    const suffix = tok ? `?token=${encodeURIComponent(tok)}` : ''
    return `/api/v1/tasks/${encodeURIComponent(taskId)}/shards/${encodeURIComponent(shardId)}/download${suffix}`
  },

  // Templates & Cron
  listTemplates: () => request<{ items: TaskTemplate[] }>('/api/v1/templates').then((r) => r.items || []),
  createTemplate: (tpl: Omit<TaskTemplate, 'id'>) =>
    request<TaskTemplate>('/api/v1/templates', { method: 'POST', body: JSON.stringify(tpl) }),
  updateTemplate: (id: string, tpl: Omit<TaskTemplate, 'id'>) =>
    request<TaskTemplate>(`/api/v1/templates/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(tpl) }),
  deleteTemplate: (id: string) => request<void>(`/api/v1/templates/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  runTemplate: (id: string, opts?: { name?: string; description?: string }) =>
    request<Task>(`/api/v1/templates/${encodeURIComponent(id)}/run`, {
      method: 'POST',
      body: JSON.stringify({ name: opts?.name || '', description: opts?.description || '' }),
    }),
  listTemplateTasks: (id: string) =>
    request<{ items: Task[] }>(`/api/v1/templates/${encodeURIComponent(id)}/tasks`).then((r) => r.items || []),

  // Git Credentials
  listGitCredentials: () => request<{ items: GitCredential[] }>('/api/v1/git-credentials').then((r) => r.items || []),
  createGitCredential: (body: {
    name: string
    host_pattern?: string
    auth_type?: string
    username?: string
    secret: string
  }) => request<GitCredential>('/api/v1/git-credentials', { method: 'POST', body: JSON.stringify(body) }),
  deleteGitCredential: (id: string) =>
    request<void>(`/api/v1/git-credentials/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  // Notification Webhooks
  listWebhooks: () => request<{ items: NotificationWebhook[] }>('/api/v1/webhooks').then((r) => r.items || []),
  createWebhook: (body: Omit<NotificationWebhook, 'id'>) =>
    request<NotificationWebhook>('/api/v1/webhooks', { method: 'POST', body: JSON.stringify(body) }),
  updateWebhook: (id: string, body: Omit<NotificationWebhook, 'id'>) =>
    request<NotificationWebhook>(`/api/v1/webhooks/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  deleteWebhook: (id: string) => request<void>(`/api/v1/webhooks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  testWebhook: (id: string) =>
    request<{ ok: boolean; message?: string }>(`/api/v1/webhooks/${encodeURIComponent(id)}/test`, { method: 'POST' }),

  // Failure Analysis & Quality Analytics
  getTaskFailureAnalysis: (taskId: string) =>
    request<FailureAnalysis>(`/api/v1/tasks/${encodeURIComponent(taskId)}/failure-analysis`),
  saveTaskFailureAnalysis: (
    taskId: string,
    body: {
      status: string
      category: string
      owner?: string
      root_cause?: string
      resolution?: string
      issue_url?: string
      updated_by?: string
    },
  ) =>
    request<FailureAnalysis>(`/api/v1/tasks/${encodeURIComponent(taskId)}/failure-analysis`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  listFailureAnalyses: (status = 'all', projectId = '') => {
    const qs = new URLSearchParams()
    if (status && status !== 'all') qs.set('status', status)
    if (projectId) qs.set('project_id', projectId)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    return request<{ items: FailureTriageItem[] }>(`/api/v1/failure-analyses${suffix}`).then((r) => r.items || [])
  },
  getAnalyticsOverview: (days = 14, projectId = '') => {
    const qs = new URLSearchParams({ days: String(days) })
    if (projectId) qs.set('project_id', projectId)
    return request<AnalyticsOverview>(`/api/v1/analytics/overview?${qs.toString()}`)
  },
  getWorkbenchTimeline: (params?: {
    window?: WorkbenchTimelineWindow
    project_id?: string
    machine_code?: string
    kind?: WorkbenchTimelineKind
  }) => {
    const qs = new URLSearchParams()
    if (params?.window) qs.set('window', params.window)
    if (params?.project_id && params.project_id !== '__all__') qs.set('project_id', params.project_id)
    if (params?.machine_code && params.machine_code !== '__all__') qs.set('machine_code', params.machine_code)
    if (params?.kind && params.kind !== 'all') qs.set('kind', params.kind)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    return request<WorkbenchTimelineResponse>(`/api/v1/analytics/timeline${suffix}`)
  },

  // PZAgent Releases & Managed Self-Upgrade
  listAgentReleases: () => request<AgentReleaseCatalog>('/api/v1/agent-releases'),
  uploadAgentReleaseArtifact: (payload: {
    version: string
    os: string
    arch: string
    notes?: string
    set_active?: boolean
    file: File
  }) => {
    const fd = new FormData()
    fd.append('version', payload.version)
    fd.append('os', payload.os)
    fd.append('arch', payload.arch)
    if (payload.notes !== undefined) fd.append('notes', payload.notes)
    fd.append('set_active', payload.set_active ? 'true' : 'false')
    fd.append('file', payload.file)
    return request<{ release: AgentRelease; artifact: AgentReleaseArtifact }>('/api/v1/agent-releases/upload', {
      method: 'POST',
      body: fd,
    })
  },
  updateAgentReleaseNotes: (version: string, notes: string) =>
    request<AgentRelease>(`/api/v1/agent-releases/${encodeURIComponent(version)}`, {
      method: 'PUT',
      body: JSON.stringify({ notes }),
    }),
  activateAgentRelease: (version: string) =>
    request<AgentRelease>(`/api/v1/agent-releases/${encodeURIComponent(version)}/activate`, {
      method: 'POST',
    }),
  deleteAgentRelease: (version: string) =>
    request<{ ok: boolean; message?: string }>(`/api/v1/agent-releases/${encodeURIComponent(version)}`, {
      method: 'DELETE',
    }),
  deleteAgentReleaseArtifact: (version: string, os: string, arch: string) =>
    request<{ ok: boolean; message?: string }>(
      `/api/v1/agent-releases/${encodeURIComponent(version)}/artifacts/${encodeURIComponent(os)}/${encodeURIComponent(arch)}`,
      { method: 'DELETE' },
    ),
  agentReleaseDownloadUrl: (version: string, os: string, arch = 'amd64') =>
    `/api/v1/agent-releases/${encodeURIComponent(version)}/download?os=${encodeURIComponent(os)}&arch=${encodeURIComponent(arch)}`,
  checkAgentUpdates: () => request<CheckUpdatesResult>('/api/v1/agent-releases/check-updates'),
  upgradeMachineFromHosted: (
    code: string,
    body: { version?: string; wait_idle_seconds?: number; auto_exit?: boolean; download_base_url?: string },
  ) =>
    request<ManagedUpgradeResult>(`/api/v1/machines/${encodeURIComponent(code)}/upgrade`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
}

export async function streamMachineDebugCommand(
  code: string,
  payload: { command: string; cwd?: string; shell?: string; timeout_seconds?: number },
  onEvent: (event: Record<string, unknown>) => void,
  signal?: AbortSignal,
) {
  const token = getAuthToken()
  const headers: Record<string, string> = { 'Content-Type': 'application/json' }
  if (token) headers.Authorization = `Bearer ${token}`
  const resp = await fetch(`/api/v1/machines/${encodeURIComponent(code)}/debug/commands`, {
    method: 'POST',
    headers,
    body: JSON.stringify(payload),
    signal,
  })
  if (!resp.ok || !resp.body) {
    throw new Error(`远程调试请求失败 (HTTP ${resp.status})`)
  }
  const reader = resp.body.getReader()
  const decoder = new TextDecoder()
  let buf = ''
  while (true) {
    const { done, value } = await reader.read()
    if (done) break
    buf += decoder.decode(value, { stream: true })
    const lines = buf.split('\n')
    buf = lines.pop() || ''
    for (const line of lines) {
      const trimmed = line.trim()
      if (!trimmed) continue
      try {
        onEvent(JSON.parse(trimmed))
      } catch {
        onEvent({ type: 'stdout', data: trimmed + '\n' })
      }
    }
  }
  if (buf.trim()) {
    try {
      onEvent(JSON.parse(buf.trim()))
    } catch {
      onEvent({ type: 'stdout', data: buf })
    }
  }
}

export function formatTime(iso?: string): string {
  if (!iso) return '-'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleString('zh-CN', { hour12: false })
}

export function formatBytes(bytes: number): string {
  if (!bytes) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB']
  let n = bytes
  let i = 0
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${n.toFixed(i === 0 ? 0 : 1)} ${units[i]}`
}
