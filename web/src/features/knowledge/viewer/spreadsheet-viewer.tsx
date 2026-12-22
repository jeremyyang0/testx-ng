import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useVirtualizer } from '@tanstack/react-virtual'
import { FileSpreadsheet, LoaderCircle, Search } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import { knowledgeApi } from '../api'
import { extractQuoteProbes, normalizeText } from '../locator'

function columnLetter(index: number): string {
  let name = ''
  for (let n = index + 1; n > 0; n = Math.floor((n - 1) / 26)) {
    name = String.fromCharCode(65 + ((n - 1) % 26)) + name
  }
  return name
}

const ROW_HEIGHT = 30
const COL_WIDTH = 152
const ROW_NUM_WIDTH = 52

/**
 * 虚拟滚动电子表格预览器（支持 XLSX/XLS/ODS/CSV）：
 * - 无论 5,000 行还是 30 列，DOM 中始终仅挂载约 25 行可视数据，彻底消除点击卡顿与滚动掉帧。
 */
export default function SpreadsheetViewer({
  docId,
  quote,
  navigationSeq = 0,
  fillHeight = false,
}: {
  docId: string
  quote?: string | null
  navigationSeq?: number
  fillHeight?: boolean
}) {
  const sheetsQ = useQuery({
    queryKey: ['kb-doc-sheets', docId],
    queryFn: () => knowledgeApi.getDocumentSheets(docId),
    staleTime: 60_000,
  })
  const [sheetIdx, setSheetIdx] = useState(0)
  const [filter, setFilter] = useState('')
  const [highlightRowNo, setHighlightRowNo] = useState<number | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)

  const sheets = sheetsQ.data || []
  const cur = sheets[Math.min(sheetIdx, Math.max(0, sheets.length - 1))]

  const indexedRows = useMemo(() => {
    const raw = cur?.rows ?? []
    const q = filter.trim().toLowerCase()
    if (!q) return raw.map((cells, idx) => ({ rowNo: idx + 1, cells }))
    const out: Array<{ rowNo: number; cells: string[] }> = []
    for (let i = 0; i < raw.length; i += 1) {
      if (i === 0 || raw[i].some((cell) => cell.toLowerCase().includes(q))) {
        out.push({ rowNo: i + 1, cells: raw[i] })
      }
    }
    return out
  }, [cur, filter])

  const colCount = useMemo(() => {
    let max = 1
    const sample = cur?.rows ?? []
    const limit = Math.min(sample.length, 300)
    for (let i = 0; i < limit; i += 1) {
      if (sample[i].length > max) max = sample[i].length
    }
    return Math.min(max, 80)
  }, [cur])

  const rowVirtualizer = useVirtualizer({
    count: indexedRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
  })

  // 当携带证据引用打开表格时，自动定位对应工作表与行并滚动高亮
  useEffect(() => {
    if (!quote?.trim() || !sheets.length) {
      setHighlightRowNo(null)
      return
    }
    const probes = extractQuoteProbes(quote)
      .map(normalizeText)
      .filter((p) => p.length >= 3)
    if (!probes.length) return
    for (let si = 0; si < sheets.length; si += 1) {
      const rows = sheets[si].rows
      for (let ri = 0; ri < rows.length; ri += 1) {
        const joinedRow = normalizeText(rows[ri].join(' '))
        if (probes.some((p) => joinedRow.includes(p.slice(0, 32)))) {
          setSheetIdx(si)
          setHighlightRowNo(ri + 1)
          requestAnimationFrame(() => {
            rowVirtualizer.scrollToIndex(ri, { align: 'center' })
          })
          return
        }
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sheets, quote, navigationSeq])

  if (sheetsQ.isPending) {
    return (
      <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 正在解析表格工作表…
      </div>
    )
  }
  if (sheetsQ.isError) {
    return (
      <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm text-destructive">
        {(sheetsQ.error as Error).message}
      </div>
    )
  }
  if (!cur) {
    return <p className="py-12 text-center text-sm text-muted-foreground">该表格未包含可预览的数据表。</p>
  }

  const totalWidth = ROW_NUM_WIDTH + colCount * COL_WIDTH

  return (
    <div
      className={cn('flex flex-col gap-2.5', fillHeight && 'min-h-0 flex-1')}
      data-testid="xlsx-viewer"
    >
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          {sheets.map((s, idx) => (
            <Button
              key={s.name}
              variant={idx === sheetIdx ? 'default' : 'outline'}
              size="xs"
              onClick={() => {
                setSheetIdx(idx)
                setFilter('')
                if (scrollRef.current) scrollRef.current.scrollTop = 0
              }}
            >
              <FileSpreadsheet className="size-3.5" />
              {s.name} ({s.total_rows})
            </Button>
          ))}
        </div>

        <div className="relative w-52">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="筛选当前表行内容…"
            className="h-7 pl-8 text-xs"
          />
        </div>
      </div>

      {cur.truncated && (
        <p className="text-xs text-amber-600 dark:text-amber-400">
          当前工作表共 {cur.total_rows} 行，在线预览已优化展示前 {cur.rows.length} 行（可点击右上角下载原文件查看完整数据）。
        </p>
      )}

      <div
        ref={scrollRef}
        className={cn(
          'overflow-auto rounded-lg border bg-card',
          fillHeight ? 'min-h-0 flex-1' : 'h-[60vh]',
        )}
      >
        <div style={{ width: totalWidth, minWidth: '100%' }}>
          {/* 粘性列标题 A / B / C */}
          <div className="sticky top-0 z-10 flex border-b bg-muted text-xs font-medium text-muted-foreground">
            <div
              className="shrink-0 border-r px-2 py-1.5 text-center font-mono text-[11px]"
              style={{ width: ROW_NUM_WIDTH }}
            >
              #
            </div>
            {Array.from({ length: colCount }, (_, ci) => (
              <div
                key={ci}
                className="shrink-0 border-r px-2.5 py-1.5 text-center font-mono text-[11px]"
                style={{ width: COL_WIDTH }}
              >
                {columnLetter(ci)}
              </div>
            ))}
          </div>

          {/* 虚拟滚动行容器 */}
          <div className="relative" style={{ height: rowVirtualizer.getTotalSize() }}>
            {rowVirtualizer.getVirtualItems().map((vRow) => {
              const item = indexedRows[vRow.index]
              const isHeader = item.rowNo === 1
              const isHit = highlightRowNo === item.rowNo
              return (
                <div
                  key={vRow.key}
                  className={cn(
                    'absolute inset-x-0 top-0 flex border-b text-xs',
                    isHit
                      ? 'kb-evidence-hit bg-amber-200/75 font-medium dark:bg-amber-800/45'
                      : isHeader
                        ? 'bg-muted/60 font-medium'
                        : vRow.index % 2 === 1
                          ? 'bg-muted/15'
                          : 'bg-card',
                  )}
                  style={{ height: ROW_HEIGHT, transform: `translateY(${vRow.start}px)` }}
                >
                  <div
                    className="flex shrink-0 items-center justify-end border-r bg-muted/40 px-2 font-mono text-[11px] tabular-nums text-muted-foreground"
                    style={{ width: ROW_NUM_WIDTH }}
                  >
                    {item.rowNo}
                  </div>
                  {Array.from({ length: colCount }, (_, ci) => {
                    const val = item.cells[ci] ?? ''
                    return (
                      <div
                        key={ci}
                        className="flex shrink-0 items-center truncate border-r px-2.5"
                        style={{ width: COL_WIDTH }}
                        title={val}
                      >
                        <span className="truncate">{val}</span>
                      </div>
                    )
                  })}
                </div>
              )
            })}
          </div>
        </div>
      </div>
    </div>
  )
}
