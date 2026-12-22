export type KbRole = 'admin' | 'viewer'

export type KbChunkStrategy = 'auto' | 'heading' | 'heuristic' | 'legacy'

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
  kind: 'space' | 'kb' | 'doc'
  id: string
  label: string
  sublabel?: string
  fileExt?: string
}
