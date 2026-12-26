import { Suspense, lazy, useCallback, useEffect, useState, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  ArrowLeft,
  Crosshair,
  Download,
  FileText,
  Image as ImageIcon,
  Layers,
  LoaderCircle,
  X,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { cn } from '@/lib/utils'
import { formatFileSize, kbAssetUrl, kbFileUrl, knowledgeApi } from './api'
import { FileIcon } from './file-icon'
import { ImagePreviewViewer, MediaStreamViewer } from './viewer/media-viewer'
import SlicedTextViewer, { SlicedMarkdownViewer } from './viewer/text-viewer'

const PdfViewer = lazy(() => import('./viewer/pdf-viewer'))
const DocxViewer = lazy(() => import('./viewer/docx-viewer'))
const SpreadsheetViewer = lazy(() => import('./viewer/spreadsheet-viewer'))
const PptxViewer = lazy(() => import('./viewer/pptx-viewer'))
const EpubViewer = lazy(() => import('./viewer/epub-viewer'))
const ChunksPanel = lazy(() => import('./viewer/chunks-panel'))

const SPREADSHEET_EXTS = new Set(['xlsx', 'xlsm', 'xlsb', 'xls', 'ods', 'csv', 'tsv'])
const IMAGE_EXTS = new Set(['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'svg', 'ico'])
const MEDIA_EXTS = new Set(['mp3', 'wav', 'm4a', 'flac', 'ogg', 'aac', 'mp4', 'webm', 'mov'])
const PPT_EXTS = new Set(['pptx', 'pptm', 'ppt', 'odp'])
const MARKDOWN_EXTS = new Set(['md', 'markdown', 'mdx'])
const TEXT_EXTS = new Set([
  'txt', 'log', 'json', 'jsonl', 'yaml', 'yml', 'xml', 'ini', 'toml', 'conf', 'cfg', 'env',
  'html', 'htm', 'py', 'rs', 'ts', 'tsx', 'js', 'jsx', 'mjs', 'cjs', 'go', 'java', 'kt',
  'c', 'cpp', 'cc', 'h', 'hpp', 'cs', 'php', 'rb', 'sh', 'bash', 'zsh', 'ps1', 'bat', 'cmd',
  'sql', 'css', 'scss', 'less', 'dockerfile', 'makefile', 'gitignore',
])

export interface DocumentViewerTarget {
  docId: string
  chunkIndex?: number | null
  pageNo?: number | null
  charStart?: number | null
  charEnd?: number | null
  quote?: string | null
  headingPath?: string | null
  claimText?: string | null
  messageHint?: string | null
  evidenceRef?: string | null
  anchor?: string | null
  initialTab?: 'preview' | 'chunks' | 'assets'
  title?: string
  navigationSeq?: number
}

interface NavEntry {
  docId: string
  anchor: string | null
  title?: string
}

function ViewerFallback({ label = '正在加载预览组件…' }: { label?: string }) {
  return (
    <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
      <LoaderCircle className="size-4 animate-spin" /> {label}
    </div>
  )
}

/**
 * 知识库文档核心查看器（弹窗 `DocumentViewerDialog` 与对话右侧分栏 `DocumentSidePane` 共用）：
 * - 默认始终打开「正文预览（preview）」并按证据偏移/引用文本自动定位与琥珀色高亮；
 * - 支持同库 Markdown 相对链接跨文档跳转、返回栈与文档内锚点定位；
 * - 「分块与修订」按需分页加载，大文档始终毫秒级响应。
 */
function DocumentViewerCore({
  target,
  mode,
  onClose,
  onActiveDocChange,
  headerExtra,
  hideBorder = false,
  hideClose = false,
}: {
  target: DocumentViewerTarget
  mode: 'dialog' | 'panel'
  onClose: () => void
  onActiveDocChange?: (docId: string) => void
  headerExtra?: ReactNode
  hideBorder?: boolean
  hideClose?: boolean
}) {
  const isPanel = mode === 'panel'
  const [activeDocId, setActiveDocId] = useState(target.docId)
  const [activeAnchor, setActiveAnchor] = useState<string | null>(target.anchor ?? null)
  const [activeTitle, setActiveTitle] = useState<string | undefined>(target.title)
  const [navHistory, setNavHistory] = useState<NavEntry[]>([])
  const [navSeq, setNavSeq] = useState(1)
  const [tab, setTab] = useState<'preview' | 'chunks' | 'assets'>(target.initialTab ?? 'preview')
  const [previewMode, setPreviewMode] = useState<'original' | 'markdown'>('original')

  useEffect(() => {
    setActiveDocId(target.docId)
    setActiveAnchor(target.anchor ?? null)
    setActiveTitle(target.title)
    setNavHistory([])
    setNavSeq((s) => s + 1)
    setTab(target.initialTab ?? 'preview')
    setPreviewMode('original')
  }, [target])

  // 默认 includeMarkdown=false，跳过大文档 parsed_markdown 传输，秒开预览
  const detailQ = useQuery({
    queryKey: ['kb-doc-detail', activeDocId],
    queryFn: () => knowledgeApi.getDocument(activeDocId, false),
    enabled: Boolean(activeDocId),
    staleTime: 30_000,
  })

  const doc = detailQ.data?.item
  const kbId = doc?.kb_id || ''

  // 拉取同知识库文档列表（复用于相对链接跨文档跳转与同库相对图片加载，独立子键避免与分页/目录汇总冲突）
  const kbDocsQ = useQuery({
    queryKey: ['kb-base-docs', kbId, 'all'],
    queryFn: () => knowledgeApi.listDocuments(kbId),
    enabled: Boolean(kbId),
    staleTime: 30_000,
  })
  const siblingDocs = kbDocsQ.data || []

  const handleOpenLinkedDoc = useCallback(
    (nextDocId: string, nextAnchor: string | null) => {
      if (nextDocId === activeDocId) {
        setActiveAnchor(nextAnchor)
        setNavSeq((s) => s + 1)
        setTab('preview')
        return
      }
      setNavHistory((prev) => [
        ...prev,
        { docId: activeDocId, anchor: activeAnchor, title: doc?.file_name || activeTitle },
      ])
      const targetMeta = siblingDocs.find((d) => d.id === nextDocId)
      setActiveDocId(nextDocId)
      setActiveAnchor(nextAnchor)
      setActiveTitle(targetMeta?.file_name)
      setNavSeq((s) => s + 1)
      setTab('preview')
      setPreviewMode('original')
      onActiveDocChange?.(nextDocId)
    },
    [activeDocId, activeAnchor, activeTitle, doc?.file_name, siblingDocs, onActiveDocChange],
  )

  const handleGoBack = useCallback(() => {
    setNavHistory((prev) => {
      if (!prev.length) return prev
      const last = prev[prev.length - 1]
      setActiveDocId(last.docId)
      setActiveAnchor(last.anchor)
      setActiveTitle(last.title)
      setNavSeq((s) => s + 1)
      setTab('preview')
      setPreviewMode('original')
      onActiveDocChange?.(last.docId)
      return prev.slice(0, -1)
    })
  }, [onActiveDocChange])

  const assets = detailQ.data?.assets || []
  const canEdit = detailQ.data?.effective_role === 'admin'
  const ext = (doc?.file_ext || '').toLowerCase()
  const fileUrl = doc ? kbFileUrl(doc.id) : ''
  const hasParsedMarkdown = (detailQ.data?.parsed_markdown_len ?? 0) > 0
  const currentPath = doc?.relative_path || doc?.file_name || ''
  const isInitialDoc = activeDocId === target.docId

  // 仅初始文档保留证据定位参数；跳转到关联文档后不再沿用原证据高亮
  const evCharStart = isInitialDoc ? target.charStart : null
  const evQuote = isInitialDoc ? target.quote : null
  const evHeadingPath = isInitialDoc ? target.headingPath : null
  const evClaimText = isInitialDoc ? target.claimText : null
  const evMessageHint = isInitialDoc ? target.messageHint : null
  const evChunkIndex = isInitialDoc ? target.chunkIndex : null
  const evPageNo = isInitialDoc ? target.pageNo : null
  const hasEvidenceLocator = Boolean(
    isInitialDoc && (evQuote || evHeadingPath || (evCharStart && evCharStart > 0) || evPageNo || evChunkIndex),
  )

  const renderOriginalPreview = () => {
    if (!doc) return null
    if (ext === 'pdf') {
      return (
        <Suspense fallback={<ViewerFallback label="正在加载 PDF 引擎…" />}>
          <PdfViewer
            key={doc.id}
            url={fileUrl}
            initialPage={evPageNo}
            navigationSeq={navSeq}
            fillHeight={isPanel}
          />
        </Suspense>
      )
    }
    if (ext === 'docx') {
      return (
        <Suspense fallback={<ViewerFallback label="正在加载 Word 引擎…" />}>
          <DocxViewer
            key={doc.id}
            docId={doc.id}
            url={fileUrl}
            fileSize={doc.file_size}
            quote={evQuote}
            headingPath={evHeadingPath}
            claimText={evClaimText}
            messageHint={evMessageHint}
            charStart={evCharStart}
            chunkIndex={evChunkIndex}
            navigationSeq={navSeq}
            fillHeight={isPanel}
          />
        </Suspense>
      )
    }
    if (SPREADSHEET_EXTS.has(ext)) {
      return (
        <Suspense fallback={<ViewerFallback label="正在加载表格预览器…" />}>
          <SpreadsheetViewer
            key={doc.id}
            docId={doc.id}
            quote={evQuote}
            navigationSeq={navSeq}
            fillHeight={isPanel}
          />
        </Suspense>
      )
    }
    if (PPT_EXTS.has(ext)) {
      return (
        <Suspense fallback={<ViewerFallback label="正在加载幻灯片预览器…" />}>
          <PptxViewer
            key={doc.id}
            docId={doc.id}
            url={fileUrl}
            fileName={doc.file_name}
            fileExt={ext}
            quote={evQuote}
            navigationSeq={navSeq}
            fillHeight={isPanel}
          />
        </Suspense>
      )
    }
    if (ext === 'epub') {
      return (
        <Suspense fallback={<ViewerFallback label="正在加载 EPUB 电子书…" />}>
          <EpubViewer key={doc.id} url={fileUrl} fillHeight={isPanel} />
        </Suspense>
      )
    }
    if (IMAGE_EXTS.has(ext) || doc.mime_type.startsWith('image/')) {
      return (
        <ImagePreviewViewer
          key={doc.id}
          url={fileUrl}
          fileName={doc.file_name}
          vlmCaption={assets[0]?.vlm_caption}
        />
      )
    }
    if (MEDIA_EXTS.has(ext) || doc.mime_type.startsWith('audio/') || doc.mime_type.startsWith('video/')) {
      return <MediaStreamViewer key={doc.id} url={fileUrl} fileName={doc.file_name} fileExt={ext} />
    }
    if (MARKDOWN_EXTS.has(ext)) {
      return hasParsedMarkdown ? (
        <SlicedMarkdownViewer
          key={`md:${doc.id}`}
          docId={doc.id}
          currentPath={currentPath}
          documents={siblingDocs}
          anchor={activeAnchor}
          charStart={evCharStart}
          quote={evQuote}
          headingPath={evHeadingPath}
          claimText={evClaimText}
          messageHint={evMessageHint}
          chunkIndex={evChunkIndex}
          navigationSeq={navSeq}
          fillHeight={isPanel}
          onOpenDocument={handleOpenLinkedDoc}
        />
      ) : (
        <SlicedTextViewer
          key={`txt:${doc.id}`}
          docId={doc.id}
          fileExt={ext}
          quote={evQuote}
          navigationSeq={navSeq}
          fillHeight={isPanel}
        />
      )
    }
    if (TEXT_EXTS.has(ext) || doc.mime_type.startsWith('text/')) {
      return (
        <SlicedTextViewer
          key={`txt:${doc.id}`}
          docId={doc.id}
          fileExt={ext}
          quote={evQuote}
          navigationSeq={navSeq}
          fillHeight={isPanel}
        />
      )
    }
    if (hasParsedMarkdown) {
      return (
        <SlicedMarkdownViewer
          key={`md:${doc.id}`}
          docId={doc.id}
          currentPath={currentPath}
          documents={siblingDocs}
          anchor={activeAnchor}
          charStart={evCharStart}
          quote={evQuote}
          headingPath={evHeadingPath}
          claimText={evClaimText}
          messageHint={evMessageHint}
          chunkIndex={evChunkIndex}
          navigationSeq={navSeq}
          fillHeight={isPanel}
          onOpenDocument={handleOpenLinkedDoc}
        />
      )
    }
    return (
      <div className="flex flex-col items-center justify-center gap-3 rounded-lg border bg-muted/25 py-14 text-center text-sm text-muted-foreground">
        <FileIcon fileName={doc.file_name} fileExt={ext} className="size-10" />
        <p>暂不支持在线渲染「.{ext || '未知'}」原始格式，您可以直接下载原文件查看。</p>
      </div>
    )
  }

  const headerTitle = (
    <div className="flex min-w-0 items-center gap-2">
      {navHistory.length > 0 && (
        <Button
          type="button"
          size="xs"
          variant="outline"
          onClick={handleGoBack}
          data-testid="viewer-nav-back"
          title={`返回 ${navHistory[navHistory.length - 1].title || '上一文档'}`}
        >
          <ArrowLeft className="size-3.5" /> 返回
        </Button>
      )}
      <FileIcon
        fileName={doc?.file_name || activeTitle}
        fileExt={doc?.file_ext}
        className="size-4.5 shrink-0"
      />
      <span className="truncate font-semibold">{doc?.file_name || activeTitle || '文档预览'}</span>
      {activeAnchor && (
        <Badge variant="outline" className="max-w-36 shrink-0 truncate font-mono text-[10px]">
          #{activeAnchor}
        </Badge>
      )}
    </div>
  )

  const headerSubtitle = (
    <span className="truncate text-xs text-muted-foreground">
      {detailQ.data?.kb_name ? `${detailQ.data.kb_name} / ` : ''}
      {doc?.relative_path || ''}
      {doc ? ` · ${formatFileSize(doc.file_size)} · ${doc.chunk_count} 分块` : ''}
    </span>
  )

  const bodySection =
    detailQ.isPending || (doc && doc.id !== activeDocId) ? (
      <ViewerFallback label="加载文档详情…" />
    ) : detailQ.isError ? (
    <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
      {(detailQ.error as Error).message}
    </div>
  ) : (
    <Tabs
      value={tab}
      onValueChange={(v) => setTab(v as 'preview' | 'chunks' | 'assets')}
      className="flex min-h-0 flex-1 flex-col overflow-hidden"
    >
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b pb-2">
        <TabsList>
          <TabsTrigger value="preview" className="gap-1.5 text-xs" data-testid="viewer-tab-preview">
            <FileText className="size-3.5" /> 正文预览
          </TabsTrigger>
          <TabsTrigger value="chunks" className="gap-1.5 text-xs" data-testid="viewer-tab-chunks">
            <Layers className="size-3.5" /> 分块与修订 ({doc?.chunk_count ?? 0})
          </TabsTrigger>
          {assets.length > 0 && (
            <TabsTrigger value="assets" className="gap-1.5 text-xs">
              <ImageIcon className="size-3.5" /> 提取图片 ({assets.length})
            </TabsTrigger>
          )}
        </TabsList>

        {tab === 'preview' && !MARKDOWN_EXTS.has(ext) && hasParsedMarkdown && (
          <div className="flex items-center gap-1 rounded-lg border p-0.5 text-xs">
            <button
              type="button"
              className={cn(
                'rounded-md px-2 py-1 transition-colors',
                previewMode === 'original'
                  ? 'bg-primary text-primary-foreground'
                  : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setPreviewMode('original')}
            >
              原格式渲染
            </button>
            <button
              type="button"
              className={cn(
                'rounded-md px-2 py-1 transition-colors',
                previewMode === 'markdown'
                  ? 'bg-primary text-primary-foreground'
                  : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setPreviewMode('markdown')}
            >
              解析后 Markdown
            </button>
          </div>
        )}
      </div>

      {/* 证据正文定位提示条 */}
      {tab === 'preview' && hasEvidenceLocator && (
        <div
          data-testid="evidence-locator-banner"
          className="mt-2 flex shrink-0 flex-wrap items-center gap-1.5 rounded-lg border border-amber-500/30 bg-amber-500/8 px-3 py-1.5 text-xs text-amber-900 dark:text-amber-200"
        >
          <Crosshair className="size-3.5 shrink-0" />
          <span className="font-medium">已定位正文</span>
          {evHeadingPath && (
            <span className="min-w-0 truncate opacity-90" title={evHeadingPath}>
              · {evHeadingPath}
            </span>
          )}
          {evPageNo && <Badge variant="outline" className="h-4 px-1.5 font-mono text-[10px]">第 {evPageNo} 页</Badge>}
          {evChunkIndex && (
            <span className="ml-auto shrink-0 font-mono text-[11px] opacity-80">
              引用分块 #{evChunkIndex}
            </span>
          )}
        </div>
      )}

      <TabsContent
        value="preview"
        className={cn(
          'mt-2.5 flex min-h-0 flex-1 flex-col',
          isPanel ? 'overflow-hidden' : 'overflow-auto',
        )}
      >
        {doc?.summary && !isPanel && (
          <div className="mb-3 shrink-0 rounded-lg border bg-muted/30 px-3.5 py-2.5 text-xs">
            <span className="font-medium text-foreground">文档摘要：</span>
            <span className="text-muted-foreground">{doc.summary}</span>
          </div>
        )}
        {previewMode === 'markdown' ? (
          <SlicedMarkdownViewer
            key={`parsed-md:${doc!.id}`}
            docId={doc!.id}
            currentPath={currentPath}
            documents={siblingDocs}
            anchor={activeAnchor}
            charStart={evCharStart}
            quote={evQuote}
            headingPath={evHeadingPath}
            claimText={evClaimText}
            messageHint={evMessageHint}
            chunkIndex={evChunkIndex}
            navigationSeq={navSeq}
            fillHeight={isPanel}
            onOpenDocument={handleOpenLinkedDoc}
          />
        ) : (
          renderOriginalPreview()
        )}
      </TabsContent>

      <TabsContent value="chunks" className="mt-2.5 flex min-h-0 flex-1 flex-col overflow-hidden">
        {tab === 'chunks' && doc && (
          <Suspense fallback={<ViewerFallback label="加载分块列表…" />}>
            <ChunksPanel
              key={doc.id}
              docId={doc.id}
              canEdit={canEdit}
              highlightChunkIndex={evChunkIndex}
              currentPath={currentPath}
              documents={siblingDocs}
              onOpenDocument={handleOpenLinkedDoc}
            />
          </Suspense>
        )}
      </TabsContent>

      {assets.length > 0 && (
        <TabsContent value="assets" className="mt-2.5 min-h-0 flex-1 overflow-auto">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {assets.map((a) => (
              <div key={a.id} className="overflow-hidden rounded-xl border bg-card p-3">
                <div className="mb-2 flex items-center justify-between text-xs">
                  <Badge variant="secondary" className="font-mono text-[10px]">
                    图片 #{a.asset_index}
                  </Badge>
                  <span className="font-mono text-[11px] text-muted-foreground">
                    {a.width > 0 ? `${a.width}×${a.height}` : a.mime_type}
                  </span>
                </div>
                <img
                  src={kbAssetUrl(doc!.id, a.asset_index)}
                  alt={a.origin_part || `图片 #${a.asset_index}`}
                  loading="lazy"
                  decoding="async"
                  className="mb-2 max-h-56 w-full rounded-lg border bg-muted/20 object-contain"
                />
                {a.vlm_caption ? (
                  <p className="text-xs leading-relaxed text-muted-foreground">{a.vlm_caption}</p>
                ) : (
                  <p className="text-[11px] text-muted-foreground/70">未生成 VLM 图片描述</p>
                )}
              </div>
            ))}
          </div>
        </TabsContent>
      )}
    </Tabs>
  )

  if (isPanel) {
    return (
      <aside
        aria-label="证据与文档预览"
        data-testid="workspace-evidence-preview"
        className={cn(
          'flex h-full min-h-0 min-w-0 flex-col bg-background',
          !hideBorder && 'border-l',
        )}
      >
        <div className="flex shrink-0 items-center justify-between gap-2 border-b px-3.5 py-2.5">
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <div className="text-sm">{headerTitle}</div>
            {headerSubtitle}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {headerExtra}
            {doc && (
              <a
                href={fileUrl}
                download={doc.file_name}
                title="下载原文件"
                aria-label="下载原文件"
                className="inline-flex size-7 items-center justify-center rounded-md border text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              >
                <Download className="size-3.5" />
              </a>
            )}
            {!hideClose && (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label="关闭文档预览"
                title="关闭右侧预览"
                data-testid="close-evidence-preview"
                onClick={onClose}
              >
                <X className="size-4" />
              </Button>
            )}
          </div>
        </div>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3">{bodySection}</div>
      </aside>
    )
  }

  return (
    <>
      <DialogHeader className="shrink-0">
        <div className="flex flex-wrap items-center justify-between gap-2 pr-8">
          <div className="min-w-0">
            <DialogTitle className="truncate text-base">{headerTitle}</DialogTitle>
            <DialogDescription className="mt-0.5 truncate text-xs">{headerSubtitle}</DialogDescription>
          </div>
          {doc && (
            <a
              href={fileUrl}
              download={doc.file_name}
              className="inline-flex h-7 items-center gap-1 rounded-md border px-2.5 text-xs font-medium hover:bg-muted"
            >
              <Download className="size-3.5" />
              下载原文件
            </a>
          )}
        </div>
      </DialogHeader>
      {bodySection}
    </>
  )
}

/** 弹窗式文档预览（用于 `/knowledge` 页面及伴随小窗模式）。 */
export function DocumentViewerDialog({
  target,
  onClose,
}: {
  target: DocumentViewerTarget | null
  onClose: () => void
}) {
  return (
    <Dialog open={Boolean(target)} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="flex max-h-[90vh] max-w-5xl flex-col overflow-hidden sm:max-w-5xl"
        data-testid="kb-document-viewer-dialog"
      >
        {target && <DocumentViewerCore target={target} mode="dialog" onClose={onClose} />}
      </DialogContent>
    </Dialog>
  )
}

/** 右侧分栏式证据与文档预览面板（对齐老版 TestX，用于 `/agent` 全屏对话右侧与 `/knowledge` 内联文档工作台）。 */
export function DocumentSidePane({
  target,
  onClose,
  onActiveDocChange,
  headerExtra,
  hideBorder,
  hideClose,
}: {
  target: DocumentViewerTarget
  onClose: () => void
  onActiveDocChange?: (docId: string) => void
  headerExtra?: ReactNode
  hideBorder?: boolean
  hideClose?: boolean
}) {
  return (
    <DocumentViewerCore
      target={target}
      mode="panel"
      onClose={onClose}
      onActiveDocChange={onActiveDocChange}
      headerExtra={headerExtra}
      hideBorder={hideBorder}
      hideClose={hideClose}
    />
  )
}
