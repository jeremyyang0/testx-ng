import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowUpCircle, CheckCircle2, LoaderCircle } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type { Machine } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetFooter, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { isMachineBusy, machineDisplayName } from './machine-utils'

interface RowProgress {
  state: 'running' | 'reconnecting' | 'done' | 'error'
  message: string
}

export function BatchUpgradeSheet({
  machines,
  open,
  onOpenChange,
}: {
  machines: Machine[]
  open: boolean
  onOpenChange: (v: boolean) => void
}) {
  const qc = useQueryClient()
  const { data: catalog } = useQuery({
    queryKey: ['agent-releases'],
    queryFn: api.listAgentReleases,
    enabled: open,
  })

  const releases = catalog?.items || []
  const activeVersion = catalog?.active_version || releases[0]?.version || ''

  const [targetVersion, setTargetVersion] = useState('')
  const [concurrency, setConcurrency] = useState('2')
  const [busyPolicy, setBusyPolicy] = useState<'skip' | 'wait'>('skip')
  const [running, setRunning] = useState(false)
  const [progressMap, setProgressMap] = useState<Record<string, RowProgress>>({})
  const cancelledRef = useRef(false)

  useEffect(() => {
    if (open) {
      cancelledRef.current = false
      setProgressMap({})
      setRunning(false)
      setTargetVersion(activeVersion)
    } else {
      cancelledRef.current = true
    }
  }, [open, activeVersion])

  const selectedRelease = useMemo(
    () => releases.find((r) => r.version === targetVersion) || null,
    [releases, targetVersion],
  )

  const evaluateRow = (m: Machine): { canRun: boolean; label: string; variant: 'default' | 'secondary' | 'outline' | 'destructive' } => {
    const prog = progressMap[m.machine_code]
    if (prog) {
      if (prog.state === 'done') return { canRun: false, label: prog.message, variant: 'secondary' }
      if (prog.state === 'error') return { canRun: false, label: prog.message, variant: 'destructive' }
      return { canRun: false, label: prog.message, variant: 'default' }
    }
    if (m.agent_status !== 'online') return { canRun: false, label: '跳过：Agent 离线', variant: 'outline' }
    const os = m.agent_os_family || ''
    const arch = m.agent_arch_norm || 'amd64'
    const hasArt = Boolean(selectedRelease?.artifacts?.some((a) => a.os === os && a.arch === arch))
    if (!hasArt) return { canRun: false, label: `跳过：无 ${os || '?'}/${arch} 包`, variant: 'outline' }
    if (m.agent_version === targetVersion) return { canRun: false, label: '已是目标版本', variant: 'secondary' }
    if (isMachineBusy(m) && busyPolicy === 'skip') return { canRun: false, label: '跳过：执行中', variant: 'outline' }
    if (isMachineBusy(m) && busyPolicy === 'wait') return { canRun: true, label: '待等待空闲后升级', variant: 'outline' }
    return { canRun: true, label: '就绪', variant: 'outline' }
  }

  const runnableMachines = useMemo(
    () => machines.filter((m) => evaluateRow(m).canRun),
    [machines, selectedRelease, targetVersion, busyPolicy, progressMap],
  )

  const startRollingUpgrade = async () => {
    if (!targetVersion || runnableMachines.length === 0) return
    setRunning(true)
    cancelledRef.current = false
    const queue = [...runnableMachines]
    const workers = Math.max(1, Math.min(Number(concurrency) || 2, queue.length))
    let okCount = 0
    let failCount = 0

    const worker = async () => {
      while (queue.length > 0 && !cancelledRef.current) {
        const m = queue.shift()!
        const code = m.machine_code
        setProgressMap((prev) => ({
          ...prev,
          [code]: { state: 'running', message: '下发校验中...' },
        }))
        try {
          const res = await api.upgradeMachineFromHosted(code, {
            version: targetVersion,
            wait_idle_seconds: busyPolicy === 'wait' ? 60 : 5,
            auto_exit: true,
            download_base_url: typeof window !== 'undefined' ? window.location.origin : undefined,
          })
          if (res.restarted) {
            setProgressMap((prev) => ({
              ...prev,
              [code]: { state: 'reconnecting', message: '重启等待新版心跳...' },
            }))
            const deadline = Date.now() + 30_000
            let confirmed = false
            while (!cancelledRef.current && Date.now() < deadline) {
              await new Promise((r) => setTimeout(r, 1800))
              try {
                const fresh = await api.getMachine(code)
                if (fresh.agent_status === 'online' && fresh.agent_version === res.target_version) {
                  confirmed = true
                  break
                }
              } catch {
                // ignore transient disconnect
              }
            }
            setProgressMap((prev) => ({
              ...prev,
              [code]: {
                state: 'done',
                message: confirmed ? `已升级 v${res.target_version}` : `已下发 v${res.target_version}`,
              },
            }))
          } else {
            setProgressMap((prev) => ({
              ...prev,
              [code]: { state: 'done', message: `已替换 v${res.target_version}` },
            }))
          }
          okCount++
        } catch (err) {
          failCount++
          setProgressMap((prev) => ({
            ...prev,
            [code]: { state: 'error', message: err instanceof Error ? err.message : '升级失败' },
          }))
        }
      }
    }

    await Promise.all(Array.from({ length: workers }, worker))
    setRunning(false)
    void qc.invalidateQueries({ queryKey: ['machines'] })
    void qc.invalidateQueries({ queryKey: ['agent-updates-check'] })
    toast.success(`批量滚动升级完成：成功 ${okCount} 台${failCount > 0 ? `，失败 ${failCount} 台` : ''}`)
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className="flex w-full flex-col sm:max-w-3xl data-[side=right]:sm:max-w-3xl">
        <SheetHeader>
          <SheetTitle className="flex items-center gap-2">
            <ArrowUpCircle className="size-4" />
            批量滚动升级 PZAgent（{machines.length} 台）
          </SheetTitle>
        </SheetHeader>

        {/* 滚动升级策略栏 */}
        <div className="grid gap-3 rounded-lg border bg-muted/20 p-3.5 text-xs sm:grid-cols-3">
          <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">目标版本</Label>
            <Select value={targetVersion} onValueChange={setTargetVersion} disabled={running}>
              <SelectTrigger className="h-8 font-mono text-xs">
                <SelectValue placeholder="暂无托管版本" />
              </SelectTrigger>
              <SelectContent>
                {releases.map((r) => (
                  <SelectItem key={r.version} value={r.version} className="font-mono text-xs">
                    v{r.version}
                    {r.is_active ? '（推荐）' : ''}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">滚动并发数</Label>
            <Select value={concurrency} onValueChange={setConcurrency} disabled={running}>
              <SelectTrigger className="h-8 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="1">串行（每次 1 台）</SelectItem>
                <SelectItem value="2">滚动（每次 2 台）</SelectItem>
                <SelectItem value="4">快速（每次 4 台）</SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">执行中机器策略</Label>
            <Select value={busyPolicy} onValueChange={(v) => setBusyPolicy(v as 'skip' | 'wait')} disabled={running}>
              <SelectTrigger className="h-8 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="skip">跳过执行中机器（安全）</SelectItem>
                <SelectItem value="wait">等待空闲最多 60s</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>

        {/* 逐台机器进度表 */}
        <div className="min-h-0 flex-1 overflow-auto rounded-lg border">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>测试机</TableHead>
                <TableHead>系统 / 架构</TableHead>
                <TableHead>版本变更</TableHead>
                <TableHead>状态</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {machines.map((m) => {
                const st = evaluateRow(m)
                const prog = progressMap[m.machine_code]
                return (
                  <TableRow key={m.machine_code}>
                    <TableCell>
                      <div className="text-xs font-medium">{machineDisplayName(m)}</div>
                      <div className="font-mono text-[11px] text-muted-foreground">{m.advertise_host}</div>
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {m.agent_os_family || m.os_type}/{m.agent_arch_norm || m.arch}
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      v{m.agent_version || '0.1.0'} → {targetVersion ? `v${targetVersion}` : '-'}
                    </TableCell>
                    <TableCell>
                      <Badge variant={st.variant} className="max-w-[220px] gap-1 truncate text-[11px]" title={st.label}>
                        {prog?.state === 'running' || prog?.state === 'reconnecting' ? (
                          <LoaderCircle className="size-3 shrink-0 animate-spin" />
                        ) : prog?.state === 'done' ? (
                          <CheckCircle2 className="size-3 shrink-0 text-emerald-600" />
                        ) : null}
                        <span className="truncate">{st.label}</span>
                      </Badge>
                    </TableCell>
                  </TableRow>
                )
              })}
              {machines.length === 0 && (
                <TableRow>
                  <TableCell colSpan={4} className="py-10 text-center text-xs text-muted-foreground">
                    当前没有待升级的测试机
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </div>

        <SheetFooter className="-mx-6 -mb-6 flex-row items-center justify-between border-t px-6 py-4">
          <span className="text-xs text-muted-foreground">
            共 {machines.length} 台，本次可执行 {runnableMachines.length} 台
          </span>
          <div className="flex items-center gap-2">
            <Button variant="outline" onClick={() => onOpenChange(false)}>
              关闭
            </Button>
            <Button onClick={() => void startRollingUpgrade()} disabled={running || runnableMachines.length === 0 || !targetVersion}>
              {running ? '滚动升级中...' : '开始滚动升级'}
            </Button>
          </div>
        </SheetFooter>
      </SheetContent>
    </Sheet>
  )
}
