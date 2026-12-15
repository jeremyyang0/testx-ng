import { useEffect, useMemo, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckCircle2, LoaderCircle, AlertTriangle } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes } from '@/lib/api'
import type { Machine } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { HelpTip } from '@/shared/help-tip'
import { isMachineBusy, machineDisplayName } from './machine-utils'

function compareSemver(a: string, b: string): number {
  const parse = (s: string) =>
    String(s || '0.0.0')
      .trim()
      .replace(/^v/i, '')
      .split('-')[0]
      .split('.')
      .map((n) => parseInt(n, 10) || 0)
  const pa = parse(a)
  const pb = parse(b)
  for (let i = 0; i < 3; i++) {
    if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0)
  }
  return 0
}

export function MachineUpgradeDialog({
  machine,
  onClose,
}: {
  machine: Machine | null
  onClose: () => void
}) {
  const qc = useQueryClient()
  const { data: catalog } = useQuery({
    queryKey: ['agent-releases'],
    queryFn: api.listAgentReleases,
    enabled: Boolean(machine),
  })

  const [tab, setTab] = useState<'managed' | 'custom'>('managed')
  const [selectedVersion, setSelectedVersion] = useState('')
  const [waitIdleSeconds, setWaitIdleSeconds] = useState('15')
  const [autoExit, setAutoExit] = useState(true)

  // 自定义 URL 高级模式
  const [customUrl, setCustomUrl] = useState('')
  const [customSha, setCustomSha] = useState('')
  const [customVer, setCustomVer] = useState('')

  // 实时升级进度反馈
  const [phase, setPhase] = useState<'idle' | 'dispatching' | 'reconnecting' | 'done' | 'error'>('idle')
  const [phaseText, setPhaseText] = useState('')
  const pollStopRef = useRef(false)

  const machineOs = machine?.agent_os_family || ''
  const machineArch = machine?.agent_arch_norm || 'amd64'

  const matchingReleases = useMemo(() => {
    if (!catalog?.items || !machineOs) return []
    return catalog.items.filter((rel) =>
      (rel.artifacts || []).some((a) => a.os === machineOs && a.arch === machineArch),
    )
  }, [catalog?.items, machineOs, machineArch])

  useEffect(() => {
    pollStopRef.current = false
    if (!machine) return
    setPhase('idle')
    setPhaseText('')
    setCustomUrl('')
    setCustomSha('')
    setCustomVer('')
    setWaitIdleSeconds('15')
    setAutoExit(true)
    const activeMatch = matchingReleases.find((r) => r.is_active)
    if (activeMatch) {
      setSelectedVersion(activeMatch.version)
      setTab('managed')
    } else if (matchingReleases.length > 0) {
      setSelectedVersion(matchingReleases[0].version)
      setTab('managed')
    } else {
      setSelectedVersion('')
      setTab('custom')
    }
    return () => {
      pollStopRef.current = true
    }
  }, [machine?.machine_code, matchingReleases.length])

  const selectedRelease = useMemo(
    () => matchingReleases.find((r) => r.version === selectedVersion) || null,
    [matchingReleases, selectedVersion],
  )
  const selectedArtifact = useMemo(
    () => selectedRelease?.artifacts?.find((a) => a.os === machineOs && a.arch === machineArch) || null,
    [selectedRelease, machineOs, machineArch],
  )

  const pollUntilReconnected = async (code: string, expectedVersion: string) => {
    setPhase('reconnecting')
    setPhaseText(`升级命令已下发，等待 Agent 重启上线并上报 v${expectedVersion}...`)
    const deadline = Date.now() + 35_000
    while (!pollStopRef.current && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 1800))
      if (pollStopRef.current) return
      try {
        const fresh = await api.getMachine(code)
        if (fresh.agent_status === 'online' && fresh.agent_version === expectedVersion) {
          setPhase('done')
          setPhaseText(`已收到新版本心跳（v${fresh.agent_version}），升级生效！`)
          void qc.invalidateQueries({ queryKey: ['machines'] })
          void qc.invalidateQueries({ queryKey: ['agent-updates-check'] })
          toast.success(`${machineDisplayName(fresh)} 已升级至 v${fresh.agent_version}`)
          return
        }
      } catch {
        // 重启瞬间允许轮询重试
      }
    }
    if (!pollStopRef.current) {
      setPhase('done')
      setPhaseText('升级已触发，请稍后刷新列表确认新版本心跳（若非服务托管启动请手动拉起）。')
      void qc.invalidateQueries({ queryKey: ['machines'] })
    }
  }

  const managedMutation = useMutation({
    mutationFn: async () => {
      if (!machine || !selectedVersion) throw new Error('请选择目标版本')
      setPhase('dispatching')
      setPhaseText('正在向 Agent 下发托管下载地址与 SHA-256 校验指令...')
      const waitSecs = Math.max(0, Math.min(600, Number(waitIdleSeconds) || 0))
      return api.upgradeMachineFromHosted(machine.machine_code, {
        version: selectedVersion,
        wait_idle_seconds: waitSecs,
        auto_exit: autoExit,
        download_base_url: typeof window !== 'undefined' ? window.location.origin : undefined,
      })
    },
    onSuccess: (res) => {
      if (res.restarted && machine) {
        void pollUntilReconnected(machine.machine_code, res.target_version)
      } else {
        setPhase('done')
        setPhaseText(res.message || '二进制替换完成（未自动重启）')
        void qc.invalidateQueries({ queryKey: ['machines'] })
        toast.success(res.message || '原子替换完成')
      }
    },
    onError: (e: Error) => {
      setPhase('error')
      setPhaseText(e.message)
      toast.error(e.message)
    },
  })

  const customMutation = useMutation({
    mutationFn: async () => {
      if (!machine) throw new Error('未选择机器')
      setPhase('dispatching')
      setPhaseText('正在向 Agent 下发自定义 URL 自升级指令...')
      return api.selfUpdateMachine(machine.machine_code, {
        download_url: customUrl.trim(),
        sha256: customSha.trim(),
        target_version: customVer.trim() || undefined,
        wait_idle_seconds: Math.max(0, Math.min(600, Number(waitIdleSeconds) || 0)),
        auto_exit: autoExit,
      })
    },
    onSuccess: (res) => {
      if (res.restarted && machine && customVer.trim()) {
        void pollUntilReconnected(machine.machine_code, customVer.trim().replace(/^v/i, ''))
      } else {
        setPhase('done')
        setPhaseText(res.message || '自升级已触发')
        void qc.invalidateQueries({ queryKey: ['machines'] })
        toast.success(res.message || '自升级已触发')
      }
    },
    onError: (e: Error) => {
      setPhase('error')
      setPhaseText(e.message)
      toast.error(e.message)
    },
  })

  const isRunning = managedMutation.isPending || customMutation.isPending || phase === 'reconnecting'
  const isDowngrade = Boolean(
    machine && selectedVersion && compareSemver(selectedVersion, machine.agent_version || '0.0.0') < 0,
  )

  return (
    <Dialog
      open={Boolean(machine)}
      onOpenChange={(v) => {
        if (!v) {
          pollStopRef.current = true
          onClose()
        }
      }}
    >
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>PZAgent 原子升级 · {machine ? machineDisplayName(machine) : ''}</DialogTitle>
        </DialogHeader>

        {machine && (
          <div className="space-y-4 py-1 text-xs">
            {/* 机器摘要 */}
            <div className="grid grid-cols-2 gap-2 rounded-lg border bg-muted/20 p-3">
              <div>
                <span className="text-muted-foreground">机器码：</span>
                <span className="font-mono">{machine.machine_code}</span>
              </div>
              <div>
                <span className="text-muted-foreground">地址：</span>
                <span className="font-mono">
                  {machine.advertise_host}:{machine.api_port}
                </span>
              </div>
              <div>
                <span className="text-muted-foreground">目标平台：</span>
                <span className="font-mono">
                  {machineOs || machine.os_type || '-'} / {machineArch || machine.arch || '-'}
                </span>
              </div>
              <div>
                <span className="text-muted-foreground">当前版本：</span>
                <span className="font-mono font-semibold">v{machine.agent_version || '0.1.0'}</span>
              </div>
            </div>

            <Tabs value={tab} onValueChange={(v) => setTab(v as 'managed' | 'custom')}>
              <TabsList className="grid w-full grid-cols-2">
                <TabsTrigger value="managed">平台托管版本（推荐）</TabsTrigger>
                <TabsTrigger value="custom">自定义 URL（高级）</TabsTrigger>
              </TabsList>

              <TabsContent value="managed" className="space-y-3 pt-2">
                {matchingReleases.length === 0 ? (
                  <div className="rounded-lg border border-dashed bg-muted/20 p-4 text-center text-muted-foreground">
                    当前暂无匹配 <span className="font-mono">{machineOs || '?'}/{machineArch || '?'}</span>{' '}
                    的托管安装包，请先在「平台配置 → Agent 版本」上传，或切换至「自定义 URL」。
                  </div>
                ) : (
                  <>
                    <div className="space-y-1.5">
                      <Label>选择目标版本</Label>
                      <Select value={selectedVersion} onValueChange={setSelectedVersion} disabled={isRunning}>
                        <SelectTrigger className="font-mono text-xs">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {matchingReleases.map((rel) => {
                            const cmp = compareSemver(rel.version, machine.agent_version || '0.0.0')
                            const suffix = rel.is_active
                              ? '（当前推荐）'
                              : cmp < 0
                                ? '（回滚）'
                                : cmp === 0
                                  ? '（与当前相同）'
                                  : ''
                            return (
                              <SelectItem key={rel.version} value={rel.version} className="font-mono text-xs">
                                v{rel.version} {suffix}
                              </SelectItem>
                            )
                          })}
                        </SelectContent>
                      </Select>
                    </div>

                    {selectedArtifact && selectedRelease && (
                      <div className="space-y-1.5 rounded-lg border bg-muted/15 p-3">
                        <div className="flex items-center justify-between gap-2">
                          <span className="truncate font-mono font-medium">{selectedArtifact.filename}</span>
                          <Badge variant="outline" className="shrink-0 font-mono text-[11px]">
                            {formatBytes(selectedArtifact.size_bytes)}
                          </Badge>
                        </div>
                        <div className="truncate font-mono text-[11px] text-muted-foreground" title={selectedArtifact.sha256}>
                          SHA-256: {selectedArtifact.sha256}
                        </div>
                        {selectedRelease.notes && (
                          <div className="text-muted-foreground">变更说明：{selectedRelease.notes}</div>
                        )}
                        {isDowngrade && (
                          <div className="flex items-center gap-1.5 text-amber-600 dark:text-amber-400">
                            <AlertTriangle className="size-3.5 shrink-0" /> 所选版本低于当前版本，将执行版本回滚
                          </div>
                        )}
                        {isMachineBusy(machine) && (
                          <div className="flex items-center gap-1.5 text-amber-600 dark:text-amber-400">
                            <AlertTriangle className="size-3.5 shrink-0" />
                            该机正在执行任务，将先等待空闲（最多 {waitIdleSeconds || 0}s），超时则拒绝替换以保护任务
                          </div>
                        )}
                      </div>
                    )}
                  </>
                )}
              </TabsContent>

              <TabsContent value="custom" className="space-y-3 pt-2">
                <div className="space-y-1.5">
                  <Label>新版本二进制下载地址（HTTP/HTTPS）</Label>
                  <Input
                    value={customUrl}
                    onChange={(e) => setCustomUrl(e.target.value)}
                    placeholder="http://192.168.1.10:18090/..."
                    disabled={isRunning}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label className="inline-flex items-center gap-1">
                    SHA-256 校验值
                    <HelpTip content="必填 64 位十六进制 SHA-256 摘要，校验不匹配或非合法 PE/ELF 二进制时拒绝替换。" />
                  </Label>
                  <Input
                    value={customSha}
                    onChange={(e) => setCustomSha(e.target.value)}
                    className="font-mono text-xs"
                    disabled={isRunning}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>目标版本号（可选）</Label>
                  <Input
                    value={customVer}
                    onChange={(e) => setCustomVer(e.target.value)}
                    placeholder="1.0.1"
                    className="font-mono text-xs"
                    disabled={isRunning}
                  />
                </div>
              </TabsContent>
            </Tabs>

            {/* 通用升级参数 */}
            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  等待任务空闲（秒）
                  <HelpTip content="Agent 进入维护闸门后等待正在运行的任务排空的秒数（0 表示若有运行中任务立即拒绝）。" />
                </Label>
                <Input
                  type="number"
                  min={0}
                  max={600}
                  value={waitIdleSeconds}
                  onChange={(e) => setWaitIdleSeconds(e.target.value)}
                  className="font-mono text-xs"
                  disabled={isRunning}
                />
              </div>
              <label className="flex cursor-pointer items-center justify-between rounded-lg border px-3 py-2 sm:mt-5">
                <span>替换后自动重启生效</span>
                <Checkbox checked={autoExit} onCheckedChange={(v) => setAutoExit(Boolean(v))} disabled={isRunning} />
              </label>
            </div>

            {/* 升级状态反馈 */}
            {phase !== 'idle' && (
              <div
                className={`flex items-start gap-2 rounded-lg border p-3 ${
                  phase === 'error'
                    ? 'border-destructive/50 bg-destructive/10 text-destructive'
                    : phase === 'done'
                      ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                      : 'border-primary/40 bg-primary/5'
                }`}
              >
                {phase === 'done' ? (
                  <CheckCircle2 className="mt-0.5 size-4 shrink-0" />
                ) : phase === 'error' ? (
                  <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                ) : (
                  <LoaderCircle className="mt-0.5 size-4 shrink-0 animate-spin" />
                )}
                <span>{phaseText}</span>
              </div>
            )}
          </div>
        )}

        <DialogFooter>
          <Button
            variant="outline"
            onClick={() => {
              pollStopRef.current = true
              onClose()
            }}
          >
            {phase === 'done' ? '完成' : '取消'}
          </Button>
          {phase !== 'done' && (
            <Button
              onClick={() => (tab === 'managed' ? managedMutation.mutate() : customMutation.mutate())}
              disabled={
                isRunning ||
                (tab === 'managed' ? !selectedArtifact : !customUrl.trim() || !customSha.trim())
              }
            >
              {isRunning ? '升级执行中...' : '执行原子升级'}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
