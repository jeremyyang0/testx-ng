import type { KbDocumentRecord } from './types'

export type DocPathNode = Pick<KbDocumentRecord, 'id' | 'file_name' | 'relative_path' | 'file_ext' | 'file_size' | 'parse_status'>

export interface ScopeFileFolder<T extends DocPathNode = KbDocumentRecord> {
  name: string
  path: string
  folders: ScopeFileFolder<T>[]
  docs: T[]
  fileCount: number
}

export interface ScopeFileTree<T extends DocPathNode = KbDocumentRecord> {
  folders: ScopeFileFolder<T>[]
  docs: T[]
}

export type ScopeFileRow<T extends DocPathNode = KbDocumentRecord> =
  | { kind: 'folder'; key: string; depth: number; folder: ScopeFileFolder<T> }
  | { kind: 'doc'; key: string; depth: number; doc: T }

const collator = new Intl.Collator('zh-CN')
const treeCache = new WeakMap<readonly DocPathNode[], ScopeFileTree<DocPathNode>>()
const searchTextCache = new WeakMap<
  DocPathNode,
  { fileName: string; relativePath: string }
>()

function getDocSearchText(doc: DocPathNode): { fileName: string; relativePath: string } {
  let cached = searchTextCache.get(doc)
  if (!cached) {
    cached = {
      fileName: doc.file_name.toLowerCase(),
      relativePath: (doc.relative_path || '').toLowerCase(),
    }
    searchTextCache.set(doc, cached)
  }
  return cached
}

/** 将知识库文档的 relative_path 构造成虚拟目录树（按数组引用 WeakMap 缓存，避免多视图/展开收起重复排序）。 */
export function buildScopeFileTree<T extends DocPathNode>(documents: readonly T[]): ScopeFileTree<T> {
  const cached = treeCache.get(documents)
  if (cached) {
    return cached as ScopeFileTree<T>
  }

  const root: ScopeFileFolder<T> = { name: '', path: '', folders: [], docs: [], fileCount: 0 }
  const folderMap = new Map<string, ScopeFileFolder<T>>()

  const getFolder = (parts: string[]) => {
    let parent = root
    const pathParts: string[] = []
    for (const part of parts) {
      pathParts.push(part)
      const path = pathParts.join('/')
      let folder = folderMap.get(path)
      if (!folder) {
        folder = { name: part, path, folders: [], docs: [], fileCount: 0 }
        folderMap.set(path, folder)
        parent.folders.push(folder)
      }
      parent = folder
    }
    return parent
  }

  for (const doc of documents) {
    const normalized = (doc.relative_path || doc.file_name).replaceAll('\\', '/')
    const parts = normalized.split('/').filter(Boolean)
    if (parts.length <= 1) {
      root.docs.push(doc)
    } else {
      getFolder(parts.slice(0, -1)).docs.push(doc)
    }
  }

  const finalize = (folder: ScopeFileFolder<T>): number => {
    folder.folders.sort((a, b) => collator.compare(a.name, b.name))
    folder.docs.sort((a, b) => collator.compare(a.file_name, b.file_name))
    let total = folder.docs.length
    for (const child of folder.folders) {
      total += finalize(child)
    }
    folder.fileCount = total
    return total
  }

  finalize(root)
  const result = { folders: root.folders, docs: root.docs }
  treeCache.set(documents, result)
  return result
}

/** 按关键词过滤目录树：目录名或文件名/路径命中时保留对应祖先路径与子树。 */
export function filterScopeFileTree<T extends DocPathNode>(
  tree: ScopeFileTree<T>,
  keyword: string,
): ScopeFileTree<T> {
  const q = keyword.trim().toLowerCase()
  if (!q) return tree

  const docMatches = (doc: T) => {
    const cached = getDocSearchText(doc)
    return cached.fileName.includes(q) || cached.relativePath.includes(q)
  }

  const filterFolder = (folder: ScopeFileFolder<T>): ScopeFileFolder<T> | null => {
    if (folder.name.toLowerCase().includes(q) || folder.path.toLowerCase().includes(q)) {
      return folder
    }
    const folders = folder.folders
      .map(filterFolder)
      .filter((item): item is ScopeFileFolder<T> => item !== null)
    const docs = folder.docs.filter(docMatches)
    if (!folders.length && !docs.length) return null
    const fileCount = docs.length + folders.reduce((sum, item) => sum + item.fileCount, 0)
    return { ...folder, folders, docs, fileCount }
  }

  return {
    folders: tree.folders
      .map(filterFolder)
      .filter((item): item is ScopeFileFolder<T> => item !== null),
    docs: tree.docs.filter(docMatches),
  }
}

/** 将可见目录与文件展平成虚拟滚动行数组；搜索态自动展开全部匹配目录。 */
export function flattenScopeFiles<T extends DocPathNode>(
  tree: ScopeFileTree<T>,
  expanded: ReadonlySet<string>,
  expandAll = false,
): ScopeFileRow<T>[] {
  const rows: ScopeFileRow<T>[] = []
  const walk = (folders: ScopeFileFolder<T>[], docs: T[], depth: number) => {
    for (const folder of folders) {
      const key = `folder:${folder.path}`
      rows.push({ kind: 'folder', key, depth, folder })
      if (expandAll || expanded.has(key)) {
        walk(folder.folders, folder.docs, depth + 1)
      }
    }
    for (const doc of docs) {
      rows.push({ kind: 'doc', key: `doc:${doc.id}`, depth, doc })
    }
  }
  walk(tree.folders, tree.docs, 0)
  return rows
}

/** 收集目录树中所有文件夹 key，便于一键全展开或重置。 */
export function collectAllFolderKeys<T extends DocPathNode>(tree: ScopeFileTree<T>): string[] {
  const keys: string[] = []
  const walk = (folders: ScopeFileFolder<T>[]) => {
    for (const f of folders) {
      keys.push(`folder:${f.path}`)
      walk(f.folders)
    }
  }
  walk(tree.folders)
  return keys
}

/** 递归收集某个虚拟文件夹下所有文档 ID（用于文件夹级全选/取消勾选）。 */
export function collectFolderDocIds<T extends DocPathNode>(folder: ScopeFileFolder<T>): string[] {
  const ids: string[] = []
  const walk = (node: ScopeFileFolder<T>) => {
    for (const d of node.docs) ids.push(d.id)
    for (const child of node.folders) walk(child)
  }
  walk(folder)
  return ids
}

const EMPTY_FOLDER_COUNTS: ReadonlyMap<string, number> = new Map()

/** 单次遍历统计每个目录路径下已选中的文档数量（替代每行 O(N²) 重复扫描）。 */
export function countSelectedByFolder<T extends DocPathNode>(
  documents: readonly T[],
  selectedIds: ReadonlySet<string>,
): ReadonlyMap<string, number> {
  if (!selectedIds.size || !documents.length) return EMPTY_FOLDER_COUNTS
  const counts = new Map<string, number>()
  for (let i = 0; i < documents.length; i += 1) {
    const doc = documents[i]
    if (!selectedIds.has(doc.id)) continue
    const normalized = (doc.relative_path || doc.file_name).replaceAll('\\', '/')
    const parts = normalized.split('/').filter(Boolean)
    if (parts.length <= 1) continue
    let prefix = ''
    for (let d = 0; d < parts.length - 1; d += 1) {
      prefix = d === 0 ? parts[d] : `${prefix}/${parts[d]}`
      counts.set(prefix, (counts.get(prefix) ?? 0) + 1)
    }
  }
  return counts
}
