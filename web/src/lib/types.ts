export interface FrameworkCapabilities {
  case_results: boolean
  case_retry: boolean
  report_link: boolean
  case_queue_distributed: boolean
  shard_artifacts: boolean
  custom_coordinator: boolean
}

export interface OSCommandSet {
  default?: string
  windows?: string
  linux?: string
  default_shell?: string
  windows_shell?: string
  linux_shell?: string
  env?: Record<string, string>
}

export interface BatchWorkerConfig {
  max_batch_size?: number
  lease_seconds?: number
  heartbeat_interval_seconds?: number
  active_case_stall_seconds?: number
  between_cases_stall_seconds?: number
  batch_timeout_seconds?: number
  continue_on_batch_failure?: boolean
  fatal_exit_codes?: number[]
  max_collect_wait_seconds?: number
}

export interface StageCommands {
  collect?: OSCommandSet
  run?: OSCommandSet
  aggregate?: OSCommandSet
  master?: OSCommandSet
  worker?: OSCommandSet
}

export interface ExecutionSpec {
  shell?: string
  workdir?: string
  env?: Record<string, string>
  graceful_cancel_timeout?: number
  batch_mode?: string
  batch_config?: BatchWorkerConfig
  setup?: OSCommandSet
  teardown?: OSCommandSet
  commands?: StageCommands
}

export interface RetryConfig {
  clear_params?: string[]
  override_params?: Record<string, unknown>
  target_param?: string
}

export type ParamFieldType = 'string' | 'int' | 'float' | 'boolean' | 'select' | 'multi_select'
export type ParamApplyStage = 'collect' | 'run' | 'both'

export interface FrameworkParamDef {
  key: string
  label: string
  field_type: ParamFieldType
  required?: boolean
  apply_stage?: ParamApplyStage
  clear_on_retry?: boolean
  default_value?: unknown
  options?: Array<string | number | boolean | { label: string; value: string | number | boolean }>
  description?: string
  sort_order?: number
}

export interface Framework {
  name: string
  display_name: string
  description?: string
  is_active: boolean
  capabilities: FrameworkCapabilities
  execution_spec: ExecutionSpec
  retry_config?: RetryConfig
  params?: FrameworkParamDef[]
  created_at?: string
  updated_at?: string
}

export interface Project {
  id: string
  name: string
  description?: string
  repository?: string
  project_types?: string[]
  framework_name: string
  support_distributed: boolean
  require_failure_handling?: boolean
  automation_coverage?: number
  execution_spec_override?: ExecutionSpec
  machine_codes?: string[]
  git_credential_id?: string
  created_at?: string
  updated_at?: string
}

export interface MachineResources {
  cpu_percent?: number
  memory_percent?: number
  disk_percent?: number
  disk_path?: string
}

export interface Machine {
  machine_code: string
  protocol_version: number
  agent_instance_id: string
  agent_version: string
  hostname: string
  os_type: string
  os_raw?: string
  arch: string
  advertise_host: string
  api_port: number
  agent_status: string
  execution_status: string
  current_execution_id?: string
  current_task_id?: string
  screen_available: boolean
  screen_reason?: string
  resources?: MachineResources
  last_heartbeat_at?: string
  updated_at?: string
}

export interface Task {
  id: string
  name: string
  description?: string
  template_id?: string
  project_id: string
  framework_name: string
  framework_snapshot: {
    name: string
    display_name: string
    capabilities: FrameworkCapabilities
  }
  status: string
  queue_state?: string
  result?: string
  progress: number
  summary?: string
  error_message?: string
  result_url?: string
  execution_mode: string
  parallelism: number
  preferred_machine_code?: string
  target_os_types?: string[]
  branch?: string
  params?: Record<string, unknown>
  extra_cli_args?: string
  setup_script?: string
  setup_shell?: string
  setup_env?: Record<string, string>
  teardown_script?: string
  teardown_shell?: string
  teardown_env?: Record<string, string>
  timeout_seconds: number
  priority?: number
  total_cases: number
  passed_cases: number
  failed_cases: number
  error_cases: number
  skipped_cases: number
  started_at?: string
  completed_at?: string
  created_at?: string
  updated_at?: string
}

export interface CaseResult {
  case_id: string
  case_key: string
  display_name?: string
  status: string
  attempt_count?: number
  execution_time?: number
  error_message?: string
  error_type?: string
  stack_trace?: string
  output?: string
  machine_code?: string
  started_at?: string
  completed_at?: string
}

export interface Allocation {
  id: string
  task_id: string
  machine_code: string
  role: string
  status: string
  agent_url?: string
  batches_completed: number
  failure_reason?: string
  allocated_at?: string
  joined_at?: string
  released_at?: string
}

export interface LogItem {
  sequence: number
  stream: string
  content: string
  timestamp: string
}

export interface LogBatch {
  task_id: string
  execution_id: string
  machine_code: string
  session_id: string
  items: LogItem[]
}

export interface ShardMeta {
  shard_id: string
  task_id: string
  batch_id?: string
  machine_code?: string
  kind: string
  shard_name: string
  size_bytes: number
  sha256?: string
  created_at?: string
}

export interface GitCredential {
  id: string
  name: string
  host_pattern?: string
  auth_type: string
  username?: string
  has_secret: boolean
  created_at?: string
}

export interface NotificationWebhook {
  id: string
  name: string
  channel: string
  url: string
  secret?: string
  events: string[]
  project_id?: string
  is_active: boolean
  created_at?: string
}

export type TemplateScheduleType = 'none' | 'interval' | 'cron'

export interface TaskTemplate {
  id: string
  name: string
  description?: string
  project_id: string
  branch?: string
  parallelism: number
  preferred_machine_code?: string
  target_os_types?: string[]
  require_screen?: boolean
  timeout_seconds: number
  params?: Record<string, unknown>
  extra_cli_args?: string
  setup_script?: string
  setup_shell?: string
  setup_env?: Record<string, string>
  teardown_script?: string
  teardown_shell?: string
  teardown_env?: Record<string, string>
  schedule_type?: TemplateScheduleType
  cron_expr?: string
  interval_minutes?: number
  cron_enabled: boolean
  last_triggered_at?: string
  next_run_at?: string
  created_at?: string
  updated_at?: string
}

export interface AgentFileEntry {
  name: string
  path: string
  is_dir: boolean
  size: number
  modified_at?: string
}

export interface AgentFileList {
  path: string
  parent?: string
  entries: AgentFileEntry[]
}

export interface RBACRoleRef {
  id: string
  code: string
  name: string
}

export interface RBACUser {
  id: string
  username: string
  display_name?: string
  email?: string
  is_active: boolean
  is_superuser: boolean
  roles?: RBACRoleRef[]
  last_login_at?: string
  created_at?: string
  updated_at?: string
}

export interface RBACRole {
  id: string
  code: string
  name: string
  description?: string
  is_builtin: boolean
  user_count?: number
  menu_count?: number
  api_count?: number
  created_at?: string
  updated_at?: string
}

export interface RBACMenuItem {
  key: string
  name: string
  group: string
  order: number
  guest_allowed: boolean
}

export interface RBACAPIRoute {
  id: string
  method: string
  path: string
  summary: string
  tags: string
  updated_at?: string
}

export interface RBACRolePermissions {
  role_id: string
  role_name: string
  menu_keys: string[]
  api_keys: string[]
}

export interface AuthMe {
  auth_enabled: boolean
  guest_read_enabled?: boolean
  authenticated: boolean
  guest?: boolean
  username: string
  role: string
  is_superuser?: boolean
  user?: RBACUser
  menus: string[]
  permissions: string[]
}

export interface FailureAnalysis {
  task_id: string
  status: 'pending' | 'in_progress' | 'resolved' | 'ignored'
  category: 'product_bug' | 'test_script' | 'environment' | 'flaky' | 'infra' | 'other'
  owner?: string
  root_cause?: string
  resolution?: string
  issue_url?: string
  updated_by?: string
  created_at?: string
  updated_at?: string
}

export interface FailureTriageItem {
  task: Task
  analysis?: FailureAnalysis
}

export interface DailyTrendPoint {
  date: string
  total: number
  passed: number
  failed: number
  errored: number
  pass_rate: number
  case_total: number
}

export interface FlakyCaseStat {
  case_key: string
  display_name?: string
  total_runs: number
  passed_runs: number
  failed_runs: number
  failure_rate: number
  last_failed_at?: string
  last_task_id?: string
}

export interface FrameworkUsageStat {
  framework_name: string
  total_tasks: number
  passed_tasks: number
  pass_rate: number
}

export interface AnalyticsOverview {
  window_days: number
  total_tasks: number
  completed_tasks: number
  passed_tasks: number
  failed_tasks: number
  pending_failures: number
  task_pass_rate: number
  daily_trends: DailyTrendPoint[]
  flaky_cases: FlakyCaseStat[]
  framework_breakdown: FrameworkUsageStat[]
}
