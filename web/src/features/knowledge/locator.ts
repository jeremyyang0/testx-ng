const STOP_TERMS = new Set([
  'the', 'and', 'for', 'with', 'from', 'that', 'this', 'are', 'was', 'were', 'has', 'have',
  'had', 'not', 'but', 'you', 'your', 'can', 'will', 'into', 'also', 'when', 'where', 'which',
  'what', 'who', 'how', 'use', 'used', 'using', 'see', 'all', 'any', 'more', 'other', 'such',
  'than', 'then', 'its', 'one', 'two', 'may', 'must', 'click', 'select', 'open', 'set', 'add',
  'file', 'tab', 'list', 'name', 'info', 'item', 'true', 'false', 'null', 'none', 'json',
  'http', 'https', 'html', 'pdf', 'docx', 'pptx', 'xlsx', 'md', 'txt', 'png', 'jpg', 'jpeg',
  'output', 'width', 'height', 'anchor', 'bookmark', 'media', 'image',
])

const BLOCK_SELECTOR = 'p, h1, h2, h3, h4, h5, h6, li, pre, td, th, blockquote'

/** 剥离 Pandoc 锚点、图片语法、宽高属性、链接地址、ASCII 表格边框与常见 Markdown 符号。 */
export function stripMarkdownNoise(raw: string): string {
  if (!raw) return ''
  return raw
    // 剥离 Pandoc 多行/单行图片及其宽高属性
    .replace(/!\[[^\]]*\]\([^)]*\)\{[^}]*(?:width|height)[^}]*\}/gi, ' ')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\{[^}]*(?:width|height)\s*=[^}]*\}/gi, ' ')
    // 剥离 Pandoc 锚点 `[]{#bookmark136 .anchor}`
    .replace(/\[\]\{[^}]*\}/g, ' ')
    // 保留 Markdown 链接文字，去掉 URL 目标
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    // 剥离裸 URL / Windows 文件路径片段
    .replace(/\bfile:\/\/\/\S+/gi, ' ')
    .replace(/\bhttps?:\/\/\S+/gi, ' ')
    .replace(/[A-Za-z]:\\[^\s)]+/g, ' ')
    .replace(/(?:[^\s()]*\\){2,}[^\s()]*/g, ' ')
    // 剥离 ASCII 网格表格边框（+----+----+ / |----|）
    .replace(/^\s*[+|:-]{3,}\s*$/gm, ' ')
    .replace(/\+-{2,}\+/g, ' ')
    .replace(/\\([.*_#`>|[\]-])/g, '$1')
    .replace(/^[>\s]+/gm, ' ')
    .replace(/[|#*`>_~]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
}

/** 判断某一行是否属于无定位价值的噪音行（图片、属性尾巴、边框、残缺 URL 片段、纯锚点）。 */
function isNoiseLine(rawLine: string): boolean {
  const t = rawLine.trim()
  if (!t) return true
  if (/^!\[.*\]\(/.test(t)) return true
  if (/^\{?\s*(?:width|height)\s*=/i.test(t) || /e-\d+in"\s*\}?$/i.test(t)) return true
  if (/^\[\]\{[^}]*\}$/.test(t)) return true
  if (/^[+\-=|: \t]{3,}$/.test(t)) return true
  // 残缺文件路径 / URL 尾巴（如重叠切分留下的 `nts\WXWork\...\foo.html)`）
  if (/(?:\\topics\\|\\cache\\|\/media\/|\.html?\)$|^file:\/\/\/)/i.test(t)) return true
  if (t.includes('\\') && !t.includes(' ')) return true
  const cleaned = stripMarkdownNoise(t)
  return normalizeText(cleaned).length < 6
}

/** 去掉空白和 Markdown 语法符号，用于在渲染后的正文中模糊比对引用文本。 */
export function normalizeText(text: string): string {
  return text.replace(/[\s|#*`>_\-\\+:=.,;:!?()[\]{}"'“”‘’/]+/g, '').toLowerCase()
}

function makeBigrams(norm: string): Set<string> {
  const grams = new Set<string>()
  if (norm.length < 2) return grams
  for (let i = 0; i < norm.length - 1; i += 1) {
    grams.add(norm.slice(i, i + 2))
  }
  return grams
}

/** 计算 text 对 probe 的二元组重合率（0..1）；完整包含返回 1。 */
function bigramOverlap(textNorm: string, probeNorm: string): number {
  if (!textNorm || !probeNorm) return 0
  if (textNorm.includes(probeNorm)) return 1
  const probeGrams = makeBigrams(probeNorm)
  if (!probeGrams.size) return 0
  let hit = 0
  for (const g of probeGrams) {
    if (textNorm.includes(g)) hit += 1
  }
  return hit / probeGrams.size
}

/**
 * 从分块片段中提取最有辨识度的定位引用行：
 * 跳过图片标签、Pandoc 属性尾巴、ASCII 表格边框、残缺 URL 路径片段与纯锚点行，
 * 返回多个代表性探针（首项始终是最干净的正文探针，避免传给后端的 quote 是垃圾片段）。
 */
export function extractQuoteProbes(snippet?: string | null, headingPath?: string | null): string[] {
  const probes: string[] = []
  const seen = new Set<string>()
  const pushProbe = (candidate: string) => {
    const clean = stripMarkdownNoise(candidate).slice(0, 120).trim()
    const norm = normalizeText(clean)
    if (norm.length < 6 || seen.has(norm)) return
    seen.add(norm)
    probes.push(clean)
  }

  const raw = (snippet || '').trim()
  if (raw) {
    const rawLines = raw.split('\n').map((l) => l.trim()).filter(Boolean)
    const cleanLines = rawLines.filter((l) => !isNoiseLine(l))

    // 跳过首行明显被截断的残片（小写开头且存在其他干净正文行）
    const hasMultiple = cleanLines.length >= 2
    const candidates = cleanLines.filter((line, idx) => {
      if (idx === 0 && hasMultiple && /^[a-z]/.test(line) && !/^(?:e\.g\.|i\.e\.)/i.test(line)) {
        return false
      }
      return true
    })
    const ordered = candidates.length ? candidates : cleanLines

    // 优先正文行（非 `#` 标题行），其次标题行，均匀抽取最多 6 条探针
    const bodyLines = ordered.filter((l) => !l.startsWith('#'))
    const headingLines = ordered.filter((l) => l.startsWith('#'))
    for (const l of bodyLines) {
      if (probes.length >= 5) break
      pushProbe(l)
    }
    for (const l of headingLines) {
      if (probes.length >= 6) break
      pushProbe(l)
    }
    if (!probes.length && ordered.length) {
      pushProbe(ordered[0])
    }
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

/** 仅保留叶子级块元素（避免 Pandoc 外层 giant `<blockquote>` 吞没并错误高亮一整章）。 */
function getLeafBlocks<T extends { textContent: string | null }>(elements: readonly T[]): T[] {
  return elements.filter((el) => {
    const node = el as unknown as Partial<HTMLElement>
    if (typeof node.querySelector !== 'function') return true
    return !node.querySelector(BLOCK_SELECTOR)
  })
}

/**
 * 在一组渲染后的 DOM 元素（Markdown 块、DOCX 段落、幻灯片等）中按 quote 查找最匹配节点：
 * 1) 优先匹配完整规范化子串，并在多个命中里选最短、最聚焦的元素；
 * 2) 模糊回退严格限制候选长度（禁止超长块靠巧合命中短探针），且二元组召回率 >= 0.55。
 */
export function findByQuote<T extends { textContent: string | null }>(
  elements: readonly T[],
  quote: string,
): T | null {
  const target = normalizeText(stripMarkdownNoise(quote))
  if (target.length < 2) return null

  const pool = getLeafBlocks(elements)
  let exactBest: T | null = null
  let exactBestLen = Number.POSITIVE_INFINITY
  let fuzzyBest: T | null = null
  let fuzzyBestScore = 0
  const maxFuzzyLen = Math.max(target.length * 6, 420)

  for (const el of pool) {
    const rawText = el.textContent || ''
    const text = normalizeText(stripMarkdownNoise(rawText))
    if (!text) continue
    if (text.includes(target)) {
      if (text.length < exactBestLen) {
        exactBest = el
        exactBestLen = text.length
      }
      continue
    }
    if (text.length > maxFuzzyLen) continue
    const recall = bigramOverlap(text, target)
    if (recall >= 0.55) {
      // 长度越聚焦得分越高，避免较长段落抢走精准标题/单元格
      const focusFactor = Math.min(1, target.length / Math.max(text.length, 1))
      const score = recall * 0.8 + focusFactor * 0.2
      if (score > fuzzyBestScore) {
        fuzzyBest = el
        fuzzyBestScore = score
      }
    }
  }
  return exactBest ?? fuzzyBest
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

interface WeightedTerm {
  norm: string
  weight: number
}

/** 从 AI 引用所在句（claimText）提取高区分度定位词/短语（英文标识符、多词短语、中文关键短语、版本号）。 */
function extractClaimTerms(text?: string | null): WeightedTerm[] {
  if (!text) return []
  const cleaned = stripMarkdownNoise(text)
  const terms: WeightedTerm[] = []
  const seen = new Set<string>()
  const add = (raw: string, weight: number) => {
    const norm = normalizeText(raw)
    if (norm.length < 2 || STOP_TERMS.has(norm) || seen.has(norm)) return
    seen.add(norm)
    terms.push({ norm, weight })
  }

  // 1. 英文连续短语（如 `Transfer to Design`, `Configuring a Data Source`, `Visibility in CIS`, `Using Data`）
  // 只要至少包含 1 个非停用词即保留整条短语，避免 `Using Data` 这类小节标题因 `using` 在停用词表中被丢弃
  const phrases = cleaned.match(/[A-Za-z][A-Za-z0-9_]*(?:\s+[A-Za-z0-9_]+){1,3}/g) || []
  for (const p of phrases) {
    const words = p.trim().split(/\s+/)
    const contentWords = words.filter((w) => !STOP_TERMS.has(w.toLowerCase()))
    if (contentWords.length >= 1 && words.length >= 2) {
      const weight =
        contentWords.length >= 2 ? Math.min(20, 8 + contentWords.length * 4) : 10
      add(p, weight)
    }
  }

  // 2. 单个英文/代码标识符（`Part_Type` / `Browsable` / `ODBC` / `CIS`）
  const words = cleaned.match(/[A-Za-z][A-Za-z0-9_.-]{1,}/g) || []
  for (const w of words) {
    const lower = w.toLowerCase()
    if (STOP_TERMS.has(lower)) continue
    if (w.includes('_') || w.includes('.') || /^[A-Z0-9]{2,}$/.test(w)) {
      add(w, w.length >= 4 ? 8 : 4)
    } else if (w.length >= 4) {
      add(w, 5)
    }
  }

  // 3. 中文 2~6 字短语（文档本身为中文时直接命中）
  const cjkChunks = cleaned.match(/[\u4e00-\u9fa5]{2,}/g) || []
  for (const chunk of cjkChunks) {
    if (chunk.length <= 6) {
      add(chunk, 4)
    } else {
      for (let i = 0; i <= chunk.length - 4 && terms.length < 40; i += 2) {
        add(chunk.slice(i, i + 4), 2.5)
      }
    }
  }

  return terms
}

/** 严格判断 DOM 块是否真正属于引用分块 `chunkNorm`（兼容跨分块边界的段落/网格表格）。 */
function isBlockInChunk(blockNorm: string, chunkNorm: string): boolean {
  if (!blockNorm || !chunkNorm) return false
  // 1. 完整落在分块内（最短允许如 `Using Data` / `CIS` 等短标题）
  if (blockNorm.length >= 6 && chunkNorm.includes(blockNorm)) return true
  // 2. 块跨越分块起点或终点（如长表从上一分块延伸进当前分块）
  const probeLen = 28
  if (blockNorm.length >= probeLen) {
    const head = blockNorm.slice(0, probeLen)
    const tail = blockNorm.slice(-probeLen)
    if (chunkNorm.includes(head) || chunkNorm.includes(tail)) return true
  }
  if (chunkNorm.length >= probeLen) {
    const chunkHead = chunkNorm.slice(0, probeLen)
    const chunkTail = chunkNorm.slice(-probeLen)
    if (blockNorm.includes(chunkHead) || blockNorm.includes(chunkTail)) return true
  }
  // 3. 对较长块使用 5-gram 连续片段命中率（杜绝短英文 2-gram 词袋碰撞误匹配跨章段落）
  if (blockNorm.length >= 20 && chunkNorm.length >= 20) {
    const step = Math.max(1, Math.floor(blockNorm.length / 24))
    let total = 0
    let hits = 0
    for (let i = 0; i <= blockNorm.length - 5; i += step) {
      total += 1
      if (chunkNorm.includes(blockNorm.slice(i, i + 5))) hits += 1
    }
    if (total > 0 && hits / total >= 0.55) return true
  }
  return false
}

/**
 * 在 Markdown 正文 DOM 中定位证据块：
 * 1) 仅在叶子块元素中匹配（避免整块外层 `<blockquote>` 吞没无关章节）；
 * 2) 若有 `snippet`，先用严格子串/边界/5-gram 将候选块约束在“确实属于该分块”的元素集合内，杜绝跳出当前分块误高亮前后章段落；
 * 3) 优先用引用按钮所在句 `claimText` 在分块内精确定位具体段落/表行（如 `Part_Type` / `Field Alias` / `Using Data`），
 *    再用 `messageHint` 作跨语言软平局决胜（如中文回答引用英文指南里的 `CIS`），最后回退干净正文探针。
 */
export function findEvidenceBlockInDom(
  root: ParentNode,
  snippet?: string | null,
  headingPath?: string | null,
  claimText?: string | null,
  messageHint?: string | null,
): HTMLElement | null {
  const leafBlocks = getLeafBlocks(Array.from(root.querySelectorAll<HTMLElement>(BLOCK_SELECTOR)))
  if (!leafBlocks.length) return null

  const cleanSnippet = snippet ? stripMarkdownNoise(snippet) : ''
  const chunkNorm = normalizeText(cleanSnippet)

  // 过滤掉无意义的纯图片占位与过短碎片
  const meaningfulBlocks = leafBlocks.filter((el) => {
    const raw = (el.textContent || '').trim()
    if (!raw) return false
    if (/^图片未上传(?:：.*)?$/.test(raw)) return false
    const norm = normalizeText(stripMarkdownNoise(raw))
    return norm.length >= 4
  })
  const searchPool = meaningfulBlocks.length ? meaningfulBlocks : leafBlocks

  // 1. 严格约束候选到真正属于该分块的元素（杜绝 `2-gram` 误放进前/后章）
  let scopedPool: HTMLElement[] = searchPool
  if (chunkNorm.length >= 12) {
    const inside = searchPool.filter((el) => {
      const bNorm = normalizeText(stripMarkdownNoise(el.textContent || ''))
      return isBlockInChunk(bNorm, chunkNorm)
    })
    if (inside.length > 0) {
      scopedPool = inside
    }
  }

  // 2. 在分块范围内用 claimText + messageHint 评分定位最相关的段落/行
  const claimTerms = extractClaimTerms(claimText)
  const hintTerms = extractClaimTerms(messageHint)
  if (claimTerms.length > 0 || (scopedPool !== searchPool && hintTerms.length > 0)) {
    let bestEl: HTMLElement | null = null
    let bestScore = 0
    for (const el of scopedPool) {
      const bRaw = el.textContent || ''
      const bNorm = normalizeText(stripMarkdownNoise(bRaw))
      if (!bNorm) continue
      let claimScore = 0
      for (const term of claimTerms) {
        if (bNorm.includes(term.norm)) {
          claimScore += term.weight
        }
      }
      let hintScore = 0
      for (const term of hintTerms) {
        if (bNorm.includes(term.norm)) {
          hintScore += Math.min(2, term.weight * 0.25)
        }
      }
      const totalScore = claimScore * 10 + (scopedPool !== searchPool ? hintScore : 0)
      if (totalScore <= 0) continue
      // 跨语言且只有软提示时，略微偏向包含标题或正文更紧凑的块
      const isHeading = /^H[1-6]$/.test(el.tagName) ? 0.5 : 0
      const compactness = 1 / Math.log2(Math.max(16, bNorm.length))
      const finalScore = totalScore + isHeading + compactness
      if (finalScore > bestScore) {
        bestScore = finalScore
        bestEl = el
      }
    }
    if (bestEl && (scopedPool !== searchPool || bestScore >= 40)) {
      return bestEl
    }
  }

  // 3. 回退：用过滤噪音后的干净正文探针匹配（优先在分块范围内）
  const probes = extractQuoteProbes(snippet, headingPath)
  for (const probe of probes) {
    const hit = findByQuote(scopedPool, probe)
    if (hit) return hit
  }
  if (scopedPool !== searchPool) {
    for (const probe of probes) {
      const hit = findByQuote(searchPool, probe)
      if (hit) return hit
    }
    return scopedPool[0]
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
