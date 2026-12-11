import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowUpCircle,
  Download,
  Folder,
  FolderOpen,
  FolderPlus,
  HardDrive,
  MonitorCheck,
  MonitorOff,
  RefreshCw,
  Terminal,
  Trash2,
  Upload,
  Wrench,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes, formatTime, streamMachineDebugCommand } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Machine } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { Badge } from '@/components/ui/badge'
import { Progress } from '@/components/ui/progress'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { StatusBadge } from '@/shared/status-badge'
import { HelpTip } from '@/shared/help-tip'
import {
  ShellSelect,
  defaultShellForScope,
  inferShellScopeFromOS,
  shellBadgeLabel,
  type ShellMode,
} from '@/shared/shell-select'
import { MachineSystem } from '@/features/machines/system-icon'
import { AnsiLog } from '@/features/execution/ansi-log'

export default function MachinesPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canMaint = can('post/api/v1/machines/{machine_code}/maintenance')
  const canDebug = can('post/api/v1/machines/{machine_code}/debug/commands')
  const canFiles = can('get/api/v1/machines/{machine_code}/files/list')
  const canUpdate = can('post/api/v1/machines/{machine_code}/self-update')
  const { data: machines = [], isFetching, refetch } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    refetchInterval: 5000,
  })

  // 远程终端状态
  const [terminalMachine, setTerminalMachine] = useState<Machine | null>(null)
  const [cmdInput, setCmdInput] = useState('')
  const [cmdCwd, setCmdCwd] = useState('')
  const [cmdShell, setCmdShell] = useState<ShellMode>('auto')
  const [terminalOut, setTerminalOut] = useState('')
  const [runningCmdId, setRunningCmdId] = useState('')
  const abortRef = useRef<AbortController | null>(null)

  // 文件浏览器状态
  const [filesMachine, setFilesMachine] = useState<Machine | null>(null)
  const [filePath, setFilePath] = useState('')
  const [newDirName, setNewDirName] = useState('')
  const uploadInputRef = useRef<HTMLInputElement | null>(null)

  // 单二进制自升级状态
  const [updateMachine, setUpdateMachine] = useState<Machine | null>(null)
  const [updateUrl, setUpdateUrl] = useState('')
  const [updateSha, setUpdateSha] = useState('')
  const [updateVer, setUpdateVer] = useState('')

  const { data: fileList, refetch: refetchFiles } = useQuery({
    queryKey: ['machine-files', filesMachine?.machine_code, filePath],
    queryFn: () => api.listMachineFiles(filesMachine!.machine_code, filePath || undefined),
    enabled: Boolean(filesMachine),
  })

  const maintMutation = useMutation({
    mutationFn: ({ code, enabled }: { code: string; enabled: boolean }) =>
      api.setMachineMaintenance(code, enabled, enabled ? '管理员在控制台开启维护模式' : undefined),
    onSuccess: (_, vars) => {
      toast.success(vars.enabled ? '已开启维护模式（停止派发新任务）' : '已退出维护模式')
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const updateMutation = useMutation({
    mutationFn: () =>
      api.selfUpdateMachine(updateMachine!.machine_code, {
        download_url: updateUrl.trim(),
        sha256: updateSha.trim(),
        target_version: updateVer.trim() || undefined,
        wait_idle_seconds: 15,
        auto_exit: true,
      }),
    onSuccess: (res) => {
      toast.success(res.message || '自升级已触发')
      setUpdateMachine(null)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const runDebugCommand = async () => {
    if (!terminalMachine || !cmdInput.trim()) return
    const ctrl = new AbortController()
    abortRef.current = ctrl
    setRunningCmdId('pending')
    setTerminalOut((prev) => `${prev}[${shellBadgeLabel(cmdShell)}]$ ${cmdInput}\n`)
    try {
      await streamMachineDebugCommand(
        terminalMachine.machine_code,
        {
          command: cmdInput,
          cwd: cmdCwd.trim() || undefined,
          shell: cmdShell,
          timeout_seconds: 120,
        },
        (ev) => {
          if (ev.type === 'started' && typeof ev.execution_id === 'string') {
            setRunningCmdId(ev.execution_id)
          } else if (ev.type === 'stdout' || ev.type === 'stderr') {
            setTerminalOut((prev) => prev + String(ev.data || ''))
          } else if (ev.type === 'error') {
            setTerminalOut((prev) => prev + `[ERROR] ${String(ev.message || '')}\n`)
          } else if (ev.type === 'exit') {
            setTerminalOut((prev) => prev + `[EXIT code=${String(ev.return_code)}]\n`)
          }
        },
        ctrl.signal,
      )
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '命令执行中断')
    } finally {
      setRunningCmdId('')
      abortRef.current = null
    }
  }

  const cancelDebug = async () => {
    if (terminalMachine && runningCmdId && runningCmdId !== 'pending') {
      await api.cancelDebugCommand(terminalMachine.machine_code, runningCmdId).catch(() => {})
    }
    abortRef.current?.abort()
  }

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">测试机池</h1>
        <Button variant="outline" size="sm" onClick={() => refetch()} disabled={isFetching}>
          <RefreshCw className={`mr-1.5 size-4 ${isFetching ? 'animate-spin' : ''}`} /> 刷新状态
        </Button>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">已注册测试机（{machines.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>机器 / 地址</TableHead>
                <TableHead>系统架构</TableHead>
                <TableHead>状态 / 屏幕</TableHead>
                <TableHead>CPU / 内存 / 磁盘</TableHead>
                <TableHead>最近心跳</TableHead>
                <TableHead className="text-right">
                  <span className="inline-flex items-center gap-1">
                    运维操作
                    <HelpTip content="通过平台代理直连测试机 PZAgent：支持维护模式准入开关、实时流式远程命令终端、受控文件浏览与带 SHA-256 校验的单二进制原子自升级。" />
                  </span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {machines.map((m) => {
                const online = m.agent_status === 'online'
                const inMaint = m.execution_status === 'maintenance'
                return (
                  <TableRow key={m.machine_code}>
                    <TableCell>
                      <div className="font-medium">{m.hostname || m.machine_code}</div>
                      <div className="font-mono text-xs text-muted-foreground">
                        {m.machine_code} · {m.advertise_host}:{m.api_port} · v{m.agent_version || '0.1.0'}
                      </div>
                    </TableCell>
                    <TableCell>
                      <MachineSystem machine={m} badge />
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <StatusBadge value={online ? m.execution_status : 'offline'} />
                        {m.screen_available ? (
                          <Badge variant="outline" className="gap-1 text-emerald-700 dark:text-emerald-300">
                            <MonitorCheck className="size-3" /> 屏幕可用
                          </Badge>
                        ) : (
                          <Badge variant="outline" className="gap-1 text-amber-700 dark:text-amber-300">
                            <MonitorOff className="size-3" /> 无桌面
                          </Badge>
                        )}
                      </div>
                    </TableCell>
                    <TableCell className="w-48">
                      <div className="space-y-1.5 text-xs tabular-nums">
                        <div className="flex items-center gap-2">
                          <span className="w-8 text-muted-foreground">CPU</span>
                          <Progress value={m.resources?.cpu_percent || 0} className="h-1.5 flex-1" />
                          <span className="w-9 text-right">{m.resources?.cpu_percent?.toFixed(0) ?? '-'}%</span>
                        </div>
                        <div className="flex items-center gap-2">
                          <span className="w-8 text-muted-foreground">MEM</span>
                          <Progress value={m.resources?.memory_percent || 0} className="h-1.5 flex-1" />
                          <span className="w-9 text-right">{m.resources?.memory_percent?.toFixed(0) ?? '-'}%</span>
                        </div>
                        <div className="flex items-center gap-2">
                          <span className="w-8 text-muted-foreground">DSK</span>
                          <Progress value={m.resources?.disk_percent || 0} className="h-1.5 flex-1" />
                          <span className="w-9 text-right">{m.resources?.disk_percent?.toFixed(0) ?? '-'}%</span>
                        </div>
                      </div>
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{formatTime(m.last_heartbeat_at)}</TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-1">
                        {canMaint && (
                          <Button
                            size="sm"
                            variant={inMaint ? 'default' : 'outline'}
                            disabled={!online}
                            onClick={() => maintMutation.mutate({ code: m.machine_code, enabled: !inMaint })}
                          >
                            <Wrench className="mr-1 size-3.5" /> {inMaint ? '退出维护' : '维护'}
                          </Button>
                        )}
                        {canDebug && (
                          <Button
                            size="icon"
                            variant="ghost"
                            disabled={!online}
                            title="远程命令调试"
                            onClick={() => {
                              setTerminalMachine(m)
                              setCmdShell(defaultShellForScope(inferShellScopeFromOS(m.os_type)))
                              setTerminalOut('')
                              setCmdInput('')
                            }}
                          >
                            <Terminal className="size-4" />
                          </Button>
                        )}
                        {canFiles && (
                          <Button
                            size="icon"
                            variant="ghost"
                            disabled={!online}
                            title="远程文件管理"
                            onClick={() => {
                              setFilesMachine(m)
                              setFilePath('')
                            }}
                          >
                            <FolderOpen className="size-4" />
                          </Button>
                        )}
                        {canUpdate && (
                          <Button
                            size="icon"
                            variant="ghost"
                            disabled={!online}
                            title="单二进制原子自升级"
                            onClick={() => {
                              setUpdateMachine(m)
                              setUpdateUrl('')
                              setUpdateSha('')
                              setUpdateVer('')
                            }}
                          >
                            <ArrowUpCircle className="size-4" />
                          </Button>
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
              {machines.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    暂无测试机上线，请在测试机运行 <code className="font-mono">pzagent run</code> 接入平台
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      {/* 远程命令调试 Sheet */}
      <Sheet open={Boolean(terminalMachine)} onOpenChange={(v) => !v && setTerminalMachine(null)}>
        <SheetContent className="w-full sm:max-w-2xl flex flex-col">
          <SheetHeader>
            <SheetTitle className="flex items-center gap-1.5">
              远程命令调试 · {terminalMachine?.hostname || terminalMachine?.machine_code}
              <HelpTip content="直连测试机流式 NDJSON 调试接口，与测试执行槽位相互独立，互不阻塞。" />
            </SheetTitle>
          </SheetHeader>
          <div className="mt-2 flex flex-1 flex-col gap-3 overflow-hidden px-4 pb-4">
            <div className="flex flex-wrap items-center gap-2">
              <ShellSelect
                scope={inferShellScopeFromOS(terminalMachine?.os_type)}
                value={cmdShell}
                onChange={setCmdShell}
                ariaLabel="远程调试命令行模式"
                className="h-8"
              />
              <Input
                value={cmdCwd}
                onChange={(e) => setCmdCwd(e.target.value)}
                placeholder="工作目录（默认 Agent workspace）"
                className="h-8 flex-1 font-mono text-xs"
              />
              {runningCmdId ? (
                <Button variant="destructive" size="sm" onClick={cancelDebug}>
                  中止
                </Button>
              ) : (
                <Button size="sm" onClick={runDebugCommand}>
                  执行
                </Button>
              )}
            </div>
            <Textarea
              rows={2}
              value={cmdInput}
              onChange={(e) => setCmdInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault()
                  void runDebugCommand()
                }
              }}
              placeholder={
                inferShellScopeFromOS(terminalMachine?.os_type) === 'windows'
                  ? '输入命令（支持多行，Shift+Enter 换行，Enter 执行），如 hostname / $PSVersionTable.PSEdition'
                  : '输入命令（支持多行，Shift+Enter 换行，Enter 执行），如 uname -a / pwd'
              }
              className="min-h-[56px] font-mono text-xs leading-relaxed"
            />
            <div className="log-viewer flex-1 overflow-auto rounded-lg border bg-zinc-950 p-3 font-mono text-xs text-zinc-100">
              {terminalOut ? <AnsiLog content={terminalOut} /> : <span className="text-zinc-500">等待输入命令...</span>}
            </div>
          </div>
        </SheetContent>
      </Sheet>

      {/* 远程文件服务 Sheet */}
      <Sheet open={Boolean(filesMachine)} onOpenChange={(v) => !v && setFilesMachine(null)}>
        <SheetContent className="w-full sm:max-w-2xl flex flex-col">
          <SheetHeader>
            <SheetTitle className="flex items-center gap-1.5">
              远程文件管理 · {filesMachine?.hostname || filesMachine?.machine_code}
              <HelpTip content="支持工作区/全盘目录浏览、新建目录、原子上传与流式下载，自动拦截系统受保护目录删除。" />
            </SheetTitle>
            <div className="truncate font-mono text-xs text-muted-foreground">
              {fileList?.path || filePath || '默认工作区'}
            </div>
          </SheetHeader>
          <div className="mt-4 flex flex-1 flex-col gap-3 overflow-hidden">
            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" variant="outline" onClick={() => setFilePath('__computer__')}>
                <HardDrive className="mr-1 size-3.5" /> 根目录/盘符
              </Button>
              {fileList?.parent && (
                <Button size="sm" variant="outline" onClick={() => setFilePath(fileList.parent || '')}>
                  返回上级
                </Button>
              )}
              <Input
                value={newDirName}
                onChange={(e) => setNewDirName(e.target.value)}
                placeholder="新建目录名"
                className="w-36 h-8 text-xs"
              />
              <Button
                size="sm"
                variant="outline"
                onClick={async () => {
                  if (!filesMachine || !newDirName.trim()) return
                  const base = fileList?.path && fileList.path !== '__computer__' ? fileList.path : ''
                  const target = base ? `${base}/${newDirName.trim()}` : newDirName.trim()
                  try {
                    await api.mkdirMachineFile(filesMachine.machine_code, target)
                    setNewDirName('')
                    toast.success('目录已创建')
                    void refetchFiles()
                  } catch (e) {
                    toast.error(e instanceof Error ? e.message : '创建失败')
                  }
                }}
              >
                <FolderPlus className="mr-1 size-3.5" /> 新建目录
              </Button>
              <input
                ref={uploadInputRef}
                type="file"
                className="hidden"
                onChange={async (e) => {
                  const file = e.target.files?.[0]
                  if (!file || !filesMachine) return
                  const dir = fileList?.path && fileList.path !== '__computer__' ? fileList.path : ''
                  try {
                    await api.uploadMachineFile(filesMachine.machine_code, dir, file)
                    toast.success(`已上传 ${file.name}`)
                    void refetchFiles()
                  } catch (err) {
                    toast.error(err instanceof Error ? err.message : '上传失败')
                  } finally {
                    e.target.value = ''
                  }
                }}
              />
              <Button size="sm" onClick={() => uploadInputRef.current?.click()}>
                <Upload className="mr-1 size-3.5" /> 上传文件
              </Button>
            </div>

            <div className="flex-1 overflow-auto rounded-lg border">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>名称</TableHead>
                    <TableHead>大小</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {(fileList?.entries || []).map((entry) => (
                    <TableRow key={entry.path}>
                      <TableCell>
                        {entry.is_dir ? (
                          <button
                            type="button"
                            className="inline-flex items-center gap-1.5 font-medium hover:underline"
                            onClick={() => setFilePath(entry.path)}
                          >
                            <Folder className="size-4 text-amber-500" /> {entry.name}
                          </button>
                        ) : (
                          <span className="font-mono text-xs">{entry.name}</span>
                        )}
                      </TableCell>
                      <TableCell className="text-xs tabular-nums text-muted-foreground">
                        {entry.is_dir ? '-' : formatBytes(entry.size)}
                      </TableCell>
                      <TableCell className="text-right">
                        <div className="flex items-center justify-end gap-1">
                          {!entry.is_dir && filesMachine && (
                            <Button size="icon" variant="ghost" asChild>
                              <a href={api.machineFileDownloadUrl(filesMachine.machine_code, entry.path)}>
                                <Download className="size-4" />
                              </a>
                            </Button>
                          )}
                          {filesMachine && fileList?.path !== '__computer__' && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="text-destructive hover:text-destructive"
                              onClick={async () => {
                                try {
                                  await api.deleteMachineFile(filesMachine.machine_code, entry.path)
                                  toast.success(`已删除 ${entry.name}`)
                                  void refetchFiles()
                                } catch (e) {
                                  toast.error(e instanceof Error ? e.message : '删除失败')
                                }
                              }}
                            >
                              <Trash2 className="size-4" />
                            </Button>
                          )}
                        </div>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          </div>
        </SheetContent>
      </Sheet>

      {/* 单二进制原子自升级 Dialog */}
      <Dialog open={Boolean(updateMachine)} onOpenChange={(v) => !v && setUpdateMachine(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>单二进制原子自升级 · {updateMachine?.machine_code}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-2">
            <div className="space-y-1.5">
              <Label>新版本二进制下载地址（HTTP/HTTPS）</Label>
              <Input
                value={updateUrl}
                onChange={(e) => setUpdateUrl(e.target.value)}
                placeholder="https://.../pzagent.exe"
              />
            </div>
            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                SHA-256 校验值
                <HelpTip content="必填 64 位十六进制 SHA-256 摘要，下载校验不匹配或非合法 PE/ELF 二进制时将拒绝替换。" />
              </Label>
              <Input
                value={updateSha}
                onChange={(e) => setUpdateSha(e.target.value)}
                className="font-mono text-xs"
                placeholder="64 位 SHA-256..."
              />
            </div>
            <div className="space-y-1.5">
              <Label>目标版本号（可选）</Label>
              <Input value={updateVer} onChange={(e) => setUpdateVer(e.target.value)} placeholder="0.2.0" />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setUpdateMachine(null)}>
              取消
            </Button>
            <Button onClick={() => updateMutation.mutate()} disabled={updateMutation.isPending}>
              {updateMutation.isPending ? '校验并替换中...' : '执行原子升级'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
