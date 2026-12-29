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

export type AggregateMode = 'allure_server' | 'command'

export interface ReportAggregationConfig {
  mode?: AggregateMode | string
  allure_server_url?: string
  allure_server_version?: string
}

export interface ExecutionSpec {
  shell?: string
  workdir?: string
  env?: Record<string, string>
  graceful_cancel_timeout?: number
  batch_mode?: string
  shard_artifact_kind?: string
  batch_config?: BatchWorkerConfig
  setup?: OSCommandSet
  teardown?: OSCommandSet
  aggregate_config?: ReportAggregationConfig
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

export interface ProjectBranchesResponse {
  configured: boolean
  branches: string[]
  default_branch?: string | null
  cached?: boolean
}

export interface MachineResources {
  cpu_percent?: number
  memory_percent?: number
  disk_percent?: number
  disk_path?: string
}

export interface ResourceSample {
  cpu_percent?: number
  memory_percent?: number
  disk_percent?: number
  disk_path?: string
  sampled_at: string
}

export interface Machine {
  machine_code: string
  name?: string
  description?: string
  protocol_version: number
  agent_instance_id: string
  agent_version: string
  hostname: string
  os_type: string
  os_raw?: string
  arch: string
  advertise_host: string
  api_port: number
  mac_address?: string
  mac_addresses?: string[]
  agent_status: string
  execution_status: string
  current_execution_id?: string
  current_task_id?: string
  screen_available: boolean
  screen_reason?: string
  resources?: MachineResources
  resource_history?: ResourceSample[]
  last_heartbeat_at?: string
  updated_at?: string
  hci_cluster_id?: string
  hci_cluster_name?: string
  hci_vm_id?: string
  hci_vm_name?: string
  hci_power_policy?: 'unmanaged' | 'elastic' | 'always_on' | 'manual' | string
  hci_power_state?: 'running' | 'starting' | 'stopping' | 'stopped' | 'unknown' | string
  hci_vcpu?: number
  hci_memory_mb?: number
  hci_power_updated_at?: string
  hci_last_boot_at?: string
  hci_idle_since?: string
  hci_stopped_since?: string
  hci_boot_failures?: number
  hci_backoff_until?: string
  hci_last_error?: string
  hci_console_active_until?: string
  hci_template_id?: string
  hci_is_cloned?: boolean
  hci_name_locked?: boolean
  project_ids?: string[]
  is_favorite?: boolean
  agent_os_family?: 'windows' | 'linux' | string
  agent_arch_norm?: 'amd64' | 'arm64' | string
  agent_update_status?: 'up_to_date' | 'update_available' | 'no_package' | 'unsupported' | string
  latest_agent_version?: string
  agent_rfb_available?: boolean
}

export interface AgentReleaseArtifact {
  id: string
  version: string
  os: string
  arch: string
  filename: string
  size_bytes: number
  sha256: string
  download_count: number
  uploaded_by?: string
  uploaded_at?: string
}

export interface AgentRelease {
  version: string
  notes: string
  is_active?: boolean
  published_by?: string
  created_at?: string
  updated_at?: string
  artifacts: AgentReleaseArtifact[]
}

export interface AgentReleaseCatalog {
  items: AgentRelease[]
  active_version: string
  supported_os: string[]
  enabled_archs: string[]
  reserved_archs: string[]
  public_base_url: string
}

export interface MachineUpdateCheckItem {
  machine_code: string
  machine_name?: string
  online: boolean
  current_version: string
  normalized_os?: string
  normalized_arch?: string
  target_version?: string
  update_state: 'up_to_date' | 'update_available' | 'no_package' | 'unsupported' | string
  artifact?: AgentReleaseArtifact
}

export interface CheckUpdatesResult {
  active_version: string
  total_machines: number
  updatable_count: number
  updatable_online_count: number
  items: MachineUpdateCheckItem[]
}

export interface ManagedUpgradeResult {
  ok: boolean
  machine_code: string
  previous_version: string
  target_version: string
  download_url: string
  sha256: string
  restarted: boolean
  message: string
}

export interface BatchEditMachineResult {
  machine_code: string
  name?: string
  advertise_host?: string
  ok: boolean
  error?: string
}

export interface BatchDeleteMachineResult {
  machine_code: string
  name?: string
  advertise_host?: string
  ok: boolean
  hci_deleted?: boolean
  error?: string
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
  git_commit?: string
  params?: Record<string, unknown>
  extra_cli_args?: string
  template_pre_clone_script?: string
  template_pre_clone_shell?: string
  template_pre_clone_status?: string
  template_pre_clone_done?: boolean
  template_pre_clone_executed_at?: string
  template_pre_clone_output?: string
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
  id?: number
  task_id: string
  execution_id: string
  machine_code: string
  session_id: string
  items: LogItem[]
}

export interface TaskPageResponse {
  items: Task[]
  total: number
  page: number
  page_size: number
  active_count: number
  failure_analyses?: Record<string, FailureAnalysis>
}

export interface CasePageResponse {
  items: CaseResult[]
  total: number
  page: number
  page_size: number
  machine_codes: string[]
}

export interface LogPageResponse {
  items: LogBatch[]
  total_batches: number
  first_id?: number | null
  last_id?: number | null
  has_more_before: boolean
  machine_codes: string[]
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
  template_pre_clone_script?: string
  template_pre_clone_shell?: string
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
  protected?: boolean
}

export interface AgentFileRootEntry {
  name: string
  path: string
  kind: string
  total_bytes?: number
  available_bytes?: number
}

export interface AgentFileRoots {
  allow_full_disk: boolean
  workspace_dir: string
  home_dir?: string
  roots: AgentFileRootEntry[]
  shortcuts: AgentFileRootEntry[]
}

export interface AgentFileList {
  path: string
  parent?: string
  entries: AgentFileEntry[]
}

export interface HCICapacitySnapshot {
  total_vcpu: number
  allocated_vcpu: number
  available_vcpu: number
  total_memory_mb: number
  allocated_memory_mb: number
  available_memory_mb: number
  cpu_usage_percent?: number
  memory_usage_percent?: number
  running_vm_count: number
  max_host_vcpu?: number
  max_host_memory_mb?: number
  min_host_vcpu?: number
  min_host_memory_mb?: number
  physical_cpu_cores?: number
  logical_cpu_cores?: number
  vcpu_allocated_all?: number | null
  az_quota_occupied?: number | null
  vcpu_capacity_source?: string
  vcpu_usage_source?: string
  host_count?: number
  host_allocation_max_total?: number
  host_mem_allocation_max_total?: number
  az_cpu_limit?: number | null
  az_cpu_total?: number | null
  overview_cpu_limit?: number | null
  overview_cpu_total?: number | null
  overview_endpoint?: string
  allocatable_memory_mb?: number
  realtime_available_vcpu?: number | null
  sampled_at?: string
}

export interface HCIClusterManagedSummary {
  total: number
  running: number
  stopped: number
  starting: number
  cloned: number
  managed_used_vcpu: number
  managed_used_memory_mb: number
}

export interface HCIProviderTypeOption {
  type: string
  label: string
  description: string
  auth_types: string[]
}

export interface HCICluster {
  id: string
  name: string
  provider_type: 'sangfor_scp' | 'generic_http' | 'mock' | string
  base_url: string
  auth_type: string
  auth_username?: string
  has_auth_secret: boolean
  auth_header_name?: string
  extra_header_keys?: string[]
  provider_options?: Record<string, unknown>
  verify_ssl: boolean
  timeout_seconds: number
  enabled: boolean
  auto_schedule_enabled: boolean
  description?: string
  max_vcpu_budget?: number | null
  max_memory_mb_budget?: number | null
  max_running_vms?: number | null
  min_free_vcpu_reserve: number
  min_free_memory_mb_reserve: number
  max_cpu_usage_percent: number
  max_concurrent_booting: number
  idle_shutdown_minutes: number
  min_boot_hold_minutes: number
  boot_timeout_seconds: number
  graceful_shutdown_timeout_seconds: number
  warm_standby_count: number
  last_capacity_snapshot?: HCICapacitySnapshot | null
  last_synced_at?: string
  last_error?: string
  managed_summary?: HCIClusterManagedSummary | null
  created_at?: string
  updated_at?: string
}

export interface HCIServerGroup {
  id: string
  name: string
  parent_id?: string
  path?: string
  az_id?: string
  vm_count?: number
}

export interface HCIVMItem {
  vm_id: string
  name: string
  power_state: string
  vcpu: number
  memory_mb: number
  ip_addresses?: string[]
  mac_addresses?: string[]
  hostname?: string
  os_family?: string
  host_name?: string
  group_id?: string
  group_name?: string
  bound_machine_code?: string
  bound_machine_name?: string
  bound_os_type?: string
  bound_power_policy?: string
}

export interface HCIDeletedMachineItem {
  machine_code: string
  machine_name: string
  vm_id: string
  vm_name: string
  reason: string
}

export interface HCISyncResult {
  cluster_id: string
  cluster_name: string
  synced_vms: number
  updated_machines: number
  auto_bound: Array<{
    machine_code: string
    machine_name?: string
    vm_id: string
    vm_name: string
    match_by: string
    matched_mac?: string
    power_state?: string
  }>
  unbound_deleted: string[]
  deleted_machines?: HCIDeletedMachineItem[]
  missing_vm_codes?: string[]
  mac_mismatches: string[]
  capacity?: HCICapacitySnapshot
}

export interface HCIPowerOperation {
  id: string
  cluster_id: string
  machine_code: string
  vm_id: string
  action: string
  status: string
  trigger_source: string
  trigger_task_id?: string
  reason?: string
  provider_task_id?: string
  requested_by_user_id?: string
  started_at?: string
  completed_at?: string
  error_message?: string
  created_at?: string
  updated_at?: string
}

export interface HCICloneLimits {
  cluster_id: string
  total_vcpu: number
  allocated_vcpu: number
  available_vcpu: number
  total_memory_mb: number
  allocated_memory_mb: number
  allocatable_memory_mb: number
  available_memory_mb: number
  cpu_usage_percent?: number | null
  memory_usage_percent?: number | null
  max_cpu_usage_percent?: number | null
  cpu_usage_blocked: boolean
  realtime_available_vcpu?: number | null
  vcpu_capacity_source?: string
  physical_cpu_cores?: number
  logical_cpu_cores?: number
  single_vm_max_vcpu: number
  single_vm_max_memory_mb: number
  cluster_free_vcpu: number
  cluster_free_memory_mb: number
  effective_max_vcpu: number
  effective_max_memory_mb: number
  in_flight_clone_count: number
  in_flight_clone_vcpu: number
  in_flight_clone_memory_mb: number
  has_capacity_snapshot: boolean
}

export interface HCIVMSnapshot {
  snapshot_id: string
  name: string
  description?: string
  created_at?: string
  snapshot_type?: string
  status?: string
  is_latest?: boolean
  is_protected?: boolean
}

export interface HCIVmTemplate {
  id: string
  cluster_id: string
  name: string
  source_vm_id: string
  source_vm_name?: string
  source_snapshot_id?: string
  source_snapshot_name?: string
  os_type: string
  clone_type: 'link' | 'fast' | 'full' | string
  name_prefix: string
  project_ids?: string[]
  project_names?: string[]
  target_group_id?: string
  default_power_policy: string
  default_vcpu: number
  min_vcpu: number
  max_vcpu: number
  default_memory_mb: number
  min_memory_mb: number
  max_memory_mb: number
  max_cloned_vms: number
  max_concurrent_cloning: number
  enabled: boolean
  auto_scale_enabled: boolean
  reclaim_mode: 'keep_stopped' | 'delete_after_idle' | string
  reclaim_idle_hours: number
  reclaim_force_delete?: boolean
  description?: string
  cloned_total: number
  cloned_running: number
  cloned_stopped: number
  active_cloning: number
  remaining_quota: number
  created_at?: string
  updated_at?: string
}

export interface HCICloneOperation {
  id: string
  cluster_id: string
  template_id?: string
  action: 'clone' | 'resize' | 'delete' | string
  status: string
  trigger_source: string
  trigger_task_id?: string
  source_vm_id: string
  source_snapshot_id?: string
  clone_type?: string
  target_vm_name: string
  target_vcpu: number
  target_memory_mb: number
  target_project_ids?: string[]
  target_power_policy?: string
  new_vm_id?: string
  new_mac_addresses?: string[]
  claimed_machine_code?: string
  provider_task_id?: string
  requested_by_user_id?: string
  reason?: string
  error_message?: string
  started_at?: string
  completed_at?: string
  created_at?: string
  updated_at?: string
}

export interface HCIReconcileClonePlanItem {
  operation_id?: string
  template_id: string
  template_name: string
  os_type: string
  target_vm_name: string
  vcpu: number
  memory_mb: number
  clone_type: string
  for_task_id?: string
  reason: string
}

export interface HCIReconcileReclaimPlanItem {
  operation_id?: string
  machine_code: string
  machine_name: string
  vm_id: string
  template_id: string
  template_name: string
  stopped_hours: number
  force_delete?: boolean
  reason: string
}

export interface HCIReconcilePlanItem {
  machine_code: string
  machine_name: string
  vm_id: string
  os_type: string
  vcpu: number
  memory_mb: number
  action: string
  trigger_source: string
  trigger_task_id?: string
  reason: string
}

export interface HCIReconcilePreview {
  cluster_id: string
  cluster_name: string
  dry_run: boolean
  auto_schedule_enabled: boolean
  capacity?: HCICapacitySnapshot
  effective_free_vcpu: number
  effective_free_memory_mb: number
  running_managed_count: number
  booting_count: number
  planned_boots: HCIReconcilePlanItem[]
  planned_evictions: HCIReconcilePlanItem[]
  planned_idle_shutdowns: HCIReconcilePlanItem[]
  planned_clones?: HCIReconcileClonePlanItem[]
  planned_reclaims?: HCIReconcileReclaimPlanItem[]
  deleted_machines?: HCIDeletedMachineItem[]
  blocked_reasons: string[]
}

export interface MachineConsoleSession {
  status: 'ready' | 'waking'
  session_id?: string
  proxy_url?: string
  protocol?: string
  console_type?: string
  channel?: 'hci' | 'agent' | string
  available_channels?: string[]
  read_only: boolean
  auto_read_only: boolean
  is_mock?: boolean
  machine_code: string
  machine_name: string
  power_state: string
  execution_status: string
  power_operation_id?: string
  message?: string
}

export interface MachineTerminalSession {
  session_id: string
  machine_code: string
  machine_name: string
  proxy_url: string
  protocol: string
  shell: string
  expires_at: string
}

export interface SystemAlert {
  id: string
  level: 'info' | 'warning' | 'error' | 'critical' | string
  status: 'open' | 'resolved' | string
  source: string
  fingerprint?: string
  title: string
  message: string
  payload?: Record<string, unknown>
  resolved_at?: string
  resolved_by?: string
  created_at?: string
  updated_at?: string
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
  case_passed?: number
  case_failed?: number
  case_skipped?: number
  case_pass_rate?: number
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
  total_cases?: number
  passed_cases?: number
  failed_cases?: number
  skipped_cases?: number
  case_pass_rate?: number
}

export interface AnalyticsOverview {
  window_days: number
  total_tasks: number
  completed_tasks: number
  passed_tasks: number
  failed_tasks: number
  pending_failures: number
  task_pass_rate: number
  total_cases?: number
  passed_cases?: number
  failed_cases?: number
  skipped_cases?: number
  case_pass_rate?: number
  daily_trends: DailyTrendPoint[]
  flaky_cases: FlakyCaseStat[]
  framework_breakdown: FrameworkUsageStat[]
}

export type WorkbenchTimelineWindow = '6h' | 'today' | '24h' | '7d'
export type WorkbenchTimelineKind = 'all' | 'task' | 'scheduled' | 'machine_op'

export interface WorkbenchTimelineItem {
  id: string
  kind: 'task' | 'scheduled' | 'machine_op' | string
  title: string
  subtitle?: string
  state: 'running' | 'queued' | 'passed' | 'partial' | 'failed' | 'cancelled' | 'planned' | 'op_running' | 'op_ok' | 'op_failed' | string
  raw_status: string
  start_at: string
  end_at: string
  is_ongoing: boolean
  is_point: boolean
  project_id?: string
  project_name?: string
  template_id?: string
  template_name?: string
  task_id?: string
  machine_codes: string[]
  machine_label?: string
  trigger_label?: string
  progress: number
  passed_cases: number
  failed_cases: number
  skipped_cases?: number
  total_cases: number
  pass_rate?: number | null
}

export interface WorkbenchTimelineCounts {
  total: number
  tasks: number
  running: number
  scheduled_upcoming: number
  machine_ops: number
  failed: number
}

export interface WorkbenchTimelineResponse {
  now: string
  window_start: string
  window_end: string
  window: WorkbenchTimelineWindow | string
  items: WorkbenchTimelineItem[]
  counts: WorkbenchTimelineCounts
}
