import { getAuthToken, request } from '@/lib/api'
import type {
  CodeFileSummary,
  CodeGitCredentialCandidate,
  CodeOverviewResponse,
  CodeProjectCandidate,
  CodeSourceReadResult,
  CodeTreeEntry,
  GitDiffResult,
  KbBaseConfig,
  KbBaseView,
  KbChunkPage,
  KbChunkRecord,
  KbChunkRevision,
  KbCodeGuideRecord,
  KbCodeRepoConfigInput,
  KbCodeRepoRecord,
  KbContentSlice,
  KbDefaultConfig,
  KbDocumentDetailResponse,
  KbDocumentPage,
  KbDocumentRecord,
  KbFolderSummary,
  KbKind,
  KbMemberRecord,
  KbPlatformSettings,
  KbRole,
  KbSearchResponse,
  KbSpaceRetrievalConfig,
  KbSpaceView,
  KbTreeSpaceNode,
  SpreadsheetSheet,
  UserCandidateItem,
} from './types'

export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B'
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`
}

export function kbFileUrl(docId: string): string {
  const tok = getAuthToken()
  const base = `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/file`
  return tok ? `${base}?token=${encodeURIComponent(tok)}` : base
}

export function kbAssetUrl(docId: string, assetIndex: number): string {
  const tok = getAuthToken()
  const base = `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/assets/${assetIndex}`
  return tok ? `${base}?token=${encodeURIComponent(tok)}` : base
}

export const knowledgeApi = {
  // Admin Platform Settings
  getSettings: () =>
    request<{ settings: KbPlatformSettings }>('/api/v1/ai/admin/knowledge/settings').then((r) => r.settings),
  saveSettings: (body: {
    embedding_model_id: string
    rerank_model_id: string
    vlm_model_id: string
    summary_model_id: string
    chat_model_id: string
    default_config: KbDefaultConfig
    ocr_parser_url: string
    ocr_parser_token?: string
    clear_ocr_parser_token?: boolean
    vlm_pdf_fallback_enabled: boolean
  }) =>
    request<{ settings: KbPlatformSettings }>('/api/v1/ai/admin/knowledge/settings', {
      method: 'PUT',
      body: JSON.stringify(body),
    }).then((r) => r.settings),
  testOcr: (body: { ocr_parser_url?: string; ocr_parser_token?: string }) =>
    request<{ ok: boolean; status_code: number; message: string }>('/api/v1/ai/admin/knowledge/ocr/test', {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  // Tree & Users & Search
  getTree: () =>
    request<{ items: KbTreeSpaceNode[] }>('/api/v1/knowledge/tree').then((r) => r.items || []),
  searchUsers: (keyword = '') =>
    request<{ items: UserCandidateItem[] }>(
      `/api/v1/knowledge/users${keyword.trim() ? `?keyword=${encodeURIComponent(keyword.trim())}` : ''}`,
    ).then((r) => r.items || []),
  search: (body: {
    query: string
    mode?: 'hybrid' | 'semantic' | 'keyword'
    space_ids?: string[]
    kb_ids?: string[]
    doc_ids?: string[]
    top_k?: number
    rerank_threshold?: number
    use_rerank?: boolean
  }) =>
    request<{ result: KbSearchResponse }>('/api/v1/knowledge/search', {
      method: 'POST',
      body: JSON.stringify(body),
    }).then((r) => r.result),

  // Spaces
  listSpaces: () =>
    request<{ items: KbSpaceView[] }>('/api/v1/knowledge/spaces').then((r) => r.items || []),
  createSpace: (body: { name: string; description?: string; retrieval_config?: Partial<KbSpaceRetrievalConfig> }) =>
    request<{ item: KbSpaceView }>('/api/v1/knowledge/spaces', {
      method: 'POST',
      body: JSON.stringify(body),
    }).then((r) => r.item),
  updateSpace: (
    spaceId: string,
    body: { name?: string; description?: string; retrieval_config?: KbSpaceRetrievalConfig },
  ) =>
    request<{ item: KbSpaceView }>(`/api/v1/knowledge/spaces/${encodeURIComponent(spaceId)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }).then((r) => r.item),
  deleteSpace: (spaceId: string) =>
    request<{ ok: boolean }>(`/api/v1/knowledge/spaces/${encodeURIComponent(spaceId)}`, {
      method: 'DELETE',
    }),
  listSpaceMembers: (spaceId: string) =>
    request<{ items: KbMemberRecord[] }>(
      `/api/v1/knowledge/spaces/${encodeURIComponent(spaceId)}/members`,
    ).then((r) => r.items || []),
  updateSpaceMembers: (
    spaceId: string,
    members: Array<{ user_id: string; username: string; display_name?: string; role: KbRole }>,
  ) =>
    request<{ items: KbMemberRecord[] }>(
      `/api/v1/knowledge/spaces/${encodeURIComponent(spaceId)}/members`,
      { method: 'PUT', body: JSON.stringify({ members }) },
    ).then((r) => r.items || []),

  // Bases
  listBases: (spaceId?: string) =>
    request<{ items: KbBaseView[] }>(
      `/api/v1/knowledge/bases${spaceId ? `?space_id=${encodeURIComponent(spaceId)}` : ''}`,
    ).then((r) => r.items || []),
  getBase: (kbId: string) =>
    request<{ item: KbBaseView }>(`/api/v1/knowledge/bases/${encodeURIComponent(kbId)}`).then((r) => r.item),
  createBase: (body: {
    space_id: string
    name: string
    description?: string
    kb_kind?: KbKind
    code_repo?: KbCodeRepoConfigInput
    embedding_model_id?: string
    vlm_model_id?: string
    summary_model_id?: string
    config?: Partial<KbBaseConfig>
  }) =>
    request<{ item: KbBaseView }>('/api/v1/knowledge/bases', {
      method: 'POST',
      body: JSON.stringify(body),
    }).then((r) => r.item),
  updateBase: (
    kbId: string,
    body: {
      name?: string
      description?: string
      code_repo?: KbCodeRepoConfigInput
      embedding_model_id?: string
      vlm_model_id?: string
      summary_model_id?: string
      config?: KbBaseConfig
    },
  ) =>
    request<{ item: KbBaseView }>(`/api/v1/knowledge/bases/${encodeURIComponent(kbId)}`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }).then((r) => r.item),
  moveBase: (kbId: string, targetSpaceId: string) =>
    request<{ item: KbBaseView }>(`/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/move`, {
      method: 'POST',
      body: JSON.stringify({ target_space_id: targetSpaceId }),
    }).then((r) => r.item),
  rebuildBase: (kbId: string, embeddingModelId?: string) =>
    request<{ ok: boolean; scheduled_documents: number; message: string }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/rebuild`,
      {
        method: 'POST',
        body: JSON.stringify(embeddingModelId !== undefined ? { embedding_model_id: embeddingModelId } : {}),
      },
    ),
  deleteBase: (kbId: string) =>
    request<{ ok: boolean }>(`/api/v1/knowledge/bases/${encodeURIComponent(kbId)}`, {
      method: 'DELETE',
    }),
  listBaseMembers: (kbId: string) =>
    request<{ items: KbMemberRecord[] }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/members`,
    ).then((r) => r.items || []),
  updateBaseMembers: (
    kbId: string,
    members: Array<{ user_id: string; username: string; display_name?: string; role: KbRole }>,
  ) =>
    request<{ items: KbMemberRecord[] }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/members`,
      { method: 'PUT', body: JSON.stringify({ members }) },
    ).then((r) => r.items || []),

  // Documents
  listDocuments: (kbId: string) =>
    request<{ items: KbDocumentRecord[] }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/documents`,
    ).then((r) => r.items || []),
  listDocumentsPage: (
    kbId: string,
    opts?: {
      page?: number
      pageSize?: number
      q?: string
      status?: string
      folder?: string
      recursive?: boolean
    },
  ) => {
    const params = new URLSearchParams()
    params.set('page', String(opts?.page ?? 1))
    params.set('page_size', String(opts?.pageSize ?? 100))
    if (opts?.q?.trim()) params.set('q', opts.q.trim())
    if (opts?.status?.trim()) params.set('status', opts.status.trim())
    if (opts?.folder !== undefined) params.set('folder', opts.folder)
    if (opts?.recursive) params.set('recursive', 'true')
    return request<KbDocumentPage>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/documents?${params.toString()}`,
    )
  },
  listDocumentFolders: (kbId: string) =>
    request<KbFolderSummary & { ok: boolean }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/documents/folders`,
    ),
  listDocumentIds: (
    kbId: string,
    opts?: { q?: string; status?: string; folder?: string; recursive?: boolean },
  ) => {
    const params = new URLSearchParams()
    if (opts?.q?.trim()) params.set('q', opts.q.trim())
    if (opts?.status?.trim()) params.set('status', opts.status.trim())
    if (opts?.folder !== undefined) params.set('folder', opts.folder)
    if (opts?.recursive) params.set('recursive', 'true')
    const qs = params.toString()
    return request<{ ok: boolean; ids: string[]; total: number; truncated: boolean }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/documents/ids${qs ? `?${qs}` : ''}`,
    )
  },
  uploadDocument: (kbId: string, file: File, relativePath?: string, overwrite = false) => {
    const fd = new FormData()
    if (relativePath) fd.append('relative_path', relativePath)
    if (overwrite) fd.append('overwrite', 'true')
    fd.append('file', file)
    return request<{ item: KbDocumentRecord }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/documents`,
      { method: 'POST', body: fd },
    ).then((r) => r.item)
  },
  getDocument: (docId: string, includeMarkdown = false) =>
    request<KbDocumentDetailResponse>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}${includeMarkdown ? '?include_markdown=true' : ''}`,
    ),
  getDocumentContent: (
    docId: string,
    kind: 'raw' | 'markdown' = 'raw',
    offset = 0,
    limit = 131_072,
    alignStart = false,
  ) =>
    request<KbContentSlice>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/content?kind=${encodeURIComponent(kind)}&offset=${offset}&limit=${limit}${alignStart ? '&align_start=true' : ''}`,
    ),
  locateDocumentAnchor: (
    docId: string,
    opts: { anchor?: string | null; quote?: string | null; chunkIndex?: number | null },
  ) => {
    const params = new URLSearchParams()
    if (opts.anchor?.trim()) params.set('anchor', opts.anchor.trim())
    if (opts.quote?.trim()) params.set('quote', opts.quote.trim().slice(0, 240))
    if (opts.chunkIndex && opts.chunkIndex > 0) params.set('chunk_index', String(opts.chunkIndex))
    return request<{ ok: boolean; found: boolean; char_offset: number | null; char_end?: number | null }>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/locate-anchor?${params.toString()}`,
    )
  },
  deleteDocument: (docId: string) =>
    request<{ ok: boolean }>(`/api/v1/knowledge/documents/${encodeURIComponent(docId)}`, {
      method: 'DELETE',
    }),
  reparseDocument: (docId: string) =>
    request<{ item: KbDocumentRecord }>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/reparse`,
      { method: 'POST' },
    ).then((r) => r.item),
  stopDocuments: (docIds: string[]) =>
    request<{ ok: boolean; stopped: number }>('/api/v1/knowledge/documents/stop', {
      method: 'POST',
      body: JSON.stringify({ doc_ids: docIds }),
    }),
  moveDocuments: (docIds: string[], targetKbId: string) =>
    request<{ ok: boolean; moved: number; reindexing: boolean }>('/api/v1/knowledge/documents/move', {
      method: 'POST',
      body: JSON.stringify({ doc_ids: docIds, target_kb_id: targetKbId }),
    }),
  getDocumentSheets: (docId: string) =>
    request<{ sheets: SpreadsheetSheet[] }>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/sheet`,
    ).then((r) => r.sheets || []),

  // Chunks & Revisions
  listChunks: (docId: string) =>
    request<{ items: KbChunkRecord[] }>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/chunks?page=1&page_size=200`,
    ).then((r) => r.items || []),
  listChunksPage: (
    docId: string,
    opts?: { page?: number; pageSize?: number; keyword?: string; aroundChunk?: number | null },
  ) => {
    const params = new URLSearchParams()
    if (opts?.page) params.set('page', String(opts.page))
    if (opts?.pageSize) params.set('page_size', String(opts.pageSize))
    if (opts?.keyword?.trim()) params.set('keyword', opts.keyword.trim())
    if (opts?.aroundChunk && opts.aroundChunk > 0) params.set('around_chunk', String(opts.aroundChunk))
    const qs = params.toString()
    return request<KbChunkPage>(
      `/api/v1/knowledge/documents/${encodeURIComponent(docId)}/chunks${qs ? `?${qs}` : ''}`,
    )
  },
  updateChunk: (chunkId: string, content: string, changeNote?: string) =>
    request<{ item: KbChunkRecord }>(`/api/v1/knowledge/chunks/${encodeURIComponent(chunkId)}`, {
      method: 'PUT',
      body: JSON.stringify({ content, change_note: changeNote || '' }),
    }).then((r) => r.item),
  toggleChunk: (chunkId: string, isEnabled: boolean) =>
    request<{ item: KbChunkRecord }>(`/api/v1/knowledge/chunks/${encodeURIComponent(chunkId)}`, {
      method: 'PATCH',
      body: JSON.stringify({ is_enabled: isEnabled }),
    }).then((r) => r.item),
  listChunkRevisions: (chunkId: string) =>
    request<{ items: KbChunkRevision[] }>(
      `/api/v1/knowledge/chunks/${encodeURIComponent(chunkId)}/revisions`,
    ).then((r) => r.items || []),
  revertChunk: (chunkId: string, revisionId: string) =>
    request<{ item: KbChunkRecord }>(`/api/v1/knowledge/chunks/${encodeURIComponent(chunkId)}/revert`, {
      method: 'POST',
      body: JSON.stringify({ revision_id: revisionId }),
    }).then((r) => r.item),

  // Code Knowledge Base
  codeQueryBranches: (body: { repo_url: string; git_credential_id?: string; project_id?: string }) =>
    request<{ branches: string[]; default_branch?: string }>('/api/v1/knowledge/code/branches', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  codeListProjects: () =>
    request<{ items: CodeProjectCandidate[] }>('/api/v1/knowledge/code/projects').then((r) => r.items || []),
  codeListGitCredentials: () =>
    request<{ items: CodeGitCredentialCandidate[] }>('/api/v1/knowledge/code/git-credentials').then(
      (r) => r.items || [],
    ),
  codeSync: (kbId: string) =>
    request<{ ok: boolean; repo: KbCodeRepoRecord }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/sync`,
      { method: 'POST' },
    ).then((r) => r.repo),
  codeSyncCancel: (kbId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/sync/cancel`,
      { method: 'POST' },
    ),
  codeOverview: (kbId: string) =>
    request<{ ok: boolean; overview: CodeOverviewResponse }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/overview`,
    ).then((r) => r.overview),
  codeGetGuide: (kbId: string, slug: string) =>
    request<{ ok: boolean; item: KbCodeGuideRecord }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/guides/${encodeURIComponent(slug)}`,
    ).then((r) => r.item),
  codeUpsertGuide: (kbId: string, slug: string, body: { title: string; scope_path?: string; content: string }) =>
    request<{ ok: boolean; item: KbCodeGuideRecord }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/guides/${encodeURIComponent(slug)}`,
      { method: 'PUT', body: JSON.stringify(body) },
    ).then((r) => r.item),
  codeDeleteGuide: (kbId: string, slug: string) =>
    request<{ ok: boolean }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/guides/${encodeURIComponent(slug)}`,
      { method: 'DELETE' },
    ),
  codeGuideGenerate: (kbId: string, body?: { model_id?: string; focus?: string }) =>
    request<{ ok: boolean; repo: KbCodeRepoRecord }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/guide/generate`,
      { method: 'POST', body: JSON.stringify(body || {}) },
    ).then((r) => r.repo),
  codeGuideCancel: (kbId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/guide/cancel`,
      { method: 'POST' },
    ),
  codeTree: (kbId: string, dir = '') =>
    request<{ ok: boolean; items: CodeTreeEntry[] }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/tree${dir ? `?dir=${encodeURIComponent(dir)}` : ''}`,
    ).then((r) => r.items || []),
  codeFiles: (kbId: string, opts?: { q?: string; lang?: string; scope?: string; limit?: number }) => {
    const params = new URLSearchParams()
    if (opts?.q?.trim()) params.set('q', opts.q.trim())
    if (opts?.lang?.trim()) params.set('lang', opts.lang.trim())
    if (opts?.scope?.trim()) params.set('scope', opts.scope.trim())
    if (opts?.limit) params.set('limit', String(opts.limit))
    const qs = params.toString()
    return request<{ ok: boolean; total: number; items: CodeFileSummary[] }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/files${qs ? `?${qs}` : ''}`,
    )
  },
  codeReadFile: (
    kbId: string,
    path: string,
    opts?: { startLine?: number; endLine?: number; maxLines?: number },
  ) => {
    const params = new URLSearchParams()
    params.set('path', path)
    if (opts?.startLine) params.set('start_line', String(opts.startLine))
    if (opts?.endLine) params.set('end_line', String(opts.endLine))
    if (opts?.maxLines) params.set('max_lines', String(opts.maxLines))
    return request<{ ok: boolean; file: CodeSourceReadResult }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/file?${params.toString()}`,
    ).then((r) => r.file)
  },
  codeSearch: (
    kbId: string,
    body: {
      mode: string
      query?: string
      scope?: string
      lang?: string
      kind?: string
      category?: string
      owner?: string
      file_glob?: string
      is_regex?: boolean
      case_sensitive?: boolean
      context_lines?: number
      limit?: number
    },
  ) =>
    request<{ ok: boolean; result: Record<string, unknown> }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/search`,
      { method: 'POST', body: JSON.stringify(body) },
    ).then((r) => r.result),
  codeDiff: (
    kbId: string,
    body: {
      base_ref: string
      head_ref?: string
      paths?: string[]
      include_patch?: boolean
      max_patch_bytes?: number
    },
  ) =>
    request<{ ok: boolean; diff: GitDiffResult }>(
      `/api/v1/knowledge/bases/${encodeURIComponent(kbId)}/code/diff`,
      { method: 'POST', body: JSON.stringify(body) },
    ).then((r) => r.diff),
}
