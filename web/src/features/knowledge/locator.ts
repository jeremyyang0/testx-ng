/** 去掉空白和 Markdown 语法符号，用于在渲染后的正文中模糊比对引用文本。 */
export function normalizeText(text: string): string {
  return text.replace(/[\s|#*`>_-]+/g, '').toLowerCase()
}

/** 计算 text 对 probe 的二元组重合率（0..1）；完整包含返回 1。 */
function bigramOverlap(text: string, probe: string): number {
  const a = normalizeText(text)
  const b = normalizeText(probe)
  if (!a || !b) return 0
  if (a.includes(b)) return 1
  if (b.length < 2) return 0
  const grams = new Set<string>()
  for (let i = 0; i < b.length - 1; i += 1) {
    grams.add(b.slice(i, i + 2))
  }
  if (!grams.size) return 0
  let hit = 0
  for (const g of grams) {
    if (a.includes(g)) hit += 1
  }
  return hit / grams.size
}

/** 从分块片段中提取最有辨识度的定位引用行（跳过过短标题/分隔线）。 */
export function extractQuoteProbes(snippet?: string | null, headingPath?: string | null): string[] {
  const probes: string[] = []
  const raw = (snippet || '').trim()
  if (raw) {
    const lines = raw
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => normalizeText(l).length >= 6)
    // 优先正文行（非 `#` 标题行），其次任意有效行
    const bodyLine = lines.find((l) => !l.startsWith('#'))
    if (bodyLine) probes.push(bodyLine.slice(0, 120))
    if (lines[0] && lines[0] !== bodyLine) probes.push(lines[0].slice(0, 120))
    if (!probes.length) probes.push(raw.slice(0, 120))
  }
  const lastHeading = (headingPath || '')
    .split('>')
    .map((s) => s.trim())
    .filter(Boolean)
    .pop()
  if (lastHeading && normalizeText(lastHeading).length >= 2) {
    probes.push(lastHeading)
  }
  return probes
}

/**
 * 在一组渲染后的 DOM 元素（Markdown 块、DOCX 段落、幻灯片等）中按 quote 查找最匹配节点：
 * 先匹配完整规范化子串，再按最高二元组重合度（>= 0.45）回退。
 */
export function findByQuote<T extends { textContent: string | null }>(
  elements: readonly T[],
  quote: string,
): T | null {
  const target = normalizeText(quote)
  if (!target) return null
  let best: T | null = null
  let bestScore = 0
  for (const el of elements) {
    const text = normalizeText(el.textContent || '')
    if (!text) continue
    if (text.includes(target)) return el
    const score = bigramOverlap(text, quote)
    if (score > bestScore) {
      best = el
      bestScore = score
    }
  }
  return bestScore >= 0.45 ? best : null
}

/** 在纯文本中查找 quote 的起止下标（忽略空白差异）。 */
export function findQuoteRange(text: string, quote: string): { start: number; end: number } | null {
  const target = quote.replace(/\s+/g, '')
  if (!target) return null
  const indexes: number[] = []
  let compact = ''
  for (let i = 0; i < text.length; i += 1) {
    if (/\s/.test(text[i])) continue
    indexes.push(i)
    compact += text[i]
  }
  const at = compact.indexOf(target)
  if (at < 0) return null
  return { start: indexes[at], end: indexes[at + target.length - 1] + 1 }
}

/** 在 Markdown 正文 DOM 中定位证据块：先依次尝试 quote 探针，再回退标题路径末级标题。 */
export function findEvidenceBlockInDom(
  root: ParentNode,
  snippet?: string | null,
  headingPath?: string | null,
): HTMLElement | null {
  const blocks = Array.from(
    root.querySelectorAll<HTMLElement>('p, h1, h2, h3, h4, h5, h6, li, pre, td, th, blockquote'),
  )
  if (!blocks.length) return null
  const probes = extractQuoteProbes(snippet, headingPath)
  for (const probe of probes) {
    const hit = findByQuote(blocks, probe)
    if (hit) return hit
  }
  return null
}

export const EVIDENCE_HIGHLIGHT_CLASSES = [
  'kb-evidence-hit',
  'rounded',
  'bg-amber-200/65',
  'ring-2',
  'ring-amber-400/80',
  'dark:bg-amber-800/40',
  'dark:ring-amber-500/70',
]

export function applyEvidenceHighlight(root: ParentNode, target: HTMLElement | null) {
  root.querySelectorAll<HTMLElement>('.kb-evidence-hit').forEach((el) => {
    el.classList.remove(...EVIDENCE_HIGHLIGHT_CLASSES)
  })
  if (!target) return
  target.classList.add(...EVIDENCE_HIGHLIGHT_CLASSES)
  target.scrollIntoView({ behavior: 'smooth', block: 'center' })
}
