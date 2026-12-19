import { useMemo, useState } from 'react'
import { BarChart3, Download, LineChart as LineIcon, Table as TableIcon } from 'lucide-react'
import {
  Bar,
  BarChart,
  CartesianGrid,
  Legend,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import type { DataViewPayload } from '../types'

const SERIES_COLORS = ['#2563eb', '#16a34a', '#ea580c', '#9333ea', '#0891b2', '#dc2626']

export function DataViewCard({ data }: { data: DataViewPayload }) {
  const defaultMode =
    data.chart_hint === 'line' || data.chart_hint === 'bar' ? data.chart_hint : 'table'
  const [mode, setMode] = useState<'line' | 'bar' | 'table'>(defaultMode)

  const dims = useMemo(() => data.columns.filter((c) => c.kind === 'dimension'), [data.columns])
  const measures = useMemo(() => data.columns.filter((c) => c.kind === 'measure'), [data.columns])
  const xKey = dims[0]?.key || data.columns[0]?.key || ''
  const canChart = Boolean(xKey && measures.length > 0 && data.rows.length > 0)

  const downloadCsv = () => {
    const header = data.columns.map((c) => `"${c.label.replace(/"/g, '""')}"`).join(',')
    const lines = data.rows.map((r) =>
      data.columns
        .map((c) => `"${String(r[c.key] ?? '').replace(/"/g, '""')}"`)
        .join(','),
    )
    const blob = new Blob(['\uFEFF' + [header, ...lines].join('\n')], {
      type: 'text/csv;charset=utf-8',
    })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = `${data.dataset || 'analytics'}.csv`
    a.click()
    URL.revokeObjectURL(url)
  }

  return (
    <Card className="my-2 border-border/80 bg-card/90">
      <CardHeader className="flex flex-row items-center justify-between gap-2 py-2.5 px-3.5">
        <CardTitle className="text-xs font-semibold flex items-center gap-1.5">
          <BarChart3 className="size-3.5 text-primary" />
          <span>{data.title || '统计分析结果'}</span>
          <span className="text-[11px] font-normal text-muted-foreground">
            ({data.rows.length} 行{data.truncated ? '，已截断' : ''})
          </span>
        </CardTitle>
        <div className="flex items-center gap-1">
          {canChart && (
            <>
              <Button
                size="icon"
                variant={mode === 'line' ? 'secondary' : 'ghost'}
                className="size-6"
                title="折线图"
                onClick={() => setMode('line')}
              >
                <LineIcon className="size-3.5" />
              </Button>
              <Button
                size="icon"
                variant={mode === 'bar' ? 'secondary' : 'ghost'}
                className="size-6"
                title="柱状图"
                onClick={() => setMode('bar')}
              >
                <BarChart3 className="size-3.5" />
              </Button>
            </>
          )}
          <Button
            size="icon"
            variant={mode === 'table' ? 'secondary' : 'ghost'}
            className="size-6"
            title="数据表"
            onClick={() => setMode('table')}
          >
            <TableIcon className="size-3.5" />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            className="size-6"
            title="导出 CSV"
            onClick={downloadCsv}
          >
            <Download className="size-3.5" />
          </Button>
        </div>
      </CardHeader>
      <CardContent className="px-3.5 pb-3 pt-0">
        {mode !== 'table' && canChart ? (
          <div className="h-56 w-full pt-1">
            <ResponsiveContainer width="100%" height="100%">
              {mode === 'line' ? (
                <LineChart data={data.rows}>
                  <CartesianGrid strokeDasharray="3 3" opacity={0.3} />
                  <XAxis dataKey={xKey} tick={{ fontSize: 11 }} />
                  <YAxis tick={{ fontSize: 11 }} />
                  <Tooltip />
                  <Legend wrapperStyle={{ fontSize: 11 }} />
                  {measures.map((m, i) => (
                    <Line
                      key={m.key}
                      type="monotone"
                      dataKey={m.key}
                      name={m.label}
                      stroke={SERIES_COLORS[i % SERIES_COLORS.length]}
                      strokeWidth={2}
                      dot={{ r: 3 }}
                    />
                  ))}
                </LineChart>
              ) : (
                <BarChart data={data.rows}>
                  <CartesianGrid strokeDasharray="3 3" opacity={0.3} />
                  <XAxis dataKey={xKey} tick={{ fontSize: 11 }} />
                  <YAxis tick={{ fontSize: 11 }} />
                  <Tooltip />
                  <Legend wrapperStyle={{ fontSize: 11 }} />
                  {measures.map((m, i) => (
                    <Bar
                      key={m.key}
                      dataKey={m.key}
                      name={m.label}
                      fill={SERIES_COLORS[i % SERIES_COLORS.length]}
                      radius={[3, 3, 0, 0]}
                    />
                  ))}
                </BarChart>
              )}
            </ResponsiveContainer>
          </div>
        ) : (
          <div className="max-h-64 overflow-auto rounded-md border">
            <Table>
              <TableHeader>
                <TableRow>
                  {data.columns.map((c) => (
                    <TableHead key={c.key} className="h-8 text-xs">
                      {c.label}
                    </TableHead>
                  ))}
                </TableRow>
              </TableHeader>
              <TableBody>
                {data.rows.length === 0 ? (
                  <TableRow>
                    <TableCell colSpan={data.columns.length} className="text-center text-xs text-muted-foreground">
                      暂无匹配数据
                    </TableCell>
                  </TableRow>
                ) : (
                  data.rows.map((r, idx) => (
                    <TableRow key={idx}>
                      {data.columns.map((c) => (
                        <TableCell key={c.key} className="py-1.5 text-xs">
                          {String(r[c.key] ?? '')}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))
                )}
              </TableBody>
            </Table>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
