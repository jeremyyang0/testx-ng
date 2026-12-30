import { getAuthToken, request } from '@/lib/api'
import type {
  ActionCardPayload,
  AiModelRecord,
  AiSessionRecord,
  AiStatus,
  AttachmentRecord,
  ContextMention,
  McpServerRecord,
  ProviderPreset,
  PublicSharedSessionResponse,
  SessionDetailResponse,
  SessionShareResponse,
  SkillRecord,
  UsageSummary,
  UserWorkspacePrefs,
  WorkspaceAgentConfig,
  WorkspaceBootstrap,
  WorkspaceProject,
  WorkspaceSkillPreviewResponse,
  WorkspaceSkillsSnapshot,
} from './types'

export const aiApi = {
  status: () => request<AiStatus>('/api/v1/ai/status'),

  // Workspace
  bootstrap: () => request<WorkspaceBootstrap>('/api/v1/ai/workspace/bootstrap'),
  savePrefs: (prefs: UserWorkspacePrefs) =>
    request<UserWorkspacePrefs>('/api/v1/ai/workspace/prefs', {
      method: 'PUT',
      body: JSON.stringify(prefs),
    }),

  // Projects
  createProject: (body: { name: string; description?: string; testx_project_id?: string; system_prompt?: string }) =>
    request<WorkspaceProject>('/api/v1/ai/workspace/projects', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteProject: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/workspace/projects/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  // Sessions
  listSessions: (includeArchived = false) =>
    request<{ items: AiSessionRecord[] }>(
      `/api/v1/ai/workspace/sessions?include_archived=${includeArchived ? 'true' : 'false'}`,
    ).then((r) => r.items || []),
  createSession: (body?: {
    title?: string
    project_id?: string
    model_id?: string
    thinking_level?: string
    permission_mode?: string
    target_machine_code?: string
    target_work_dir?: string
  }) =>
    request<AiSessionRecord>('/api/v1/ai/workspace/sessions', {
      method: 'POST',
      body: JSON.stringify(body || {}),
    }),
  getSession: (id: string) =>
    request<SessionDetailResponse>(`/api/v1/ai/workspace/sessions/${encodeURIComponent(id)}`),
  patchSession: (
    id: string,
    body: {
      title?: string
      project_id?: string
      model_id?: string
      thinking_level?: string
      permission_mode?: string
      target_machine_code?: string
      target_work_dir?: string
      is_archived?: boolean
    },
  ) =>
    request<AiSessionRecord>(`/api/v1/ai/workspace/sessions/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteSession: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/workspace/sessions/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  prompt: (
    sessionId: string,
    body: {
      text: string
      attachment_ids?: string[]
      page_context?: Record<string, unknown>
      knowledge_scope?: Record<string, unknown>
      context_mentions?: ContextMention[]
      model_id?: string
      thinking_level?: string
      permission_mode?: string
      target_machine_code?: string
      target_work_dir?: string
    },
  ) =>
    request<{ accepted: boolean; run_id: string }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/prompt`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  steer: (sessionId: string, text: string) =>
    request<{ ok: boolean; steered?: boolean; entry_id?: string; reason?: string }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/steer`,
      { method: 'POST', body: JSON.stringify({ text }) },
    ),
  abort: (sessionId: string) =>
    request<{ ok: boolean; reclaimed_steer: string[] }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/abort`,
      { method: 'POST' },
    ),
  uiResponse: (sessionId: string, request_id: string, answer: unknown) =>
    request<{ ok: boolean }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/ui-response`,
      { method: 'POST', body: JSON.stringify({ request_id, answer }) },
    ),
  rewind: (sessionId: string, entry_id: string | null) =>
    request<{ ok: boolean }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/rewind`,
      { method: 'POST', body: JSON.stringify({ entry_id }) },
    ),
  fork: (sessionId: string, entry_id?: string | null, title?: string) =>
    request<AiSessionRecord>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/fork`,
      { method: 'POST', body: JSON.stringify({ entry_id, title }) },
    ),
  clone: (sessionId: string) =>
    request<AiSessionRecord>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/clone`,
      { method: 'POST' },
    ),
  compactSession: (sessionId: string, instructions?: string) =>
    request<{ ok: boolean; status: string; message?: string; summary?: string }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/compact`,
      { method: 'POST', body: JSON.stringify(instructions ? { instructions } : {}) },
    ),
  createShare: (sessionId: string, regenerate = false) =>
    request<SessionShareResponse>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/share`,
      { method: 'POST', body: JSON.stringify({ regenerate }) },
    ),
  revokeShare: (sessionId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/share`,
      { method: 'DELETE' },
    ),
  getSessionWorkspaceSkills: (sessionId: string) =>
    request<WorkspaceSkillsSnapshot>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/workspace-skills`,
    ),
  refreshSessionWorkspaceSkills: (sessionId: string) =>
    request<WorkspaceSkillsSnapshot>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/workspace-skills/refresh`,
      { method: 'POST' },
    ),
  saveSessionWorkspaceSkillPrefs: (sessionId: string, disabled_skill_ids: string[]) =>
    request<WorkspaceSkillsSnapshot>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/workspace-skills/prefs`,
      { method: 'PUT', body: JSON.stringify({ disabled_skill_ids }) },
    ),
  previewSessionWorkspaceSkill: (sessionId: string, slug: string, file?: string) => {
    const q = file && file.trim() ? `?file=${encodeURIComponent(file.trim())}` : ''
    return request<WorkspaceSkillPreviewResponse>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/workspace-skills/${encodeURIComponent(slug)}/preview${q}`,
    )
  },
  getPublicShare: async (token: string): Promise<PublicSharedSessionResponse> => {
    const resp = await fetch(`/api/v1/ai/public/shares/${encodeURIComponent(token)}`, {
      headers: { Accept: 'application/json' },
    })
    if (!resp.ok) {
      let msg = resp.status === 404 ? '分享链接不存在或已被取消分享' : `加载失败 (HTTP ${resp.status})`
      try {
        const data = await resp.json()
        if (typeof data?.detail === 'string' && data.detail.trim()) msg = data.detail
      } catch {
        // ignore
      }
      throw new Error(msg)
    }
    return (await resp.json()) as PublicSharedSessionResponse
  },

  // Action Approval Cards
  getAction: (sessionId: string, auditId: string) =>
    request<ActionCardPayload>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/actions/${encodeURIComponent(auditId)}`,
    ),
  resolveAction: (sessionId: string, auditId: string, values: Record<string, unknown>) =>
    request<ActionCardPayload>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/actions/${encodeURIComponent(auditId)}/resolve`,
      { method: 'POST', body: JSON.stringify({ values }) },
    ),
  confirmAction: (
    sessionId: string,
    auditId: string,
    body: {
      values?: Record<string, unknown>
      selected_indices?: number[]
      item_overrides?: Record<string, Record<string, unknown>>
      retry_failed_only?: boolean
    },
  ) =>
    request<{ audit: ActionCardPayload['audit']; ok: boolean; message: string; outcomes: unknown[] }>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/actions/${encodeURIComponent(auditId)}/confirm`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  cancelAction: (sessionId: string, auditId: string) =>
    request<ActionCardPayload['audit']>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/actions/${encodeURIComponent(auditId)}/cancel`,
      { method: 'POST' },
    ),
  retryFailedAction: (sessionId: string, auditId: string) =>
    request<ActionCardPayload>(
      `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/actions/${encodeURIComponent(auditId)}/retry-failed`,
      { method: 'POST' },
    ),

  // Workspace Skills & HTTP MCP
  listWorkspaceSkills: () =>
    request<{ global: SkillRecord[]; user: SkillRecord[] }>('/api/v1/ai/workspace/skills'),
  createUserSkill: (body: { name: string; slug?: string; description?: string; content: string }) =>
    request<SkillRecord>('/api/v1/ai/workspace/skills', { method: 'POST', body: JSON.stringify(body) }),
  uploadUserSkillZip: (file: File) => {
    const fd = new FormData()
    fd.append('file', file)
    return request<SkillRecord>('/api/v1/ai/workspace/skills/upload', { method: 'POST', body: fd })
  },
  deleteUserSkill: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/workspace/skills/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  listWorkspaceMcp: () =>
    request<{ global: McpServerRecord[]; user: McpServerRecord[] }>('/api/v1/ai/workspace/mcp'),
  createUserMcp: (body: {
    name: string
    description?: string
    url: string
    headers?: Record<string, string>
    timeout_secs?: number
  }) => request<McpServerRecord>('/api/v1/ai/workspace/mcp', { method: 'POST', body: JSON.stringify(body) }),
  probeUserMcpDraft: (body: { name?: string; url: string; headers?: Record<string, string> }) =>
    request<{ ok: boolean; message: string; tools: Array<{ name: string; description: string }> }>(
      '/api/v1/ai/workspace/mcp/probe-draft',
      { method: 'POST', body: JSON.stringify(body) },
    ),
  deleteUserMcp: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/workspace/mcp/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  // Attachments
  uploadAttachment: (file: File, sessionId: string) => {
    const fd = new FormData()
    fd.append('file', file)
    return request<AttachmentRecord>(
      `/api/v1/ai/workspace/attachments?session_id=${encodeURIComponent(sessionId)}`,
      { method: 'POST', body: fd },
    )
  },
  deleteAttachment: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/workspace/attachments/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  // Admin AI Config
  listProviderPresets: () =>
    request<{ providers: ProviderPreset[] }>('/api/v1/ai/admin/models/providers').then((r) => r.providers || []),
  listModels: () =>
    request<{ items: AiModelRecord[] }>('/api/v1/ai/admin/models').then((r) => r.items || []),
  createModel: (body: Record<string, unknown>) =>
    request<AiModelRecord>('/api/v1/ai/admin/models', { method: 'POST', body: JSON.stringify(body) }),
  updateModel: (id: string, body: Record<string, unknown>) =>
    request<AiModelRecord>(`/api/v1/ai/admin/models/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  deleteModel: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/admin/models/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  resolveModelPreview: (body: Record<string, unknown>) =>
    request<Record<string, unknown>>('/api/v1/ai/admin/models/resolve', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  probeModelDraft: (body: Record<string, unknown>) =>
    request<{ ok: boolean; latency_ms: number; status_code: number; message: string; reply_preview?: string }>(
      '/api/v1/ai/admin/models/probe-draft',
      { method: 'POST', body: JSON.stringify(body) },
    ),

  getAgentConfig: () => request<WorkspaceAgentConfig>('/api/v1/ai/admin/agent'),
  saveAgentConfig: (cfg: WorkspaceAgentConfig) =>
    request<WorkspaceAgentConfig>('/api/v1/ai/admin/agent', { method: 'PUT', body: JSON.stringify(cfg) }),

  listGlobalSkills: () =>
    request<{ items: SkillRecord[] }>('/api/v1/ai/admin/skills').then((r) => r.items || []),
  createGlobalSkill: (body: { name: string; slug?: string; description?: string; content: string; is_enabled?: boolean }) =>
    request<SkillRecord>('/api/v1/ai/admin/skills', { method: 'POST', body: JSON.stringify(body) }),
  updateGlobalSkill: (id: string, body: Partial<SkillRecord>) =>
    request<SkillRecord>(`/api/v1/ai/admin/skills/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  uploadGlobalSkillZip: (file: File) => {
    const fd = new FormData()
    fd.append('file', file)
    return request<SkillRecord>('/api/v1/ai/admin/skills/upload', { method: 'POST', body: fd })
  },
  deleteGlobalSkill: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/admin/skills/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  listGlobalMcp: () =>
    request<{ items: McpServerRecord[] }>('/api/v1/ai/admin/mcp').then((r) => r.items || []),
  createGlobalMcp: (body: {
    name: string
    description?: string
    url: string
    headers?: Record<string, string>
    timeout_secs?: number
  }) => request<McpServerRecord>('/api/v1/ai/admin/mcp', { method: 'POST', body: JSON.stringify(body) }),
  probeGlobalMcpDraft: (body: { name?: string; url: string; headers?: Record<string, string> }) =>
    request<{ ok: boolean; message: string; tools: Array<{ name: string; description: string }> }>(
      '/api/v1/ai/admin/mcp/probe-draft',
      { method: 'POST', body: JSON.stringify(body) },
    ),
  probeGlobalMcpSaved: (id: string) =>
    request<{ ok: boolean; message: string; tools: Array<{ name: string; description: string }> }>(
      `/api/v1/ai/admin/mcp/${encodeURIComponent(id)}/probe`,
      { method: 'POST' },
    ),
  deleteGlobalMcp: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/ai/admin/mcp/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  usageSummary: (days = 90, options?: { userId?: string | null; limit?: number }) => {
    const sp = new URLSearchParams({ days: String(days) })
    if (options?.userId && options.userId.trim()) {
      sp.set('user_id', options.userId.trim())
    }
    if (typeof options?.limit === 'number') {
      sp.set('limit', String(options.limit))
    }
    return request<UsageSummary>(`/api/v1/ai/admin/usage?${sp.toString()}`)
  },
  myUsage: (days = 90) =>
    request<UsageSummary>(`/api/v1/ai/workspace/my-usage?days=${encodeURIComponent(String(days))}`),
}

export interface SubscribeSessionEventsOptions {
  /** 每次成功建立 SSE 连接时触发（isReconnect=true 表示断线重连后的恢复连接）。 */
  onOpen?: (isReconnect: boolean) => void
  /** 鉴权失效或会话不存在（401/403/404）等不可恢复错误时触发，停止重连。 */
  onFatalError?: (status: number, err: Error) => void
  /** 服务端长时间无任何字节/心跳（半开 TCP 断流）的检测超时毫秒数，默认 45s。 */
  inactivityTimeoutMs?: number
}

/**
 * 基于 fetch ReadableStream 的会话 SSE 订阅器：
 * - 支持 Bearer Header 与断线 after_seq 追帧；
 * - 处理正常 EOF（代理超时/服务端重启断开）与半开连接（45s 心跳看门狗）；
 * - 指数退避 + 抖动重连，遇到 401/403/404 立即停止重试；
 * - 兼容 CRLF 分隔，并在收到 session_state(resync_required) 时自动重置 seq 游标。
 */
export function subscribeSessionEvents(
  sessionId: string,
  afterSeq: number,
  onEvent: (event: string, data: unknown, seq: number) => void,
  onError?: (err: unknown) => void,
  options?: SubscribeSessionEventsOptions,
): () => void {
  let lastSeq = afterSeq
  let closed = false
  let attempt = 0
  let hasConnectedOnce = false
  let activeCtrl: AbortController | null = null
  let retryTimer: number | null = null
  let watchdogTimer: number | null = null
  const inactivityTimeoutMs = options?.inactivityTimeoutMs ?? 45_000

  const clearTimers = () => {
    if (retryTimer !== null) {
      window.clearTimeout(retryTimer)
      retryTimer = null
    }
    if (watchdogTimer !== null) {
      window.clearTimeout(watchdogTimer)
      watchdogTimer = null
    }
  }

  const scheduleReconnect = () => {
    if (closed) return
    clearTimers()
    const baseDelay = Math.min(15_000, 1000 * 2 ** Math.min(attempt, 4))
    const jitter = Math.floor(Math.random() * 400)
    attempt += 1
    retryTimer = window.setTimeout(() => {
      retryTimer = null
      if (!closed) void connect()
    }, baseDelay + jitter)
  }

  const connect = async () => {
    if (closed) return
    clearTimers()
    const connCtrl = new AbortController()
    activeCtrl = connCtrl

    const armWatchdog = () => {
      if (watchdogTimer !== null) window.clearTimeout(watchdogTimer)
      watchdogTimer = window.setTimeout(() => {
        watchdogTimer = null
        if (!closed && !connCtrl.signal.aborted) {
          connCtrl.abort(new Error('SSE heartbeat timeout'))
        }
      }, inactivityTimeoutMs)
    }

    const token = getAuthToken()
    const headers: Record<string, string> = { Accept: 'text/event-stream' }
    if (token) headers.Authorization = `Bearer ${token}`
    if (lastSeq > 0) headers['Last-Event-ID'] = String(lastSeq)

    try {
      armWatchdog()
      const resp = await fetch(
        `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/events?after_seq=${lastSeq}`,
        { headers, signal: connCtrl.signal },
      )
      if (!resp.ok || !resp.body) {
        const httpErr = new Error(`SSE HTTP ${resp.status}`)
        if (resp.status === 401 || resp.status === 403 || resp.status === 404) {
          closed = true
          clearTimers()
          options?.onFatalError?.(resp.status, httpErr)
          onError?.(httpErr)
          return
        }
        throw httpErr
      }

      const isReconnect = hasConnectedOnce
      hasConnectedOnce = true
      attempt = 0
      options?.onOpen?.(isReconnect)

      const reader = resp.body.getReader()
      const decoder = new TextDecoder()
      let buf = ''

      while (!closed) {
        armWatchdog()
        const { value, done } = await reader.read()
        if (done) break
        buf += decoder.decode(value, { stream: true })
        const frames = buf.split(/\r?\n\r?\n/)
        buf = frames.pop() || ''
        for (const frame of frames) {
          let evName = 'message'
          let evId = lastSeq
          let hasId = false
          const dataLines: string[] = []
          for (const rawLine of frame.split(/\r?\n/)) {
            if (rawLine.startsWith('event:')) evName = rawLine.slice(6).trim()
            else if (rawLine.startsWith('id:')) {
              const parsed = Number(rawLine.slice(3).trim())
              if (Number.isFinite(parsed) && parsed > 0) {
                evId = parsed
                hasId = true
              }
            } else if (rawLine.startsWith('data:')) {
              dataLines.push(rawLine.slice(5).trimStart())
            }
          }
          if (dataLines.length === 0) continue
          const rawData = dataLines.join('\n')
          let parsed: unknown = rawData
          try {
            parsed = JSON.parse(rawData)
          } catch {
            // keep raw text
          }
          if (evName === 'session_state' && parsed && typeof parsed === 'object') {
            const st = parsed as { current_seq?: unknown; resync_required?: unknown }
            if (typeof st.current_seq === 'number' && Number.isFinite(st.current_seq)) {
              if (st.resync_required || st.current_seq < lastSeq) {
                lastSeq = st.current_seq
              } else {
                lastSeq = Math.max(lastSeq, st.current_seq)
              }
            }
          } else if (hasId) {
            lastSeq = Math.max(lastSeq, evId)
          }
          onEvent(evName, parsed, hasId ? evId : lastSeq)
        }
      }

      // 服务端重启或反代空闲断开触发的干净 EOF 也必须重连，避免界面永久停留在"运行中"
      if (!closed) {
        scheduleReconnect()
      }
    } catch (err) {
      if (!closed) {
        onError?.(err)
        scheduleReconnect()
      }
    } finally {
      if (watchdogTimer !== null) {
        window.clearTimeout(watchdogTimer)
        watchdogTimer = null
      }
      if (activeCtrl === connCtrl) {
        activeCtrl = null
      }
    }
  }

  void connect()
  return () => {
    closed = true
    clearTimers()
    activeCtrl?.abort()
    activeCtrl = null
  }
}

export function authBlobUrl(path: string): string {
  const token = getAuthToken()
  if (!token) return path
  const sep = path.includes('?') ? '&' : '?'
  return `${path}${sep}token=${encodeURIComponent(token)}`
}
