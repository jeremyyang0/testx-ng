import type { KbEvidenceItem } from '@/features/knowledge/types'

export interface AiStatus {
  enabled: boolean
  reachable: boolean
  version: string | null
  expected_version: string
  version_matched: boolean
}

export interface ModelEndpoint {
  url: string
  weight?: number
  api_key?: string
  has_api_key?: boolean
  label?: string
}

export type PermissionMode = 'request_review' | 'bypass'

export interface AiModelRecord {
  id: string
  name: string
  provider: string
  model_type: 'chat' | 'embedding' | 'rerank' | string
  model_id: string
  wire_api: 'chat_completions' | 'responses' | string
  base_url: string
  has_api_key: boolean
  endpoints: ModelEndpoint[]
  endpoint_strategy: 'failover' | 'balanced' | string
  compat: Record<string, unknown>
  request_overrides: Record<string, unknown>
  supports_images: boolean
  supports_reasoning: boolean
  thinking_prefill: boolean
  thinking_levels: string[]
  default_thinking_level: string
  context_window: number
  max_tokens: number
  input_price_per_1m: number
  output_price_per_1m: number
  is_default: boolean
  is_enabled: boolean
  max_concurrency: number
  created_at: string
  updated_at: string
}

export interface ProviderPreset {
  key: string
  label: string
  base_url: string
  compat: Record<string, unknown>
  supports_images: boolean
  supports_reasoning: boolean
  thinking_levels?: string[]
  default_thinking_level?: string
  note: string
  model_types: string[]
}

export interface WorkspaceAgentConfig {
  key?: string
  name: string
  default_model_id: string | null
  system_prompt: string
  thinking_level: string
  default_permission_mode: PermissionMode
  max_tool_turns: number
  tool_timeout_secs: number
  allow_user_mcp: boolean
  allow_user_skills: boolean
  mcp_allowed_hosts: string[]
  updated_at?: string
}

export interface WorkspaceProject {
  id: string
  user_id: string
  name: string
  description: string
  testx_project_id: string
  system_prompt: string
  default_model_id: string | null
  created_at: string
  updated_at: string
}

export interface AiSessionRecord {
  id: string
  user_id: string
  username: string
  project_id: string | null
  title: string
  model_id: string | null
  thinking_level: string
  permission_mode: PermissionMode
  target_machine_code?: string | null
  target_work_dir?: string | null
  parent_session_id: string | null
  is_archived: boolean
  share_token?: string | null
  shared_at?: string | null
  last_seq: number
  message_count: number
  created_at: string
  updated_at: string
}

export interface WorkspaceSkillLocation {
  machine_code: string
  work_dir: string
  source_root: string
  relative_dir: string
  remote_dir: string
  remote_skill_md: string
}

export interface SkillRecord {
  id: string
  user_id?: string | null
  slug: string
  name: string
  description: string
  content: string
  files: Record<string, string>
  is_builtin: boolean
  is_enabled: boolean
  scope: 'global' | 'user' | 'workspace' | string
  workspace?: WorkspaceSkillLocation
  created_at: string
  updated_at: string
}

export interface WorkspaceSkillsSnapshot {
  machine_code?: string | null
  work_dir?: string | null
  skills: SkillRecord[]
  disabled_skill_ids: string[]
  scanned: boolean
  scanned_at?: string | null
  error?: string | null
  warnings?: string[]
}

export interface WorkspaceSkillPreviewDoc {
  file: string
  remote_path: string
  content: string
  truncated: boolean
  references: string[]
  scripts: string[]
  other_files: string[]
}

export interface WorkspaceSkillPreviewResponse {
  skill: SkillRecord
  doc: WorkspaceSkillPreviewDoc
}

export interface McpServerRecord {
  id: string
  user_id?: string | null
  name: string
  description: string
  url: string
  header_keys: string[]
  timeout_secs: number
  is_enabled: boolean
  scope: 'global' | 'user' | string
  created_at: string
  updated_at: string
}

export interface UserWorkspacePrefs {
  user_id?: string
  preferred_model_id: string | null
  disabled_skill_ids: string[]
  disabled_mcp_ids: string[]
}

export interface AttachmentRecord {
  id: string
  user_id: string
  session_id: string
  filename: string
  mime_type: string
  kind: 'image' | 'text' | 'document' | string
  size_bytes: number
  text_preview: string
  expires_at: string
  created_at: string
}

export interface UsageLedgerEntry {
  id: number
  user_id: string
  username: string
  session_id: string
  model_name: string
  provider: string
  endpoint_url: string
  input_tokens: number
  output_tokens: number
  cached_tokens: number
  estimated_cost_usd: number
  latency_ms: number
  status: string
  error_message: string
  created_at: string
}

export interface UsageDailyPoint {
  date: string
  requests: number
  error_requests: number
  input_tokens: number
  output_tokens: number
  cached_tokens: number
  total_tokens: number
  cost_usd: number
  active_users: number
  top_model?: string
}

export interface UsageMiniDay {
  date: string
  total_tokens: number
  requests: number
  cost_usd: number
}

export interface UsageUserStat {
  user_id: string
  username: string
  requests: number
  error_requests: number
  sessions: number
  input_tokens: number
  output_tokens: number
  cached_tokens: number
  total_tokens: number
  cost_usd: number
  active_days: number
  last_active_at?: string | null
  top_model?: string
  recent_14d: UsageMiniDay[]
}

export interface UsageModelStat {
  model_name: string
  provider: string
  requests: number
  input_tokens: number
  output_tokens: number
  cached_tokens: number
  total_tokens: number
  cost_usd: number
}

export interface UsageSummary {
  window_days?: number
  total_requests: number
  error_requests: number
  total_input_tokens: number
  total_output_tokens: number
  total_cached_tokens: number
  total_cost_usd: number
  active_users?: number
  active_days?: number
  current_streak_days?: number
  daily_heatmap?: UsageDailyPoint[]
  by_user?: UsageUserStat[]
  by_model?: UsageModelStat[]
  recent_limit?: number
  recent: UsageLedgerEntry[]
}

export type ContextMentionKind = 'project' | 'task' | 'machine' | 'template' | 'framework' | 'hci_cluster'

export interface ContextMention {
  kind: ContextMentionKind
  id: string
  label: string
  subtitle?: string
  route?: string
  meta?: Record<string, unknown>
}

export interface UserContextTag {
  kind: ContextMentionKind | 'knowledge' | string
  id?: string
  label: string
  subtitle?: string
  route?: string
}

export interface UserMessageImage {
  index: number
  mime_type: string
  url: string
  filename?: string
}

export interface UserMessageAttachment {
  attachment_id: string
  filename: string
  kind: 'text' | 'document' | string
  size_bytes: number
  content_url: string
  download_url: string
}

export interface DisplayMessage {
  id: string
  role: 'user' | 'assistant' | 'tool' | 'platform_action' | 'subagent_message' | 'compaction' | string
  text: string
  thinking?: string
  has_image?: boolean
  images?: UserMessageImage[]
  attachments?: UserMessageAttachment[]
  context_tags?: UserContextTag[]
  tool_call_id?: string
  tool_name?: string
  is_error?: boolean
  tool_calls?: Array<{ id: string; name: string; arguments: unknown }>
  details?: Record<string, unknown>
  timestamp: number
  usage?: { input: number; output: number; context_tokens?: number; total_tokens: number }
  data?: Record<string, unknown>
}

export interface SessionTreeNode {
  id: string
  parent_id: string | null
  seq: number
  timestamp: number
  kind: string
  preview: string
}

export interface FormRules {
  min_length?: number
  max_length?: number
  pattern?: string
  pattern_message?: string
  integer?: boolean
  min?: number
  max?: number
  min_items?: number
  max_items?: number
}

export interface FormFieldSpec {
  key: string
  label: string
  widget: 'input' | 'textarea' | 'number' | 'select' | 'radio' | 'multiselect' | 'switch' | string
  required: boolean
  readonly?: boolean
  options?: Array<{ value: unknown; label: string }>
  depends_on?: string[]
  default?: unknown
  description?: string
  section?: string
  rules?: FormRules
}

export interface BatchDiff {
  key: string
  label: string
  before: string
  after: string
  changed: boolean
}

export interface BatchItemSpec {
  item_id: string
  index: number
  key_label: string
  title: string
  subtitle?: string
  selected: boolean
  target_values: Record<string, unknown>
  original_values: Record<string, unknown>
  original_display: Record<string, string>
  values: Record<string, unknown>
  overrides: Record<string, unknown>
  diffs: BatchDiff[]
  precheck_error?: string | null
  field_errors: Record<string, string>
  href?: string | null
}

export interface BatchFormSpec {
  command_id: string
  command_label: string
  batch_mode: 'uniform' | 'per_item' | string
  common_values: Record<string, unknown>
  active_patch_keys: string[]
  editable_keys: string[]
  patch_fields: FormFieldSpec[]
  items: BatchItemSpec[]
}

export interface PlanStepSpec {
  step_id: string
  order: number
  command_id: string
  command_label: string
  danger: boolean
  selected: boolean
  key_label: string
  target_label: string
  target_subtitle?: string
  target_values: Record<string, unknown>
  fields: FormFieldSpec[]
  touched_keys: string[]
  original_values: Record<string, unknown>
  original_display: Record<string, string>
  values: Record<string, unknown>
  diffs: BatchDiff[]
  precheck_error?: string | null
  field_errors: Record<string, string>
  href?: string | null
}

export interface PlanFormSpec {
  steps: PlanStepSpec[]
}

export interface FormSpec {
  mode?: 'single' | 'batch' | 'plan' | string
  title: string
  submit_label: string
  danger: boolean
  fields: FormFieldSpec[]
  values: Record<string, unknown>
  items?: Array<{ label: string; value: unknown }>
  refs?: Record<string, unknown>
  notices?: string[]
  batch?: BatchFormSpec
  plan?: PlanFormSpec
}

export interface BatchResultItem {
  id: string
  index: number
  key_label?: string
  title?: string
  command_id?: string
  command_label?: string
  status: 'success' | 'failed' | 'skipped' | string
  message?: string
  summary?: Record<string, unknown>
  field_errors?: Record<string, string>
  href?: string | null
}

export interface CompositeActionResult {
  kind?: 'batch' | 'plan' | string
  message?: string
  total?: number
  succeeded_count?: number
  failed_count?: number
  skipped_count?: number
  succeeded?: boolean
  partial?: boolean
  can_retry_failed?: boolean
  items?: BatchResultItem[]
}

export interface ActionAuditRecord {
  id: string
  kind: 'single' | 'batch' | 'composite' | string
  command_id: string
  title: string
  danger: boolean
  status: 'pending' | 'executing' | 'confirmed' | 'partial' | 'failed' | 'cancelled' | 'expired' | string
  request_data: Record<string, unknown>
  submitted_data?: Record<string, unknown>
  result_data?: Record<string, unknown>
  error_message?: string
  created_at: string
}

export interface ActionItemPreview {
  index: number
  command_id: string
  label: string
  danger: boolean
  valid: boolean
  values: Record<string, unknown>
  errors?: Record<string, string>
  target?: {
    items?: Array<{ label: string; value: unknown }>
    refs?: Record<string, unknown>
    notices?: string[]
  }
}

export interface ActionCardPayload {
  audit: ActionAuditRecord
  spec?: FormSpec
  errors?: Record<string, string>
  previews?: ActionItemPreview[]
  auto_executed?: boolean
}

export interface DataViewPayload {
  id: string
  title: string
  dataset: string
  columns: Array<{ key: string; label: string; kind: string; value_type: string }>
  rows: Array<Record<string, unknown>>
  truncated?: boolean
  chart_hint?: 'line' | 'bar' | 'table' | string
}

export interface ScreenshotCardPayload {
  machine_code: string
  width: number
  height: number
  backend: string
  attachment_id?: string
  image_url?: string | null
  compressed_bytes?: number
}

export interface GeneratedFileCardPayload {
  attachment_id: string
  filename: string
  description?: string
  mime_type?: string
  extension?: string
  size_bytes: number
  line_count: number
  preview?: string
  preview_truncated?: boolean
  content_url?: string
  download_url?: string
  expires_at?: string
}

export interface AskUserRequestPayload {
  request_id: string
  question: string
  options?: Array<{ label: string; value?: string; description?: string }>
  multi_select?: boolean
  allow_custom?: boolean
}

export interface ContextUsageSummary {
  used_tokens: number
  context_window: number
  reserve_tokens: number
  compaction_threshold: number
  usage_percent: number
  measured: boolean
}

export interface ToolTimingRecord {
  started_at: number
  ended_at?: number
  duration_ms?: number
}

export interface SubagentToolStep {
  id: string
  name: string
  args?: unknown
  status: 'running' | 'done' | 'failed' | string
  started_at: number
  ended_at?: number
  duration_ms?: number
  preview?: string
}

export interface SubagentMessagePayload {
  id: string
  tool_call_id: string
  subagent_id: string
  role: string
  mode?: string
  title?: string
  message: string
  status?: 'done' | 'progress' | 'blocked' | 'failed' | 'aborted' | string
  turns?: number
  tool_calls?: number
  duration_ms?: number
  timestamp?: number
  waking_parent?: boolean
}

export type SubagentTraceBlock =
  | { kind: 'user'; id: string; text: string; timestamp: number }
  | { kind: 'thinking'; id: string; text: string; pending?: boolean; started_at?: number }
  | ({ kind: 'tool' } & SubagentToolStep)
  | { kind: 'assistant'; id: string; text: string; closed?: boolean }
  | { kind: 'report'; id: string; title?: string; text: string; status: string; timestamp: number }

export interface SubagentRunRecord {
  tool_call_id: string
  child_session_id?: string
  role: string
  task: string
  context?: string
  mode: 'readonly' | 'full' | string
  downgraded_from_full?: boolean
  status: 'running' | 'done' | 'failed' | 'aborted' | string
  status_label?: string
  started_at?: number
  ended_at?: number
  duration_ms?: number
  turns: number
  tool_calls: number
  last_sub_seq?: number
  error?: string
  steps_log?: string[]
  fallback_text?: string
  blocks: SubagentTraceBlock[]
  evidences?: KbEvidenceItem[]
}

export interface SessionStateEventPayload {
  session_id?: string
  running: boolean
  run_started_at?: number | null
  server_time_ms?: number
  current_seq: number
  resync_required?: boolean
  pending_steers?: Array<{ entry_id: string; text: string }>
  pending_ui?: AskUserRequestPayload[]
  tool_timings?: Record<string, ToolTimingRecord>
  subagent_runs?: Record<string, SubagentRunRecord>
}

export interface SessionDetailResponse {
  session: AiSessionRecord
  running: boolean
  run_started_at?: number | null
  run_base_message_count?: number | null
  server_time_ms?: number
  tool_timings?: Record<string, ToolTimingRecord>
  subagent_runs?: Record<string, SubagentRunRecord>
  evidences?: Record<string, KbEvidenceItem>
  workspace_skills?: WorkspaceSkillsSnapshot
  pending_steers?: Array<{ entry_id: string; text: string }>
  pending_ui?: AskUserRequestPayload[]
  active_leaf_id: string | null
  context_usage?: ContextUsageSummary
  messages: DisplayMessage[]
  tree: SessionTreeNode[]
  audits: ActionAuditRecord[]
  cards: Array<{ type: string; data: unknown; timestamp: number }>
  attachments: AttachmentRecord[]
}

export interface SessionShareResponse {
  ok: boolean
  session_id: string
  share_token: string
  shared_at: string | null
  share_path: string
}

export interface PublicSharedSessionResponse {
  read_only: boolean
  share_token: string
  export_url: string
  running: boolean
  subagent_runs?: Record<string, SubagentRunRecord>
  session: {
    id: string
    title: string
    username: string
    agent_name: string
    model_name?: string | null
    thinking_level?: string
    target_machine_code?: string | null
    target_work_dir?: string | null
    message_count: number
    shared_at?: string | null
    created_at: string
    updated_at: string
  }
  messages: DisplayMessage[]
  cards: Array<{ type: string; data: unknown; timestamp: number }>
}

export interface WorkspaceBootstrap {
  agent: {
    name: string
    default_model_id: string | null
    thinking_level: string
    default_permission_mode?: PermissionMode
    allow_user_mcp: boolean
    allow_user_skills: boolean
  }
  models: AiModelRecord[]
  projects: WorkspaceProject[]
  sessions: AiSessionRecord[]
  prefs: UserWorkspacePrefs
  skills: { global: SkillRecord[]; user: SkillRecord[] }
  mcp_servers: { global: McpServerRecord[]; user: McpServerRecord[] }
}
