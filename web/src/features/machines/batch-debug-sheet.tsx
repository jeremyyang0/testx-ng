import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { toast } from 'sonner'
import { api, streamMachineDebugCommand } from '@/lib/api'
import type { Machine } from '@/lib/types'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Textarea } from '@/components/ui/textarea'
import { ShellSelect, type ShellMode } from '@/shared/shell-select'
import { AnsiLog } from '@/features/execution/ansi-log'
import { agentOperationReason, machineDisplayName } from './machine-utils'

const MAX_OUTPUT_CHARS = 1_000_000
const MAX_OUTPUT_LINES = 4000

// 保留跨网络块的原始 ANSI 文本，只裁剪历史窗口，防止多机大输出拖慢浏览器。
export function appendDebugOutput(previous: string, incoming: string): string {
  const text = (previous + incoming).slice(-MAX_OUTPUT_CHARS)
  const lines = text.split('\n')
  const cap = MAX_OUTPUT_LINES + (text.endsWith('\n') ? 1 : 0)
  return lines.length > cap ? lines.slice(-cap).join('\n') : text
}

interface DebugJob {
  machine: Machine
  output: string
  state: string
  done: boolean
  failed: boolean
  controller?: AbortController
  executionId?: string
  cancelled: boolean
  returnCode?: number | null
}

interface DebugBatchSession {
  jobs: DebugJob[]
  stopped: boolean
}

const DebugOutputPane = memo(function DebugOutputPane({ output }: { output: string }) {
  const viewportRef = useRef<HTMLDivElement | null>(null)
  const followRef = useRef(true)

  useLayoutEffect(() => {
    const node = viewportRef.current
    if (node && followRef.current) {
      node.scrollTop = node.scrollHeight
    }
  }, [output])

  return (
    <div
      ref={viewportRef}
      role="log"
      aria-live="off"
      aria-label="命令输出"
      onScroll={() => {
        const node = viewportRef.current
        if (node) {
          followRef.current = node.scrollHeight - node.scrollTop - node.clientHeight < 48
        }
      }}
      className="max-h-60 overflow-auto border-t bg-zinc-950 p-2.5 font-mono text-[11px] leading-relaxed text-zinc-100"
    >
      {output ? <AnsiLog content={output} /> : <span className="text-zinc-500">暂无输出</span>}
    </div>
  )
})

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
  const [timeoutSeconds, setTimeoutSeconds] = useState('60')
  const [running, setRunning] = useState(false)
  const [jobs, setJobs] = useState<DebugJob[]>([])

  const sessionRef = useRef<DebugBatchSession | null>(null)
  const flushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  const flush = (batch: DebugBatchSession) => {
    if (batch.stopped || sessionRef.current !== batch || flushTimerRef.current) return
    flushTimerRef.current = setTimeout(() => {
      flushTimerRef.current = null
      if (!batch.stopped && sessionRef.current === batch) {
        setJobs(batch.jobs.map((j) => ({ ...j })))
      }
    }, 80)
  }

  const remoteCancel = async (job: DebugJob) => {
    if (!job.executionId || job.done) return
    await api.cancelDebugCommand(job.machine.machine_code, job.executionId)
  }

  const stopSession = () => {
    const batch = sessionRef.current
    if (batch) {
      batch.stopped = true
      for (const job of batch.jobs) {
        if (!job.done) {
          job.cancelled = true
          void remoteCancel(job).catch(() => {})
          job.controller?.abort()
        }
      }
    }
    if (flushTimerRef.current) {
      clearTimeout(flushTimerRef.current)
      flushTimerRef.current = null
    }
    setRunning(false)
  }

  useEffect(() => {
    if (!open) {
      stopSession()
      setJobs([])
      sessionRef.current = null
    }
    return () => {
      stopSession()
    }
  }, [open])

  const cancelJob = async (job: DebugJob) => {
    const batch = sessionRef.current
    if (!batch || job.done || job.cancelled) return
    job.cancelled = true
    job.state = job.controller ? '取消中' : '已取消'
    if (!job.controller) job.done = true
    flush(batch)
    try {
      await remoteCancel(job)
    } catch (err) {
      const msg = err instanceof Error ? err.message : '取消失败'
      job.state = msg
      job.cancelled = false
      toast.error(msg)
      flush(batch)
    }
  }

  const cancelAll = async () => {
    const batch = sessionRef.current
    if (!batch) return
    await Promise.all(batch.jobs.map((job) => cancelJob(job)))
  }

  const runBatch = async (e: React.FormEvent) => {
    e.preventDefault()
    if (sessionRef.current?.jobs.some((j) => !j.done)) return
    const cmd = command.trim()
    if (!cmd) {
      toast.error('请输入要执行的命令')
      return
    }
    const timeoutVal = Number(timeoutSeconds)
    if (!Number.isInteger(timeoutVal) || timeoutVal < 1 || timeoutVal > 1800) {
      toast.error('超时秒数须为 1 至 1800 之间的整数')
      return
    }

    const batch: DebugBatchSession = {
      stopped: false,
      jobs: machines.map((machine) => ({
        machine,
        state: '排队中',
        output: '',
        done: false,
        failed: false,
        cancelled: false,
      })),
    }
    sessionRef.current = batch
    setJobs(batch.jobs.map((j) => ({ ...j })))
    setRunning(true)

    let next = 0
    // 四个消费者共享队列，每台连接独立收敛，单机失败或离线不影响其他机器。
    const worker = async () => {
      while (next < batch.jobs.length && !batch.stopped) {
        const job = batch.jobs[next++]
        if (job.done) continue

        const skipReason = agentOperationReason(job.machine)
        if (skipReason) {
          job.state = `跳过：${skipReason}`
          job.done = true
          flush(batch)
          continue
        }

        job.controller = new AbortController()
        job.state = '正在启动'
        flush(batch)

        try {
          await streamMachineDebugCommand(
            job.machine.machine_code,
            {
              command: cmd,
              cwd: cwd.trim() || undefined,
              shell,
              timeout_seconds: timeoutVal,
            },
            (event) => {
              if (event.type === 'started' && typeof event.execution_id === 'string') {
                job.executionId = event.execution_id
                job.state = job.cancelled ? '取消中' : '执行中'
                if (job.cancelled) {
                  void remoteCancel(job).catch((err) => {
                    job.state = err instanceof Error ? err.message : '取消失败'
                    flush(batch)
                  })
                }
              }
              if (event.type === 'stdout' || event.type === 'stderr') {
                job.output = appendDebugOutput(job.output, String(event.data || ''))
              }
              if (event.type === 'error') {
                job.failed = true
                job.output = appendDebugOutput(job.output, `\n${String(event.message || '执行错误')}\n`)
              }
              if (event.type === 'exit') {
                job.returnCode = typeof event.return_code === 'number' ? event.return_code : Number(event.return_code)
              }
              if (event.type === 'done') {
                job.done = true
                job.state = event.timed_out
                  ? '执行超时'
                  : event.killed || job.cancelled
                    ? '已取消'
                    : job.failed || (job.returnCode != null && job.returnCode !== 0)
                      ? `执行失败${job.returnCode != null ? ` (${job.returnCode})` : ''}`
                      : '执行完成'
              }
              flush(batch)
            },
            job.controller.signal,
          )
          if (!job.done) {
            if (job.returnCode != null) {
              job.state = job.cancelled
                ? '已取消'
                : job.failed || job.returnCode !== 0
                  ? `执行失败 (${job.returnCode})`
                  : '执行完成'
            } else {
              job.state = '连接中断'
              await remoteCancel(job).catch(() => {})
            }
          }
        } catch (err) {
          job.state = job.controller.signal.aborted
            ? '已取消'
            : `连接失败：${err instanceof Error ? err.message : '未知错误'}`
          await remoteCancel(job).catch(() => {})
        } finally {
          job.done = true
          flush(batch)
        }
      }
    }

    await Promise.all(Array.from({ length: Math.min(4, Math.max(1, machines.length)) }, worker))
    if (!batch.stopped && sessionRef.current === batch) {
      if (flushTimerRef.current) {
        clearTimeout(flushTimerRef.current)
        flushTimerRef.current = null
      }
      setJobs(batch.jobs.map((j) => ({ ...j })))
      setRunning(false)
    }
  }

  const doneCount = jobs.filter((j) => j.done).length
  const sheetWidthClass =
    machines.length > 1
      ? 'sm:max-w-[1200px] data-[side=right]:sm:max-w-[1200px]'
      : 'sm:max-w-2xl data-[side=right]:sm:max-w-2xl'

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className={`flex w-full flex-col ${sheetWidthClass}`}>
        <SheetHeader>
          <SheetTitle>批量命令调试 · {machines.length} 台机器</SheetTitle>
        </SheetHeader>

        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-hidden">
          <form onSubmit={(e) => void runBatch(e)} className="flex flex-col gap-3">
            <div className="space-y-1.5">
              <Label htmlFor="batch-debug-command">命令</Label>
              <Textarea
                id="batch-debug-command"
                rows={3}
                value={command}
                onChange={(e) => setCommand(e.target.value)}
                disabled={running}
                placeholder="输入要在选中机器执行的单行或多行命令..."
                className="min-h-[68px] font-mono text-xs"
              />
            </div>

            <div className="grid gap-3 sm:grid-cols-[auto_1fr_130px]">
              <div className="space-y-1.5">
                <Label>命令行模式</Label>
                <div>
                  <ShellSelect scope="any" value={shell} onChange={setShell} disabled={running} className="h-9" />
                </div>
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="batch-debug-cwd">工作目录</Label>
                <Input
                  id="batch-debug-cwd"
                  value={cwd}
                  onChange={(e) => setCwd(e.target.value)}
                  disabled={running}
                  placeholder="默认 Agent workspace"
                  className="h-9 font-mono text-xs"
                />
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="batch-debug-timeout">超时秒数</Label>
                <Input
                  id="batch-debug-timeout"
                  type="number"
                  min={1}
                  max={1800}
                  value={timeoutSeconds}
                  onChange={(e) => setTimeoutSeconds(e.target.value)}
                  disabled={running}
                  className="h-9 font-mono text-xs"
                />
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <span role="status" className="text-xs text-muted-foreground tabular-nums">
                {jobs.length > 0 ? `已结束 ${doneCount} / ${jobs.length} 台（最多 4 并发）` : '就绪（最多 4 并发）'}
              </span>
              <div className="flex items-center gap-2">
                <Button type="button" variant="outline" size="sm" disabled={!running} onClick={() => void cancelAll()}>
                  <Square className="mr-1.5 size-3.5" /> 取消全部
                </Button>
                <Button type="submit" size="sm" disabled={running || machines.length === 0}>
                  <Play className="mr-1.5 size-3.5" /> {running ? '执行中...' : '执行命令'}
                </Button>
              </div>
            </div>
          </form>

          <div className="machine-debug-grid min-h-0 flex-1 overflow-y-auto pr-0.5">
            {machines.map((machine, index) => {
              const job = jobs[index]
              const display = machineDisplayName(machine)
              const subtitle = `${machine.advertise_host || '-'} · ${machine.machine_code}`
              const stateText = job?.state || '就绪'
              const isErrState =
                stateText.startsWith('执行失败') ||
                stateText.startsWith('连接失败') ||
                stateText === '执行超时' ||
                stateText === '连接中断'
              const isSkipState = stateText.startsWith('跳过')

              return (
                <section
                  key={machine.machine_code}
                  aria-label={`${display} 命令执行`}
                  className="flex min-w-0 flex-col overflow-hidden rounded-lg border"
                >
                  <div className="flex items-start justify-between gap-3 p-3">
                    <div className="min-w-0">
                      <h3 className="truncate text-sm font-medium" title={display}>
                        {display}
                      </h3>
                      <p className="truncate font-mono text-xs text-muted-foreground" title={subtitle}>
                        {subtitle}
                      </p>
                      <span
                        role="status"
                        className={`mt-1.5 block break-words text-xs ${
                          isErrState
                            ? 'font-medium text-destructive'
                            : isSkipState
                              ? 'text-amber-600 dark:text-amber-400'
                              : stateText === '执行完成'
                                ? 'text-emerald-600 dark:text-emerald-400'
                                : 'text-muted-foreground'
                        }`}
                      >
                        {stateText}
                      </span>
                    </div>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="shrink-0"
                      disabled={!job || job.done || job.cancelled || !running}
                      onClick={() => {
                        const target = sessionRef.current?.jobs[index]
                        if (target) void cancelJob(target)
                      }}
                    >
                      <Square className="mr-1 size-3" /> 取消此机
                    </Button>
                  </div>
                  <DebugOutputPane output={job?.output || ''} />
                </section>
              )
            })}
          </div>
        </div>
      </SheetContent>
    </Sheet>
  )
}
