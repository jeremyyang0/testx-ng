import { Fragment, memo, useMemo, type CSSProperties } from 'react'
import Anser from 'anser'

export type Segment = { content: string; style: CSSProperties }

function color(value: string, trueColor: string) {
  if (!value) return undefined
  if (value.startsWith('ansi-palette-')) {
    const index = value.slice('ansi-palette-'.length)
    const entry = Anser.ansiToJson(`\u001b[38;5;${index}m `, { remove_empty: true })[0]
    return entry?.fg ? `rgb(${entry.fg})` : undefined
  }
  return value === 'ansi-truecolor' ? `rgb(${trueColor})` : `var(--${value})`
}

// 解析为 React 文本节点，保留颜色与修饰，日志中的 HTML 始终作为普通文字显示。
export function parseAnsiLines(content: string): Segment[][] {
  const lines: Segment[][] = [[]]
  const entries = Anser.ansiToJson(content, { use_classes: true, remove_empty: true })
  for (const entry of entries) {
    const decorations = entry.decorations || []
    const style: CSSProperties = {
      color: color(entry.fg, entry.fg_truecolor),
      backgroundColor: color(entry.bg, entry.bg_truecolor),
      fontWeight: decorations.includes('bold') ? 700 : undefined,
      fontStyle: decorations.includes('italic') ? 'italic' : undefined,
      opacity: decorations.includes('dim') ? 0.65 : undefined,
      textDecoration:
        [decorations.includes('underline') && 'underline', decorations.includes('strikethrough') && 'line-through']
          .filter(Boolean)
          .join(' ') || undefined,
    }
    const parts = entry.content.replace(/\r\n?/g, '\n').split('\n')
    parts.forEach((part, index) => {
      if (index) lines.push([])
      if (part) lines[lines.length - 1].push({ content: part, style })
    })
  }
  if (!lines.at(-1)?.length) lines.pop()
  return lines
}

// 先在整行可见文本中定位，再按颜色片段切分高亮，支持关键词跨 ANSI 边界。
export function matchRanges(text: string, search: string): [number, number][] {
  const ranges: [number, number][] = []
  if (search) {
    const normalized = text.toLowerCase()
    let cursor = 0
    while (cursor < text.length) {
      const start = normalized.indexOf(search.toLowerCase(), cursor)
      if (start < 0) break
      ranges.push([start, start + search.length])
      cursor = start + search.length
    }
  }
  return ranges
}

function highlight(segments: Segment[], search: string, lineIndex: number, activeStart?: number) {
  const ranges = matchRanges(segments.map((segment) => segment.content).join(''), search)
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

export const AnsiLog = memo(function AnsiLog({ content, search = '' }: { content: string; search?: string }) {
  const lines = useMemo(() => parseAnsiLines(content), [content])
  const matching = search
    ? lines.filter((line) =>
        line
          .map((segment) => segment.content)
          .join('')
          .toLowerCase()
          .includes(search.toLowerCase()),
      )
    : lines
  // 来源或机器码命中时保留整条事件，正文命中时仅显示匹配行。
  const visible = matching.length ? matching : lines
  return visible.map((line, index) => (
    <span key={index} className="log-line">
      {highlight(line, search, index)}
    </span>
  ))
})
