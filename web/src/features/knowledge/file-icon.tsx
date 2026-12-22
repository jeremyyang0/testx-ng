import { useEffect, useState } from 'react'
import { File as FallbackFile, Folder as FallbackFolder, FolderOpen as FallbackFolderOpen } from 'lucide-react'
import { getIconForFile, getIconForFolder, getIconForOpenFolder } from 'vscode-icons-js'
import { cn } from '@/lib/utils'

interface IconifyEntry {
  body: string
  width?: number
  height?: number
}

interface IconifyBundle {
  icons: Record<string, IconifyEntry>
  aliases?: Record<string, { parent: string }>
  width?: number
  height?: number
}

let cachedBundle: IconifyBundle | null = null
let bundlePromise: Promise<IconifyBundle> | null = null

function loadVscodeIconsBundle(): Promise<IconifyBundle> {
  if (cachedBundle) return Promise.resolve(cachedBundle)
  if (!bundlePromise) {
    // 独立异步 chunk 按需加载，主包 0 增量；100% 本地打包，离线环境零外网请求
    bundlePromise = import('@iconify-json/vscode-icons/icons.json').then((mod) => {
      const data = ((mod as { default?: IconifyBundle }).default ?? mod) as IconifyBundle
      cachedBundle = data
      return data
    })
  }
  return bundlePromise
}

// 针对常见文档/数据/电子书格式优先使用更清晰的 VS Code Icons v2 彩色图标
const EXT_PREFERRED_SLUG: Record<string, string> = {
  pdf: 'file-type-pdf2',
  doc: 'file-type-word2',
  docx: 'file-type-word2',
  odt: 'file-type-word2',
  rtf: 'file-type-word2',
  xls: 'file-type-excel2',
  xlsx: 'file-type-excel2',
  xlsm: 'file-type-excel2',
  xlsb: 'file-type-excel2',
  ods: 'file-type-excel2',
  csv: 'file-type-csv',
  tsv: 'file-type-csv',
  ppt: 'file-type-powerpoint2',
  pptx: 'file-type-powerpoint2',
  pptm: 'file-type-powerpoint2',
  odp: 'file-type-powerpoint2',
  epub: 'file-type-epub',
  md: 'file-type-markdown',
  markdown: 'file-type-markdown',
  mdx: 'file-type-markdown',
  txt: 'file-type-text',
  log: 'file-type-log',
  json: 'file-type-json',
  jsonl: 'file-type-json',
  yaml: 'file-type-yaml',
  yml: 'file-type-yaml',
  toml: 'file-type-toml',
  xml: 'file-type-xml',
  html: 'file-type-html',
  htm: 'file-type-html',
  css: 'file-type-css',
  scss: 'file-type-scss',
  sql: 'file-type-sql',
  rs: 'file-type-rust',
  py: 'file-type-python',
  go: 'file-type-go',
  java: 'file-type-java',
  ts: 'file-type-typescript-official',
  tsx: 'file-type-reactts',
  js: 'file-type-js-official',
  jsx: 'file-type-reactjs',
  sh: 'file-type-shell',
  bash: 'file-type-shell',
  zsh: 'file-type-shell',
  ps1: 'file-type-powershell',
  bat: 'file-type-bat',
  cmd: 'file-type-bat',
  zip: 'file-type-zip2',
  gz: 'file-type-zip2',
  tar: 'file-type-zip2',
  rar: 'file-type-zip2',
  '7z': 'file-type-zip2',
  png: 'file-type-image',
  jpg: 'file-type-image',
  jpeg: 'file-type-image',
  webp: 'file-type-image',
  gif: 'file-type-image',
  bmp: 'file-type-image',
  ico: 'file-type-image',
  svg: 'file-type-svg',
  mp3: 'file-type-audio',
  wav: 'file-type-audio',
  ogg: 'file-type-audio',
  flac: 'file-type-audio',
  m4a: 'file-type-audio',
  aac: 'file-type-audio',
  mp4: 'file-type-video',
  webm: 'file-type-video',
  mov: 'file-type-video',
  mkv: 'file-type-video',
  avi: 'file-type-video',
}

function normalizeIconSlug(raw: string | undefined, fallback: string): string {
  if (!raw) return fallback
  return raw.replace(/\.svg$/i, '').replace(/_/g, '-')
}

function resolveFileIconSlug(fileName?: string, fileExt?: string): string {
  const cleanName = (fileName || '').split(/[\\/]/).pop()?.trim() || ''
  const lowerName = cleanName.toLowerCase()
  if (lowerName === 'dockerfile' || lowerName.startsWith('dockerfile.')) {
    return 'file-type-docker2'
  }
  const derivedExt = (
    fileExt ||
    (cleanName.includes('.') ? cleanName.split('.').pop() || '' : '')
  )
    .replace(/^\./, '')
    .toLowerCase()
  if (derivedExt && EXT_PREFERRED_SLUG[derivedExt]) {
    return EXT_PREFERRED_SLUG[derivedExt]
  }
  const probe = cleanName || (derivedExt ? `file.${derivedExt}` : '')
  if (probe) {
    const raw = getIconForFile(probe)
    const slug = normalizeIconSlug(raw, 'default-file')
    if (slug !== 'default-file') return slug
  }
  return 'default-file'
}

function resolveFolderIconSlug(folderName?: string, open = false): string {
  const clean = (folderName || '').split(/[\\/]/).filter(Boolean).pop()?.trim() || ''
  if (clean) {
    const raw = open ? getIconForOpenFolder(clean) : getIconForFolder(clean)
    return normalizeIconSlug(raw, open ? 'default-folder-opened' : 'default-folder')
  }
  return open ? 'default-folder-opened' : 'default-folder'
}

function lookupIconEntry(bundle: IconifyBundle, slug: string, fallbackSlug: string): IconifyEntry | null {
  const resolveOne = (name: string): IconifyEntry | null => {
    if (bundle.icons[name]) return bundle.icons[name]
    const alias = bundle.aliases?.[name]
    if (alias && bundle.icons[alias.parent]) return bundle.icons[alias.parent]
    return null
  }
  return (
    resolveOne(slug) ||
    resolveOne(slug.replace('-light-', '-')) ||
    resolveOne(fallbackSlug) ||
    null
  )
}

function useVscodeIconsBundle(): IconifyBundle | null {
  const [bundle, setBundle] = useState<IconifyBundle | null>(cachedBundle)
  useEffect(() => {
    if (bundle) return
    let alive = true
    void loadVscodeIconsBundle().then((loaded) => {
      if (alive) setBundle(loaded)
    })
    return () => {
      alive = false
    }
  }, [bundle])
  return bundle
}

/**
 * 官方 VS Code 文件图标（基于 vscode-icons-js 映射 + @iconify-json/vscode-icons 离线 SVG 矢量渲染）。
 */
export function FileIcon({
  fileName,
  fileExt,
  className,
}: {
  fileName?: string
  fileExt?: string
  className?: string
}) {
  const bundle = useVscodeIconsBundle()
  const slug = resolveFileIconSlug(fileName, fileExt)
  const entry = bundle ? lookupIconEntry(bundle, slug, 'default-file') : null

  if (!entry) {
    return <FallbackFile aria-hidden="true" className={cn('size-4 shrink-0 text-muted-foreground', className)} />
  }

  const width = entry.width ?? bundle?.width ?? 32
  const height = entry.height ?? bundle?.height ?? 32
  return (
    <svg
      aria-hidden="true"
      data-vscode-icon={slug}
      viewBox={`0 0 ${width} ${height}`}
      className={cn('size-4 shrink-0', className)}
      dangerouslySetInnerHTML={{ __html: entry.body }}
    />
  )
}

/**
 * 官方 VS Code 文件夹图标（支持折叠/展开态及常见语义目录图标如 docs/src/tests/images）。
 */
export function FolderIcon({
  name,
  open = false,
  className,
}: {
  name?: string
  open?: boolean
  className?: string
}) {
  const bundle = useVscodeIconsBundle()
  const fallbackSlug = open ? 'default-folder-opened' : 'default-folder'
  const slug = resolveFolderIconSlug(name, open)
  const entry = bundle ? lookupIconEntry(bundle, slug, fallbackSlug) : null

  if (!entry) {
    const Fallback = open ? FallbackFolderOpen : FallbackFolder
    return <Fallback aria-hidden="true" className={cn('size-4 shrink-0 text-muted-foreground', className)} />
  }

  const width = entry.width ?? bundle?.width ?? 32
  const height = entry.height ?? bundle?.height ?? 32
  return (
    <svg
      aria-hidden="true"
      data-vscode-icon={slug}
      viewBox={`0 0 ${width} ${height}`}
      className={cn('size-4 shrink-0', className)}
      dangerouslySetInnerHTML={{ __html: entry.body }}
    />
  )
}
