import { useEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { toast } from 'sonner'
import { api, streamMachineDebugCommand } from '@/lib/api'
import type { Machine } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Textarea } from '@/components/ui/textarea'
import { ShellSelect, type ShellMode } from '@/shared/shell-select'
import { AnsiLog } from '@/features/execution/ansi-log'
import { machineDisplayName } from './machine-utils'

interface RunSlot {
  status: 'idle' | 'running' | 'done' | 'error'
  execId?: string
  exitCode?: number | null
  output: string
}

export function BatchDebugSheet({
  machines,
  open,
  onOpenChange,
}: {
  machines: Machine[]
  open: boolean
  onOpenChange: (v: boolean) => void
}) {
  const [command, setCommand] = useState('')
  const [cwd, setCwd] = useState('')
  const [shell, setShell] = useState<ShellMode>('auto')
  const [running, setRunning] = useState(false)
  const [slots, setSlots] = useState<Record<string, RunSlot>>({})
  const abortsRef = useRef<Record<string, AbortController>>({})

  useEffect(() => {
    if (!open) {
      for (const ctrl of Object.values(abortsRef.current)) {
        ctrl.abort()
      }
      abortsRef.current = {}
      setRunning(false)
    }
  }, [open])

  const onlineMachines = machines.filter((m) => m.agent_status === 'online')

  const cancelOne = async (code: string) => {
    const execId = slots[code]?.execId
    if (execId) {
      await api.cancelDebugCommand(code, execId).catch(() => {})
    }
    abortsRef.current[code]?.abort()
  }

  const cancelAll = async () => {
    await Promise.all(onlineMachines.map((m) => cancelOne(m.machine_code)))
    setRunning(false)
  }

  const runBatch = async () => {
    if (!command.trim() || onlineMachines.length === 0) {
      toast.error('请输入命令并确保至少选中一台在线机器')
      return
    }
    setRunning(true)
    const initSlots: Record<string, RunSlot> = {}
    for (const m of onlineMachines) {
      initSlots[m.machine_code] = { status: 'idle', output: '' }
    }
    setSlots(initSlots)

    // 最多 4 并发流式执行
    const queue = [...onlineMachines]
    const workers = Array.from({ length: Math.min(4, queue.length) }, async () => {
      while (queue.length > 0) {
        const m = queue.shift()!
        const code = m.machine_code
        const ctrl = new AbortController()
        abortsRef.current[code] = ctrl
        setSlots((prev) => ({ ...prev, [code]: { status: 'running', output: `$ ${command}\n` } }))
        try {
          await streamMachineDebugCommand(
            code,
            { command, cwd: cwd.trim() || undefined, shell, timeout_seconds: 120 },
            (ev) => {
              setSlots((prev) => {
                const cur = prev[code] || { status: 'running', output: '' }
                if (ev.type === 'started' && typeof ev.execution_id === 'string') {
                  return { ...prev, [code]: { ...cur, execId: ev.execution_id } }
                }
                if (ev.type === 'stdout' || ev.type === 'stderr') {
                  return { ...prev, [code]: { ...cur, output: cur.output + String(ev.data || '') } }
                }
                if (ev.type === 'error') {
                  return { ...prev, [code]: { ...cur, output: cur.output + `[ERROR] ${String(ev.message || '')}\n` } }
                }
                if (ev.type === 'exit') {
                  const rc = typeof ev.return_code === 'number' ? ev.return_code : null
                  return {
                    ...prev,
                    [code]: { ...cur, exitCode: rc, output: cur.output + `[EXIT code=${String(ev.return_code)}]\n` },
                  }
                }
                return prev
              })
            },
            ctrl.signal,
          )
          setSlots((prev) => ({
            ...prev,
            [code]: { ...(prev[code] || { output: '' }), status: prev[code]?.exitCode === 0 ? 'done' : 'error' },
          }))
        } catch (err) {
          setSlots((prev) => ({
            ...prev,
            [code]: {
              ...(prev[code] || { output: '' }),
              status: 'error',
              output: (prev[code]?.output || '') + `\n[ABORT] ${err instanceof Error ? err.message : '中断'}\n`,
            },
          }))
        } finally {
          delete abortsRef.current[code]
        }
      }
    })

    await Promise.all(workers)
    setRunning(false)
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className="flex w-full flex-col sm:max-w-4xl data-[side=right]:sm:max-w-4xl">
        <SheetHeader>
          <SheetTitle>批量远程命令调试（在线 {onlineMachines.length} / 已选 {machines.length} 台，最多 4 并发）</SheetTitle>
        </SheetHeader>

        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden">
          <div className="flex flex-wrap items-center gap-2">
            <ShellSelect scope="any" value={shell} onChange={setShell} className="h-8" />
            <Input
              value={cwd}
              onChange={(e) => setCwd(e.target.value)}
              placeholder="工作目录（默认 Agent workspace）"
              className="h-8 flex-1 font-mono text-xs"
            />
            {running ? (
              <Button variant="destructive" size="sm" onClick={() => void cancelAll()}>
                <Square className="mr-1 size-3.5" /> 全部中止
              </Button>
            ) : (
              <Button size="sm" onClick={() => void runBatch()} disabled={onlineMachines.length === 0}>
                <Play className="mr-1 size-3.5" /> 并发执行
              </Button>
            )}
          </div>
          <Textarea
            rows={2}
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            placeholder="输入要在多台机器并发执行的命令..."
            className="min-h-[54px] font-mono text-xs"
          />

          <div className="grid flex-1 gap-3 overflow-y-auto md:grid-cols-2">
            {onlineMachines.map((m) => {
              const slot = slots[m.machine_code] || { status: 'idle', output: '' }
              return (
                <div key={m.machine_code} className="flex h-64 flex-col overflow-hidden rounded-lg border">
                  <div className="flex items-center justify-between border-b bg-muted/40 px-2.5 py-1.5 text-xs">
                    <div className="truncate font-medium">
                      {machineDisplayName(m)} <span className="font-mono text-[11px] text-muted-foreground">({m.advertise_host})</span>
                    </div>
                    <div className="flex items-center gap-1.5">
                      <Badge variant={slot.status === 'error' ? 'destructive' : slot.status === 'done' ? 'secondary' : 'outline'}>
                        {slot.status === 'running'
                          ? '执行中'
                          : slot.status === 'done'
                            ? '完成'
                            : slot.status === 'error'
                              ? `失败${slot.exitCode !== undefined && slot.exitCode !== null ? ` (${slot.exitCode})` : ''}`
                              : '就绪'}
                      </Badge>
                      {slot.status === 'running' && (
                        <Button size="sm" variant="ghost" className="h-6 px-1.5 text-[11px]" onClick={() => void cancelOne(m.machine_code)}>
                          中止
                        </Button>
                      )}
                    </div>
                  </div>
                  <div className="flex-1 overflow-auto bg-zinc-950 p-2.5 font-mono text-[11px] text-zinc-100">
                    {slot.output ? <AnsiLog content={slot.output} /> : <span className="text-zinc-500">等待执行...</span>}
                  </div>
                </div>
              )
            })}
          </div>
        </div>
      </SheetContent>
    </Sheet>
  )
}
