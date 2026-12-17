import {
  Fragment,
  memo,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
} from 'react'
import type { LogBatch } from '@/lib/types'

export type Segment = { content: string; style: CSSProperties }

export interface LogLineRecord {
  key: string
  raw: string
  plain: string
  lower: string
  segments: Segment[] | null
}

const EMPTY_STYLE: CSSProperties = {}

const ANSI_STD_VARS = [
  'var(--ansi-black)',
  'var(--ansi-red)',
  'var(--ansi-green)',
  'var(--ansi-yellow)',
  'var(--ansi-blue)',
  'var(--ansi-magenta)',
  'var(--ansi-cyan)',
  'var(--ansi-white)',
  'var(--ansi-bright-black)',
  'var(--ansi-bright-red)',
  'var(--ansi-bright-green)',
  'var(--ansi-bright-yellow)',
  'var(--ansi-bright-blue)',
  'var(--ansi-bright-magenta)',
  'var(--ansi-bright-cyan)',
  'var(--ansi-bright-white)',
]

// 预计算 256 色查找表，彻底消除逐片段重复调用第三方解析器的开销。
const ANSI_256_TABLE: string[] = (() => {
  const table: string[] = [...ANSI_STD_VARS]
  const steps = [0, 95, 135, 175, 215, 255]
  for (let r = 0; r < 6; r++) {
    for (let g = 0; g < 6; g++) {
      for (let b = 0; b < 6; b++) {
        table.push(`rgb(${steps[r]}, ${steps[g]}, ${steps[b]})`)
      }
    }
  }
  for (let i = 0; i < 24; i++) {
    const v = 8 + i * 10
    table.push(`rgb(${v}, ${v}, ${v})`)
  }
  return table
})()

// 匹配标准 CSI (含 SGR) 与 OSC 转义序列
const ANSI_ESCAPE_RE = /\u001b(?:\[([0-9;?]*)([ -/]*[@-~])|\][^\u0007\u001b]*(?:\u0007|\u001b\\))/g

interface AnsiState {
  fg?: string
  bg?: string
  bold: boolean
  dim: boolean
  italic: boolean
  underline: boolean
  strikethrough: boolean
}

function emptyAnsiState(): AnsiState {
  return {
    fg: undefined,
    bg: undefined,
    bold: false,
    dim: false,
    italic: false,
    underline: false,
    strikethrough: false,
  }
}

function stateToStyle(st: AnsiState): CSSProperties {
  if (!st.fg && !st.bg && !st.bold && !st.dim && !st.italic && !st.underline && !st.strikethrough) {
    return EMPTY_STYLE
  }
  const style: CSSProperties = {}
  if (st.fg) style.color = st.fg
  if (st.bg) style.backgroundColor = st.bg
  if (st.bold) style.fontWeight = 700
  if (st.italic) style.fontStyle = 'italic'
  if (st.dim) style.opacity = 0.65
  if (st.underline || st.strikethrough) {
    style.textDecoration = [st.underline && 'underline', st.strikethrough && 'line-through']
      .filter(Boolean)
      .join(' ')
  }
  return style
}

function applySgrParams(st: AnsiState, rawParams: string) {
  if (!rawParams) {
    Object.assign(st, emptyAnsiState())
    return
  }
  const parts = rawParams.split(';')
  for (let i = 0; i < parts.length; i++) {
    const code = parts[i] === '' ? 0 : Number(parts[i])
    if (Number.isNaN(code)) continue
    if (code === 0) {
      Object.assign(st, emptyAnsiState())
    } else if (code === 1) {
      st.bold = true
    } else if (code === 2) {
      st.dim = true
    } else if (code === 3) {
      st.italic = true
    } else if (code === 4) {
      st.underline = true
    } else if (code === 9) {
      st.strikethrough = true
    } else if (code === 22) {
      st.bold = false
      st.dim = false
    } else if (code === 23) {
      st.italic = false
    } else if (code === 24) {
      st.underline = false
    } else if (code === 29) {
      st.strikethrough = false
    } else if (code >= 30 && code <= 37) {
      st.fg = ANSI_STD_VARS[code - 30]
    } else if (code === 39) {
      st.fg = undefined
    } else if (code >= 40 && code <= 47) {
      st.bg = ANSI_STD_VARS[code - 40]
    } else if (code === 49) {
      st.bg = undefined
    } else if (code >= 90 && code <= 97) {
      st.fg = ANSI_STD_VARS[code - 90 + 8]
    } else if (code >= 100 && code <= 107) {
      st.bg = ANSI_STD_VARS[code - 100 + 8]
    } else if (code === 38 || code === 48) {
      const mode = Number(parts[i + 1])
      let color: string | undefined
      if (mode === 5 && i + 2 < parts.length) {
        const idx = Number(parts[i + 2])
        if (idx >= 0 && idx < ANSI_256_TABLE.length) color = ANSI_256_TABLE[idx]
        i += 2
      } else if (mode === 2 && i + 4 < parts.length) {
        const r = Number(parts[i + 2])
        const g = Number(parts[i + 3])
        const b = Number(parts[i + 4])
        if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
          color = `rgb(${r}, ${g}, ${b})`
        }
        i += 4
      }
      if (code === 38) st.fg = color
      else st.bg = color
    }
  }
}

export function stripAnsi(raw: string): string {
  if (!raw || !raw.includes('\u001b')) return raw
  ANSI_ESCAPE_RE.lastIndex = 0
  return raw.replace(ANSI_ESCAPE_RE, '')
}

export function parseAnsiLine(rawLine: string, state?: AnsiState): Segment[] {
  if (!rawLine) return []
  if (!rawLine.includes('\u001b')) {
    const style = state ? stateToStyle(state) : EMPTY_STYLE
    return [{ content: rawLine, style }]
  }
  const st = state || emptyAnsiState()
  const segments: Segment[] = []
  ANSI_ESCAPE_RE.lastIndex = 0
  let cursor = 0
  let match: RegExpExecArray | null
  while ((match = ANSI_ESCAPE_RE.exec(rawLine)) !== null) {
    if (match.index > cursor) {
      segments.push({
        content: rawLine.slice(cursor, match.index),
        style: stateToStyle(st),
      })
    }
    const params = match[1]
    const finalCmd = match[2]
    if (finalCmd === 'm') {
      applySgrParams(st, params || '')
    }
    cursor = match.index + match[0].length
  }
  if (cursor < rawLine.length) {
    segments.push({
      content: rawLine.slice(cursor),
      style: stateToStyle(st),
    })
  }
  return segments
}

// 解析为 React 文本节点，保留颜色与修饰，日志中的 HTML 始终作为普通文字显示。
export function parseAnsiLines(content: string): Segment[][] {
  if (!content) return []
  const rawLines = content.replace(/\r\n?/g, '\n').split('\n')
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === '') {
    rawLines.pop()
  }
  const state = emptyAnsiState()
  const out: Segment[][] = new Array(rawLines.length)
  for (let i = 0; i < rawLines.length; i++) {
    out[i] = parseAnsiLine(rawLines[i], state)
  }
  return out
}

// 增量行状态：将一批批日志高效切分为行数组，ANSI 样式延后到行进入可视区时按需懒解析。
export interface LogLineStreamState {
  lines: LogLineRecord[]
  trailingOpen: boolean
  nextLineId: number
}

export function createLogLineStreamState(): LogLineStreamState {
  return { lines: [], trailingOpen: false, nextLineId: 1 }
}

function makeLineRecord(key: string, raw: string): LogLineRecord {
  const plain = stripAnsi(raw)
  return {
    key,
    raw,
    plain,
    lower: plain.toLowerCase(),
    segments: null,
  }
}

export function appendBatchesToLineState(
  prev: LogLineStreamState,
  batches: LogBatch[],
  machineFilter = '__all__',
): LogLineStreamState {
  if (!batches.length) return prev
  const lines = prev.lines.slice()
  let trailingOpen = prev.trailingOpen
  let nextLineId = prev.nextLineId

  for (const batch of batches) {
    if (machineFilter !== '__all__' && batch.machine_code !== machineFilter) continue
    for (const item of batch.items || []) {
      const chunk = item.content
      if (!chunk) continue
      const normalized = chunk.includes('\r') ? chunk.replace(/\r\n?/g, '\n') : chunk
      const prefix = `[${batch.machine_code}][${item.stream}] `
      const parts = normalized.split('\n')
      const endsWithNewline = normalized.endsWith('\n')
      const count = endsWithNewline ? parts.length - 1 : parts.length

      for (let i = 0; i < count; i++) {
        const part = parts[i]
        if (i === 0 && trailingOpen && lines.length > 0) {
          const last = lines[lines.length - 1]
          const combinedRaw = last.raw + part
          lines[lines.length - 1] = makeLineRecord(last.key, combinedRaw)
        } else {
          const raw = i === 0 ? prefix + part : part
          lines.push(makeLineRecord(`L${nextLineId++}`, raw))
        }
        if (i < count - 1) {
          trailingOpen = false
        }
      }
      trailingOpen = !endsWithNewline
    }
  }

  return { lines, trailingOpen, nextLineId }
}

export function buildLineStateFromBatches(batches: LogBatch[], machineFilter = '__all__'): LogLineStreamState {
  return appendBatchesToLineState(createLogLineStreamState(), batches, machineFilter)
}

function getLineSegments(line: LogLineRecord): Segment[] {
  if (line.segments === null) {
    line.segments = parseAnsiLine(line.raw)
  }
  return line.segments
}

// 先在整行可见文本中定位，再按颜色片段切分高亮，支持关键词跨 ANSI 边界。
export function matchRanges(text: string, search: string): [number, number][] {
  const ranges: [number, number][] = []
  if (search) {
    const needle = search.toLowerCase()
    const normalized = text.toLowerCase()
    let cursor = 0
    while (cursor < text.length) {
      const start = normalized.indexOf(needle, cursor)
      if (start < 0) break
      ranges.push([start, start + needle.length])
      cursor = start + needle.length
    }
  }
  return ranges
}

function renderSegmentsPlain(segments: Segment[]) {
  if (segments.length === 1 && segments[0].style === EMPTY_STYLE) {
    return segments[0].content
  }
  return segments.map((segment, index) =>
    segment.style === EMPTY_STYLE ? (
      <Fragment key={index}>{segment.content}</Fragment>
    ) : (
      <span key={index} style={segment.style}>
        {segment.content}
      </span>
    ),
  )
}

function highlight(segments: Segment[], search: string, lineIndex: number, activeStart?: number) {
  if (!search) {
    return renderSegmentsPlain(segments)
  }
  const plain = segments.length === 1 ? segments[0].content : segments.map((s) => s.content).join('')
  const ranges = matchRanges(plain, search)
  if (!ranges.length) {
    return renderSegmentsPlain(segments)
  }
  let offset = 0
  return segments.map((segment, index) => {
    const start = offset
    offset += segment.content.length
    const boundaries = [start, ...ranges.flat().filter((position) => position > start && position < offset), offset]
    return (
      <span key={index} style={segment.style}>
        {boundaries.slice(0, -1).map((position, part) => {
          const value = segment.content.slice(position - start, boundaries[part + 1] - start)
          const match = ranges.find(([left, right]) => position >= left && position < right)
          return match ? (
            <mark
              key={position}
              className="log-match"
              data-log-match={`${lineIndex}:${match[0]}`}
              aria-current={match[0] === activeStart ? 'true' : undefined}
            >
              {value}
            </mark>
          ) : (
            <Fragment key={position}>{value}</Fragment>
          )
        })}
      </span>
    )
  })
}

export const AnsiLine = memo(function AnsiLine({
  segments,
  search,
  activeStart,
}: {
  segments: Segment[]
  search: string
  activeStart?: number
}) {
  return <span className="log-line">{highlight(segments, search, 0, activeStart)}</span>
})

const VirtualLogRow = memo(function VirtualLogRow({
  line,
  lineIndex,
  search,
}: {
  line: LogLineRecord
  lineIndex: number
  search: string
}) {
  const segments = getLineSegments(line)
  return <span className="log-line">{highlight(segments, search, lineIndex)}</span>
})

export const AnsiLog = memo(function AnsiLog({ content, search = '' }: { content: string; search?: string }) {
  const lines = useMemo(() => {
    if (!content) return []
    const rawLines = content.replace(/\r\n?/g, '\n').split('\n')
    if (rawLines.length > 0 && rawLines[rawLines.length - 1] === '') rawLines.pop()
    const st = emptyAnsiState()
    return rawLines.map((raw, i) => {
      const segs = parseAnsiLine(raw, st)
      const plain = segs.length === 1 ? segs[0].content : segs.map((s) => s.content).join('')
      return { key: String(i), raw, plain, lower: plain.toLowerCase(), segments: segs }
    })
  }, [content])

  const needle = search.trim().toLowerCase()
  const visible = useMemo(() => {
    if (!needle) return lines
    const matched = lines.filter((l) => l.lower.includes(needle))
    return matched.length ? matched : lines
  }, [lines, needle])

  const useContentVisibility = visible.length > 250
  return visible.map((line, index) => (
    <span
      key={line.key}
      className="log-line"
      style={useContentVisibility ? { contentVisibility: 'auto', containIntrinsicSize: 'auto 21px' } : undefined}
    >
      {highlight(line.segments || [], search, index)}
    </span>
  ))
})

const BASE_LINE_HEIGHT = 20.4 // 12px * 1.7
const OVERSCAN = 24

function estimateWrappedUnits(text: string): number {
  let units = 0
  for (let i = 0; i < text.length; i++) {
    units += text.charCodeAt(i) > 255 ? 2 : 1
  }
  return units
}

function findIndexForOffset(offsets: Float64Array, target: number): number {
  let lo = 0
  let hi = offsets.length - 2
  while (lo < hi) {
    const mid = (lo + hi) >>> 1
    if (offsets[mid + 1] <= target) lo = mid + 1
    else hi = mid
  }
  return lo
}

export interface VirtualAnsiLogProps {
  lines: LogLineRecord[]
  search?: string
  viewportRef: RefObject<HTMLDivElement | null>
  followTailRef?: RefObject<boolean>
  hasMoreBefore?: boolean
  loadingBefore?: boolean
  onLoadBefore?: () => void
  emptyText?: string
  prependAnchorVersion?: number
}

// 纯 TypeScript 虚拟滚动日志控制台：无论数万还是数十万行，DOM 始终稳定在 ~60 行左右，秒开零卡顿。
export const VirtualAnsiLog = memo(function VirtualAnsiLog({
  lines,
  search = '',
  viewportRef,
  followTailRef,
  hasMoreBefore = false,
  loadingBefore = false,
  onLoadBefore,
  emptyText = '暂无日志',
  prependAnchorVersion = 0,
}: VirtualAnsiLogProps) {
  const [scrollTop, setScrollTop] = useState(0)
  const [viewportSize, setViewportSize] = useState({ width: 960, height: 480 })
  const prevScrollHeightRef = useRef(0)
  const lastPrependVersionRef = useRef(prependAnchorVersion)
  const loadBeforeTriggeredRef = useRef(false)

  const needle = search.trim().toLowerCase()
  const visibleLines = useMemo(() => {
    if (!needle) return lines
    const matched: LogLineRecord[] = []
    for (let i = 0; i < lines.length; i++) {
      if (lines[i].lower.includes(needle)) matched.push(lines[i])
    }
    return matched.length ? matched : lines
  }, [lines, needle])

  // 监测可视容器宽高，动态计算换行高度估计
  useEffect(() => {
    const el = viewportRef.current
    if (!el) return
    const update = () => {
      const w = el.clientWidth || 960
      const h = el.clientHeight || 480
      setViewportSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }))
    }
    update()
    if (typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(update)
      ro.observe(el)
      return () => ro.disconnect()
    }
  }, [viewportRef])

  const layout = useMemo(() => {
    const count = visibleLines.length
    const offsets = new Float64Array(count + 1)
    const charsPerLine = Math.max(40, Math.floor((viewportSize.width - 36) / 7.25))
    let y = 0
    for (let i = 0; i < count; i++) {
      offsets[i] = y
      const plain = visibleLines[i].plain
      const visualLen = plain.length <= charsPerLine / 2 ? plain.length : estimateWrappedUnits(plain)
      const wrapped = Math.max(1, Math.ceil(Math.max(1, visualLen) / charsPerLine))
      y += wrapped * BASE_LINE_HEIGHT
    }
    offsets[count] = y
    return { offsets, totalHeight: y }
  }, [visibleLines, viewportSize.width])

  // 顶部加载更早历史批次时保持可视锚点不跳动；追加新日志时若处于跟随底部态则自动滚底。
  useLayoutEffect(() => {
    const el = viewportRef.current
    if (!el) return
    if (prependAnchorVersion !== lastPrependVersionRef.current) {
      lastPrependVersionRef.current = prependAnchorVersion
      const delta = el.scrollHeight - prevScrollHeightRef.current
      if (delta > 0) {
        el.scrollTop += delta
        setScrollTop(el.scrollTop)
      }
      prevScrollHeightRef.current = el.scrollHeight
      loadBeforeTriggeredRef.current = false
      return
    }
    prevScrollHeightRef.current = el.scrollHeight
    if (followTailRef?.current && !needle) {
      el.scrollTop = el.scrollHeight
      setScrollTop(el.scrollTop)
    }
  }, [visibleLines.length, layout.totalHeight, prependAnchorVersion, viewportRef, followTailRef, needle])

  useEffect(() => {
    if (!loadingBefore) {
      loadBeforeTriggeredRef.current = false
    }
  }, [loadingBefore])

  const handleScroll = () => {
    const el = viewportRef.current
    if (!el) return
    const st = el.scrollTop
    setScrollTop(st)
    if (followTailRef) {
      followTailRef.current = el.scrollHeight - st - el.clientHeight < 64
    }
    if (hasMoreBefore && !loadingBefore && onLoadBefore && st < 140 && !loadBeforeTriggeredRef.current) {
      loadBeforeTriggeredRef.current = true
      prevScrollHeightRef.current = el.scrollHeight
      onLoadBefore()
    }
  }

  const count = visibleLines.length
  let startIdx = 0
  let endIdx = 0
  let topPad = 0
  let bottomPad = 0
  if (count > 0) {
    const firstVisible = findIndexForOffset(layout.offsets, scrollTop)
    const lastVisible = findIndexForOffset(layout.offsets, scrollTop + viewportSize.height)
    startIdx = Math.max(0, firstVisible - OVERSCAN)
    endIdx = Math.min(count, lastVisible + OVERSCAN + 1)
    topPad = layout.offsets[startIdx]
    bottomPad = Math.max(0, layout.totalHeight - layout.offsets[endIdx])
  }

  const slice = count > 0 ? visibleLines.slice(startIdx, endIdx) : []

  return (
    <div
      ref={viewportRef}
      className="log-console"
      role="log"
      aria-label="执行日志"
      onScroll={handleScroll}
    >
      {hasMoreBefore && (
        <div className="mb-2 flex items-center justify-center">
          <button
            type="button"
            disabled={loadingBefore}
            onClick={() => {
              const el = viewportRef.current
              if (el) prevScrollHeightRef.current = el.scrollHeight
              onLoadBefore?.()
            }}
            className="rounded border bg-background/80 px-2.5 py-1 text-[11px] text-muted-foreground hover:bg-background hover:text-foreground disabled:opacity-50"
          >
            {loadingBefore ? '正在加载更早日志...' : '加载更早日志'}
          </button>
        </div>
      )}

      {count === 0 ? (
        <span className="text-muted-foreground">{emptyText}</span>
      ) : (
        <>
          {topPad > 0 && <div style={{ height: topPad }} aria-hidden="true" />}
          {slice.map((line, offset) => (
            <VirtualLogRow key={line.key} line={line} lineIndex={startIdx + offset} search={search} />
          ))}
          {bottomPad > 0 && <div style={{ height: bottomPad }} aria-hidden="true" />}
        </>
      )}
    </div>
  )
})
