export type KbRole = 'admin' | 'viewer'

export type KbKind = 'document' | 'code_repo'

export type KbChunkStrategy = 'auto' | 'heading' | 'heuristic' | 'legacy'

export interface KbCodeLangStat {
  files: number
  lines: number
}

export interface KbCodeIndexStats {
  files: number
  lines: number
  symbols: number
  call_edges: number
  ui_widgets: number
  translations: number
  entry_candidates: number
  api_routes: number
  elapsed_ms: number
  engine?: string
  languages: Record<string, KbCodeLangStat>
  file_categories?: Record<string, number>
  top_dirs: Record<string, number>
}

export interface KbCodeRepoRecord {
  kb_id: string
  repo_url: string
  repo_key: string
  branch: string
  git_credential_id: string
  linked_project_id: string
  linked_project_name: string
  subpath: string
  exclude_globs: string[]
  sync_status: 'idle' | 'syncing' | 'ready' | 'failed' | string
  sync_stage: string
  sync_error: string
  current_commit: string
  indexed_commit: string
  index_stats: KbCodeIndexStats
  last_synced_at?: string | null
  guide_status: 'idle' | 'generating' | 'ready' | 'failed' | string
  guide_error: string
  guide_commit: string
  guide_model_id: string
  guide_focus: string
  guide_updated_at?: string | null
  created_at: string
  updated_at: string
}

export interface KbCodeRepoConfigInput {
  repo_url: string
  branch?: string
  git_credential_id?: string
  linked_project_id?: string
  linked_project_name?: string
  subpath?: string
  exclude_globs?: string[]
}

export interface KbCodeGuideSummary {
  id: string
  slug: string
  title: string
  scope_path: string
  source: 'auto' | 'manual' | string
  commit_sha: string
  updated_by: string
  updated_at: string
  line_count: number
}

export interface KbCodeGuideRecord {
  id: string
  kb_id: string
  slug: string
  title: string
  scope_path: string
  content: string
  source: 'auto' | 'manual' | string
  commit_sha: string
  updated_by: string
  created_at: string
  updated_at: string
}

export interface CodeOverviewResponse {
  kb_id: string
  kb_name: string
  space_id: string
  space_name: string
  description: string
  repo: KbCodeRepoRecord
  overview_guide: KbCodeGuideRecord | null
  guides: KbCodeGuideSummary[]
  builtin_stack_hint: string
  drift_changed_files?: number | null
}

export interface CodeTreeEntry {
  kind: 'dir' | 'file'
  name: string
  path: string
  file_count: number
  lang?: string
  lines?: number
  bytes?: number
}

export interface CodeFileSummary {
  path: string
  lang: string
  lines: number
  bytes: number
  category: string
}

export interface CodeSymbolHit {
  name: string
  qualified_name: string
  kind: string
  parent: string
  base_classes: string[]
  signature: string
  file: string
  line_start: number
  line_end: number
}

export interface CodeCallerHit {
  file: string
  caller: string
  kind: string
  callee: string
  receiver: string
  event: string
  handler: string
  str_literals: string[]
  line_start: number
  line_end: number
}

export interface CodeWidgetHit {
  file: string
  source_kind: string
  owner_class: string
  var_name: string
  widget_type: string
  label_raw: string
  label_zh: string
  properties: Record<string, unknown>
  bindings: unknown[]
  line_start: number
  line_end: number
}

export interface CodeEntryHit {
  file: string
  origin: string
  owner_class: string
  category: string
  display_text: string
  target_hint: string
  target_file: string
  confidence: number
  line_start: number
  line_end: number
  snippet: string
}

export interface CodeTranslationHit {
  file: string
  context: string
  source_text: string
  translated: string
  locale: string
  line: number
}

export interface CodeGrepMatch {
  file: string
  line: number
  text: string
  context_before?: string[]
  context_after?: string[]
}

export interface CodeBm25Hit {
  path: string
  lang: string
  category: string
  score: number
  snippet: string
}

export interface CodeSourceReadResult {
  path: string
  lang: string
  encoding: string
  total_lines: number
  start_line: number
  end_line: number
  truncated: boolean
  content: string
  symbols: CodeSymbolHit[]
}

export interface GitFileChange {
  status: string
  path: string
  old_path?: string
  additions: number
  deletions: number
}

export interface GitDiffResult {
  base_ref: string
  head_ref: string
  base_commit: string
  head_commit: string
  total_files: number
  total_additions: number
  total_deletions: number
  files: GitFileChange[]
  patch: string
  patch_truncated: boolean
}

export interface CodeProjectCandidate {
  id: string
  name: string
  repository: string
  default_branch?: string
  git_credential_id: string
  framework_name: string
  description: string
}

export interface CodeGitCredentialCandidate {
  id: string
  name: string
  host_pattern: string
  username: string
  auth_type: string
}

export interface KbDefaultConfig {
  chunk_strategy: KbChunkStrategy | string
  heading_max_level: number
  separators: string[]
  chunk_size: number
  chunk_overlap: number
  parent_child_enabled: boolean
  parent_chunk_size: number
  embedding_top_k: number
  bm25_top_k: number
  rerank_top_k: number
  rerank_threshold: number
  rrf_k: number
  vlm_enabled: boolean
  summary_enabled: boolean
}

export interface KbPlatformSettings {
  embedding_model_id: string
  rerank_model_id: string
  vlm_model_id: string
  summary_model_id: string
  chat_model_id: string
  default_config: KbDefaultConfig
  ocr_parser_url: string
  has_ocr_parser_token: boolean
  vlm_pdf_fallback_enabled: boolean
  updated_at?: string
}

export interface KbSpaceRetrievalConfig {
  default_mode: '' | 'hybrid' | 'semantic' | 'keyword' | string
  top_k?: number | null
  rerank_threshold?: number | null
  rerank_model_id: string
  system_prompt_hint: string
}

export interface KbSpaceView {
  id: string
  name: string
  description: string
  created_by: string
  created_by_name: string
  retrieval_config: KbSpaceRetrievalConfig
  created_at: string
  updated_at: string
  effective_role: KbRole
  base_count: number
  doc_count: number
  member_count: number
}

export interface KbBaseConfig {
  chunk_strategy: KbChunkStrategy | string
  heading_max_level: number
  separators: string[]
  chunk_size: number
  chunk_overlap: number
  parent_child_enabled: boolean
  parent_chunk_size: number
  vlm_enabled: boolean
  summary_enabled: boolean
}

export interface KbBaseView {
  id: string
  space_id: string
  space_name: string
  name: string
  description: string
  kb_kind?: KbKind
  code_repo?: KbCodeRepoRecord | null
  embedding_model_id: string
  embedding_dim: number
  vlm_model_id: string
  summary_model_id: string
  config: KbBaseConfig
  created_by: string
  created_by_name: string
  created_at: string
  updated_at: string
  effective_role: KbRole
  doc_count: number
  chunk_count: number
  member_count: number
}

export interface KbTreeBaseNode {
  id: string
  space_id: string
  name: string
  description: string
  kb_kind?: KbKind
  code_repo?: KbCodeRepoRecord | null
  effective_role: KbRole
  embedding_model_id: string
  embedding_dim: number
  doc_count: number
  chunk_count: number
}

export interface KbTreeSpaceNode {
  id: string
  name: string
  description: string
  effective_role: KbRole
  bases: KbTreeBaseNode[]
}

export interface KbMemberRecord {
  user_id: string
  username: string
  display_name: string
  role: KbRole
  created_at?: string
  updated_at?: string
}

export interface UserCandidateItem {
  id: string
  username: string
  display_name: string
  is_superuser: boolean
}

export type KbParseStatus = 'pending' | 'processing' | 'finalizing' | 'completed' | 'failed' | 'cancelled'

export interface KbDocumentRecord {
  id: string
  kb_id: string
  file_name: string
  relative_path: string
  path_aliases?: string[]
  file_ext: string
  mime_type: string
  file_size: number
  file_hash: string
  parse_status: KbParseStatus | string
  parse_stage: string
  error_message: string
  summary: string
  chunk_count: number
  image_count: number
  uploaded_by: string
  uploaded_by_name: string
  created_at: string
  updated_at: string
}

export interface KbDocumentPage {
  items: KbDocumentRecord[]
  total: number
  kb_total: number
  active_count: number
  has_folders: boolean
  page: number
  page_size: number
  has_more: boolean
}

export interface KbFolderNodeSummary {
  path: string
  name: string
  parent_path: string
  direct_count: number
  file_count: number
  active_count: number
}

export interface KbFolderSummary {
  kb_total: number
  root_count: number
  root_active_count: number
  active_count: number
  folders: KbFolderNodeSummary[]
}

export interface KbDocumentAsset {
  id: string
  doc_id: string
  kb_id: string
  asset_index: number
  origin_part: string
  mime_type: string
  width: number
  height: number
  vlm_caption: string
  page_no?: number | null
  created_at: string
}

export interface KbDocumentDetailResponse {
  ok: boolean
  item: KbDocumentRecord
  parsed_markdown: string
  parsed_markdown_len?: number
  assets: KbDocumentAsset[]
  kb_name: string
  space_id: string
  effective_role: KbRole
}

export interface KbContentSlice {
  ok?: boolean
  kind: 'raw' | 'markdown' | string
  text: string
  offset: number
  next_offset: number
  total: number
  has_more: boolean
  unit: 'bytes' | 'chars' | string
}

export interface KbChunkPage {
  ok?: boolean
  items: KbChunkRecord[]
  total: number
  page: number
  page_size: number
  has_more: boolean
}

export interface KbChunkRecord {
  id: string
  doc_id: string
  kb_id: string
  space_id: string
  parent_id?: string | null
  chunk_kind: 'parent' | 'child' | 'flat' | string
  chunk_index: number
  heading_path: string
  page_no?: number | null
  char_start: number
  char_end: number
  content: string
  asset_ids: number[]
  token_count: number
  is_enabled: boolean
  embedding_dim: number
  version: number
  updated_by: string
  created_at: string
  updated_at: string
}

export interface KbChunkRevision {
  id: string
  chunk_id: string
  version: number
  content: string
  edited_by: string
  edited_by_name: string
  change_note: string
  created_at: string
}

export interface SpreadsheetSheet {
  name: string
  rows: string[][]
  total_rows: number
  truncated: boolean
}

export interface KbEvidenceItem {
  ref: string
  doc_id: string
  kb_id: string
  space_id: string
  space_name: string
  kb_name: string
  file_name: string
  relative_path: string
  chunk_id: string
  chunk_index: number
  heading_path: string
  page_no?: number | null
  char_start?: number
  char_end?: number
  score: number
  semantic_score?: number | null
  bm25_score?: number | null
  rerank_score?: number | null
  snippet: string
  parent_content?: string
  asset_ids: number[]
}

export interface KbSearchResponse {
  query: string
  mode_used: 'hybrid' | 'semantic' | 'keyword' | string
  degraded_reason: string
  rerank_used: boolean
  total_candidates: number
  hits: KbEvidenceItem[]
}

export interface KbScopeChip {
  kind: 'space' | 'kb' | 'doc' | 'code_path'
  id: string
  label: string
  sublabel?: string
  fileExt?: string
  kbId?: string
  kbKind?: KbKind
  path?: string
  isDir?: boolean
}
