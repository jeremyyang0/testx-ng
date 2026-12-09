/**
 * TestX NG 前端类型定义（严格对齐 Go `NG/testx/internal/domain/*.go` 与 OpenAPI 3.1 契约）。
 */

export interface FrameworkCapabilities {
  case_results: boolean;
  case_retry: boolean;
  report_link: boolean;
  case_queue_distributed: boolean;
  shard_artifacts: boolean;
  custom_coordinator: boolean;
}

export interface OSCommandSet {
  default?: string;
  windows?: string;
  linux?: string;
}

export interface BatchWorkerConfig {
  max_batch_size?: number;
  lease_seconds?: number;
  heartbeat_interval_seconds?: number;
  active_case_stall_seconds?: number;
  between_cases_stall_seconds?: number;
  batch_timeout_seconds?: number;
  continue_on_batch_failure?: boolean;
  fatal_exit_codes?: number[];
  max_collect_wait_seconds?: number;
}

export interface StageCommands {
  collect?: OSCommandSet;
  run?: OSCommandSet;
  aggregate?: OSCommandSet;
  master?: OSCommandSet;
  worker?: OSCommandSet;
}

export interface ExecutionSpec {
  shell?: string;
  workdir?: string;
  env?: Record<string, string>;
  graceful_cancel_timeout?: number;
  batch_mode?: string;
  batch_config?: BatchWorkerConfig;
  setup?: OSCommandSet;
  commands: StageCommands;
}

export interface RetryConfig {
  clear_params?: string[];
  override_params?: Record<string, unknown>;
  target_param?: string;
}

export interface ParamSpec {
  key: string;
  label: string;
  field_type: 'string' | 'int' | 'float' | 'boolean' | 'multi_select';
  required?: boolean;
  default_value?: unknown;
  options?: unknown[];
  description?: string;
  sort_order?: number;
}

export interface Framework {
  name: string;
  display_name: string;
  description?: string;
  is_active: boolean;
  capabilities: FrameworkCapabilities;
  execution_spec: ExecutionSpec;
  retry_config?: RetryConfig;
  params?: ParamSpec[];
  created_at: string;
  updated_at: string;
}

export interface FrameworkSnapshot {
  name: string;
  display_name: string;
  capabilities: FrameworkCapabilities;
}

export interface Project {
  id: string;
  name: string;
  description?: string;
  repository?: string;
  framework_name: string;
  support_distributed: boolean;
  execution_spec_override?: ExecutionSpec;
  machine_codes?: string[];
  created_at: string;
  updated_at: string;
}

export interface MachineResources {
  cpu_percent?: number;
  memory_percent?: number;
  disk_percent?: number;
  disk_path?: string;
}

export interface Machine {
  machine_code: string;
  protocol_version: number;
  agent_instance_id: string;
  agent_version: string;
  hostname: string;
  os_type: string;
  os_raw?: string;
  arch: string;
  advertise_host: string;
  api_port: number;
  agent_sync_version: number;
  agent_status: 'online' | 'offline' | string;
  execution_status: 'idle' | 'preparing' | 'running' | 'unknown' | string;
  current_execution_id?: string;
  current_task_id?: string;
  screen_available: boolean;
  screen_reason?: string;
  resources: MachineResources;
  last_heartbeat_at: string;
  updated_at: string;
}

export interface Allocation {
  id: string;
  task_id: string;
  machine_code: string;
  role: string;
  status: string;
  agent_url?: string;
  batches_completed: number;
  failure_reason?: string;
  allocated_at: string;
  joined_at?: string;
  released_at?: string;
}

export interface RetryTarget {
  case_id?: string;
  case_key: string;
}

export interface Task {
  id: string;
  name: string;
  project_id: string;
  framework_name: string;
  framework_snapshot: FrameworkSnapshot;
  status: string;
  queue_state: string;
  result?: string;
  progress: number;
  summary?: string;
  error_message?: string;
  result_url?: string;
  framework_finalized: boolean;
  execution_mode: 'standalone' | 'distributed' | string;
  parallelism: number;
  target_os_types?: string[];
  branch?: string;
  params?: Record<string, unknown>;
  retry_targets?: RetryTarget[];
  timeout_seconds: number;
  total_cases: number;
  passed_cases: number;
  failed_cases: number;
  error_cases: number;
  skipped_cases: number;
  started_at?: string;
  completed_at?: string;
  created_at: string;
  updated_at: string;
}

export interface CaseResult {
  task_id: string;
  case_id: string;
  case_key: string;
  display_name?: string;
  status: 'pending' | 'running' | 'passed' | 'failed' | 'error' | 'skipped' | 'cancelled' | string;
  lease_batch_id?: string;
  lease_allocation_id?: string;
  attempt: number;
  execution_time?: number;
  started_at?: string;
  completed_at?: string;
  error_message?: string;
  error_type?: string;
  stack_trace?: string;
  output?: string;
  machine_code?: string;
  updated_at: string;
}

export interface LogItem {
  sequence: number;
  stream: 'stdout' | 'stderr' | string;
  content: string;
  timestamp: string;
}

export interface LogBatch {
  task_id: string;
  execution_id: string;
  machine_code: string;
  session_id: string;
  items: LogItem[];
}

export interface ShardMeta {
  shard_id: string;
  task_id: string;
  batch_id?: string;
  machine_code?: string;
  kind: string;
  shard_name: string;
  size_bytes: number;
  sha256?: string;
  download_path: string;
  created_at: string;
}

export function supportsDistributed(caps?: Partial<FrameworkCapabilities>): boolean {
  return Boolean(caps?.case_queue_distributed || caps?.custom_coordinator);
}

export function isTerminalTaskStatus(status: string): boolean {
  return ['completed', 'failed', 'error', 'cancelled', 'timeout'].includes(status);
}
