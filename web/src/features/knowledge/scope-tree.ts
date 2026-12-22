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

/** 将知识库文档的 relative_path 构造成虚拟目录树（根目录普通文件直列在根级）。 */
export function buildScopeFileTree<T extends DocPathNode>(documents: readonly T[]): ScopeFileTree<T> {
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
  return { folders: root.folders, docs: root.docs }
}

/** 按关键词过滤目录树：目录名或文件名/路径命中时保留对应祖先路径与子树。 */
export function filterScopeFileTree<T extends DocPathNode>(
  tree: ScopeFileTree<T>,
  keyword: string,
): ScopeFileTree<T> {
  const q = keyword.trim().toLowerCase()
  if (!q) return tree

  const filterFolder = (folder: ScopeFileFolder<T>): ScopeFileFolder<T> | null => {
    if (folder.name.toLowerCase().includes(q) || folder.path.toLowerCase().includes(q)) {
      return folder
    }
    const folders = folder.folders
      .map(filterFolder)
      .filter((item): item is ScopeFileFolder<T> => item !== null)
    const docs = folder.docs.filter((doc) =>
      `${doc.file_name} ${doc.relative_path || ''}`.toLowerCase().includes(q),
    )
    if (!folders.length && !docs.length) return null
    const fileCount = docs.length + folders.reduce((sum, item) => sum + item.fileCount, 0)
    return { ...folder, folders, docs, fileCount }
  }

  return {
    folders: tree.folders
      .map(filterFolder)
      .filter((item): item is ScopeFileFolder<T> => item !== null),
    docs: tree.docs.filter((doc) =>
      `${doc.file_name} ${doc.relative_path || ''}`.toLowerCase().includes(q),
    ),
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
