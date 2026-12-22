import { useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Cpu, MonitorPlay, Power, PowerOff, RotateCw, Trash2, Unlink } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Machine, Project } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import { StatusBadge } from '@/shared/status-badge'
import { useConsoleTabs } from './console-tabs-context'
import { HCI_POWER_STATE_LABELS, canOpenMachineConsole, isHCIManaged, machineDisplayName } from './machine-utils'

export function MachineDetailDrawer({
  machine,
  projects,
  onClose,
}: {
  machine: Machine | null
  projects: Project[]
  onClose: () => void
}) {
  const qc = useQueryClient()
  const { can } = useAuth()
  const { openTab } = useConsoleTabs()
  const canEdit = can('put/api/v1/machines/{machine_code}')
  const canBindHCI = can('put/api/v1/machines/{machine_code}/hci-binding')
  const canPowerOn = can('post/api/v1/machines/{machine_code}/power-on')
  const canPowerOff = can('post/api/v1/machines/{machine_code}/power-off')
  const canReboot = can('post/api/v1/machines/{machine_code}/reboot')
  const canConsole = can('post/api/v1/machines/{machine_code}/console')
  const canResizeSpec = can('put/api/v1/machines/{machine_code}/hci-spec')
  const canDestroyClone = can('delete/api/v1/machines/{machine_code}/hci-clone')

  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [nameLocked, setNameLocked] = useState(false)
  const [selectedProjects, setSelectedProjects] = useState<string[]>([])

  const [clusterId, setClusterId] = useState('')
  const [vmId, setVmId] = useState('')
  const [policy, setPolicy] = useState('elastic')

  const [specVcpu, setSpecVcpu] = useState(4)
  const [specMemGb, setSpecMemGb] = useState(8)
  const [specReason, setSpecReason] = useState('')

  const [destroyOpen, setDestroyOpen] = useState(false)
  const [destroyForce, setDestroyForce] = useState(true)
  const [destroyReason, setDestroyReason] = useState('')

  useEffect(() => {
    if (!machine) return
    setName(machine.name || machine.hostname || '')
    setDescription(machine.description || '')
    setNameLocked(Boolean(machine.hci_name_locked))
    setSelectedProjects(machine.project_ids || [])
    setClusterId(machine.hci_cluster_id || '')
    setVmId(machine.hci_vm_id || '')
    setPolicy(machine.hci_power_policy && machine.hci_power_policy !== 'unmanaged' ? machine.hci_power_policy : 'elastic')
    setSpecVcpu(machine.hci_vcpu || 4)
    setSpecMemGb(Math.max(1, Math.round((machine.hci_memory_mb || 8192) / 1024)))
    setSpecReason('')
    setDestroyOpen(false)
    setDestroyForce(true)
    setDestroyReason('')
  }, [machine])

  const { data: tasks = [] } = useQuery({
    queryKey: ['machine-tasks', machine?.machine_code],
    queryFn: () => api.listMachineTasks(machine!.machine_code, 30),
    enabled: Boolean(machine),
  })

  const { data: hciClusters = [] } = useQuery({
    queryKey: ['machine-hci-clusters'],
    queryFn: api.listMachineHCIClusters,
    enabled: Boolean(machine && canBindHCI),
  })

  const { data: clusterVMs = [] } = useQuery({
    queryKey: ['machine-hci-vms', clusterId],
    queryFn: () => api.listMachineHCIClusterVMs(clusterId),
    enabled: Boolean(machine && canBindHCI && clusterId),
  })

  const saveBasic = useMutation({
    mutationFn: () =>
      api.updateMachine(machine!.machine_code, {
        name: name.trim(),
        description: description.trim(),
        hci_name_locked: nameLocked,
        project_ids: selectedProjects,
      }),
    onSuccess: () => {
      toast.success('机器配置已保存')
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['projects'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const saveHCI = useMutation({
    mutationFn: (unbind: boolean) => {
      if (unbind) {
        return api.updateMachineHCIBinding(machine!.machine_code, { cluster_id: '', vm_id: '', power_policy: 'unmanaged' })
      }
      const vm = clusterVMs.find((v) => v.vm_id === vmId)
      return api.updateMachineHCIBinding(machine!.machine_code, {
        cluster_id: clusterId,
        vm_id: vmId,
        vm_name: vm?.name || machine?.hci_vm_name || '',
        power_policy: policy,
        vcpu: vm?.vcpu || machine?.hci_vcpu || 0,
        memory_mb: vm?.memory_mb || machine?.hci_memory_mb || 0,
      })
    },
    onSuccess: (_, unbind) => {
      toast.success(unbind ? '已解除超融合绑定' : '超融合绑定已保存')
      void qc.invalidateQueries({ queryKey: ['machines'] })
      if (unbind) {
        setClusterId('')
        setVmId('')
      }
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const powerMutation = useMutation({
    mutationFn: (kind: 'on' | 'off' | 'force_off' | 'reboot') => {
      const code = machine!.machine_code
      if (kind === 'on') return api.powerOnMachine(code)
      if (kind === 'off') return api.powerOffMachine(code, false)
      if (kind === 'force_off') return api.powerOffMachine(code, true)
      return api.rebootMachine(code, false)
    },
    onSuccess: () => {
      toast.success('电源指令已下发')
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const resizeSpecMutation = useMutation({
    mutationFn: () =>
      api.resizeMachineHCISpec(machine!.machine_code, {
        vcpu: Math.max(1, Number(specVcpu) || 1),
        memory_mb: Math.max(512, Math.round((Number(specMemGb) || 1) * 1024)),
        reason: specReason.trim(),
      }),
    onSuccess: () => {
      toast.success('虚拟机规格已调整并同步')
      setSpecReason('')
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const destroyCloneMutation = useMutation({
    mutationFn: () => api.destroyMachineHCIClone(machine!.machine_code, destroyForce, destroyReason.trim()),
    onSuccess: () => {
      toast.success('已发起动态克隆机销毁回收任务，稍后将从机器池移除')
      setDestroyOpen(false)
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
      onClose()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const toggleProject = (pid: string) => {
    setSelectedProjects((prev) => (prev.includes(pid) ? prev.filter((id) => id !== pid) : [...prev, pid]))
  }

  return (
    <Sheet open={Boolean(machine)} onOpenChange={(v) => !v && onClose()}>
      <SheetContent className="flex w-full flex-col overflow-hidden sm:max-w-2xl data-[side=right]:sm:max-w-2xl">
        <SheetHeader>
          <SheetTitle className="flex flex-wrap items-center gap-2">
            <span>{machine ? machineDisplayName(machine) : ''}</span>
            {machine?.hci_is_cloned && (
              <Badge className="bg-violet-600/15 text-violet-700 hover:bg-violet-600/20 dark:text-violet-300">
                动态克隆机
              </Badge>
            )}
            {machine && <span className="font-mono text-xs font-normal text-muted-foreground">{machine.machine_code}</span>}
          </SheetTitle>
        </SheetHeader>

        {machine && (
          <Tabs defaultValue="basic" className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <TabsList className="grid w-full grid-cols-3">
              <TabsTrigger value="basic">基础与项目</TabsTrigger>
              <TabsTrigger value="hci">超融合托管</TabsTrigger>
              <TabsTrigger value="tasks">历史任务 ({tasks.length})</TabsTrigger>
            </TabsList>

            <TabsContent value="basic" className="flex-1 space-y-4 overflow-y-auto px-0.5 pt-3 pb-1">
              <div className="grid grid-cols-2 gap-2 rounded-lg border bg-muted/20 p-3 text-xs">
                <div>
                  <span className="text-muted-foreground">主机名：</span>
                  <span className="font-mono">{machine.hostname || '-'}</span>
                </div>
                <div>
                  <span className="text-muted-foreground">地址：</span>
                  <span className="font-mono">
                    {machine.advertise_host}:{machine.api_port}
                  </span>
                </div>
                <div>
                  <span className="text-muted-foreground">系统 / 架构：</span>
                  <span>
                    {machine.os_type} ({machine.arch})
                  </span>
                </div>
                <div>
                  <span className="text-muted-foreground">Agent 版本：</span>
                  <span className="font-mono">v{machine.agent_version || '0.1.0'}</span>
                </div>
                <div className="col-span-2">
                  <span className="text-muted-foreground">MAC 地址：</span>
                  <span className="font-mono">{(machine.mac_addresses || []).join(', ') || machine.mac_address || '-'}</span>
                </div>
                {canConsole && canOpenMachineConsole(machine) && (
                  <div className="col-span-2 flex items-center justify-between border-t pt-2">
                    <span className="text-muted-foreground">
                      远程桌面：{isHCIManaged(machine) ? '超融合 / Agent RFB' : 'PZAgent 内置 RFB'}
                    </span>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      className="h-7 text-xs"
                      onClick={() => {
                        openTab({ machineCode: machine.machine_code, label: machineDisplayName(machine) })
                        onClose()
                      }}
                    >
                      <MonitorPlay className="mr-1 size-3.5" /> 打开远程控制台
                    </Button>
                  </div>
                )}
              </div>

              <div className="space-y-3">
                <div className="grid gap-3 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label>展示名称</Label>
                    <Input value={name} onChange={(e) => setName(e.target.value)} disabled={!canEdit} />
                  </div>
                  <div className="flex items-center justify-between rounded-md border px-3 py-2 sm:mt-5">
                    <Label className="inline-flex items-center gap-1 text-xs">
                      锁定展示名
                      <HelpTip content="开启后，Agent 上报的主机名不会覆盖此处手工设置的展示名称。" />
                    </Label>
                    <Switch checked={nameLocked} onCheckedChange={setNameLocked} disabled={!canEdit} />
                  </div>
                </div>

                <div className="space-y-1.5">
                  <Label>备注</Label>
                  <Textarea
                    rows={2}
                    value={description}
                    onChange={(e) => setDescription(e.target.value)}
                    disabled={!canEdit}
                    placeholder="填写机器用途、物理位置或环境说明"
                  />
                </div>

                <div className="space-y-1.5">
                  <Label className="inline-flex items-center gap-1">
                    关联项目（双向同步）
                    <HelpTip content="勾选后将自动同步至对应项目的绑定机器池；未关联任何项目时，平台不会向该机分配测试任务。" />
                  </Label>
                  <div className="grid max-h-40 grid-cols-2 gap-1.5 overflow-y-auto rounded-lg border p-2.5">
                    {projects.map((p) => (
                      <label key={p.id} className="flex cursor-pointer items-center gap-2 text-xs">
                        <Checkbox
                          checked={selectedProjects.includes(p.id)}
                          onCheckedChange={() => toggleProject(p.id)}
                          disabled={!canEdit}
                        />
                        <span className="truncate">{p.name}</span>
                      </label>
                    ))}
                    {projects.length === 0 && <span className="text-xs text-muted-foreground">暂无项目</span>}
                  </div>
                </div>

                {canEdit && (
                  <div className="flex justify-end">
                    <Button size="sm" onClick={() => saveBasic.mutate()} disabled={saveBasic.isPending}>
                      {saveBasic.isPending ? '保存中...' : '保存基础配置'}
                    </Button>
                  </div>
                )}
              </div>
            </TabsContent>

            <TabsContent value="hci" className="flex-1 space-y-4 overflow-y-auto px-0.5 pt-3 pb-1">
              {isHCIManaged(machine) && (
                <div className="space-y-2.5 rounded-lg border bg-muted/20 p-3 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <Badge variant="secondary">{machine.hci_cluster_name || machine.hci_cluster_id}</Badge>
                      <span className="font-medium">{machine.hci_vm_name || machine.hci_vm_id}</span>
                      <StatusBadge value={machine.hci_power_state || 'unknown'} />
                    </div>
                    <span className="font-mono text-muted-foreground">
                      {machine.hci_vcpu || '-'}c / {machine.hci_memory_mb ? `${(machine.hci_memory_mb / 1024).toFixed(0)}G` : '-'}
                    </span>
                  </div>
                  <div className="text-muted-foreground">
                    电源状态：{HCI_POWER_STATE_LABELS[machine.hci_power_state || 'unknown'] || machine.hci_power_state}
                    {machine.hci_backoff_until && ` · 退避至 ${formatTime(machine.hci_backoff_until)}`}
                  </div>
                  {machine.hci_last_error && (
                    <div className="rounded bg-destructive/10 px-2 py-1 text-destructive">{machine.hci_last_error}</div>
                  )}
                  <div className="flex flex-wrap items-center gap-1.5 pt-1">
                    {canConsole && (
                      <Button
                        type="button"
                        size="sm"
                        variant="default"
                        onClick={() => {
                          openTab({ machineCode: machine.machine_code, label: machineDisplayName(machine) })
                          onClose()
                        }}
                      >
                        <MonitorPlay className="mr-1 size-3.5" /> 远程控制台
                      </Button>
                    )}
                    {canPowerOn && (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => powerMutation.mutate('on')}
                        disabled={powerMutation.isPending}
                      >
                        <Power className="mr-1 size-3.5" /> 开机
                      </Button>
                    )}
                    {canReboot && (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => powerMutation.mutate('reboot')}
                        disabled={powerMutation.isPending}
                      >
                        <RotateCw className="mr-1 size-3.5" /> 重启
                      </Button>
                    )}
                    {canPowerOff && (
                      <>
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() => powerMutation.mutate('off')}
                          disabled={powerMutation.isPending}
                        >
                          <PowerOff className="mr-1 size-3.5" /> 优雅关机
                        </Button>
                        <Button
                          size="sm"
                          variant="destructive"
                          onClick={() => {
                            if (window.confirm('确认强制断电？')) powerMutation.mutate('force_off')
                          }}
                          disabled={powerMutation.isPending}
                        >
                          强制断电
                        </Button>
                      </>
                    )}
                  </div>
                </div>
              )}

              <div className="space-y-3">
                <div className="space-y-1.5">
                  <Label>超融合集群</Label>
                  <Select
                    value={clusterId}
                    onValueChange={(v) => {
                      setClusterId(v)
                      setVmId('')
                    }}
                    disabled={!canBindHCI}
                  >
                    <SelectTrigger>
                      <SelectValue placeholder="选择已启用的超融合集群" />
                    </SelectTrigger>
                    <SelectContent>
                      {hciClusters.map((c) => (
                        <SelectItem key={c.id} value={c.id}>
                          {c.name} ({c.provider_type})
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>

                <div className="space-y-1.5">
                  <Label>超融合虚拟机</Label>
                  {clusterVMs.length > 0 ? (
                    <Select value={vmId} onValueChange={setVmId} disabled={!canBindHCI}>
                      <SelectTrigger>
                        <SelectValue placeholder="选择虚拟机" />
                      </SelectTrigger>
                      <SelectContent>
                        {clusterVMs.map((vm) => (
                          <SelectItem
                            key={vm.vm_id}
                            value={vm.vm_id}
                            disabled={Boolean(vm.bound_machine_code && vm.bound_machine_code !== machine.machine_code)}
                          >
                            {vm.name} · {vm.vcpu}c/{(vm.memory_mb / 1024).toFixed(0)}G · {vm.power_state}
                            {vm.bound_machine_code && vm.bound_machine_code !== machine.machine_code
                              ? ` [已绑 ${vm.bound_machine_code}]`
                              : ''}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  ) : (
                    <Input
                      value={vmId}
                      onChange={(e) => setVmId(e.target.value)}
                      placeholder="输入超融合 VM ID"
                      disabled={!canBindHCI}
                    />
                  )}
                </div>

                <div className="space-y-1.5">
                  <Label className="inline-flex items-center gap-1">
                    弹性电源策略
                    <HelpTip content="elastic=任务按需拉起+空闲关机/跨系统置换；always_on=常驻不自动关机；manual=仅人工控制。" />
                  </Label>
                  <Select value={policy} onValueChange={setPolicy} disabled={!canBindHCI}>
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="elastic">弹性调度 (elastic)</SelectItem>
                      <SelectItem value="always_on">常驻保护 (always_on)</SelectItem>
                      <SelectItem value="manual">仅手动控制 (manual)</SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                {canBindHCI && (
                  <div className="flex items-center justify-between pt-2">
                    {isHCIManaged(machine) ? (
                      <Button
                        size="sm"
                        variant="outline"
                        className="text-destructive hover:text-destructive"
                        onClick={() => saveHCI.mutate(true)}
                        disabled={saveHCI.isPending}
                      >
                        <Unlink className="mr-1 size-3.5" /> 解除绑定
                      </Button>
                    ) : (
                      <div />
                    )}
                    <Button
                      size="sm"
                      onClick={() => saveHCI.mutate(false)}
                      disabled={saveHCI.isPending || !clusterId || !vmId}
                    >
                      保存超融合绑定
                    </Button>
                  </div>
                )}
              </div>

              {/* 关机态规格改配 */}
              {isHCIManaged(machine) && canResizeSpec && (
                <div className="space-y-3 rounded-lg border p-3 text-xs">
                  <div className="flex items-center justify-between">
                    <span className="inline-flex items-center gap-1.5 font-medium">
                      <Cpu className="size-3.5 text-muted-foreground" /> 关机态 CPU / 内存规格改配
                    </span>
                    {machine.hci_power_state !== 'stopped' && (
                      <Badge variant="outline" className="text-[10px] text-amber-600">
                        需先安全关机
                      </Badge>
                    )}
                  </div>
                  <div className="grid gap-2.5 sm:grid-cols-2">
                    <div className="space-y-1">
                      <Label className="text-xs">目标 vCPU (核)</Label>
                      <Input
                        type="number"
                        min={1}
                        max={128}
                        value={specVcpu}
                        onChange={(e) => setSpecVcpu(Number(e.target.value))}
                        disabled={machine.hci_power_state !== 'stopped'}
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">目标内存 (GB)</Label>
                      <Input
                        type="number"
                        min={1}
                        max={512}
                        value={specMemGb}
                        onChange={(e) => setSpecMemGb(Number(e.target.value))}
                        disabled={machine.hci_power_state !== 'stopped'}
                      />
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <Input
                      value={specReason}
                      onChange={(e) => setSpecReason(e.target.value)}
                      placeholder="改配原因（可选）"
                      disabled={machine.hci_power_state !== 'stopped'}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => resizeSpecMutation.mutate()}
                      disabled={machine.hci_power_state !== 'stopped' || resizeSpecMutation.isPending}
                    >
                      {resizeSpecMutation.isPending ? '调整中...' : '应用规格'}
                    </Button>
                  </div>
                </div>
              )}

              {/* 动态克隆机安全销毁回收 */}
              {isHCIManaged(machine) && machine.hci_is_cloned && canDestroyClone && (
                <div className="flex items-center justify-between gap-3 rounded-lg border border-destructive/40 bg-destructive/5 p-3 text-xs">
                  <div>
                    <div className="font-medium text-destructive">销毁动态克隆机</div>
                    <div className="text-muted-foreground">
                      仅平台动态克隆生成的测试机支持此操作；将先断电并调用超融合删除 VM，再清理平台记录。
                    </div>
                  </div>
                  <Button
                    size="sm"
                    variant="destructive"
                    disabled={machine.execution_status === 'deleting'}
                    onClick={() => setDestroyOpen(true)}
                  >
                    <Trash2 className="mr-1 size-3.5" />
                    {machine.execution_status === 'deleting' ? '删除中...' : '销毁回收'}
                  </Button>
                </div>
              )}
            </TabsContent>

            <TabsContent value="tasks" className="flex-1 overflow-auto pt-3">
              <div className="rounded-lg border">
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>任务名称</TableHead>
                      <TableHead>状态</TableHead>
                      <TableHead>创建时间</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {tasks.map((t) => (
                      <TableRow key={t.id}>
                        <TableCell>
                          <Link
                            to={`/test/execution/${t.id}`}
                            className="text-xs font-medium text-primary hover:underline"
                            onClick={onClose}
                          >
                            {t.name}
                          </Link>
                        </TableCell>
                        <TableCell>
                          <StatusBadge value={t.result || t.status} />
                        </TableCell>
                        <TableCell className="text-xs text-muted-foreground">{formatTime(t.created_at)}</TableCell>
                      </TableRow>
                    ))}
                    {tasks.length === 0 && (
                      <TableRow>
                        <TableCell colSpan={3} className="py-8 text-center text-xs text-muted-foreground">
                          暂无该机的历史执行任务
                        </TableCell>
                      </TableRow>
                    )}
                  </TableBody>
                </Table>
              </div>
            </TabsContent>
          </Tabs>
        )}
      </SheetContent>

      <Dialog open={destroyOpen} onOpenChange={setDestroyOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>销毁动态克隆测试机 · {machine ? machineDisplayName(machine) : ''}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-1 text-xs">
            <p className="text-muted-foreground">
              确认后将先对虚拟机 <span className="font-mono">{machine?.hci_vm_name || machine?.hci_vm_id}</span>{' '}
              执行断电并向超融合发起删除，随后移除该测试机记录。
            </p>
            <label className="flex items-center gap-2">
              <Checkbox checked={destroyForce} onCheckedChange={(v) => setDestroyForce(Boolean(v))} />
              彻底删除（不进入超融合回收站）
            </label>
            <div className="space-y-1">
              <Label>销毁原因（可选）</Label>
              <Input
                value={destroyReason}
                onChange={(e) => setDestroyReason(e.target.value)}
                placeholder="如：版本回归完成释放临时克隆机"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDestroyOpen(false)}>
              取消
            </Button>
            <Button
              variant="destructive"
              onClick={() => destroyCloneMutation.mutate()}
              disabled={destroyCloneMutation.isPending}
            >
              {destroyCloneMutation.isPending ? '销毁中...' : '确认销毁'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Sheet>
  )
}
