import { memo, useEffect, useMemo, useState, type ReactNode } from 'react'
import ReactMarkdown, { defaultUrlTransform, type Components, type UrlTransform } from 'react-markdown'
import rehypeRaw from 'rehype-raw'
import rehypeSanitize, { defaultSchema } from 'rehype-sanitize'
import remarkGfm from 'remark-gfm'
import type { Pluggable } from 'unified'
import { ZoomIn } from 'lucide-react'
import { ImageLightboxDialog } from '@/shared/image-lightbox'
import { kbAssetUrl, kbFileUrl } from '../api'
import {
  decodeDocumentAnchor,
  isExternalDocumentHref,
  isRelativeDocumentHref,
  resolveDocumentLink,
  resolveImageLink,
  type DocumentPathRef,
} from '../links'

const KB_ASSET_RE = /^kb-asset:\/\/(\d+)$/

const MARKDOWN_SANITIZE_SCHEMA = {
  // 对齐老版 TestX：开放安全文档排版标签与锚点 id/name，禁止脚本、事件、样式、表单和 iframe
  tagNames: [
    'a', 'blockquote', 'br', 'code', 'del', 'div', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6',
    'hr', 'img', 'li', 'mark', 'ol', 'p', 'pre', 'span', 'strong', 'sub', 'sup', 'table', 'tbody',
    'td', 'tfoot', 'th', 'thead', 'tr', 'ul',
  ],
  attributes: {
    a: ['href', 'id', 'name', 'title', 'target', 'rel'],
    div: ['id'],
    img: ['src', 'alt', 'title', 'width', 'height'],
    li: ['id'],
    ol: ['id'],
    p: ['id'],
    span: ['id'],
    table: ['id'],
    tbody: ['id'],
    td: ['id', 'colSpan', 'rowSpan', 'align'],
    tfoot: ['id'],
    th: ['id', 'colSpan', 'rowSpan', 'align'],
    thead: ['id'],
    tr: ['id'],
    ul: ['id'],
    code: ['className'],
    h1: ['id'],
    h2: ['id'],
    h3: ['id'],
    h4: ['id'],
    h5: ['id'],
    h6: ['id'],
  },
  protocols: {
    ...defaultSchema.protocols,
    src: [...(defaultSchema.protocols?.src ?? ['http', 'https']), 'kb-asset'],
  },
}

const REMARK_PLUGINS: Pluggable[] = [remarkGfm]
const REHYPE_PLUGINS: Pluggable[] = [rehypeRaw, [rehypeSanitize, MARKDOWN_SANITIZE_SCHEMA]]

const documentUrlTransform: UrlTransform = (url, key, node) => {
  if (key === 'src' && node.tagName === 'img' && KB_ASSET_RE.test(url)) return url
  return defaultUrlTransform(url)
}

/**
 * 清理 Pandoc 转换 Word/HTML 文档时附在图片后的 `{width="..." height="..."}` 属性尾巴
 * （避开围栏代码块，避免标准 Markdown 渲染器把属性当成乱码正文打印在图片旁边）。
 */
function stripPandocImageAttrs(markdown: string): string {
  if (!markdown.includes('{')) return markdown
  const lines = markdown.split('\n')
  let inFence = false
  let fenceChar = ''
  const out = lines.map((line) => {
    const trimmed = line.trimStart()
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      const ch = trimmed[0]
      if (!inFence) {
        inFence = true
        fenceChar = ch
      } else if (ch === fenceChar) {
        inFence = false
      }
      return line
    }
    if (inFence) return line
    return line.replace(/(!\[[^\]]*\]\([^)]+\))\{[^}\n]*(?:width|height)[^}\n]*\}/gi, '$1')
  })
  return out.join('\n')
}

interface LightboxImage {
  url: string
  title: string
  subtitle?: string
}

function SafeKnowledgeImage({
  src,
  alt,
  docId,
  currentPath,
  documents,
  onZoom,
}: {
  src: string
  alt?: string
  docId: string
  currentPath: string
  documents: readonly DocumentPathRef[]
  onZoom?: (img: LightboxImage) => void
}) {
  const raw = (src || '').trim()
  const assetMatch = KB_ASSET_RE.exec(raw)
  const resolved = !assetMatch && !/^(?:https?:\/\/|\/\/)/i.test(raw)
    ? resolveImageLink(currentPath, raw, documents)
    : null
  const resolvedId = resolved?.doc.id ?? ''

  const [broken, setBroken] = useState(false)
  useEffect(() => {
    setBroken(false)
  }, [raw, resolvedId])

  const renderClickableImage = (
    url: string,
    label: string,
    sourceKind: 'asset' | 'external' | 'same-kb',
    subtitle?: string,
    noReferrer = false,
  ) => (
    <span className="group relative my-2 inline-flex max-w-full align-middle">
      <img
        src={url}
        alt={label}
        loading="lazy"
        decoding="async"
        referrerPolicy={noReferrer ? 'no-referrer' : undefined}
        data-testid="kb-md-inline-image"
        data-image-source={sourceKind}
        data-doc-id={sourceKind === 'same-kb' ? resolvedId : undefined}
        onError={() => setBroken(true)}
        onClick={() => onZoom?.({ url, title: label || '图片预览', subtitle })}
        className="max-h-96 max-w-full cursor-zoom-in rounded-lg border bg-muted/15 object-contain transition-shadow hover:shadow-md"
      />
      <button
        type="button"
        aria-label={`放大查看 ${label || '图片'}`}
        title="点击放大查看"
        onClick={() => onZoom?.({ url, title: label || '图片预览', subtitle })}
        className="pointer-events-none absolute top-2 right-2 inline-flex items-center gap-1 rounded-md bg-background/85 px-1.5 py-0.5 text-[11px] text-foreground opacity-0 shadow-sm ring-1 ring-border backdrop-blur-xs transition-opacity group-hover:pointer-events-auto group-hover:opacity-100"
      >
        <ZoomIn className="size-3" /> 放大
      </button>
    </span>
  )

  // 1. 文档解析出的内嵌图片资产 kb-asset://N
  if (assetMatch) {
    const idx = Number(assetMatch[1])
    if (!Number.isFinite(idx) || broken) {
      return (
        <span className="inline-block rounded border bg-muted/40 px-2 py-0.5 text-xs text-muted-foreground">
          图片加载失败
        </span>
      )
    }
    return renderClickableImage(kbAssetUrl(docId, idx), alt || `文档图片 #${idx}`, 'asset')
  }

  // 2. 外部 URL 图片（不携带平台鉴权信息与 Referrer）
  if (/^(?:https?:\/\/|\/\/)/i.test(raw)) {
    if (broken) {
      return (
        <span className="inline-block rounded border bg-muted/40 px-2 py-0.5 text-xs text-muted-foreground">
          外链图片不可用
        </span>
      )
    }
    return renderClickableImage(raw, alt || raw, 'external', raw, true)
  }

  // 3. 同知识库相对路径图片（如 ./media/arch.png、../graphics/flow.png）→ 解析为同库文件鉴权地址
  if (resolved && !broken) {
    return renderClickableImage(
      kbFileUrl(resolved.doc.id),
      alt || resolved.doc.file_name,
      'same-kb',
      resolved.doc.relative_path || resolved.doc.file_name,
    )
  }

  return (
    <span
      role="img"
      aria-label={alt || raw || '图片'}
      className="inline-block rounded border bg-muted/40 px-2 py-0.5 text-xs text-muted-foreground"
    >
      图片未上传{raw ? `：${raw}` : ''}
    </span>
  )
}

export interface KnowledgeMarkdownProps {
  content: string
  docId: string
  currentPath?: string
  documents?: readonly DocumentPathRef[]
  onLocateAnchor?: (anchor: string) => void
  onOpenDocument?: (docId: string, anchor: string | null) => void
  onLinkNotice?: (message: string | null) => void
}

/**
 * 知识库安全 Markdown 渲染器（原文与分块共用，对齐老版 TestX）：
 * - 支持安全 HTML 锚点（`<a id="...">` / `<a name="...">` / `user-content-`）；
 * - 支持文档内 `#anchor` 平滑定位与大文件远端锚点跳页；
 * - 支持同库相对链接跨文档跳转（含 `.html -> .md`、`path_aliases` 与复合锚点）；
 * - 支持 `kb-asset://N` 内嵌图片与同库相对路径图片鉴权加载、点击放大灯箱预览，并清理 Pandoc 属性尾巴。
 */
export const KnowledgeMarkdown = memo(function KnowledgeMarkdown({
  content,
  docId,
  currentPath = '',
  documents = [],
  onLocateAnchor,
  onOpenDocument,
  onLinkNotice,
}: KnowledgeMarkdownProps) {
  const [zoomImage, setZoomImage] = useState<LightboxImage | null>(null)
  const preparedContent = useMemo(() => stripPandocImageAttrs(content), [content])

  const components = useMemo<Components>(
    () => ({
      a: ({ href, id, title, children }) => {
        const rawHref = (href || '').trim()
        // 纯 HTML 锚点标签 `<a id="sec-1"></a>`（无 href）直接保留 DOM 锚点
        if (!rawHref) {
          return (
            <a id={id} title={title}>
              {children}
            </a>
          )
        }
        return (
          <a
            id={id}
            href={rawHref}
            title={title}
            className="cursor-pointer text-primary underline underline-offset-2 hover:text-primary/80"
            onClick={(e) => {
              e.preventDefault()
              onLinkNotice?.(null)

              // 1. 文档内锚点 `#section`
              if (rawHref.startsWith('#')) {
                const decoded = decodeDocumentAnchor(rawHref.slice(1))
                if (decoded) onLocateAnchor?.(decoded)
                return
              }

              // 2. 外部链接（安全新标签页打开）
              if (isExternalDocumentHref(rawHref)) {
                window.open(rawHref, '_blank', 'noopener,noreferrer')
                return
              }

              // 3. 同库相对链接（含 path_aliases 与 .html -> .md 兼容）
              const resolved = resolveDocumentLink(currentPath, rawHref, documents)
              if (resolved) {
                if (resolved.doc.id === docId) {
                  if (resolved.anchor) onLocateAnchor?.(resolved.anchor)
                } else if (onOpenDocument) {
                  onOpenDocument(resolved.doc.id, resolved.anchor)
                } else {
                  onLinkNotice?.(`已找到目标文档「${resolved.doc.file_name}」，当前视图不支持直接切换`)
                }
                return
              }

              if (isRelativeDocumentHref(rawHref)) {
                onLinkNotice?.(`链接目标不在当前知识库：${rawHref}`)
              }
            }}
          >
            {children}
          </a>
        )
      },
      img: ({ src, alt }) => (
        <SafeKnowledgeImage
          src={src || ''}
          alt={alt}
          docId={docId}
          currentPath={currentPath}
          documents={documents}
          onZoom={setZoomImage}
        />
      ),
      table: ({ children, id }) => (
        <div className="my-2 overflow-x-auto">
          <table id={id} className="w-full border-collapse text-xs">
            {children}
          </table>
        </div>
      ),
      th: ({ children, id }) => (
        <th id={id} className="border bg-muted/60 px-2 py-1 text-left font-medium">
          {children}
        </th>
      ),
      td: ({ children, id }) => (
        <td id={id} className="border px-2 py-1 align-top">
          {children}
        </td>
      ),
      pre: ({ children, id }) => (
        <pre
          id={id}
          className="my-3 overflow-x-auto rounded-lg border border-border/70 bg-muted/55 px-3.5 py-3 font-mono text-[12.5px] font-normal leading-[1.6]"
        >
          {children}
        </pre>
      ),
      code: ({ children, className, id }) => (
        <code id={id} className={className}>
          {children}
        </code>
      ),
    }),
    [docId, currentPath, documents, onLocateAnchor, onOpenDocument, onLinkNotice],
  )

  return (
    <>
      <ReactMarkdown
        remarkPlugins={REMARK_PLUGINS}
        rehypePlugins={REHYPE_PLUGINS}
        urlTransform={documentUrlTransform}
        components={components}
      >
        {preparedContent}
      </ReactMarkdown>

      <ImageLightboxDialog
        open={Boolean(zoomImage)}
        src={zoomImage?.url ?? ''}
        title={zoomImage?.title}
        subtitle={zoomImage?.subtitle || '同知识库图片原图预览'}
        downloadName={zoomImage?.title}
        testId="kb-md-image-lightbox"
        onOpenChange={(open) => !open && setZoomImage(null)}
      />
    </>
  )
}) as (props: KnowledgeMarkdownProps) => ReactNode
