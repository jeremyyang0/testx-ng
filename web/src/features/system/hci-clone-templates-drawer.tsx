import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AlertTriangle,
  CopyPlus,
  Cpu,
  History,
  Layers,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import type { HCICluster, HCIVmTemplate } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Progress } from '@/components/ui/progress'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import { StatusBadge } from '@/shared/status-badge'

const CLONE_TYPE_LABELS: Record<string, string> = {
  link: '链接克隆 (秒级省空间)',
  fast: '快速克隆',
  full: '完整克隆 (独立磁盘)',
}

const ACTION_LABELS: Record<string, string> = {
  clone: '动态克隆',
  resize: '规格改配',
  delete: '回收销毁',
}

const ACTIVE_CLONE_STATUSES = new Set([
  'pending',
  'preparing_template',
  'cloning',
  'configuring',
  'booting',
  'waiting_claim',
])

interface TemplateFormState {
  name: string
  source_vm_id: string
  source_vm_name: string
  source_snapshot_id: string
  source_snapshot_name: string
  os_type: string
  clone_type: string
  name_prefix: string
  project_ids: string[]
  target_group_id: string
  default_power_policy: string
  default_vcpu: number
  min_vcpu: number
  max_vcpu: number
  default_memory_mb: number
  min_memory_mb: number
  max_memory_mb: number
  max_cloned_vms: number
  max_concurrent_cloning: number
  enabled: boolean
  auto_scale_enabled: boolean
  reclaim_mode: string
  reclaim_idle_hours: number
  reclaim_force_delete: boolean
  description: string
}

function emptyTemplateForm(): TemplateFormState {
  return {
    name: '',
    source_vm_id: '',
    source_vm_name: '',
    source_snapshot_id: '',
    source_snapshot_name: '',
    os_type: '',
    clone_type: 'link',
    name_prefix: '',
    project_ids: [],
    target_group_id: '',
    default_power_policy: 'elastic',
    default_vcpu: 4,
    min_vcpu: 2,
    max_vcpu: 16,
    default_memory_mb: 8192,
    min_memory_mb: 4096,
    max_memory_mb: 32768,
    max_cloned_vms: 10,
    max_concurrent_cloning: 2,
    enabled: true,
    auto_scale_enabled: false,
    reclaim_mode: 'keep_stopped',
    reclaim_idle_hours: 24,
    reclaim_force_delete: false,
    description: '',
  }
}

function templateToForm(t: HCIVmTemplate): TemplateFormState {
  return {
    name: t.name,
    source_vm_id: t.source_vm_id,
    source_vm_name: t.source_vm_name || '',
    source_snapshot_id: t.source_snapshot_id || '',
    source_snapshot_name: t.source_snapshot_name || '',
    os_type: t.os_type,
    clone_type: t.clone_type || 'link',
    name_prefix: t.name_prefix || '',
    project_ids: t.project_ids || [],
    target_group_id: t.target_group_id || '',
    default_power_policy: t.default_power_policy || 'elastic',
    default_vcpu: t.default_vcpu || 4,
    min_vcpu: t.min_vcpu || 2,
    max_vcpu: t.max_vcpu || 16,
    default_memory_mb: t.default_memory_mb || 8192,
    min_memory_mb: t.min_memory_mb || 4096,
    max_memory_mb: t.max_memory_mb || 32768,
    max_cloned_vms: t.max_cloned_vms || 10,
    max_concurrent_cloning: t.max_concurrent_cloning || 2,
    enabled: t.enabled,
    auto_scale_enabled: t.auto_scale_enabled,
    reclaim_mode: t.reclaim_mode || 'keep_stopped',
    reclaim_idle_hours: t.reclaim_idle_hours || 24,
    reclaim_force_delete: Boolean(t.reclaim_force_delete),
    description: t.description || '',
  }
}

export function HCICloneTemplatesDrawer({
  cluster,
  onClose,
}: {
  cluster: HCICluster | null
  onClose: () => void
}) {
  const qc = useQueryClient()
  const open = Boolean(cluster)
  const clusterId = cluster?.id || ''

  const [tab, setTab] = useState<'templates' | 'ops'>('templates')
  const [tplDialogOpen, setTplDialogOpen] = useState(false)
  const [editingTpl, setEditingTpl] = useState<HCIVmTemplate | null>(null)
  const [tplForm, setTplForm] = useState<TemplateFormState>(emptyTemplateForm)

  const [cloneTarget, setCloneTarget] = useState<HCIVmTemplate | null>(null)
  const [cloneCount, setCloneCount] = useState(1)
  const [cloneTypeOverride, setCloneTypeOverride] = useState('link')
  const [clonePrefix, setClonePrefix] = useState('')
  const [clonePolicy, setClonePolicy] = useState('elastic')
  const [cloneProjects, setCloneProjects] = useState<string[]>([])
  const [cloneReason, setCloneReason] = useState('')

  const {
    data: limits,
    isFetching: loadingLimits,
    refetch: refetchLimits,
  } = useQuery({
    queryKey: ['hci-clone-limits', clusterId],
    queryFn: () => api.getHCICloneLimits(clusterId, false),
    enabled: open,
  })

  const {
    data: templates = [],
    isFetching: loadingTemplates,
    refetch: refetchTemplates,
  } = useQuery({
    queryKey: ['hci-templates', clusterId],
    queryFn: () => api.listHCITemplates(clusterId),
    enabled: open,
  })

  const {
    data: cloneOps = [],
    isFetching: loadingOps,
    refetch: refetchOps,
  } = useQuery({
    queryKey: ['hci-clone-ops', clusterId],
    queryFn: () => api.listHCICloneOperations(clusterId, 100),
    enabled: open,
    refetchInterval: (q) => {
      const rows = q.state.data || []
      return rows.some((o) => ACTIVE_CLONE_STATUSES.has(o.status)) ? 2000 : false
    },
  })

  // 打开动态克隆抽屉时先用缓存快照秒开，同时静默后台预热一次实盘算力上限（不阻塞用户点击）
  useEffect(() => {
    if (!open || !clusterId) return
    let cancelled = false
    void api
      .getHCICloneLimits(clusterId, true)
      .then((fresh) => {
        if (!cancelled) {
          qc.setQueryData(['hci-clone-limits', clusterId], fresh)
        }
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [open, clusterId, qc])

  // VM 清单、资源分组与机器池仅在打开「新建/编辑模板」或「手动克隆」弹窗时按需加载，避免打开抽屉时无意义直连 SCP
  const { data: vms = [] } = useQuery({
    queryKey: ['hci-cluster-vms', clusterId],
    queryFn: () => api.listHCIClusterVMs(clusterId),
    enabled: open && tplDialogOpen,
    staleTime: 30_000,
  })

  const { data: groups = [] } = useQuery({
    queryKey: ['hci-cluster-groups', clusterId],
    queryFn: () => api.listHCIClusterGroups(clusterId),
    enabled: open && tplDialogOpen && cluster?.provider_type !== 'generic_http',
    staleTime: 60_000,
  })

  const { data: projects = [] } = useQuery({
    queryKey: ['projects'],
    queryFn: api.listProjects,
    enabled: open && (tplDialogOpen || Boolean(cloneTarget)),
  })

  const { data: machines = [] } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    enabled: open && tplDialogOpen,
  })

  const { data: snapshots = [], isFetching: loadingSnaps } = useQuery({
    queryKey: ['hci-vm-snapshots', clusterId, tplForm.source_vm_id],
    queryFn: () => api.listHCIVMSnapshots(clusterId, tplForm.source_vm_id),
    enabled: open && tplDialogOpen && Boolean(tplForm.source_vm_id),
  })

  const osSuggestions = useMemo(() => {
    const set = new Set<string>()
    for (const m of machines) {
      if (m.os_type && m.os_type.toLowerCase() !== 'unknown') set.add(m.os_type)
    }
    for (const vm of vms) {
      if (vm.bound_os_type) set.add(vm.bound_os_type)
    }
    return Array.from(set).sort()
  }, [machines, vms])

  const refreshLimitsMutation = useMutation({
    mutationFn: () => api.getHCICloneLimits(clusterId, true),
    onSuccess: (data) => {
      qc.setQueryData(['hci-clone-limits', clusterId], data)
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
      toast.success('已刷新超融合实时算力上限')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const saveTplMutation = useMutation({
    mutationFn: () => {
      const payload = {
        name: tplForm.name.trim(),
        source_vm_id: tplForm.source_vm_id.trim(),
        source_vm_name: tplForm.source_vm_name.trim(),
        source_snapshot_id: tplForm.source_snapshot_id.trim(),
        source_snapshot_name: tplForm.source_snapshot_name.trim(),
        os_type: tplForm.os_type.trim(),
        clone_type: tplForm.clone_type,
        name_prefix: tplForm.name_prefix.trim(),
        project_ids: tplForm.project_ids,
        target_group_id: tplForm.target_group_id.trim(),
        default_power_policy: tplForm.default_power_policy,
        default_vcpu: Number(tplForm.default_vcpu) || 4,
        min_vcpu: Number(tplForm.min_vcpu) || 2,
        max_vcpu: Number(tplForm.max_vcpu) || 16,
        default_memory_mb: Number(tplForm.default_memory_mb) || 8192,
        min_memory_mb: Number(tplForm.min_memory_mb) || 4096,
        max_memory_mb: Number(tplForm.max_memory_mb) || 32768,
        max_cloned_vms: Number(tplForm.max_cloned_vms) || 10,
        max_concurrent_cloning: Number(tplForm.max_concurrent_cloning) || 2,
        enabled: tplForm.enabled,
        auto_scale_enabled: tplForm.auto_scale_enabled,
        reclaim_mode: tplForm.reclaim_mode,
        reclaim_idle_hours: Number(tplForm.reclaim_idle_hours) || 24,
        reclaim_force_delete: tplForm.reclaim_force_delete,
        description: tplForm.description.trim(),
      }
      return editingTpl
        ? api.updateHCITemplate(clusterId, editingTpl.id, payload)
        : api.createHCITemplate(clusterId, payload)
    },
    onSuccess: () => {
      toast.success(editingTpl ? '动态克隆模板已更新' : '动态克隆模板已创建')
      setTplDialogOpen(false)
      void qc.invalidateQueries({ queryKey: ['hci-templates', clusterId] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteTplMutation = useMutation({
    mutationFn: (tplId: string) => api.deleteHCITemplate(clusterId, tplId),
    onSuccess: () => {
      toast.success('克隆模板已删除')
      void qc.invalidateQueries({ queryKey: ['hci-templates', clusterId] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const manualCloneMutation = useMutation({
    mutationFn: () =>
      api.manualCloneFromTemplate(clusterId, cloneTarget!.id, {
        count: Math.max(1, Number(cloneCount) || 1),
        clone_type: cloneTypeOverride,
        name_prefix: clonePrefix.trim(),
        project_ids: cloneProjects,
        power_policy: clonePolicy,
        reason: cloneReason.trim(),
      }),
    onSuccess: (ops) => {
      toast.success(`已发起 ${ops.length} 台动态克隆任务，将在克隆开机后自动通过 MAC 认领入池`)
      setCloneTarget(null)
      setTab('ops')
      void qc.invalidateQueries({ queryKey: ['hci-templates', clusterId] })
      void qc.invalidateQueries({ queryKey: ['hci-clone-ops', clusterId] })
      void qc.invalidateQueries({ queryKey: ['hci-clone-limits', clusterId] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const openCreateTpl = () => {
    setEditingTpl(null)
    setTplForm(emptyTemplateForm())
    setTplDialogOpen(true)
  }

  const openEditTpl = (t: HCIVmTemplate) => {
    setEditingTpl(t)
    setTplForm(templateToForm(t))
    setTplDialogOpen(true)
  }

  const openManualClone = (t: HCIVmTemplate) => {
    setCloneTarget(t)
    setCloneCount(1)
    setCloneTypeOverride(t.clone_type || 'link')
    setClonePrefix(t.name_prefix || t.os_type || '')
    setClonePolicy(t.default_power_policy || 'elastic')
    setCloneProjects(t.project_ids || [])
    setCloneReason('')
  }

  const handleSelectSourceVM = (vmId: string) => {
    const vm = vms.find((v) => v.vm_id === vmId)
    setTplForm((prev) => ({
      ...prev,
      source_vm_id: vmId,
      source_vm_name: vm?.name || '',
      source_snapshot_id: '',
      source_snapshot_name: '',
      os_type: prev.os_type || vm?.bound_os_type || vm?.os_family || '',
      name_prefix: prev.name_prefix || (vm?.name ? `${vm.name}-auto` : ''),
      default_vcpu: vm?.vcpu || prev.default_vcpu,
      min_vcpu: Math.min(prev.min_vcpu, vm?.vcpu || prev.default_vcpu),
      max_vcpu: Math.max(prev.max_vcpu, vm?.vcpu || prev.default_vcpu),
      default_memory_mb: vm?.memory_mb || prev.default_memory_mb,
      min_memory_mb: Math.min(prev.min_memory_mb, vm?.memory_mb || prev.default_memory_mb),
      max_memory_mb: Math.max(prev.max_memory_mb, vm?.memory_mb || prev.default_memory_mb),
    }))
  }

  const toggleProjectIn = (list: string[], pid: string) =>
    list.includes(pid) ? list.filter((x) => x !== pid) : [...list, pid]

  const reqCloneVcpu = (cloneTarget?.default_vcpu || 4) * Math.max(1, cloneCount)
  const reqCloneMem = (cloneTarget?.default_memory_mb || 8192) * Math.max(1, cloneCount)
  const capacityExceeded =
    Boolean(limits?.has_capacity_snapshot) &&
    (reqCloneVcpu > (limits?.cluster_free_vcpu ?? 0) || reqCloneMem > (limits?.cluster_free_memory_mb ?? 0))

  return (
    <>
      <Sheet open={open} onOpenChange={(v) => !v && onClose()}>
        <SheetContent className="flex w-full flex-col overflow-hidden sm:max-w-5xl data-[side=right]:sm:max-w-5xl">
          <SheetHeader className="flex flex-row items-center justify-between gap-2 pr-10">
            <SheetTitle className="flex items-center gap-2">
              <Layers className="size-4" />
              动态克隆模板与扩容流水 · {cluster?.name}
            </SheetTitle>
            <div className="flex items-center gap-2">
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  refreshLimitsMutation.mutate()
                  void refetchTemplates()
                  void refetchOps()
                }}
                disabled={loadingLimits || loadingTemplates || refreshLimitsMutation.isPending}
              >
                <RefreshCw
                  className={`mr-1 size-3.5 ${loadingLimits || refreshLimitsMutation.isPending ? 'animate-spin' : ''}`}
                />
                刷新余量
              </Button>
              <Button size="sm" onClick={openCreateTpl}>
                <Plus className="mr-1 size-3.5" /> 新建模板
              </Button>
            </div>
          </SheetHeader>

          {/* 集群硬件上限与余量概览条 */}
          {limits && (
            <div className="grid gap-2 rounded-lg border bg-muted/25 p-3 text-xs sm:grid-cols-4">
              <div>
                <div className="text-muted-foreground">单宿主机上限 (单机封顶)</div>
                <div className="mt-0.5 font-mono font-semibold tabular-nums">
                  {limits.single_vm_max_vcpu} 核 / {(limits.single_vm_max_memory_mb / 1024).toFixed(0)} GB
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">集群当前可配余量</div>
                <div className="mt-0.5 font-mono font-semibold tabular-nums">
                  {limits.cluster_free_vcpu} 核 / {(limits.cluster_free_memory_mb / 1024).toFixed(1)} GB
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">在途克隆占位</div>
                <div className="mt-0.5 font-mono font-semibold tabular-nums">
                  {limits.in_flight_clone_count} 台 ({limits.in_flight_clone_vcpu}c /{' '}
                  {(limits.in_flight_clone_memory_mb / 1024).toFixed(1)}G)
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">物理 CPU 负载</div>
                <div className="mt-0.5 flex items-center gap-1.5 font-mono font-semibold tabular-nums">
                  {limits.cpu_usage_percent != null ? `${limits.cpu_usage_percent.toFixed(1)}%` : '-'}
                  {limits.cpu_usage_blocked && (
                    <Badge variant="destructive" className="px-1.5 py-0 text-[10px]">
                      已熔断
                    </Badge>
                  )}
                </div>
              </div>
            </div>
          )}

          <Tabs
            value={tab}
            onValueChange={(v) => setTab(v as 'templates' | 'ops')}
            className="flex min-h-0 flex-1 flex-col overflow-hidden"
          >
            <TabsList className="grid w-full grid-cols-2">
              <TabsTrigger value="templates">
                <CopyPlus className="mr-1.5 size-3.5" /> 动态克隆模板 ({templates.length})
              </TabsTrigger>
              <TabsTrigger value="ops">
                <History className="mr-1.5 size-3.5" /> 克隆 / 改配 / 回收流水 ({cloneOps.length})
              </TabsTrigger>
            </TabsList>

            <TabsContent value="templates" className="mt-3 flex-1 overflow-auto">
              {templates.length === 0 ? (
                <div className="flex flex-col items-center justify-center gap-3 rounded-lg border border-dashed py-14 text-center">
                  <Layers className="size-8 text-muted-foreground/50" />
                  <div className="text-sm font-medium">尚未配置动态克隆模板</div>
                  <p className="max-w-md text-xs text-muted-foreground">
                    将预装 PZAgent 的纯净测试机（或其快照）配置为克隆模板后，支持一键批量链接克隆扩容，或在任务算力不足时自动弹性扩容并在闲置后回收。
                  </p>
                  <Button size="sm" onClick={openCreateTpl}>
                    <Plus className="mr-1 size-3.5" /> 创建首个克隆模板
                  </Button>
                </div>
              ) : (
                <div className="space-y-3">
                  {templates.map((tpl) => {
                    const used = tpl.cloned_total + tpl.active_cloning
                    const pct = Math.min(100, Math.round((used / Math.max(1, tpl.max_cloned_vms)) * 100))
                    return (
                      <div key={tpl.id} className="rounded-lg border p-3.5 text-xs">
                        <div className="flex flex-wrap items-start justify-between gap-2">
                          <div className="space-y-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-sm font-semibold">{tpl.name}</span>
                              <Badge variant="secondary">{tpl.os_type}</Badge>
                              <Badge variant="outline">{CLONE_TYPE_LABELS[tpl.clone_type] || tpl.clone_type}</Badge>
                              {!tpl.enabled && <Badge variant="outline">已停用</Badge>}
                              {tpl.auto_scale_enabled && (
                                <Badge className="bg-emerald-600/15 text-emerald-700 hover:bg-emerald-600/20 dark:text-emerald-300">
                                  自动弹性扩容
                                </Badge>
                              )}
                              {tpl.reclaim_mode === 'delete_after_idle' ? (
                                <Badge variant="outline" className="border-amber-500/50 text-amber-700 dark:text-amber-300">
                                  关机 {tpl.reclaim_idle_hours}h 自动销毁{tpl.reclaim_force_delete ? '（彻底删）' : ''}
                                </Badge>
                              ) : (
                                <Badge variant="outline">闲置保留关机复用</Badge>
                              )}
                            </div>
                            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted-foreground">
                              <span>
                                源机：<span className="font-mono">{tpl.source_vm_name || tpl.source_vm_id}</span>
                              </span>
                              {tpl.source_snapshot_id && (
                                <span>快照：{tpl.source_snapshot_name || tpl.source_snapshot_id}</span>
                              )}
                              <span>
                                规格：{tpl.default_vcpu}c / {(tpl.default_memory_mb / 1024).toFixed(0)}G
                              </span>
                              <span>前缀：{tpl.name_prefix}</span>
                              <span>并发上限：{tpl.max_concurrent_cloning} 台</span>
                              {(tpl.project_names || []).length > 0 && (
                                <span>归属项目：{tpl.project_names?.join(', ')}</span>
                              )}
                            </div>
                          </div>

                          <div className="flex items-center gap-1.5">
                            <Button
                              size="sm"
                              onClick={() => openManualClone(tpl)}
                              disabled={!tpl.enabled || tpl.remaining_quota <= 0}
                            >
                              <CopyPlus className="mr-1 size-3.5" /> 立即克隆
                            </Button>
                            <Button size="icon" variant="ghost" title="编辑模板" onClick={() => openEditTpl(tpl)}>
                              <Pencil className="size-3.5" />
                            </Button>
                            <Button
                              size="icon"
                              variant="ghost"
                              className="text-destructive hover:text-destructive"
                              title="删除模板"
                              onClick={() => {
                                if (window.confirm(`确认删除动态克隆模板「${tpl.name}」？（已克隆的测试机不会被删除）`)) {
                                  deleteTplMutation.mutate(tpl.id)
                                }
                              }}
                              disabled={deleteTplMutation.isPending}
                            >
                              <Trash2 className="size-3.5" />
                            </Button>
                          </div>
                        </div>

                        <div className="mt-3 space-y-1">
                          <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                            <span>
                              配额使用：{used} / {tpl.max_cloned_vms} 台（运行 {tpl.cloned_running} · 关机{' '}
                              {tpl.cloned_stopped} · 克隆中 {tpl.active_cloning}）
                            </span>
                            <span>剩余配额：{tpl.remaining_quota} 台</span>
                          </div>
                          <Progress value={pct} className="h-1.5" />
                        </div>
                      </div>
                    )
                  })}
                </div>
              )}
            </TabsContent>

            <TabsContent value="ops" className="mt-3 flex-1 overflow-auto">
              <div className="mb-2 flex justify-end">
                <Button size="sm" variant="outline" onClick={() => refetchOps()} disabled={loadingOps}>
                  <RefreshCw className={`mr-1 size-3.5 ${loadingOps ? 'animate-spin' : ''}`} /> 刷新流水
                </Button>
              </div>
              <div className="rounded-lg border">
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>时间</TableHead>
                      <TableHead>动作 / 来源</TableHead>
                      <TableHead>目标 VM / 认领机器</TableHead>
                      <TableHead>规格 / MAC</TableHead>
                      <TableHead>状态</TableHead>
                      <TableHead>说明 / 错误</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {cloneOps.map((op) => (
                      <TableRow key={op.id}>
                        <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                          {formatTime(op.created_at)}
                        </TableCell>
                        <TableCell className="text-xs">
                          <Badge variant="outline" className="mr-1">
                            {ACTION_LABELS[op.action] || op.action}
                          </Badge>
                          <span className="text-muted-foreground">{op.trigger_source}</span>
                        </TableCell>
                        <TableCell className="text-xs">
                          <div className="font-medium">{op.target_vm_name}</div>
                          {op.new_vm_id && <div className="font-mono text-[11px] text-muted-foreground">{op.new_vm_id}</div>}
                          {op.claimed_machine_code && (
                            <Badge variant="secondary" className="mt-0.5 font-mono text-[10px]">
                              已认领: {op.claimed_machine_code}
                            </Badge>
                          )}
                        </TableCell>
                        <TableCell className="font-mono text-[11px] text-muted-foreground">
                          <div>
                            {op.target_vcpu}c / {(op.target_memory_mb / 1024).toFixed(0)}G
                          </div>
                          {(op.new_mac_addresses || []).length > 0 && (
                            <div>{op.new_mac_addresses?.join(', ')}</div>
                          )}
                        </TableCell>
                        <TableCell>
                          <StatusBadge value={op.status} />
                        </TableCell>
                        <TableCell
                          className="max-w-xs truncate text-xs text-muted-foreground"
                          title={op.error_message || op.reason}
                        >
                          <span className={op.error_message ? 'text-destructive' : ''}>
                            {op.error_message || op.reason || '-'}
                          </span>
                        </TableCell>
                      </TableRow>
                    ))}
                    {cloneOps.length === 0 && (
                      <TableRow>
                        <TableCell colSpan={6} className="py-8 text-center text-xs text-muted-foreground">
                          暂无动态克隆、改配或销毁回收记录
                        </TableCell>
                      </TableRow>
                    )}
                  </TableBody>
                </Table>
              </div>
            </TabsContent>
          </Tabs>
        </SheetContent>
      </Sheet>

      {/* 新建 / 编辑克隆模板 Dialog */}
      <Dialog open={tplDialogOpen} onOpenChange={setTplDialogOpen}>
        <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>{editingTpl ? `编辑动态克隆模板 · ${editingTpl.name}` : '新建动态克隆模板'}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 text-xs">
            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label>模板名称</Label>
                <Input
                  value={tplForm.name}
                  onChange={(e) => setTplForm({ ...tplForm, name: e.target.value })}
                  placeholder="如：Win10 链接克隆模板"
                />
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  目标系统标识 (os_type)
                  <HelpTip content="必须与克隆机内 PZAgent 上报的 os_type 一致，否则自动弹性扩容将触发防循环熔断。" />
                </Label>
                <Input
                  value={tplForm.os_type}
                  onChange={(e) => setTplForm({ ...tplForm, os_type: e.target.value })}
                  placeholder="如：Win10 / 麒麟(x86) / Linux"
                />
                {osSuggestions.length > 0 && (
                  <div className="flex flex-wrap gap-1 pt-0.5">
                    {osSuggestions.slice(0, 6).map((os) => (
                      <button
                        key={os}
                        type="button"
                        className="rounded border px-1.5 py-0.5 text-[10px] hover:bg-muted"
                        onClick={() => setTplForm({ ...tplForm, os_type: os })}
                      >
                        {os}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label>源模板虚拟机</Label>
                {vms.length > 0 ? (
                  <Select value={tplForm.source_vm_id} onValueChange={handleSelectSourceVM}>
                    <SelectTrigger>
                      <SelectValue placeholder="选择预装 PZAgent 的模板 VM" />
                    </SelectTrigger>
                    <SelectContent>
                      {vms.map((vm) => (
                        <SelectItem key={vm.vm_id} value={vm.vm_id}>
                          {vm.name} · {vm.vcpu}c/{(vm.memory_mb / 1024).toFixed(0)}G · {vm.power_state}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                ) : (
                  <Input
                    value={tplForm.source_vm_id}
                    onChange={(e) => setTplForm({ ...tplForm, source_vm_id: e.target.value })}
                    placeholder="输入超融合 VM ID"
                  />
                )}
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  源快照（可选）
                  <HelpTip content="留空将直接基于模板 VM 当前磁盘克隆；选择干净快照可保证每台新机初始环境完全一致。" />
                </Label>
                <Select
                  value={tplForm.source_snapshot_id || '__none__'}
                  onValueChange={(v) => {
                    if (v === '__none__') {
                      setTplForm({ ...tplForm, source_snapshot_id: '', source_snapshot_name: '' })
                    } else {
                      const s = snapshots.find((x) => x.snapshot_id === v)
                      setTplForm({ ...tplForm, source_snapshot_id: v, source_snapshot_name: s?.name || '' })
                    }
                  }}
                  disabled={!tplForm.source_vm_id || loadingSnaps}
                >
                  <SelectTrigger>
                    <SelectValue placeholder={loadingSnaps ? '加载快照中...' : '不使用快照（直接克隆当前盘）'} />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="__none__">不使用快照（直接克隆当前盘）</SelectItem>
                    {snapshots.map((s) => (
                      <SelectItem key={s.snapshot_id} value={s.snapshot_id}>
                        {s.name}
                        {s.is_latest ? ' [最新]' : ''}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="grid gap-3 sm:grid-cols-3">
              <div className="space-y-1.5">
                <Label>克隆方式</Label>
                <Select value={tplForm.clone_type} onValueChange={(v) => setTplForm({ ...tplForm, clone_type: v })}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="link">链接克隆 (link)</SelectItem>
                    <SelectItem value="fast">快速克隆 (fast)</SelectItem>
                    <SelectItem value="full">完整克隆 (full)</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>新机命名前缀</Label>
                <Input
                  value={tplForm.name_prefix}
                  onChange={(e) => setTplForm({ ...tplForm, name_prefix: e.target.value })}
                  placeholder="如：win10-auto"
                />
              </div>
              <div className="space-y-1.5">
                <Label>默认电源策略</Label>
                <Select
                  value={tplForm.default_power_policy}
                  onValueChange={(v) => setTplForm({ ...tplForm, default_power_policy: v })}
                >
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
            </div>

            <div className="grid gap-3 sm:grid-cols-3">
              <div className="space-y-1.5">
                <Label>最大克隆总数</Label>
                <Input
                  type="number"
                  min={1}
                  max={1000}
                  value={tplForm.max_cloned_vms}
                  onChange={(e) => setTplForm({ ...tplForm, max_cloned_vms: Number(e.target.value) })}
                />
              </div>
              <div className="space-y-1.5">
                <Label>最大并发克隆数</Label>
                <Input
                  type="number"
                  min={1}
                  max={20}
                  value={tplForm.max_concurrent_cloning}
                  onChange={(e) => setTplForm({ ...tplForm, max_concurrent_cloning: Number(e.target.value) })}
                />
              </div>
              <div className="space-y-1.5">
                <Label>目标分组（可选）</Label>
                {groups.length > 0 ? (
                  <Select
                    value={tplForm.target_group_id || '__default__'}
                    onValueChange={(v) => setTplForm({ ...tplForm, target_group_id: v === '__default__' ? '' : v })}
                  >
                    <SelectTrigger>
                      <SelectValue placeholder="沿用集群/源机分组" />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="__default__">沿用集群 / 源机分组</SelectItem>
                      {groups.map((g) => (
                        <SelectItem key={g.id} value={g.id}>
                          {g.path || g.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                ) : (
                  <Input
                    value={tplForm.target_group_id}
                    onChange={(e) => setTplForm({ ...tplForm, target_group_id: e.target.value })}
                    placeholder="留空沿用集群分组"
                  />
                )}
              </div>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label>允许改配核数范围 (min ~ max vCPU)</Label>
                <div className="flex items-center gap-2">
                  <Input
                    type="number"
                    min={1}
                    value={tplForm.min_vcpu}
                    onChange={(e) => setTplForm({ ...tplForm, min_vcpu: Number(e.target.value) })}
                  />
                  <span>~</span>
                  <Input
                    type="number"
                    min={1}
                    value={tplForm.max_vcpu}
                    onChange={(e) => setTplForm({ ...tplForm, max_vcpu: Number(e.target.value) })}
                  />
                </div>
              </div>
              <div className="space-y-1.5">
                <Label>允许改配内存范围 (min ~ max MB)</Label>
                <div className="flex items-center gap-2">
                  <Input
                    type="number"
                    min={512}
                    step={1024}
                    value={tplForm.min_memory_mb}
                    onChange={(e) => setTplForm({ ...tplForm, min_memory_mb: Number(e.target.value) })}
                  />
                  <span>~</span>
                  <Input
                    type="number"
                    min={512}
                    step={1024}
                    value={tplForm.max_memory_mb}
                    onChange={(e) => setTplForm({ ...tplForm, max_memory_mb: Number(e.target.value) })}
                  />
                </div>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                默认关联项目（认领后自动授权给勾选项目）
                <HelpTip content="仅勾选的项目会使用该模板自动扩容与复用存量关机克隆机；未勾选任何项目则代表不绑定任何项目，不参与自动克隆。" />
              </Label>
              <div className="grid max-h-28 grid-cols-2 gap-1.5 overflow-y-auto rounded-md border p-2">
                {projects.map((p) => (
                  <label key={p.id} className="flex cursor-pointer items-center gap-2">
                    <Checkbox
                      checked={tplForm.project_ids.includes(p.id)}
                      onCheckedChange={() =>
                        setTplForm({ ...tplForm, project_ids: toggleProjectIn(tplForm.project_ids, p.id) })
                      }
                    />
                    <span className="truncate">{p.name}</span>
                  </label>
                ))}
                {projects.length === 0 && <span className="text-muted-foreground">暂无项目</span>}
              </div>
            </div>

            <div className="grid gap-3 rounded-lg border bg-muted/20 p-3 sm:grid-cols-2">
              <div className="flex items-center justify-between">
                <Label>启用此模板</Label>
                <Switch checked={tplForm.enabled} onCheckedChange={(v) => setTplForm({ ...tplForm, enabled: v })} />
              </div>
              <div className="flex items-center justify-between">
                <Label className="inline-flex items-center gap-1">
                  算力不足时自动扩容
                  <HelpTip content="当存量关机测试机全部唤醒后仍满足不了任务并行度需求时，编排器将自动按此模板克隆新机。" />
                </Label>
                <Switch
                  checked={tplForm.auto_scale_enabled}
                  onCheckedChange={(v) => setTplForm({ ...tplForm, auto_scale_enabled: v })}
                />
              </div>
              <div className="space-y-1.5">
                <Label>第二阶段回收策略</Label>
                <Select
                  value={tplForm.reclaim_mode}
                  onValueChange={(v) => setTplForm({ ...tplForm, reclaim_mode: v })}
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="keep_stopped">仅保留关机复用（默认）</SelectItem>
                    <SelectItem value="delete_after_idle">关机超期自动销毁回收</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              {tplForm.reclaim_mode === 'delete_after_idle' && (
                <div className="space-y-1.5">
                  <Label>关机超期销毁阈值 (小时)</Label>
                  <div className="flex items-center gap-3">
                    <Input
                      type="number"
                      min={1}
                      value={tplForm.reclaim_idle_hours}
                      onChange={(e) => setTplForm({ ...tplForm, reclaim_idle_hours: Number(e.target.value) })}
                    />
                    <label className="flex shrink-0 items-center gap-1.5">
                      <Checkbox
                        checked={tplForm.reclaim_force_delete}
                        onCheckedChange={(v) => setTplForm({ ...tplForm, reclaim_force_delete: Boolean(v) })}
                      />
                      彻底删除
                    </label>
                  </div>
                </div>
              )}
            </div>

            <div className="space-y-1.5">
              <Label>备注</Label>
              <Textarea
                rows={2}
                value={tplForm.description}
                onChange={(e) => setTplForm({ ...tplForm, description: e.target.value })}
                placeholder="可选说明"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setTplDialogOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveTplMutation.mutate()} disabled={saveTplMutation.isPending}>
              {saveTplMutation.isPending ? '保存中...' : '保存模板'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 手动触发克隆 Dialog */}
      <Dialog open={Boolean(cloneTarget)} onOpenChange={(v) => !v && setCloneTarget(null)}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <CopyPlus className="size-4" /> 手动动态克隆 · {cloneTarget?.name}
            </DialogTitle>
          </DialogHeader>
          {cloneTarget && (
            <div className="space-y-3 text-xs">
              <div className="rounded-md border bg-muted/25 p-3">
                <div className="flex items-center justify-between">
                  <span className="inline-flex items-center gap-1 text-muted-foreground">
                    <Cpu className="size-3.5" /> 沿用模板机规格
                  </span>
                  <span className="font-mono font-semibold">
                    {cloneTarget.default_vcpu} 核 / {(cloneTarget.default_memory_mb / 1024).toFixed(0)} GB
                  </span>
                </div>
                <div className="mt-1 flex items-center justify-between text-muted-foreground">
                  <span>本次预计占用 ({cloneCount} 台)</span>
                  <span className={`font-mono ${capacityExceeded ? 'font-semibold text-destructive' : ''}`}>
                    {reqCloneVcpu} 核 / {(reqCloneMem / 1024).toFixed(1)} GB（剩余配额 {cloneTarget.remaining_quota} 台）
                  </span>
                </div>
              </div>

              {capacityExceeded && (
                <div className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-2.5 text-destructive">
                  <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                  <span>
                    本次克隆需求超出集群当前可配余量（余 {limits?.cluster_free_vcpu} 核 /{' '}
                    {((limits?.cluster_free_memory_mb || 0) / 1024).toFixed(1)} GB），请调小数量或释放空闲机后再试。
                  </span>
                </div>
              )}

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>克隆数量 (≤ 剩余配额 {cloneTarget.remaining_quota} / 并发 {cloneTarget.max_concurrent_cloning})</Label>
                  <Input
                    type="number"
                    min={1}
                    max={Math.max(1, Math.min(cloneTarget.remaining_quota, cloneTarget.max_concurrent_cloning))}
                    value={cloneCount}
                    onChange={(e) => setCloneCount(Math.max(1, Number(e.target.value) || 1))}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>克隆方式</Label>
                  <Select value={cloneTypeOverride} onValueChange={setCloneTypeOverride}>
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="link">链接克隆 (link)</SelectItem>
                      <SelectItem value="fast">快速克隆 (fast)</SelectItem>
                      <SelectItem value="full">完整克隆 (full)</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>命名前缀</Label>
                  <Input value={clonePrefix} onChange={(e) => setClonePrefix(e.target.value)} />
                </div>
                <div className="space-y-1.5">
                  <Label>电源策略</Label>
                  <Select value={clonePolicy} onValueChange={setClonePolicy}>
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
              </div>

              <div className="space-y-1.5">
                <Label>关联项目</Label>
                <div className="grid max-h-24 grid-cols-2 gap-1.5 overflow-y-auto rounded-md border p-2">
                  {projects.map((p) => (
                    <label key={p.id} className="flex cursor-pointer items-center gap-2">
                      <Checkbox
                        checked={cloneProjects.includes(p.id)}
                        onCheckedChange={() => setCloneProjects(toggleProjectIn(cloneProjects, p.id))}
                      />
                      <span className="truncate">{p.name}</span>
                    </label>
                  ))}
                </div>
              </div>

              <div className="space-y-1.5">
                <Label>扩容原因（可选）</Label>
                <Input
                  value={cloneReason}
                  onChange={(e) => setCloneReason(e.target.value)}
                  placeholder="如：大版本回归扩容"
                />
              </div>
            </div>
          )}
          <DialogFooter>
            <Button variant="outline" onClick={() => setCloneTarget(null)}>
              取消
            </Button>
            <Button
              onClick={() => manualCloneMutation.mutate()}
              disabled={manualCloneMutation.isPending || capacityExceeded}
            >
              {manualCloneMutation.isPending ? '发起中...' : `确认克隆 ${cloneCount} 台`}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
