import { useEffect, useRef, useState } from 'react'
import { LoaderCircle } from 'lucide-react'
import { cn } from '@/lib/utils'

interface EpubChapter {
  index: number
  html: string
}

interface EpubLoaded {
  chapters: EpubChapter[]
  imageUrls: string[]
}

const CHAPTERS_BATCH = 6
const ALLOWED_TAGS = new Set([
  'a', 'article', 'blockquote', 'br', 'caption', 'code', 'dd', 'div', 'dl', 'dt', 'em',
  'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'img', 'li', 'ol', 'p', 'pre', 'section',
  'small', 'span', 'strong', 'sub', 'sup', 'table', 'tbody', 'td', 'tfoot', 'th', 'thead',
  'tr', 'ul',
])

function zipPath(base: string, href: string): string {
  let decoded = href.split('#', 1)[0].split('?', 1)[0]
  try {
    decoded = decodeURIComponent(decoded)
  } catch {
    // ignore malformed encoding
  }
  if (decoded.startsWith('/')) decoded = decoded.slice(1)
  const parts = base.replaceAll('\\', '/').split('/').slice(0, -1)
  for (const part of decoded.replaceAll('\\', '/').split('/')) {
    if (!part || part === '.') continue
    if (part === '..') parts.pop()
    else parts.push(part)
  }
  return parts.join('/')
}

function localName(el: Element): string {
  return el.localName || el.tagName.toLowerCase()
}

function findByLocalName(root: Document | Element, name: string): Element[] {
  return Array.from(root.getElementsByTagName('*')).filter((el) => localName(el) === name)
}

async function parseEpub(data: ArrayBuffer): Promise<EpubLoaded> {
  const { default: JSZip } = await import('jszip')
  const zip = await JSZip.loadAsync(data)
  const container = await zip.file('META-INF/container.xml')?.async('string')
  if (!container) throw new Error('EPUB 缺少 META-INF/container.xml')
  const parser = new DOMParser()
  const rootfile = findByLocalName(parser.parseFromString(container, 'application/xml'), 'rootfile')[0]
    ?.getAttribute('full-path')
    ?.replaceAll('\\', '/')
  if (!rootfile) throw new Error('EPUB 缺少 package 文档')
  const opfText = await zip.file(rootfile)?.async('string')
  if (!opfText) throw new Error('EPUB package 文档不存在')
  const opf = parser.parseFromString(opfText, 'application/xml')
  const manifest = new Map<string, string>()
  for (const item of findByLocalName(opf, 'item')) {
    const id = item.getAttribute('id')
    const href = item.getAttribute('href')
    if (id && href) manifest.set(id, zipPath(rootfile, href))
  }
  const spine = findByLocalName(opf, 'itemref')
    .map((item) => manifest.get(item.getAttribute('idref') || ''))
    .filter((v): v is string => Boolean(v))

  const imageUrls: string[] = []
  const imageCache = new Map<string, string>()
  const resolveImg = async (path: string) => {
    const cached = imageCache.get(path)
    if (cached) return cached
    const entry = zip.file(path)
    if (!entry) return ''
    const ext = path.split('.').pop()?.toLowerCase() || ''
    const mime: Record<string, string> = {
      bmp: 'image/bmp',
      gif: 'image/gif',
      jpeg: 'image/jpeg',
      jpg: 'image/jpeg',
      png: 'image/png',
      svg: 'image/svg+xml',
      webp: 'image/webp',
    }
    const blobUrl = URL.createObjectURL(
      new Blob([await entry.async('arraybuffer')], { type: mime[ext] || 'application/octet-stream' }),
    )
    imageUrls.push(blobUrl)
    imageCache.set(path, blobUrl)
    return blobUrl
  }

  const chapters: EpubChapter[] = []
  for (let i = 0; i < spine.length; i += 1) {
    const path = spine[i]
    const raw = await zip.file(path)?.async('string')
    if (!raw) continue
    const parsed = parser.parseFromString(raw, 'application/xhtml+xml')
    const body = parsed.getElementsByTagName('body')[0] || parsed.documentElement
    for (const el of Array.from(body.querySelectorAll('*'))) {
      const tag = localName(el)
      if (!ALLOWED_TAGS.has(tag)) {
        el.remove()
        continue
      }
      for (const attr of Array.from(el.attributes)) {
        const name = attr.name.toLowerCase()
        if (name.startsWith('on') || !['alt', 'class', 'height', 'href', 'id', 'src', 'title', 'width'].includes(name)) {
          el.removeAttribute(attr.name)
        }
      }
      if (tag === 'img') {
        const src = el.getAttribute('src') || ''
        const resolved = src && !/^(?:data:|https?:|\/\/)/i.test(src) ? await resolveImg(zipPath(path, src)) : ''
        if (resolved) el.setAttribute('src', resolved)
        else el.remove()
      } else if (tag === 'a') {
        const href = el.getAttribute('href') || ''
        if (href && !/^(?:https?:|mailto:|#)/i.test(href)) el.removeAttribute('href')
      }
    }
    chapters.push({ index: i + 1, html: body.innerHTML })
  }
  return { chapters, imageUrls }
}

/** 安全 EPUB 预览器：严格清洗标签属性并按批次增量挂载章节，大电子书同样零卡顿。 */
export default function EpubViewer({
  url,
  fillHeight = false,
}: {
  url: string
  fillHeight?: boolean
}) {
  const [loaded, setLoaded] = useState<EpubLoaded | null>(null)
  const [visibleCount, setVisibleCount] = useState(CHAPTERS_BATCH)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const sentinelRef = useRef<HTMLDivElement | null>(null)

  const hasMoreChapters = Boolean(loaded && visibleCount < loaded.chapters.length)

  useEffect(() => {
    const root = scrollRef.current
    const sentinel = sentinelRef.current
    if (!root || !sentinel || !hasMoreChapters || !loaded) return
    if (typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisibleCount((n) => Math.min(loaded.chapters.length, n + CHAPTERS_BATCH))
        }
      },
      { root, rootMargin: '0px 0px 400px 0px' },
    )
    observer.observe(sentinel)
    return () => observer.disconnect()
  }, [hasMoreChapters, loaded, visibleCount])

  useEffect(() => {
    let cancelled = false
    let urlsToRevoke: string[] = []
    const controller = new AbortController()
    setLoading(true)
    setError(null)
    setLoaded(null)
    setVisibleCount(CHAPTERS_BATCH)

    ;(async () => {
      try {
        const resp = await fetch(url, { signal: controller.signal })
        if (!resp.ok) throw new Error(`下载 EPUB 失败 (${resp.status})`)
        const buf = await resp.arrayBuffer()
        if (cancelled) return
        const result = await parseEpub(buf)
        if (cancelled) {
          result.imageUrls.forEach((u) => URL.revokeObjectURL(u))
          return
        }
        urlsToRevoke = result.imageUrls
        setLoaded(result)
      } catch (e) {
        if (!cancelled && (e as Error).name !== 'AbortError') {
          setError((e as Error).message || '加载 EPUB 失败')
        }
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()

    return () => {
      cancelled = true
      controller.abort()
      urlsToRevoke.forEach((u) => URL.revokeObjectURL(u))
    }
  }, [url])

  if (loading) {
    return (
      <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在加载 EPUB 电子书…
      </div>
    )
  }
  if (error) {
    return (
      <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
        {error}
      </div>
    )
  }
  if (!loaded || !loaded.chapters.length) {
    return <p className="py-12 text-center text-sm text-muted-foreground">未提取到可显示的电子书章节。</p>
  }

  const visibleChapters = loaded.chapters.slice(0, visibleCount)

  return (
    <div
      ref={scrollRef}
      className={cn(
        'overflow-auto rounded-lg border bg-card p-6',
        fillHeight ? 'min-h-0 flex-1' : 'max-h-[64vh]',
      )}
      data-testid="epub-viewer"
    >
      <article className="ws-prose mx-auto max-w-3xl space-y-6 text-sm leading-7 [&_img]:mx-auto [&_img]:max-h-96 [&_img]:rounded">
        {visibleChapters.map((ch) => (
          <section
            key={ch.index}
            className="border-b pb-6 last:border-b-0"
            dangerouslySetInnerHTML={{ __html: ch.html }}
          />
        ))}
      </article>
      {visibleCount < loaded.chapters.length && (
        <div
          ref={sentinelRef}
          className="mt-4 flex items-center justify-center py-2 text-xs text-muted-foreground"
        >
          向下滚动自动加载更多章节（已显示 {visibleCount} / {loaded.chapters.length} 章）
        </div>
      )}
    </div>
  )
}
