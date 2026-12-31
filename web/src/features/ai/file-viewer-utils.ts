export type FileViewerSource = 'attachment' | 'remote' | 'code_kb'

export type FilePreviewKind =
  | 'html'
  | 'markdown'
  | 'code'
  | 'diff'
  | 'image'
  | 'media'
  | 'pdf'
  | 'docx'
  | 'spreadsheet'
  | 'pptx'
  | 'text'

export interface FileViewerTarget {
  /** 稳定标签标识：attachment:<id>、remote:<machineCode>:<normalizedPath> 或 code_kb:<kbId>:<path> */
  id: string
  source: FileViewerSource
  filename: string
  path: string
  machineCode?: string
  kbId?: string
  kbName?: string
  attachmentId?: string
  contentUrl?: string
  downloadUrl?: string
  sizeBytes?: number
  lineCount?: number
  mimeType?: string
  description?: string
  initialPreview?: string
  previewTruncated?: boolean
  lineStart?: number
  lineEnd?: number
  navigationSeq?: number
  publicMode?: boolean
}

export interface ParsedMachineFileHref {
  machineCode: string
  path: string
  filename: string
  lineStart?: number
  lineEnd?: number
}

const POSIX_ABSOLUTE_ROOTS = new Set([
  'home',
  'root',
  'tmp',
  'var',
  'etc',
  'opt',
  'srv',
  'usr',
  'mnt',
  'media',
  'proc',
  'sys',
  'run',
  'bin',
  'sbin',
  'lib',
  'lib64',
  'dev',
  'boot',
  'Users',
  'Volumes',
  'Applications',
  'Library',
  'private',
])

const IMAGE_EXTS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif', 'svg'])
const AUDIO_EXTS = new Set(['mp3', 'wav', 'm4a', 'flac', 'ogg', 'aac'])
const VIDEO_EXTS = new Set(['mp4', 'webm', 'mov', 'mkv', 'avi'])
const SPREADSHEET_EXTS = new Set(['csv', 'tsv', 'xlsx', 'xls', 'ods'])
const MARKDOWN_EXTS = new Set(['md', 'markdown', 'mdx'])
const HTML_EXTS = new Set(['html', 'htm'])
const DIFF_EXTS = new Set(['diff', 'patch'])

const EXT_TO_HLJS_LANG: Record<string, string> = {
  rs: 'rust',
  py: 'python',
  pyw: 'python',
  pyi: 'python',
  ts: 'typescript',
  tsx: 'typescript',
  mts: 'typescript',
  cts: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  json: 'json',
  jsonc: 'json',
  jsonl: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  xml: 'xml',
  html: 'xml',
  htm: 'xml',
  svg: 'xml',
  xhtml: 'xml',
  vue: 'xml',
  css: 'css',
  scss: 'css',
  less: 'css',
  sh: 'bash',
  bash: 'bash',
  zsh: 'bash',
  fish: 'bash',
  ps1: 'powershell',
  psm1: 'powershell',
  psd1: 'powershell',
  bat: 'dos',
  cmd: 'dos',
  sql: 'sql',
  go: 'go',
  java: 'java',
  kt: 'java',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  cc: 'cpp',
  cxx: 'cpp',
  hpp: 'cpp',
  hh: 'cpp',
  hxx: 'cpp',
  inl: 'cpp',
  cs: 'csharp',
  qml: 'javascript',
  ui: 'xml',
  ts_qt: 'xml',
  qrc: 'xml',
  cmake: 'cmake',
  diff: 'diff',
  patch: 'diff',
  md: 'markdown',
  markdown: 'markdown',
  mdx: 'markdown',
  toml: 'ini',
  ini: 'ini',
  cfg: 'ini',
  conf: 'ini',
  env: 'ini',
  properties: 'ini',
  dockerfile: 'dockerfile',
}

export function basenameFromPath(rawPath: string): string {
  const trimmed = (rawPath || '').trim().replace(/[\\/]+$/, '')
  if (!trimmed) return '未命名文件'
  const parts = trimmed.split(/[\\/]/)
  const last = parts[parts.length - 1]
  return last || trimmed
}

export function fileExtension(filename: string): string {
  const base = basenameFromPath(filename)
  const dot = base.lastIndexOf('.')
  if (dot <= 0 || dot === base.length - 1) return ''
  return base.slice(dot + 1).toLowerCase()
}

export function classifyPreviewKind(filename: string, mimeType?: string): FilePreviewKind {
  const ext = fileExtension(filename)
  const mime = (mimeType || '').toLowerCase()

  if (HTML_EXTS.has(ext) || mime.includes('text/html')) return 'html'
  if (MARKDOWN_EXTS.has(ext) || mime.includes('text/markdown')) return 'markdown'
  if (DIFF_EXTS.has(ext) || mime.includes('text/x-diff') || mime.includes('text/x-patch')) return 'diff'
  if (IMAGE_EXTS.has(ext) || mime.startsWith('image/')) return 'image'
  if (AUDIO_EXTS.has(ext) || VIDEO_EXTS.has(ext) || mime.startsWith('audio/') || mime.startsWith('video/')) {
    return 'media'
  }
  if (ext === 'pdf' || mime === 'application/pdf') return 'pdf'
  if (ext === 'docx' || mime.includes('wordprocessingml')) return 'docx'
  if (ext === 'pptx' || ext === 'pptm' || mime.includes('presentationml')) return 'pptx'
  if (SPREADSHEET_EXTS.has(ext) || mime.includes('spreadsheet') || mime === 'text/csv' || mime === 'text/tab-separated-values') {
    return 'spreadsheet'
  }

  const baseLower = basenameFromPath(filename).toLowerCase()
  if (baseLower === 'dockerfile' || baseLower.startsWith('dockerfile.') || baseLower === 'makefile' || EXT_TO_HLJS_LANG[ext]) {
    return 'code'
  }
  return 'text'
}

export function resolveHighlightLanguage(filename: string): string | null {
  const baseLower = basenameFromPath(filename).toLowerCase()
  if (baseLower === 'dockerfile' || baseLower.startsWith('dockerfile.')) return 'dockerfile'
  const ext = fileExtension(baseLower)
  return EXT_TO_HLJS_LANG[ext] ?? null
}

function safeDecodeURIComponent(raw: string): string {
  try {
    return decodeURIComponent(raw)
  } catch {
    return raw
  }
}

export function joinRemotePath(baseDir: string, entryName: string): string {
  const entry = (entryName || '').trim()
  if (!entry) return (baseDir || '').trim()
  if (/^[A-Za-z]:[\\/]/.test(entry) || entry.startsWith('/') || entry.startsWith('\\\\')) {
    return entry
  }
  const dir = (baseDir || '').trim()
  if (!dir || dir === '__computer__') return entry
  const sep = dir.includes('\\') && !dir.includes('/') ? '\\' : '/'
  const cleanDir = dir.replace(/[\\/]+$/, '')
  const cleanEntry = entry.replace(/^[\\/]+/, '')
  return `${cleanDir}${sep}${cleanEntry}`
}

function parseLineHash(hash: string): { lineStart?: number; lineEnd?: number } {
  const clean = hash.replace(/^#/, '').trim()
  if (!clean) return {}
  const m = /^L(\d+)(?:-L?(\d+))?$/i.exec(clean)
  if (!m) return {}
  const start = Number.parseInt(m[1], 10)
  const end = m[2] ? Number.parseInt(m[2], 10) : start
  if (!Number.isFinite(start) || start < 1) return {}
  const safeEnd = Number.isFinite(end) && end >= start ? end : start
  return { lineStart: start, lineEnd: safeEnd }
}

/**
 * 解析形如 `machine://<machine_code>/<path>#L10-L25` 的远端测试机文件预览链接。
 * - Windows 绝对路径：`machine://WIN-01/D:/work/presets.rs` -> `D:/work/presets.rs`
 * - Linux 绝对路径：`machine://LNX-01//srv/app/a.py` 或 `machine://LNX-01/home/dev/a.py` -> `/srv/app/a.py` / `/home/dev/a.py`
 * - 相对路径：`machine://WIN-01/src/main.rs` -> 若提供 `defaultWorkDir` 则拼接，否则保留相对路径交由远端 workspace 解析
 */
export function parseMachineFileHref(
  href: string,
  defaultWorkDir?: string | null,
): ParsedMachineFileHref | null {
  const raw = (href || '').trim()
  if (!/^machine:\/\//i.test(raw)) return null
  const withoutScheme = raw.slice('machine://'.length)
  const hashIdx = withoutScheme.indexOf('#')
  const mainPart = hashIdx >= 0 ? withoutScheme.slice(0, hashIdx) : withoutScheme
  const hashPart = hashIdx >= 0 ? withoutScheme.slice(hashIdx + 1) : ''

  const firstSlash = mainPart.indexOf('/')
  if (firstSlash <= 0) return null
  const machineCode = safeDecodeURIComponent(mainPart.slice(0, firstSlash)).trim()
  if (!machineCode || /[\\/]/.test(machineCode)) return null

  const rawPathPart = mainPart.slice(firstSlash + 1)
  if (!rawPathPart.trim()) return null

  const decoded = rawPathPart
    .split('/')
    .map((seg) => safeDecodeURIComponent(seg))
    .join('/')
    .trim()
  if (!decoded) return null

  let resolvedPath = decoded
  if (decoded.startsWith('/')) {
    // 显式双斜杠 machine://LNX-01//srv/a.py -> 规范化为单前导斜杠 /srv/a.py
    resolvedPath = '/' + decoded.replace(/^\/+/, '')
  } else if (/^[A-Za-z]:[\\/]/.test(decoded)) {
    // Windows 盘符绝对路径
    resolvedPath = decoded.replace(/\\/g, '/')
  } else {
    const firstSeg = decoded.split(/[\\/]/)[0]
    if (POSIX_ABSOLUTE_ROOTS.has(firstSeg)) {
      resolvedPath = `/${decoded}`
    } else if (defaultWorkDir && defaultWorkDir.trim()) {
      resolvedPath = joinRemotePath(defaultWorkDir, decoded)
    }
  }

  const { lineStart, lineEnd } = parseLineHash(hashPart)
  return {
    machineCode,
    path: resolvedPath,
    filename: basenameFromPath(resolvedPath),
    lineStart,
    lineEnd,
  }
}

export function normalizeRemoteTargetId(machineCode: string, path: string): string {
  const norm = path.trim().replace(/\\/g, '/')
  return `remote:${machineCode.trim()}:${norm}`
}

export function makeRemoteFileTarget(params: {
  machineCode: string
  path: string
  filename?: string
  sizeBytes?: number
  lineStart?: number
  lineEnd?: number
  workDir?: string | null
}): FileViewerTarget {
  const code = params.machineCode.trim()
  const rawPath = params.path.trim()
  const path =
    params.workDir &&
    params.workDir.trim() &&
    !/^[A-Za-z]:[\\/]/.test(rawPath) &&
    !rawPath.startsWith('/') &&
    !rawPath.startsWith('\\\\')
      ? joinRemotePath(params.workDir, rawPath)
      : rawPath
  return {
    id: normalizeRemoteTargetId(code, path),
    source: 'remote',
    machineCode: code,
    path,
    filename: params.filename?.trim() || basenameFromPath(path),
    sizeBytes: params.sizeBytes,
    lineStart: params.lineStart,
    lineEnd: params.lineEnd ?? params.lineStart,
  }
}

export function makeAttachmentFileTarget(
  file: {
    attachment_id: string
    filename: string
    content_url?: string
    download_url?: string
    size_bytes?: number
    line_count?: number
    mime_type?: string
    description?: string
    preview?: string
    preview_truncated?: boolean
  },
  options?: {
    publicMode?: boolean
    lineStart?: number
    lineEnd?: number
  },
): FileViewerTarget {
  const contentUrl =
    file.content_url || `/api/v1/ai/workspace/attachments/${encodeURIComponent(file.attachment_id)}/content`
  const downloadUrl = file.download_url || `${contentUrl}?download=1`
  return {
    id: `attachment:${file.attachment_id}`,
    source: 'attachment',
    attachmentId: file.attachment_id,
    filename: file.filename,
    path: file.filename,
    contentUrl,
    downloadUrl,
    sizeBytes: file.size_bytes,
    lineCount: file.line_count,
    mimeType: file.mime_type,
    description: file.description,
    initialPreview: file.preview,
    previewTruncated: file.preview_truncated,
    lineStart: options?.lineStart,
    lineEnd: options?.lineEnd ?? options?.lineStart,
    publicMode: options?.publicMode,
  }
}

export function makeCodeKbFileTarget(params: {
  kbId: string
  kbName?: string
  path: string
  filename?: string
  lineStart?: number
  lineEnd?: number
}): FileViewerTarget {
  const cleanKb = params.kbId.trim()
  const normPath = params.path.trim().replace(/\\/g, '/').replace(/^\/+/, '')
  return {
    id: `code_kb:${cleanKb}:${normPath}`,
    source: 'code_kb',
    kbId: cleanKb,
    kbName: params.kbName?.trim() || undefined,
    path: normPath,
    filename: params.filename?.trim() || basenameFromPath(normPath),
    lineStart: params.lineStart,
    lineEnd: params.lineEnd ?? params.lineStart,
  }
}

/** 解析 `#evidence:code:<kb_id>:<path>#L<start>-L<end>` 中的代码定位信息。 */
export function parseCodeEvidenceRef(
  refId: string,
): { kbId: string; path: string; lineStart?: number; lineEnd?: number } | null {
  if (!refId || !refId.startsWith('code:')) return null
  const body = refId.slice('code:'.length)
  const colonIdx = body.indexOf(':')
  if (colonIdx <= 0) return null
  const kbId = body.slice(0, colonIdx).trim()
  const rest = body.slice(colonIdx + 1)
  const hashIdx = rest.indexOf('#')
  const rawPath = (hashIdx >= 0 ? rest.slice(0, hashIdx) : rest).trim().replace(/^\/+/, '')
  if (!kbId || !rawPath) return null
  const hash = hashIdx >= 0 ? rest.slice(hashIdx + 1) : ''
  const { lineStart, lineEnd } = parseLineHash(hash)
  return { kbId, path: rawPath, lineStart, lineEnd }
}

export function splitPathBreadcrumbs(
  target: Pick<FileViewerTarget, 'source' | 'machineCode' | 'kbName' | 'path' | 'filename'>,
): string[] {
  if (target.source === 'attachment') {
    return ['平台文件', target.filename]
  }
  const segments = (target.path || target.filename)
    .replace(/\\/g, '/')
    .split('/')
    .filter((s) => s.length > 0)
  const prefix =
    target.source === 'code_kb'
      ? [target.kbName || '代码知识库']
      : target.machineCode
        ? [target.machineCode]
        : []
  if (segments.length === 0) return [...prefix, target.filename]
  return [...prefix, ...segments]
}

export function formatFileSizeShort(bytes?: number): string {
  if (bytes === undefined || !Number.isFinite(bytes) || bytes < 0) return ''
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

/**
 * RFC-4180 兼容 CSV/TSV 解析器（支持引号转义、字段内逗号与换行，自动去除 UTF-8 BOM）。
 */
export function parseDelimitedTable(
  rawText: string,
  delimiter: ',' | '\t' = ',',
  maxRows = 500,
): { headers: string[]; rows: string[][]; truncated: boolean } {
  const text = rawText.startsWith('\uFEFF') ? rawText.slice(1) : rawText
  const allRows: string[][] = []
  let row: string[] = []
  let cell = ''
  let inQuotes = false
  let truncated = false

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          cell += '"'
          i += 1
        } else {
          inQuotes = false
        }
      } else {
        cell += ch
      }
      continue
    }

    if (ch === '"' && cell.length === 0) {
      inQuotes = true
    } else if (ch === delimiter) {
      row.push(cell)
      cell = ''
    } else if (ch === '\r' || ch === '\n') {
      if (ch === '\r' && text[i + 1] === '\n') i += 1
      row.push(cell)
      cell = ''
      if (row.some((c) => c.length > 0)) {
        if (allRows.length >= maxRows + 1) {
          truncated = true
          break
        }
        allRows.push(row)
      }
      row = []
    } else {
      cell += ch
    }
  }

  if (!truncated && (cell.length > 0 || row.length > 0)) {
    row.push(cell)
    if (row.some((c) => c.length > 0)) {
      if (allRows.length >= maxRows + 1) {
        truncated = true
      } else {
        allRows.push(row)
      }
    }
  }

  if (allRows.length === 0) {
    return { headers: [], rows: [], truncated: false }
  }
  const headers = allRows[0]
  const body = allRows.slice(1, maxRows + 1)
  return { headers, rows: body, truncated }
}
