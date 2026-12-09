import type {
  Allocation,
  CaseResult,
  ExecutionSpec,
  Framework,
  FrameworkCapabilities,
  LogBatch,
  Machine,
  ParamSpec,
  Project,
  RetryConfig,
  ShardMeta,
  Task,
} from './types';

const API_BASE = (import.meta.env.VITE_API_BASE as string | undefined)?.replace(/\/+$/, '') || '';

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const headers: Record<string, string> = {
    Accept: 'application/json',
    ...(init?.headers as Record<string, string> | undefined),
  };
  if (init?.body && !headers['Content-Type']) {
    headers['Content-Type'] = 'application/json';
  }
  const resp = await fetch(`${API_BASE}${path}`, { ...init, headers });
  if (resp.status === 204) {
    return undefined as unknown as T;
  }
  const text = await resp.text();
  if (!resp.ok) {
    let message = `HTTP ${resp.status}`;
    try {
      const parsed = JSON.parse(text);
      if (parsed?.errors?.length) {
        message = parsed.errors
          .map((e: { location?: string; message?: string }) => `${e.location ? e.location + ': ' : ''}${e.message || ''}`)
          .join('; ');
      } else if (parsed?.detail) {
        message = parsed.detail;
      } else if (parsed?.title) {
        message = parsed.title;
      }
    } catch {
      if (text.trim()) message = text.trim();
    }
    throw new Error(message);
  }
  return text ? (JSON.parse(text) as T) : (undefined as unknown as T);
}

export interface CreateFrameworkPayload {
  name: string;
  display_name: string;
  description?: string;
  is_active: boolean;
  capabilities: FrameworkCapabilities;
  execution_spec: ExecutionSpec;
  retry_config?: RetryConfig;
  params?: ParamSpec[];
}

export type UpdateFrameworkPayload = Omit<CreateFrameworkPayload, 'name'>;

export interface CreateProjectPayload {
  name: string;
  description?: string;
  repository?: string;
  framework_name: string;
  support_distributed: boolean;
  execution_spec_override?: ExecutionSpec;
  machine_codes?: string[];
}

export interface CreateTaskPayload {
  name: string;
  project_id: string;
  parallelism?: number;
  target_os_types?: string[];
  branch?: string;
  params?: Record<string, unknown>;
  timeout_seconds?: number;
}

export const api = {
  health: () => request<{ status: string; service: string }>('/healthz'),

  // Frameworks
  listFrameworks: async (): Promise<Framework[]> => {
    const res = await request<{ items: Framework[] | null }>('/api/v1/frameworks');
    return res.items || [];
  },
  getFramework: (name: string) => request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}`),
  createFramework: (payload: CreateFrameworkPayload) =>
    request<Framework>('/api/v1/frameworks', { method: 'POST', body: JSON.stringify(payload) }),
  updateFramework: (name: string, payload: UpdateFrameworkPayload) =>
    request<Framework>(`/api/v1/frameworks/${encodeURIComponent(name)}`, {
      method: 'PUT',
      body: JSON.stringify(payload),
    }),
  deleteFramework: (name: string) =>
    request<void>(`/api/v1/frameworks/${encodeURIComponent(name)}`, { method: 'DELETE' }),

  // Projects
  listProjects: async (): Promise<Project[]> => {
    const res = await request<{ items: Project[] | null }>('/api/v1/projects');
    return res.items || [];
  },
  createProject: (payload: CreateProjectPayload) =>
    request<Project>('/api/v1/projects', { method: 'POST', body: JSON.stringify(payload) }),

  // Machines
  listMachines: async (): Promise<Machine[]> => {
    const res = await request<{ items: Machine[] | null }>('/api/v1/machines');
    return res.items || [];
  },

  // Tasks
  listTasks: async (): Promise<Task[]> => {
    const res = await request<{ items: Task[] | null }>('/api/v1/tasks');
    return res.items || [];
  },
  getTask: (id: string) => request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}`),
  createTask: (payload: CreateTaskPayload) =>
    request<Task>('/api/v1/tasks', { method: 'POST', body: JSON.stringify(payload) }),
  cancelTask: (id: string, reason = '控制台人工取消') =>
    request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      body: JSON.stringify({ reason }),
    }),
  retryTaskCases: (id: string, caseKeys: string[] = []) =>
    request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}/retry`, {
      method: 'POST',
      body: JSON.stringify({ case_keys: caseKeys }),
    }),
  listTaskCases: async (id: string): Promise<CaseResult[]> => {
    const res = await request<{ items: CaseResult[] | null }>(`/api/v1/tasks/${encodeURIComponent(id)}/cases`);
    return res.items || [];
  },
  listTaskAllocations: async (id: string): Promise<Allocation[]> => {
    const res = await request<{ items: Allocation[] | null }>(
      `/api/v1/tasks/${encodeURIComponent(id)}/allocations`,
    );
    return res.items || [];
  },
  listTaskLogs: async (id: string): Promise<LogBatch[]> => {
    const res = await request<{ items: LogBatch[] | null }>(`/api/v1/tasks/${encodeURIComponent(id)}/logs`);
    return res.items || [];
  },
  listTaskShards: async (id: string, kind = ''): Promise<ShardMeta[]> => {
    const q = kind ? `?kind=${encodeURIComponent(kind)}` : '';
    const res = await request<{ items: ShardMeta[] | null }>(`/api/v1/tasks/${encodeURIComponent(id)}/shards${q}`);
    return res.items || [];
  },
  shardDownloadURL: (taskId: string, shardId: string) =>
    `${API_BASE}/api/v1/tasks/${encodeURIComponent(taskId)}/shards/${encodeURIComponent(shardId)}/download`,
};
