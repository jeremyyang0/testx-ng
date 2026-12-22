import type { KbDocumentRecord } from './types'

export type DocumentPathRef = Pick<KbDocumentRecord, 'id' | 'file_name'> & {
  relative_path?: string
  path_aliases?: string[]
}

export type ResolvedDocumentLink = {
  doc: DocumentPathRef
  anchor: string | null
}

/** 统一文档路径分隔符，前端只处理知识库内的虚拟路径，越过根目录时返回 null。 */
export function normalizeDocumentPath(path: string): string | null {
  const parts: string[] = []
  for (const part of path.replaceAll('\\', '/').split('/')) {
    if (!part || part === '.') continue
    if (part === '..') {
      if (!parts.length) return null
      parts.pop()
      continue
    }
    parts.push(part)
  }
  return parts.join('/') || null
}

export function documentPath(doc: DocumentPathRef): string {
  return normalizeDocumentPath(doc.relative_path || doc.file_name) || doc.file_name
}

/**
 * 生成一个文档路径的兼容候选值。转换后的帮助文档有时仍保留原始 .html/.htm/.xhtml
 * 链接，而知识库里保存的是同名 .md 文件；两种路径应指向同一份文档。
 */
function documentPathCandidates(path: string): string[] {
  const normalized = normalizeDocumentPath(path)
  if (!normalized) return []
  const candidates = [normalized]
  if (/\.(?:html?|xhtml)$/i.test(normalized)) {
    candidates.push(normalized.replace(/\.(?:html?|xhtml)$/i, '.md'))
  }
  return candidates
}

function safeDecode(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}

/** 解码 URL 片段；非法百分号编码保留原值，避免点击链接时抛出异常。 */
export function decodeDocumentAnchor(value: string): string {
  return safeDecode(value)
}

function splitHref(href: string): { path: string; anchor: string | null } {
  const hash = href.indexOf('#')
  const rawPath = hash >= 0 ? href.slice(0, hash) : href
  const rawAnchor = hash >= 0 ? href.slice(hash + 1) : ''
  const query = rawPath.indexOf('?')
  // 旧版 DITA / 帮助文档转换器会生成 "topic.html#topic.xml#anchor" 复合锚点，取最后一段还原真实 id
  const anchorPart = rawAnchor ? rawAnchor.split('#').pop() || '' : ''
  return {
    path: safeDecode(query >= 0 ? rawPath.slice(0, query) : rawPath),
    anchor: anchorPart ? safeDecode(anchorPart) : null,
  }
}

export function isExternalDocumentHref(href: string): boolean {
  return /^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(href.trim())
}

function pathFromHref(currentPath: string, href: string): { path: string | null; anchor: string | null } {
  const { path, anchor } = splitHref(href)
  const current = normalizeDocumentPath(currentPath)
  if (!current) return { path: null, anchor }
  if (!path) return { path: current, anchor }
  const base = path.startsWith('/') ? [] : current.split('/').slice(0, -1)
  return { path: normalizeDocumentPath([...base, path].join('/')), anchor }
}

/**
 * 解析 Markdown 文档链接，返回同库文档与锚点；
 * 支持 `./` / `../`、`path_aliases` 别名、`.html -> .md` 兼容及复合锚点；
 * 外部链接或越过知识库根目录时返回 null。
 */
export function resolveDocumentLink(
  currentPath: string,
  href: string,
  documents: readonly DocumentPathRef[],
): ResolvedDocumentLink | null {
  const value = href.trim()
  if (isExternalDocumentHref(value)) return null
  const target = pathFromHref(currentPath, value)
  if (!target.path) return null
  const wanted = new Set(documentPathCandidates(target.path))
  const doc = documents.find((item) => {
    const paths = [documentPath(item), ...(item.path_aliases ?? [])]
    return paths.some((p) => documentPathCandidates(p).some((candidate) => wanted.has(candidate)))
  })
  return doc ? { doc, anchor: target.anchor } : null
}

const IMAGE_FILE_EXTS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'tif', 'tiff', 'svg', 'ico'])

function isImageDoc(doc: DocumentPathRef): boolean {
  const ext = doc.file_name.split('.').pop()?.toLowerCase() ?? ''
  return IMAGE_FILE_EXTS.has(ext)
}

/**
 * 解析同知识库相对路径图片引用：
 * 1. 优先精确匹配同库相对路径（与 resolveDocumentLink 规则完全一致，支持 `./`、`../`、`path_aliases`）；
 * 2. 若文档与图片目录分批上传导致外层目录前缀略有差异，按标准化路径后缀唯一匹配同库图片；
 * 3. 若仍未命中且同库恰好仅存在唯一同名图片，兜底按文件名唯一匹配（同名多图时绝不误匹配）。
 */
export function resolveImageLink(
  currentPath: string,
  href: string,
  documents: readonly DocumentPathRef[],
): ResolvedDocumentLink | null {
  const exact = resolveDocumentLink(currentPath, href, documents)
  if (exact && isImageDoc(exact.doc)) return exact

  const value = href.trim()
  if (!value || isExternalDocumentHref(value) || value.startsWith('#')) return null
  const { path } = splitHref(value)
  const cleanTarget = normalizeDocumentPath(path.replace(/^\/+/, ''))
  if (!cleanTarget) return null

  const imageDocs = documents.filter(isImageDoc)
  if (!imageDocs.length) return null

  const lowerTarget = cleanTarget.toLowerCase()
  const suffixHits = imageDocs.filter((item) => {
    const allPaths = [documentPath(item), ...(item.path_aliases ?? [])]
      .map((p) => normalizeDocumentPath(p)?.toLowerCase())
      .filter((p): p is string => Boolean(p))
    return allPaths.some((p) => p === lowerTarget || p.endsWith(`/${lowerTarget}`))
  })
  if (suffixHits.length === 1) {
    return { doc: suffixHits[0], anchor: null }
  }
  if (suffixHits.length > 1) {
    // 若其中存在完全相等的路径优先采用
    const exactPathHit = suffixHits.find((item) => documentPath(item).toLowerCase() === lowerTarget)
    if (exactPathHit) return { doc: exactPathHit, anchor: null }
  }

  const baseName = lowerTarget.split('/').pop() || ''
  if (baseName) {
    const nameHits = imageDocs.filter((item) => item.file_name.toLowerCase() === baseName)
    if (nameHits.length === 1) {
      return { doc: nameHits[0], anchor: null }
    }
  }
  return null
}

/** 判断 href 是否为可能指向同库资源的相对路径（用于给未上传目标显示明确提示）。 */
export function isRelativeDocumentHref(href: string): boolean {
  const value = href.trim()
  return Boolean(value) && !isExternalDocumentHref(value) && !value.startsWith('#')
}

export function headingTextSlug(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}_\s-]/gu, '')
    .replace(/[\s-]+/g, '-')
    .replace(/^-+|-+$/g, '')
}

/**
 * 在文档 DOM 中查找目标锚点：
 * 1. 匹配原始 `id` / `name` 以及 `rehype-sanitize` 自动附加的 `user-content-` 前缀；
 * 2. 回退匹配 Markdown 渲染出的标题元素（h1~h6）的文本或 GitHub slug。
 */
export function findDocumentAnchor(root: ParentNode, anchor: string): HTMLElement | null {
  const trimmed = anchor.trim()
  if (!trimmed) return null
  const candidates = new Set([trimmed, `user-content-${trimmed}`])
  const byAttr =
    Array.from(root.querySelectorAll<HTMLElement>('[id], [name]')).find(
      (el) => candidates.has(el.id) || candidates.has(el.getAttribute('name') ?? ''),
    ) ?? null
  if (byAttr) return byAttr

  const lower = trimmed.toLowerCase()
  const slug = headingTextSlug(trimmed)
  return (
    Array.from(root.querySelectorAll<HTMLElement>('h1, h2, h3, h4, h5, h6')).find((h) => {
      const txt = (h.textContent || '').trim()
      if (!txt) return false
      return txt.toLowerCase() === lower || (slug && headingTextSlug(txt) === slug)
    }) ?? null
  )
}
