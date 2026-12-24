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

  usageSummary: (days = 14, limit = 100) =>
    request<UsageSummary>(`/api/v1/ai/admin/usage?days=${days}&limit=${limit}`),
}

/**
 * 基于 fetch ReadableStream 的会话 SSE 订阅器（支持 Bearer Header 与断线 after_seq 追帧）。
 */
export function subscribeSessionEvents(
  sessionId: string,
  afterSeq: number,
  onEvent: (event: string, data: unknown, seq: number) => void,
  onError?: (err: unknown) => void,
): () => void {
  const ctrl = new AbortController()
  let lastSeq = afterSeq
  let closed = false

  const connect = async () => {
    const token = getAuthToken()
    const headers: Record<string, string> = { Accept: 'text/event-stream' }
    if (token) headers.Authorization = `Bearer ${token}`
    if (lastSeq > 0) headers['Last-Event-ID'] = String(lastSeq)

    try {
      const resp = await fetch(
        `/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/events?after_seq=${lastSeq}`,
        { headers, signal: ctrl.signal },
      )
      if (!resp.ok || !resp.body) {
        throw new Error(`SSE HTTP ${resp.status}`)
      }
      const reader = resp.body.getReader()
      const decoder = new TextDecoder()
      let buf = ''

      while (!closed) {
        const { value, done } = await reader.read()
        if (done) break
        buf += decoder.decode(value, { stream: true })
        const frames = buf.split('\n\n')
        buf = frames.pop() || ''
        for (const frame of frames) {
          let evName = 'message'
          let evId = lastSeq
          const dataLines: string[] = []
          for (const rawLine of frame.split('\n')) {
            const line = rawLine.replace(/\r$/, '')
            if (line.startsWith('event:')) evName = line.slice(6).trim()
            else if (line.startsWith('id:')) {
              const parsed = Number(line.slice(3).trim())
              if (Number.isFinite(parsed) && parsed > 0) evId = parsed
            } else if (line.startsWith('data:')) {
              dataLines.push(line.slice(5).trimStart())
            }
          }
          if (dataLines.length === 0) continue
          lastSeq = Math.max(lastSeq, evId)
          const rawData = dataLines.join('\n')
          let parsed: unknown = rawData
          try {
            parsed = JSON.parse(rawData)
          } catch {
            // keep raw text
          }
          onEvent(evName, parsed, evId)
        }
      }
    } catch (err) {
      if (!closed && !ctrl.signal.aborted) {
        onError?.(err)
        window.setTimeout(() => {
          if (!closed) void connect()
        }, 2500)
      }
    }
  }

  void connect()
  return () => {
    closed = true
    ctrl.abort()
  }
}

export function authBlobUrl(path: string): string {
  const token = getAuthToken()
  if (!token) return path
  const sep = path.includes('?') ? '&' : '?'
  return `${path}${sep}token=${encodeURIComponent(token)}`
}
