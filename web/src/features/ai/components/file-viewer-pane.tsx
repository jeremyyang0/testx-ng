import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react'
import {
  AlertCircle,
  Check,
  ChevronRight,
  Code2,
  Copy,
  Download,
  Eye,
  FileWarning,
  LoaderCircle,
  Monitor,
  RefreshCw,
  Table2,
} from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { knowledgeApi } from '@/features/knowledge/api'
import { FileIcon } from '@/features/knowledge/file-icon'
import { KnowledgeMarkdown } from '@/features/knowledge/viewer/knowledge-markdown'
import {
  ImagePreviewViewer,
  MediaStreamViewer,
} from '@/features/knowledge/viewer/media-viewer'
import { api } from '@/lib/api'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { authBlobUrl } from '../api'
import {
  classifyPreviewKind,
  fileExtension,
  formatFileSizeShort,
  parseDelimitedTable,
  resolveHighlightLanguage,
  splitPathBreadcrumbs,
  type FilePreviewKind,
  type FileViewerTarget,
} from '../file-viewer-utils'
import { highlightCodeLines } from './code-highlight'

const PdfViewer = lazy(() => import('@/features/knowledge/viewer/pdf-viewer'))
const DocxViewer = lazy(() => import('@/features/knowledge/viewer/docx-viewer'))
const PptxViewer = lazy(() => import('@/features/knowledge/viewer/pptx-viewer'))

const REMOTE_PAGE_LINES = 500
const REMOTE_PAGE_MAX_BYTES = 262_144
const MAX_INLINE_HTML_BYTES = 5 * 1024 * 1024
const MAX_INLINE_XLSX_BYTES = 15 * 1024 * 1024
const LARGE_DOCX_BYTES = 6 * 1024 * 1024

interface TextSliceState {
  content: string
  startLine: number
  endLine: number
  totalLines: number
  sizeBytes?: number
  encoding?: string
  truncated: boolean
  isBinary: boolean
  effectivePath: string
}

interface XlsxSheetData {
  name: string
  rows: string[][]
  truncated: boolean
}

function colRefToIndex(ref: string): number {
  const letters = ref.replace(/\d+/g, '').toUpperCase()
  let idx = 0
  for (let i = 0; i < letters.length; i += 1) {
    idx = idx * 26 + (letters.charCodeAt(i) - 64)
  }
  return Math.max(0, idx - 1)
}

/** 轻量离线 XLSX 解析器（复用已安装的 JSZip，无额外外部依赖，最多解析 500 行 × 50 列/表）。 */
async function parseXlsxWorkbook(buf: ArrayBuffer): Promise<XlsxSheetData[]> {
  const { default: JSZip } = await import('jszip')
  const zip = await JSZip.loadAsync(buf)
  const parser = new DOMParser()

  // 1. 解析共享字符串表
  const sharedStrings: string[] = []
  const ssXml = await zip.file('xl/sharedStrings.xml')?.async('string')
  if (ssXml) {
    const doc = parser.parseFromString(ssXml, 'application/xml')
    const siNodes = Array.from(doc.getElementsByTagName('*')).filter((el) => (el.localName || el.tagName) === 'si')
    for (const si of siNodes) {
      const tText = Array.from(si.getElementsByTagName('*'))
        .filter((el) => (el.localName || el.tagName) === 't')
        .map((el) => el.textContent || '')
        .join('')
      sharedStrings.push(tText)
    }
  }

  // 2. 读取工作表名称与路径映射
  const relMap = new Map<string, string>()
  const relsXml = await zip.file('xl/_rels/workbook.xml.rels')?.async('string')
  if (relsXml) {
    const doc = parser.parseFromString(relsXml, 'application/xml')
    const rels = Array.from(doc.getElementsByTagName('*')).filter(
      (el) => (el.localName || el.tagName) === 'Relationship',
    )
    for (const r of rels) {
      const id = r.getAttribute('Id')
      const target = r.getAttribute('Target')
      if (id && target) {
        const normalized = target.startsWith('/')
          ? target.slice(1)
          : target.startsWith('xl/')
            ? target
            : `xl/${target.replace(/^\.\//, '')}`
        relMap.set(id, normalized)
      }
    }
  }

  const sheetEntries: Array<{ name: string; path: string }> = []
  const wbXml = await zip.file('xl/workbook.xml')?.async('string')
  if (wbXml) {
    const doc = parser.parseFromString(wbXml, 'application/xml')
    const sheetNodes = Array.from(doc.getElementsByTagName('*')).filter(
      (el) => (el.localName || el.tagName) === 'sheet',
    )
    sheetNodes.forEach((sn, idx) => {
      const name = sn.getAttribute('name') || `Sheet ${idx + 1}`
      const rid = sn.getAttribute('r:id') || sn.getAttribute('id') || ''
      const mapped = (rid && relMap.get(rid)) || `xl/worksheets/sheet${idx + 1}.xml`
      sheetEntries.push({ name, path: mapped })
    })
  }
  if (sheetEntries.length === 0) {
    zip.forEach((relPath) => {
      if (/^xl\/worksheets\/sheet\d+\.xml$/i.test(relPath)) {
        sheetEntries.push({ name: relPath.split('/').pop() || relPath, path: relPath })
      }
    })
  }

  const sheets: XlsxSheetData[] = []
  for (const entry of sheetEntries.slice(0, 12)) {
    const xml = await zip.file(entry.path)?.async('string')
    if (!xml) continue
    const doc = parser.parseFromString(xml, 'application/xml')
    const rowNodes = Array.from(doc.getElementsByTagName('*')).filter(
      (el) => (el.localName || el.tagName) === 'row',
    )
    const rows: string[][] = []
    let maxCols = 0
    const truncated = rowNodes.length > 500
    for (const rn of rowNodes.slice(0, 500)) {
      const cells: string[] = []
      const cNodes = Array.from(rn.children).filter((el) => (el.localName || el.tagName) === 'c')
      for (const c of cNodes) {
        const ref = c.getAttribute('r') || ''
        const colIdx = ref ? Math.min(49, colRefToIndex(ref)) : cells.length
        const t = c.getAttribute('t') || ''
        let val = ''
        if (t === 'inlineStr') {
          val = Array.from(c.getElementsByTagName('*'))
            .filter((el) => (el.localName || el.tagName) === 't')
            .map((el) => el.textContent || '')
            .join('')
        } else {
          const vNode = Array.from(c.children).find((el) => (el.localName || el.tagName) === 'v')
          const rawV = vNode?.textContent || ''
          if (t === 's') {
            const idx = Number.parseInt(rawV, 10)
            val = Number.isFinite(idx) && sharedStrings[idx] !== undefined ? sharedStrings[idx] : rawV
          } else if (t === 'b') {
            val = rawV === '1' ? 'TRUE' : 'FALSE'
          } else {
            val = rawV
          }
        }
        while (cells.length <= colIdx) cells.push('')
        cells[colIdx] = val
      }
      if (cells.length > maxCols) maxCols = cells.length
      if (cells.some((v) => v !== '')) rows.push(cells)
    }
    const padded = rows.map((r) => {
      if (r.length >= maxCols) return r
      return [...r, ...new Array<string>(maxCols - r.length).fill('')]
    })
    sheets.push({ name: entry.name, rows: padded, truncated })
  }
  return sheets
}

function shouldTryPosixLeadingSlashFallback(path: string, errMsg: string): boolean {
  if (!path || path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith('\\\\')) {
    return false
  }
  return /404|不存在|not found/i.test(errMsg)
}

function CodeLinesView({
  content,
  startLine,
  language,
  isDiff,
  highlightStart,
  highlightEnd,
  navigationSeq,
}: {
  content: string
  startLine: number
  language: string | null
  isDiff: boolean
  highlightStart?: number
  highlightEnd?: number
  navigationSeq?: number
}) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const rawLines = useMemo(() => content.replace(/\r\n/g, '\n').split('\n'), [content])
  const [highlightedLines, setHighlightedLines] = useState<string[] | null>(null)

  useEffect(() => {
    let cancelled = false
    setHighlightedLines(null)
    if (!language || isDiff) return
    void highlightCodeLines(content, language).then((lines) => {
      if (!cancelled) setHighlightedLines(lines)
    })
    return () => {
      cancelled = true
    }
  }, [content, language, isDiff])

  useEffect(() => {
    if (!highlightStart || highlightStart < startLine) return
    const raf = requestAnimationFrame(() => {
      const row = scrollRef.current?.querySelector<HTMLElement>(`[data-fv-line="${highlightStart}"]`)
      row?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    })
    return () => cancelAnimationFrame(raf)
  }, [highlightStart, startLine, navigationSeq, rawLines.length])

  const endLineTarget = highlightEnd ?? highlightStart

  return (
    <div
      ref={scrollRef}
      data-testid="file-viewer-code"
      className="min-h-0 flex-1 overflow-auto bg-background"
    >
      <table className="w-full border-collapse font-mono text-[12.5px] leading-[1.65]">
        <tbody>
          {rawLines.map((rawLine, i) => {
            const lineNo = startLine + i
            const isTarget =
              typeof highlightStart === 'number' &&
              typeof endLineTarget === 'number' &&
              lineNo >= highlightStart &&
              lineNo <= endLineTarget

            const diffClass = isDiff
              ? rawLine.startsWith('+++') || rawLine.startsWith('---')
                ? 'bg-muted/50 font-semibold text-foreground'
                : rawLine.startsWith('@@')
                  ? 'bg-sky-500/10 text-sky-700 dark:text-sky-300'
                  : rawLine.startsWith('+')
                    ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                    : rawLine.startsWith('-')
                      ? 'bg-rose-500/10 text-rose-700 dark:text-rose-300'
                      : ''
              : ''

            const htmlLine = highlightedLines && highlightedLines.length === rawLines.length ? highlightedLines[i] : null

            return (
              <tr
                key={lineNo}
                data-fv-line={lineNo}
                data-fv-highlighted={isTarget ? 'true' : undefined}
                className={cn(
                  'group transition-colors hover:bg-muted/35',
                  diffClass,
                  isTarget && 'bg-amber-400/15 hover:bg-amber-400/20 dark:bg-amber-400/12',
                )}
              >
                <td
                  className={cn(
                    'w-12 select-none pr-3 pl-2.5 text-right align-top text-[11.5px] tabular-nums text-muted-foreground/55',
                    isTarget && 'border-l-2 border-amber-500 font-medium text-amber-700 dark:text-amber-300',
                  )}
                >
                  {lineNo}
                </td>
                <td className="fv-code pr-4 pl-2 align-top whitespace-pre text-foreground/92">
                  {htmlLine !== null ? (
                    <span dangerouslySetInnerHTML={{ __html: htmlLine || ' ' }} />
                  ) : (
                    rawLine || ' '
                  )}
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
    </div>
  )
}

function DelimitedTableView({
  content,
  delimiter,
}: {
  content: string
  delimiter: ',' | '\t'
}) {
  const parsed = useMemo(() => parseDelimitedTable(content, delimiter, 500), [content, delimiter])
  if (parsed.headers.length === 0) {
    return (
      <div className="flex flex-1 items-center justify-center p-8 text-xs text-muted-foreground">
        表格文件为空
      </div>
    )
  }
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden" data-testid="file-viewer-csv-table">
      <div className="min-h-0 flex-1 overflow-auto">
        <table className="w-full border-collapse text-left text-xs">
          <thead className="sticky top-0 z-10 bg-muted/90 backdrop-blur-xs">
            <tr className="border-b">
              <th className="w-10 border-r px-2 py-1.5 text-right font-mono text-[10.5px] font-normal text-muted-foreground">
                #
              </th>
              {parsed.headers.map((h, idx) => (
                <th key={idx} className="border-r px-2.5 py-1.5 font-medium text-foreground last:border-r-0">
                  {h || `列 ${idx + 1}`}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-border/60">
            {parsed.rows.map((row, ri) => (
              <tr key={ri} className="hover:bg-muted/35">
                <td className="border-r px-2 py-1 text-right font-mono text-[10.5px] tabular-nums text-muted-foreground/70">
                  {ri + 1}
                </td>
                {parsed.headers.map((_, ci) => (
                  <td key={ci} className="max-w-72 truncate border-r px-2.5 py-1 text-foreground/90 last:border-r-0" title={row[ci] ?? ''}>
                    {row[ci] ?? ''}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {parsed.truncated && (
        <div className="shrink-0 border-t bg-muted/35 px-3 py-1.5 text-[11px] text-muted-foreground">
          仅展示前 500 行数据，完整内容请切换源码视图或下载原文件查看。
        </div>
      )}
    </div>
  )
}

function XlsxWorkbookView({
  url,
  filename,
  sizeBytes,
}: {
  url: string
  filename: string
  sizeBytes?: number
}) {
  const [sheets, setSheets] = useState<XlsxSheetData[] | null>(null)
  const [activeSheet, setActiveSheet] = useState(0)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (sizeBytes && sizeBytes > MAX_INLINE_XLSX_BYTES) {
      setError(`表格文件超过 ${formatFileSizeShort(MAX_INLINE_XLSX_BYTES)}，请直接下载查看。`)
      setLoading(false)
      return
    }
    let cancelled = false
    const controller = new AbortController()
    setLoading(true)
    setError(null)
    setSheets(null)
    setActiveSheet(0)
    ;(async () => {
      try {
        const resp = await fetch(url, { signal: controller.signal })
        if (!resp.ok) throw new Error(`下载表格失败 (HTTP ${resp.status})`)
        const buf = await resp.arrayBuffer()
        if (cancelled) return
        if (buf.byteLength > MAX_INLINE_XLSX_BYTES) {
          throw new Error(`表格文件超过 ${formatFileSizeShort(MAX_INLINE_XLSX_BYTES)}，请直接下载查看。`)
        }
        const parsed = await parseXlsxWorkbook(buf)
        if (cancelled) return
        if (parsed.length === 0) throw new Error('未能解析到工作表内容')
        setSheets(parsed)
      } catch (e) {
        if (!cancelled && (e as Error).name !== 'AbortError') {
          setError((e as Error).message || '解析电子表格失败')
        }
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [url, sizeBytes])

  if (loading) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在解析表格工作簿…
      </div>
    )
  }
  if (error || !sheets) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-xs text-muted-foreground">
        <FileWarning className="size-8 text-muted-foreground/60" />
        <p className="max-w-sm">{error || '暂不支持在线预览该表格格式，请下载原文件查看。'}</p>
        <Button size="sm" variant="outline" asChild>
          <a href={url} download={filename}>
            <Download className="mr-1.5 size-3.5" /> 下载 {filename}
          </a>
        </Button>
      </div>
    )
  }

  const current = sheets[Math.min(activeSheet, sheets.length - 1)]
  const headers = current.rows[0] ?? []
  const body = current.rows.slice(1)

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden" data-testid="file-viewer-xlsx">
      {sheets.length > 1 && (
        <div className="flex shrink-0 items-center gap-1 overflow-x-auto border-b bg-muted/30 px-2.5 py-1.5">
          {sheets.map((sh, idx) => (
            <button
              key={sh.name + idx}
              type="button"
              onClick={() => setActiveSheet(idx)}
              className={cn(
                'rounded-md px-2 py-0.5 text-xs transition-colors',
                idx === activeSheet
                  ? 'bg-background font-medium text-foreground shadow-xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {sh.name}
            </button>
          ))}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-auto">
        {current.rows.length === 0 ? (
          <div className="p-8 text-center text-xs text-muted-foreground">当前工作表为空</div>
        ) : (
          <table className="w-full border-collapse text-left text-xs">
            <thead className="sticky top-0 z-10 bg-muted/90 backdrop-blur-xs">
              <tr className="border-b">
                <th className="w-10 border-r px-2 py-1.5 text-right font-mono text-[10.5px] font-normal text-muted-foreground">
                  #
                </th>
                {headers.map((h, ci) => (
                  <th key={ci} className="border-r px-2.5 py-1.5 font-medium text-foreground last:border-r-0">
                    {h || `列 ${ci + 1}`}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-border/60">
              {body.map((row, ri) => (
                <tr key={ri} className="hover:bg-muted/35">
                  <td className="border-r px-2 py-1 text-right font-mono text-[10.5px] tabular-nums text-muted-foreground/70">
                    {ri + 1}
                  </td>
                  {headers.map((_, ci) => (
                    <td
                      key={ci}
                      className="max-w-72 truncate border-r px-2.5 py-1 text-foreground/90 last:border-r-0"
                      title={row[ci] ?? ''}
                    >
                      {row[ci] ?? ''}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      {current.truncated && (
        <div className="shrink-0 border-t bg-muted/35 px-3 py-1.5 text-[11px] text-muted-foreground">
          当前工作表行数较多，仅展示前 500 行；完整数据请点击右上角下载查看。
        </div>
      )}
    </div>
  )
}

export function FileViewerPane({
  target,
  onOpenMachine,
  inDialog = false,
}: {
  target: FileViewerTarget
  onOpenMachine?: (machineCode: string) => void
  inDialog?: boolean
}) {
  const kind: FilePreviewKind = useMemo(
    () => classifyPreviewKind(target.filename, target.mimeType),
    [target.filename, target.mimeType],
  )
  const ext = useMemo(() => fileExtension(target.filename), [target.filename])
  const isDelimitedTable = kind === 'spreadsheet' && (ext === 'csv' || ext === 'tsv')
  const isBinarySpread = kind === 'spreadsheet' && !isDelimitedTable
  const isTextBased =
    kind === 'html' ||
    kind === 'markdown' ||
    kind === 'code' ||
    kind === 'diff' ||
    kind === 'text' ||
    isDelimitedTable

  // HTML 默认「渲染页面」、Markdown 默认「渲染预览」、CSV/TSV 默认「表格」
  const [viewMode, setViewMode] = useState<'rendered' | 'source'>('rendered')
  const [slice, setSlice] = useState<TextSliceState | null>(null)
  const [loading, setLoading] = useState(() => isTextBased)
  const [loadingMore, setLoadingMore] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const [downloading, setDownloading] = useState(false)
  const [refreshTick, setRefreshTick] = useState(0)
  const [forceLargeDocx, setForceLargeDocx] = useState(false)

  useEffect(() => {
    setViewMode('rendered')
    setForceLargeDocx(false)
  }, [target.id])

  const resolveAttachmentUrl = useCallback(
    (url?: string) => {
      if (!url) return ''
      return target.publicMode ? url : authBlobUrl(url)
    },
    [target.publicMode],
  )

  const effectivePath = slice?.effectivePath || target.path

  const directRawUrl = useMemo(() => {
    if (target.source === 'code_kb') return ''
    if (target.source === 'attachment') {
      const base =
        target.contentUrl ||
        (target.attachmentId
          ? `/api/v1/ai/workspace/attachments/${encodeURIComponent(target.attachmentId)}/content`
          : '')
      return resolveAttachmentUrl(base)
    }
    if (!target.machineCode) return ''
    return api.machineFileDownloadUrl(target.machineCode, effectivePath)
  }, [target, effectivePath, resolveAttachmentUrl])

  const directDownloadUrl = useMemo(() => {
    if (target.source === 'code_kb') return ''
    if (target.source === 'attachment') {
      const base =
        target.downloadUrl ||
        (target.contentUrl ? `${target.contentUrl}?download=1` : '') ||
        (target.attachmentId
          ? `/api/v1/ai/workspace/attachments/${encodeURIComponent(target.attachmentId)}/content?download=1`
          : '')
      return resolveAttachmentUrl(base)
    }
    if (!target.machineCode) return ''
    return api.machineFileDownloadUrl(target.machineCode, effectivePath)
  }, [target, effectivePath, resolveAttachmentUrl])

  // 加载文本类文件内容（含 HTML、Markdown、代码、日志、Diff、CSV/TSV）
  useEffect(() => {
    if (!isTextBased) {
      setSlice(null)
      setError(null)
      setLoading(false)
      return
    }
    let cancelled = false
    const controller = new AbortController()
    setLoading(true)
    setError(null)

    ;(async () => {
      try {
        if (target.source === 'attachment') {
          if (
            refreshTick === 0 &&
            !target.previewTruncated &&
            typeof target.initialPreview === 'string' &&
            target.initialPreview.length > 0
          ) {
            const lines = target.initialPreview.replace(/\r\n/g, '\n').split('\n').length
            if (!cancelled) {
              setSlice({
                content: target.initialPreview,
                startLine: 1,
                endLine: lines,
                totalLines: target.lineCount || lines,
                sizeBytes: target.sizeBytes,
                encoding: 'utf-8',
                truncated: false,
                isBinary: false,
                effectivePath: target.path,
              })
            }
            return
          }
          const resp = await fetch(directRawUrl, { signal: controller.signal })
          if (!resp.ok) {
            throw new Error(resp.status === 404 ? '文件已过期或不存在' : `加载文件失败 (HTTP ${resp.status})`)
          }
          const text = await resp.text()
          if (cancelled) return
          const lines = text.replace(/\r\n/g, '\n').split('\n').length
          setSlice({
            content: text,
            startLine: 1,
            endLine: lines,
            totalLines: lines,
            sizeBytes: target.sizeBytes ?? new TextEncoder().encode(text).length,
            encoding: 'utf-8',
            truncated: false,
            isBinary: false,
            effectivePath: target.path,
          })
          return
        }

        if (target.source === 'code_kb') {
          const kbId = target.kbId
          if (!kbId) throw new Error('缺少代码知识库标识')
          const initialOffset =
            target.lineStart && target.lineStart > REMOTE_PAGE_LINES - 80
              ? Math.max(1, target.lineStart - 100)
              : 1
          const res = await knowledgeApi.codeReadFile(kbId, target.path, {
            startLine: initialOffset,
            endLine: initialOffset + REMOTE_PAGE_LINES - 1,
            maxLines: REMOTE_PAGE_LINES,
          })
          if (cancelled) return
          setSlice({
            content: res.content ?? '',
            startLine: res.start_line || initialOffset,
            endLine: res.end_line || initialOffset,
            totalLines: res.total_lines || 0,
            encoding: res.encoding,
            truncated: Boolean(res.truncated),
            isBinary: false,
            effectivePath: res.path || target.path,
          })
          return
        }

        // 远端测试机文件
        const code = target.machineCode
        if (!code) throw new Error('缺少目标测试机编码')

        // HTML 文件需完整加载才能正常渲染交互页面与样式（受 5 MiB 保护）
        if (kind === 'html') {
          let usePath = target.path
          let resp = await fetch(api.machineFileDownloadUrl(code, usePath), { signal: controller.signal })
          if (
            resp.status === 404 &&
            shouldTryPosixLeadingSlashFallback(usePath, '404')
          ) {
            usePath = `/${usePath}`
            resp = await fetch(api.machineFileDownloadUrl(code, usePath), { signal: controller.signal })
          }
          if (!resp.ok) {
            const detail = await resp.text().catch(() => '')
            throw new Error(detail.trim() || `读取远端 HTML 失败 (HTTP ${resp.status})`)
          }
          const lenHeader = Number(resp.headers.get('content-length') || '0')
          if (lenHeader > MAX_INLINE_HTML_BYTES) {
            throw new Error(`HTML 文件超过 ${formatFileSizeShort(MAX_INLINE_HTML_BYTES)}，请直接下载查看。`)
          }
          const text = await resp.text()
          if (cancelled) return
          if (text.length > MAX_INLINE_HTML_BYTES) {
            throw new Error(`HTML 文件超过 ${formatFileSizeShort(MAX_INLINE_HTML_BYTES)}，请直接下载查看。`)
          }
          const lines = text.replace(/\r\n/g, '\n').split('\n').length
          setSlice({
            content: text,
            startLine: 1,
            endLine: lines,
            totalLines: lines,
            sizeBytes: lenHeader || text.length,
            encoding: 'utf-8',
            truncated: false,
            isBinary: false,
            effectivePath: usePath,
          })
          return
        }

        // 普通文本 / 代码 / 日志 / Markdown / CSV：分页读取（目标行号较深时直接定位到窗口）
        const initialOffset =
          target.lineStart && target.lineStart > REMOTE_PAGE_LINES - 80
            ? Math.max(1, target.lineStart - 100)
            : 1

        let usePath = target.path
        let res
        try {
          res = await api.readMachineFile(code, {
            path: usePath,
            offset_line: initialOffset,
            limit_lines: REMOTE_PAGE_LINES,
            max_bytes: REMOTE_PAGE_MAX_BYTES,
          })
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err)
          if (shouldTryPosixLeadingSlashFallback(usePath, msg)) {
            usePath = `/${usePath}`
            res = await api.readMachineFile(code, {
              path: usePath,
              offset_line: initialOffset,
              limit_lines: REMOTE_PAGE_LINES,
              max_bytes: REMOTE_PAGE_MAX_BYTES,
            })
          } else {
            throw err
          }
        }
        if (cancelled) return
        setSlice({
          content: res.content ?? '',
          startLine: res.start_line || initialOffset,
          endLine: res.end_line || initialOffset,
          totalLines: res.total_lines || 0,
          sizeBytes: res.size,
          encoding: res.encoding,
          truncated: Boolean(res.truncated),
          isBinary: Boolean(res.is_binary),
          effectivePath: res.path || usePath,
        })
      } catch (err) {
        if (!cancelled && (err as Error).name !== 'AbortError') {
          setError(err instanceof Error ? err.message : '加载文件内容失败')
        }
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()

    return () => {
      cancelled = true
      controller.abort()
    }
  }, [
    isTextBased,
    kind,
    target.id,
    target.source,
    target.machineCode,
    target.kbId,
    target.path,
    target.lineStart,
    target.initialPreview,
    target.previewTruncated,
    target.lineCount,
    target.sizeBytes,
    directRawUrl,
    refreshTick,
  ])

  const handleLoadAdjacentLines = async (direction: 'prev' | 'next') => {
    if (!slice || loadingMore) return
    if (target.source === 'code_kb') {
      if (!target.kbId) return
      setLoadingMore(true)
      try {
        if (direction === 'next') {
          const nextStart = slice.endLine + 1
          const res = await knowledgeApi.codeReadFile(target.kbId, slice.effectivePath, {
            startLine: nextStart,
            endLine: nextStart + REMOTE_PAGE_LINES - 1,
            maxLines: REMOTE_PAGE_LINES,
          })
          setSlice((prev) => {
            if (!prev) return prev
            const joined = prev.content && res.content ? `${prev.content}\n${res.content}` : prev.content || res.content
            return {
              ...prev,
              content: joined,
              endLine: res.end_line || prev.endLine,
              totalLines: res.total_lines || prev.totalLines,
              truncated: Boolean(res.truncated),
            }
          })
        } else {
          const prevStart = Math.max(1, slice.startLine - REMOTE_PAGE_LINES)
          const prevEnd = slice.startLine - 1
          if (prevEnd < prevStart) return
          const res = await knowledgeApi.codeReadFile(target.kbId, slice.effectivePath, {
            startLine: prevStart,
            endLine: prevEnd,
            maxLines: prevEnd - prevStart + 1,
          })
          setSlice((prev) => {
            if (!prev) return prev
            const joined = res.content && prev.content ? `${res.content}\n${prev.content}` : res.content || prev.content
            return {
              ...prev,
              content: joined,
              startLine: res.start_line || prevStart,
              totalLines: res.total_lines || prev.totalLines,
            }
          })
        }
      } catch (err) {
        toast.error(err instanceof Error ? err.message : '加载更多代码失败')
      } finally {
        setLoadingMore(false)
      }
      return
    }
    if (target.source !== 'remote' || !target.machineCode) return
    setLoadingMore(true)
    try {
      if (direction === 'next') {
        const nextStart = slice.endLine + 1
        const res = await api.readMachineFile(target.machineCode, {
          path: slice.effectivePath,
          offset_line: nextStart,
          limit_lines: REMOTE_PAGE_LINES,
          max_bytes: REMOTE_PAGE_MAX_BYTES,
        })
        setSlice((prev) => {
          if (!prev) return prev
          const joined = prev.content && res.content ? `${prev.content}\n${res.content}` : prev.content || res.content
          return {
            ...prev,
            content: joined,
            endLine: res.end_line || prev.endLine,
            totalLines: res.total_lines || prev.totalLines,
            truncated: Boolean(res.truncated),
          }
        })
      } else {
        const prevStart = Math.max(1, slice.startLine - REMOTE_PAGE_LINES)
        const count = slice.startLine - prevStart
        if (count <= 0) return
        const res = await api.readMachineFile(target.machineCode, {
          path: slice.effectivePath,
          offset_line: prevStart,
          limit_lines: count,
          max_bytes: REMOTE_PAGE_MAX_BYTES,
        })
        setSlice((prev) => {
          if (!prev) return prev
          const joined = res.content && prev.content ? `${res.content}\n${prev.content}` : res.content || prev.content
          return {
            ...prev,
            content: joined,
            startLine: res.start_line || prevStart,
            totalLines: res.total_lines || prev.totalLines,
          }
        })
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载更多内容失败')
    } finally {
      setLoadingMore(false)
    }
  }

  const handleCopy = async () => {
    if (!slice?.content) return
    try {
      await copyTextToClipboard(slice.content)
      setCopied(true)
      toast.success(`已复制 ${target.filename}`)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      toast.error('复制失败')
    }
  }

  const handleDownload = async () => {
    if (!directDownloadUrl || downloading) return
    setDownloading(true)
    try {
      const resp = await fetch(directDownloadUrl)
      if (!resp.ok) {
        throw new Error(resp.status === 404 ? '文件已过期或不存在' : `下载失败 (HTTP ${resp.status})`)
      }
      const blob = await resp.blob()
      const objectUrl = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = objectUrl
      a.download = target.filename
      document.body.appendChild(a)
      a.click()
      a.remove()
      URL.revokeObjectURL(objectUrl)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '下载文件失败')
    } finally {
      setDownloading(false)
    }
  }

  const breadcrumbs = useMemo(() => {
    const full = splitPathBreadcrumbs({
      source: target.source,
      machineCode: target.machineCode,
      kbName: target.kbName,
      path: effectivePath,
      filename: target.filename,
    })
    if (full.length <= 5) return full
    return [full[0], '…', ...full.slice(-3)]
  }, [target.source, target.machineCode, target.kbName, effectivePath, target.filename])

  const highlightLang = useMemo(() => {
    if (kind === 'html') return 'xml'
    if (kind === 'markdown') return 'markdown'
    return resolveHighlightLanguage(target.filename)
  }, [kind, target.filename])

  const hasToggle = kind === 'html' || kind === 'markdown' || isDelimitedTable
  const sizeLabel = formatFileSizeShort(slice?.sizeBytes ?? target.sizeBytes)
  const hasMoreAfter =
    (target.source === 'remote' || target.source === 'code_kb') &&
    Boolean(slice && !slice.isBinary && (slice.truncated || (slice.totalLines > 0 && slice.endLine < slice.totalLines)))
  const hasMoreBefore =
    (target.source === 'remote' || target.source === 'code_kb') &&
    Boolean(slice && !slice.isBinary && slice.startLine > 1)

  return (
    <div
      className="flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background"
      data-testid="file-viewer-pane"
      data-file-source={target.source}
      data-file-kind={kind}
    >
      {/* 次级面包屑与操作工具条（对齐截图 IDE 预览布局） */}
      <div
        className={cn(
          'flex min-h-9 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border/75 bg-background/95 py-1.5 pl-3',
          inDialog ? 'pr-11' : 'pr-3',
        )}
      >
        <div
          className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto text-[12px] text-muted-foreground [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
          title={effectivePath}
        >
          {breadcrumbs.map((seg, idx) => {
            const isFirstRemote = idx === 0 && target.source === 'remote' && target.machineCode
            const isFirstCodeKb = idx === 0 && target.source === 'code_kb'
            const isLast = idx === breadcrumbs.length - 1
            return (
              <span key={`${seg}-${idx}`} className="inline-flex shrink-0 items-center gap-1">
                {idx > 0 && <ChevronRight className="size-3 shrink-0 opacity-45" />}
                {isFirstCodeKb ? (
                  <span className="inline-flex items-center gap-1 rounded bg-muted/60 px-1.5 py-0.5 text-[11px] font-medium text-foreground/85">
                    <Code2 className="size-3 shrink-0 text-primary" />
                    <span>{seg}</span>
                  </span>
                ) : isFirstRemote ? (
                  onOpenMachine ? (
                    <button
                      type="button"
                      onClick={() => onOpenMachine(target.machineCode!)}
                      title={`切换到测试机 ${target.machineCode} 画面/终端`}
                      className="inline-flex cursor-pointer items-center gap-1 rounded px-1 py-0.5 font-mono text-[11.5px] text-foreground/80 transition-colors hover:bg-muted hover:text-primary"
                    >
                      <Monitor className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                      <span>{seg}</span>
                    </button>
                  ) : (
                    <span className="inline-flex items-center gap-1 font-mono text-[11.5px] text-foreground/80">
                      <Monitor className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                      <span>{seg}</span>
                    </span>
                  )
                ) : isLast ? (
                  <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
                    <FileIcon fileName={target.filename} className="size-3.5 shrink-0" />
                    <span>{seg}</span>
                  </span>
                ) : (
                  <span className="text-muted-foreground/85">{seg}</span>
                )}
              </span>
            )
          })}
          {typeof target.lineStart === 'number' && (
            <span className="ml-1 shrink-0 rounded bg-amber-500/12 px-1.5 py-0 font-mono text-[10.5px] text-amber-700 dark:text-amber-300">
              L{target.lineStart}
              {target.lineEnd && target.lineEnd > target.lineStart ? `-L${target.lineEnd}` : ''}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {sizeLabel && (
            <span className="hidden font-mono text-[11px] tabular-nums text-muted-foreground/75 2xl:inline">
              {sizeLabel}
              {slice?.totalLines ? ` · ${slice.totalLines} 行` : ''}
            </span>
          )}

          {hasToggle && (
            <div
              role="tablist"
              aria-label="切换预览视图"
              className="inline-flex items-center rounded-md border border-border/80 bg-muted/45 p-0.5 text-[11px]"
            >
              <button
                type="button"
                role="tab"
                aria-selected={viewMode === 'rendered'}
                data-testid="file-viewer-mode-rendered"
                onClick={() => setViewMode('rendered')}
                className={cn(
                  'inline-flex cursor-pointer items-center gap-1 rounded-xs px-1.5 py-0.5 transition-colors',
                  viewMode === 'rendered'
                    ? 'bg-background font-medium text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {isDelimitedTable ? <Table2 className="size-3" /> : <Eye className="size-3" />}
                <span>
                  {kind === 'html' ? '渲染页面' : kind === 'markdown' ? '渲染预览' : '表格'}
                </span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={viewMode === 'source'}
                data-testid="file-viewer-mode-source"
                onClick={() => setViewMode('source')}
                className={cn(
                  'inline-flex cursor-pointer items-center gap-1 rounded-xs px-1.5 py-0.5 transition-colors',
                  viewMode === 'source'
                    ? 'bg-background font-medium text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <Code2 className="size-3" />
                <span>{kind === 'html' ? 'HTML 源码' : '源码'}</span>
              </button>
            </div>
          )}

          {isTextBased && slice && !slice.isBinary && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="size-7 text-muted-foreground hover:text-foreground"
              title={copied ? '已复制' : '复制当前内容'}
              aria-label="复制文件内容"
              onClick={() => void handleCopy()}
            >
              {copied ? <Check className="size-3.5 text-emerald-500" /> : <Copy className="size-3.5" />}
            </Button>
          )}

          {isTextBased && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="size-7 text-muted-foreground hover:text-foreground"
              title="重新加载"
              aria-label="刷新文件"
              onClick={() => setRefreshTick((t) => t + 1)}
            >
              <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
            </Button>
          )}

          {directDownloadUrl && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="size-7 text-muted-foreground hover:text-foreground"
              title={`下载 ${target.filename}`}
              aria-label="下载文件"
              disabled={downloading}
              onClick={() => void handleDownload()}
            >
              {downloading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
            </Button>
          )}
        </div>
      </div>

      {target.description && (
        <div className="shrink-0 border-b border-border/60 bg-muted/25 px-3.5 py-1.5 text-[11.5px] text-muted-foreground">
          {target.description}
        </div>
      )}

      {/* 主内容渲染区域 */}
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
        {loading || (isTextBased && !slice && !error) ? (
          <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
            <LoaderCircle className="size-4 animate-spin" />
            <span>正在加载 {target.filename}…</span>
          </div>
        ) : error ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
            <AlertCircle className="size-7 text-destructive/80" />
            <p className="max-w-md text-xs leading-relaxed text-destructive">{error}</p>
            <div className="flex items-center gap-2">
              <Button size="sm" variant="outline" onClick={() => setRefreshTick((t) => t + 1)}>
                <RefreshCw className="mr-1.5 size-3.5" /> 重试
              </Button>
              {directDownloadUrl && (
                <Button size="sm" variant="outline" onClick={() => void handleDownload()}>
                  <Download className="mr-1.5 size-3.5" /> 下载原件
                </Button>
              )}
            </div>
          </div>
        ) : kind === 'image' ? (
          <div className="min-h-0 flex-1 overflow-auto p-4">
            <ImagePreviewViewer url={directRawUrl} fileName={target.filename} />
          </div>
        ) : kind === 'media' ? (
          <div className="min-h-0 flex-1 overflow-auto p-4">
            <MediaStreamViewer url={directRawUrl} fileName={target.filename} fileExt={ext} />
          </div>
        ) : kind === 'pdf' ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
                  <LoaderCircle className="size-4 animate-spin" /> 加载 PDF 预览器…
                </div>
              }
            >
              <PdfViewer url={directRawUrl} fillHeight />
            </Suspense>
          </div>
        ) : kind === 'docx' ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3">
            {!forceLargeDocx && (target.sizeBytes ?? 0) > LARGE_DOCX_BYTES ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-3 rounded-lg border bg-muted/20 p-8 text-center text-xs text-muted-foreground">
                <FileWarning className="size-8 text-amber-500" />
                <p>该 Word 文档体积较大（{formatFileSizeShort(target.sizeBytes)}），直接在线渲染可能较慢。</p>
                <div className="flex items-center gap-2">
                  <Button size="sm" variant="outline" onClick={() => setForceLargeDocx(true)}>
                    继续在线渲染
                  </Button>
                  <Button size="sm" onClick={() => void handleDownload()}>
                    <Download className="mr-1.5 size-3.5" /> 下载原件
                  </Button>
                </div>
              </div>
            ) : (
              <Suspense
                fallback={
                  <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
                    <LoaderCircle className="size-4 animate-spin" /> 加载 Word 预览器…
                  </div>
                }
              >
                <DocxViewer docId="" url={directRawUrl} fileSize={0} fillHeight />
              </Suspense>
            )}
          </div>
        ) : kind === 'pptx' ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3">
            <Suspense
              fallback={
                <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
                  <LoaderCircle className="size-4 animate-spin" /> 加载演示文稿预览器…
                </div>
              }
            >
              <PptxViewer docId="" url={directRawUrl} fileName={target.filename} fileExt={ext} fillHeight />
            </Suspense>
          </div>
        ) : isBinarySpread ? (
          ext === 'xlsx' ? (
            <XlsxWorkbookView url={directRawUrl} filename={target.filename} sizeBytes={target.sizeBytes} />
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-xs text-muted-foreground">
              <FileIcon fileName={target.filename} className="size-10" />
              <p>暂不支持在线渲染 `.{ext}` 表格格式，请下载原件使用本地软件打开。</p>
              <Button size="sm" variant="outline" onClick={() => void handleDownload()}>
                <Download className="mr-1.5 size-3.5" /> 下载 {target.filename}
              </Button>
            </div>
          )
        ) : slice?.isBinary ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-xs text-muted-foreground">
            <FileIcon fileName={target.filename} className="size-10" />
            <p>检测到二进制文件（{sizeLabel || '未知大小'}），无法以文本预览，请下载查看。</p>
            <Button size="sm" variant="outline" onClick={() => void handleDownload()}>
              <Download className="mr-1.5 size-3.5" /> 下载 {target.filename}
            </Button>
          </div>
        ) : kind === 'html' && viewMode === 'rendered' ? (
          <iframe
            key={`${target.id}-${refreshTick}`}
            title={target.filename}
            sandbox="allow-scripts"
            srcDoc={slice?.content ?? ''}
            data-testid="html-preview-iframe"
            className="h-full w-full flex-1 border-0 bg-white"
          />
        ) : kind === 'markdown' && viewMode === 'rendered' ? (
          <div className="min-h-0 flex-1 overflow-auto px-6 py-5" data-testid="file-viewer-markdown">
            <div className="ws-prose mx-auto max-w-3xl text-[14px] leading-[1.7]">
              <KnowledgeMarkdown content={slice?.content ?? ''} docId="" />
            </div>
          </div>
        ) : isDelimitedTable && viewMode === 'rendered' ? (
          <DelimitedTableView
            content={slice?.content ?? ''}
            delimiter={ext === 'tsv' ? '\t' : ','}
          />
        ) : (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            {hasMoreBefore && (
              <div className="flex shrink-0 items-center justify-between border-b bg-muted/30 px-3 py-1 text-[11px] text-muted-foreground">
                <span>当前从第 {slice?.startLine} 行开始展示</span>
                <Button
                  type="button"
                  size="xs"
                  variant="ghost"
                  disabled={loadingMore}
                  onClick={() => void handleLoadAdjacentLines('prev')}
                >
                  {loadingMore ? '加载中…' : `向上加载前 ${Math.min(REMOTE_PAGE_LINES, (slice?.startLine ?? 1) - 1)} 行`}
                </Button>
              </div>
            )}
            <CodeLinesView
              content={slice?.content ?? ''}
              startLine={slice?.startLine ?? 1}
              language={highlightLang}
              isDiff={kind === 'diff'}
              highlightStart={target.lineStart}
              highlightEnd={target.lineEnd}
              navigationSeq={target.navigationSeq}
            />
            {hasMoreAfter && (
              <div className="flex shrink-0 items-center justify-between border-t bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
                <span>
                  已显示第 {slice?.startLine}–{slice?.endLine} 行
                  {slice?.totalLines ? ` / 共 ${slice.totalLines} 行` : ''}
                </span>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  disabled={loadingMore}
                  onClick={() => void handleLoadAdjacentLines('next')}
                >
                  {loadingMore ? '加载中…' : `加载后续 ${REMOTE_PAGE_LINES} 行`}
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  )
}

/** 宽弹窗文件预览器：用于伴随 Dock 窄窗模式以及独立机器池文件管理页。 */
export function FileViewerDialog({
  target,
  onClose,
  onOpenMachine,
}: {
  target: FileViewerTarget | null
  onClose: () => void
  onOpenMachine?: (machineCode: string) => void
}) {
  return (
    <Dialog open={Boolean(target)} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="flex h-[84vh] max-w-[min(94vw,1120px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(94vw,1120px)]"
        data-testid="file-viewer-dialog"
      >
        <DialogHeader className="sr-only">
          <DialogTitle>{target?.filename || '文件预览'}</DialogTitle>
          <DialogDescription>只读预览平台文件或远程测试机文件</DialogDescription>
        </DialogHeader>
        {target && <FileViewerPane target={target} onOpenMachine={onOpenMachine} inDialog />}
      </DialogContent>
    </Dialog>
  )
}
