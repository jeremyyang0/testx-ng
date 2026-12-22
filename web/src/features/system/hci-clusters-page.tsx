import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  Activity,
  CheckCircle2,
  Cpu,
  Eye,
  FolderTree,
  History,
  Layers,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Server,
  ServerCog,
  Trash2,
  Wifi,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import type { HCICluster, HCIReconcilePreview, HCISyncResult } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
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
import { HelpTip } from '@/shared/help-tip'
import { StatusBadge } from '@/shared/status-badge'
import { HCICloneTemplatesDrawer } from './hci-clone-templates-drawer'

const PROVIDER_LABELS: Record<string, string> = {
  sangfor_scp: '深信服 SCP 直连',
  generic_http: '标准 HTTP 适配器',
  mock: 'Mock 演练驱动',
}

const AUTH_LABELS: Record<string, string> = {
  sangfor_ec2: 'EC2 AK/SK',
  sangfor_token: 'RSA Token',
  bearer_token: 'Bearer',
  api_key: 'API Key',
  basic: 'Basic',
  custom_headers: '自定义头',
  none: '无鉴权',
}

const AUTH_OPTIONS_BY_PROVIDER: Record<string, Array<{ value: string; label: string }>> = {
  sangfor_scp: [
    { value: 'sangfor_ec2', label: 'EC2 AK/SK 签名（推荐）' },
    { value: 'sangfor_token', label: '账号密码 RSA Token' },
  ],
  generic_http: [
    { value: 'bearer_token', label: 'Bearer Token' },
    { value: 'api_key', label: 'API Key 请求头' },
    { value: 'basic', label: 'HTTP Basic' },
    { value: 'custom_headers', label: '自定义请求头' },
    { value: 'none', label: '无鉴权' },
  ],
  mock: [{ value: 'none', label: '无需鉴权' }],
}

interface ClusterFormState {
  name: string
  provider_type: string
  base_url: string
  auth_type: string
  auth_username: string
  auth_secret: string
  clear_auth_secret: boolean
  auth_header_name: string
  verify_ssl: boolean
  timeout_seconds: number
  enabled: boolean
  auto_schedule_enabled: boolean
  description: string
  // Sangfor / Provider options
  group_name: string
  group_id: string
  az_id: string
  project_id: string
  region: string
  service: string
  include_child_groups: boolean
  auto_bind_enabled: boolean
  auto_bind_default_policy: string
  // Budgets & Guardrails
  max_vcpu_budget: string
  max_memory_mb_budget: string
  max_running_vms: string
  min_free_vcpu_reserve: number
  min_free_memory_mb_reserve: number
  max_cpu_usage_percent: number
  max_concurrent_booting: number
  idle_shutdown_minutes: number
  min_boot_hold_minutes: number
  boot_timeout_seconds: number
  graceful_shutdown_timeout_seconds: number
  warm_standby_count: number
}

function defaultForm(): ClusterFormState {
  return {
    name: '',
    provider_type: 'sangfor_scp',
    base_url: '',
    auth_type: 'sangfor_ec2',
    auth_username: '',
    auth_secret: '',
    clear_auth_secret: false,
    auth_header_name: 'X-API-Key',
    verify_ssl: false,
    timeout_seconds: 30,
    enabled: true,
    auto_schedule_enabled: false,
    description: '',
    group_name: '',
    group_id: '',
    az_id: '',
    project_id: '',
    region: 'cn-south-1',
    service: 'open-api',
    include_child_groups: true,
    auto_bind_enabled: false,
    auto_bind_default_policy: 'elastic',
    max_vcpu_budget: '',
    max_memory_mb_budget: '',
    max_running_vms: '',
    min_free_vcpu_reserve: 4,
    min_free_memory_mb_reserve: 4096,
    max_cpu_usage_percent: 85,
    max_concurrent_booting: 3,
    idle_shutdown_minutes: 10,
    min_boot_hold_minutes: 5,
    boot_timeout_seconds: 240,
    graceful_shutdown_timeout_seconds: 90,
    warm_standby_count: 0,
  }
}

function clusterToForm(c: HCICluster): ClusterFormState {
  const opts = c.provider_options || {}
  return {
    name: c.name,
    provider_type: c.provider_type,
    base_url: c.base_url || '',
    auth_type: c.auth_type || 'sangfor_ec2',
    auth_username: c.auth_username || '',
    auth_secret: '',
    clear_auth_secret: false,
    auth_header_name: c.auth_header_name || 'X-API-Key',
    verify_ssl: c.verify_ssl,
    timeout_seconds: c.timeout_seconds || 30,
    enabled: c.enabled,
    auto_schedule_enabled: c.auto_schedule_enabled,
    description: c.description || '',
    group_name: String(opts.group_name || ''),
    group_id: String(opts.group_id || ''),
    az_id: String(opts.az_id || ''),
    project_id: String(opts.project_id || ''),
    region: String(opts.region || 'cn-south-1'),
    service: String(opts.service || 'open-api'),
    include_child_groups: opts.include_child_groups !== false,
    auto_bind_enabled: Boolean(opts.auto_bind_enabled),
    auto_bind_default_policy: String(opts.auto_bind_default_policy || 'elastic'),
    max_vcpu_budget: c.max_vcpu_budget ? String(c.max_vcpu_budget) : '',
    max_memory_mb_budget: c.max_memory_mb_budget ? String(c.max_memory_mb_budget) : '',
    max_running_vms: c.max_running_vms ? String(c.max_running_vms) : '',
    min_free_vcpu_reserve: c.min_free_vcpu_reserve ?? 4,
    min_free_memory_mb_reserve: c.min_free_memory_mb_reserve ?? 4096,
    max_cpu_usage_percent: c.max_cpu_usage_percent ?? 85,
    max_concurrent_booting: c.max_concurrent_booting ?? 3,
    idle_shutdown_minutes: c.idle_shutdown_minutes ?? 10,
    min_boot_hold_minutes: c.min_boot_hold_minutes ?? 5,
    boot_timeout_seconds: c.boot_timeout_seconds ?? 240,
    graceful_shutdown_timeout_seconds: c.graceful_shutdown_timeout_seconds ?? 90,
    warm_standby_count: c.warm_standby_count ?? 0,
  }
}

export default function HciClustersPage() {
  const qc = useQueryClient()
  const { data: clusters = [], isFetching, refetch } = useQuery({
    queryKey: ['hci-clusters'],
    queryFn: api.listHCIClusters,
    refetchInterval: 15000,
  })

  const [editorOpen, setEditorOpen] = useState(false)
  const [editing, setEditing] = useState<HCICluster | null>(null)
  const [form, setForm] = useState<ClusterFormState>(defaultForm)

  const [vmsCluster, setVmsCluster] = useState<HCICluster | null>(null)
  const [opsCluster, setOpsCluster] = useState<HCICluster | null>(null)
  const [groupsCluster, setGroupsCluster] = useState<HCICluster | null>(null)
  const [cloneCluster, setCloneCluster] = useState<HCICluster | null>(null)
  const [previewData, setPreviewData] = useState<HCIReconcilePreview | null>(null)
  const [deletingCluster, setDeletingCluster] = useState<HCICluster | null>(null)
  const [forceDelete, setForceDelete] = useState(false)

  const [syncTarget, setSyncTarget] = useState<HCICluster | null>(null)
  const [syncAutoBind, setSyncAutoBind] = useState(true)
  const [syncDefaultPolicy, setSyncDefaultPolicy] = useState('elastic')
  const [syncResult, setSyncResult] = useState<HCISyncResult | null>(null)

  const { data: vms = [], isFetching: loadingVMs, refetch: refetchVMs } = useQuery({
    queryKey: ['hci-cluster-vms', vmsCluster?.id],
    queryFn: () => api.listHCIClusterVMs(vmsCluster!.id),
    enabled: Boolean(vmsCluster),
  })

  const { data: ops = [], isFetching: loadingOps, refetch: refetchOps } = useQuery({
    queryKey: ['hci-cluster-ops', opsCluster?.id],
    queryFn: () => api.listHCIClusterOperations(opsCluster!.id, 80),
    enabled: Boolean(opsCluster),
  })

  const { data: groups = [], isFetching: loadingGroups } = useQuery({
    queryKey: ['hci-cluster-groups', groupsCluster?.id],
    queryFn: () => api.listHCIClusterGroups(groupsCluster!.id),
    enabled: Boolean(groupsCluster),
  })

  const saveMutation = useMutation({
    mutationFn: () => {
      // 保留原有高级 provider_options 字段（如 signed_headers / include_query_string / use_cookie / mock_*），避免编辑覆盖丢失
      const provider_options: Record<string, unknown> = {
        ...(editing?.provider_options || {}),
        include_child_groups: form.include_child_groups,
        auto_bind_enabled: form.auto_bind_enabled,
        auto_bind_default_policy: form.auto_bind_default_policy,
      }
      const setOrDelete = (key: string, val: string) => {
        const trimmed = val.trim()
        if (trimmed) provider_options[key] = trimmed
        else delete provider_options[key]
      }
      setOrDelete('group_name', form.group_name)
      setOrDelete('group_id', form.group_id)
      setOrDelete('az_id', form.az_id)
      setOrDelete('project_id', form.project_id)
      if (form.provider_type === 'sangfor_scp') {
        setOrDelete('region', form.region || 'cn-south-1')
        setOrDelete('service', form.service || 'open-api')
      }

      const payload: Record<string, unknown> = {
        name: form.name.trim(),
        provider_type: form.provider_type,
        base_url: form.base_url.trim(),
        auth_type: form.auth_type,
        auth_username: form.auth_username.trim(),
        auth_header_name: form.auth_header_name.trim(),
        clear_auth_secret: form.clear_auth_secret,
        provider_options,
        verify_ssl: form.verify_ssl,
        timeout_seconds: Number(form.timeout_seconds) || 30,
        enabled: form.enabled,
        auto_schedule_enabled: form.auto_schedule_enabled,
        description: form.description.trim(),
        max_vcpu_budget: form.max_vcpu_budget.trim() ? Number(form.max_vcpu_budget) : null,
        max_memory_mb_budget: form.max_memory_mb_budget.trim() ? Number(form.max_memory_mb_budget) : null,
        max_running_vms: form.max_running_vms.trim() ? Number(form.max_running_vms) : null,
        min_free_vcpu_reserve: Number(form.min_free_vcpu_reserve),
        min_free_memory_mb_reserve: Number(form.min_free_memory_mb_reserve),
        max_cpu_usage_percent: Number(form.max_cpu_usage_percent),
        max_concurrent_booting: Number(form.max_concurrent_booting),
        idle_shutdown_minutes: Number(form.idle_shutdown_minutes),
        min_boot_hold_minutes: Number(form.min_boot_hold_minutes),
        boot_timeout_seconds: Number(form.boot_timeout_seconds),
        graceful_shutdown_timeout_seconds: Number(form.graceful_shutdown_timeout_seconds),
        warm_standby_count: Number(form.warm_standby_count),
      }
      if (form.auth_secret.length > 0) {
        payload.auth_secret = form.auth_type === 'sangfor_token' ? form.auth_secret : form.auth_secret.trim()
      }
      return editing ? api.updateHCICluster(editing.id, payload) : api.createHCICluster(payload)
    },
    onSuccess: (saved) => {
      toast.success(editing ? '超融合集群配置已更新' : '超融合集群已添加')
      qc.setQueryData<HCICluster[]>(['hci-clusters'], (prev) => {
        if (!prev) return [saved]
        const idx = prev.findIndex((item) => item.id === saved.id)
        if (idx >= 0) {
          const next = [...prev]
          next[idx] = saved
          return next
        }
        return [saved, ...prev]
      })
      setEditorOpen(false)
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const testMutation = useMutation({
    mutationFn: (id: string) => api.testHCICluster(id),
    onSuccess: (res) => {
      const cap = res.capacity
      const extra = cap ? ` · 可用 ${cap.available_vcpu}/${cap.total_vcpu} vCPU` : ''
      const prof = res.health.raw?.ec2_profile ? ` · 签名 ${String(res.health.raw.ec2_profile)}` : ''
      toast.success(
        `${res.health.message || '连接成功'}${res.health.provider_version ? ` (${res.health.provider_version})` : ''}${prof}${extra}`,
      )
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const syncMutation = useMutation({
    mutationFn: ({ id, autoBind, defaultPolicy }: { id: string; autoBind: boolean; defaultPolicy?: string }) =>
      api.syncHCICluster(id, autoBind, defaultPolicy || ''),
    onSuccess: (res) => {
      setSyncResult(res)
      const delCount = res.deleted_machines?.length ?? res.unbound_deleted.length
      toast.success(
        `已同步 ${res.synced_vms} 台 VM，刷新 ${res.updated_machines} 台机器，自动绑定 ${res.auto_bound.length} 台` +
          (delCount > 0 ? `，清理已删 ${delCount} 台` : '') +
          (res.mac_mismatches.length > 0 ? `，MAC 冲突 ${res.mac_mismatches.length} 台` : ''),
      )
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['hci-cluster-vms'] })
      void qc.invalidateQueries({ queryKey: ['system-alerts-count'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const previewMutation = useMutation({
    mutationFn: (id: string) => api.previewHCIReconcile(id),
    onSuccess: (data) => setPreviewData(data),
    onError: (e: Error) => toast.error(e.message),
  })

  const reconcileMutation = useMutation({
    mutationFn: (id: string) => api.runHCIReconcile(id),
    onSuccess: (data) => {
      toast.success(
        `编排完成：开机 ${data.planned_boots.length}，驱逐 ${data.planned_evictions.length}，空闲回收 ${data.planned_idle_shutdowns.length}` +
          ((data.planned_clones?.length || 0) > 0 ? `，动态克隆 ${data.planned_clones?.length}` : '') +
          ((data.planned_reclaims?.length || 0) > 0 ? `，销毁回收 ${data.planned_reclaims?.length}` : ''),
      )
      setPreviewData(data)
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: () => api.deleteHCICluster(deletingCluster!.id, forceDelete),
    onSuccess: () => {
      toast.success('超融合集群已删除')
      setDeletingCluster(null)
      setForceDelete(false)
      void qc.invalidateQueries({ queryKey: ['hci-clusters'] })
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const openCreate = () => {
    setEditing(null)
    setForm(defaultForm())
    setEditorOpen(true)
  }

  const openEdit = (c: HCICluster) => {
    setEditing(c)
    setForm(clusterToForm(c))
    setEditorOpen(true)
  }

  const openSyncDialog = (c: HCICluster) => {
    setSyncTarget(c)
    setSyncAutoBind(true)
    setSyncDefaultPolicy(String(c.provider_options?.auto_bind_default_policy || 'elastic'))
    setSyncResult(null)
  }

  const authOptions = AUTH_OPTIONS_BY_PROVIDER[form.provider_type] || AUTH_OPTIONS_BY_PROVIDER.generic_http

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <h1 className="text-2xl font-semibold tracking-tight">超融合集群</h1>
          <HelpTip content="接入深信服 SCP、标准 HTTP 适配器或 Mock 演练集群，支持按实盘开机核数自动调度虚拟机的按需拉起、跨系统空闲置换、动态克隆扩容与双阶段回收；凭据以 AES-256-GCM 加密存储。" />
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" onClick={() => refetch()} disabled={isFetching}>
            <RefreshCw className={`mr-1.5 size-4 ${isFetching ? 'animate-spin' : ''}`} /> 刷新
          </Button>
          <Button size="sm" onClick={openCreate}>
            <Plus className="mr-1.5 size-4" /> 新增集群
          </Button>
        </div>
      </div>

      {clusters.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center justify-center gap-3 py-16 text-center">
            <ServerCog className="size-10 text-muted-foreground/60" />
            <div className="text-sm font-medium">尚未接入任何超融合集群</div>
            <Button size="sm" onClick={openCreate}>
              <Plus className="mr-1.5 size-4" /> 立即配置集群
            </Button>
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {clusters.map((c) => {
            const cap = c.last_capacity_snapshot
            const summary = c.managed_summary
            const vcpuPct = cap && cap.total_vcpu > 0 ? Math.min(100, Math.round((cap.allocated_vcpu / cap.total_vcpu) * 100)) : 0
            const memPct =
              cap && cap.total_memory_mb > 0
                ? Math.min(100, Math.round((cap.allocated_memory_mb / cap.total_memory_mb) * 100))
                : 0
            const budgetPct =
              c.max_vcpu_budget && c.max_vcpu_budget > 0 && summary
                ? Math.min(100, Math.round((summary.managed_used_vcpu / c.max_vcpu_budget) * 100))
                : null
            const groupLabel = String(c.provider_options?.group_name || c.provider_options?.group_id || '')

            return (
              <Card key={c.id} className="flex flex-col">
                <CardHeader className="flex flex-row items-start justify-between gap-2 pb-3">
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <CardTitle className="text-base">{c.name}</CardTitle>
                      <Badge variant="outline">{PROVIDER_LABELS[c.provider_type] || c.provider_type}</Badge>
                      {c.provider_type !== 'mock' && (
                        <Badge variant="outline" className="font-mono text-[10px]">
                          {AUTH_LABELS[c.auth_type] || c.auth_type}
                        </Badge>
                      )}
                      <Badge variant={c.enabled ? 'secondary' : 'outline'}>{c.enabled ? '已启用' : '已停用'}</Badge>
                      {c.auto_schedule_enabled && (
                        <Badge className="bg-emerald-600/15 text-emerald-700 hover:bg-emerald-600/20 dark:text-emerald-300">
                          自动弹性
                        </Badge>
                      )}
                    </div>
                    <div className="truncate font-mono text-xs text-muted-foreground">
                      {c.base_url}
                      {groupLabel ? ` · 分组: ${groupLabel}` : ''}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <Button size="icon" variant="ghost" title="编辑集群" onClick={() => openEdit(c)}>
                      <Pencil className="size-4" />
                    </Button>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="text-destructive hover:text-destructive"
                      title="删除集群"
                      onClick={() => {
                        setDeletingCluster(c)
                        setForceDelete(false)
                      }}
                    >
                      <Trash2 className="size-4" />
                    </Button>
                  </div>
                </CardHeader>

                <CardContent className="flex flex-1 flex-col justify-between gap-4">
                  <div className="space-y-3">
                    {summary && (
                      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                        <span>
                          已纳管 <strong className="text-foreground">{summary.total}</strong> 台
                        </span>
                        <span>· 运行 {summary.running}</span>
                        {summary.starting > 0 && <span>· 启动中 {summary.starting}</span>}
                        <span>· 关机 {summary.stopped}</span>
                        {summary.cloned > 0 && (
                          <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
                            动态克隆机 {summary.cloned}
                          </Badge>
                        )}
                      </div>
                    )}

                    {cap ? (
                      <div className="space-y-2 rounded-lg border bg-muted/30 p-3 text-xs">
                        <div className="flex items-center justify-between">
                          <span className="inline-flex items-center gap-1 font-medium">
                            <Cpu className="size-3.5 text-muted-foreground" />
                            实盘已占 vCPU
                            <HelpTip
                              content={`分子为该可用区当前实际开机云主机总核数（不含已关机机）；分母为超融合可分配上限${cap.vcpu_capacity_source ? `（来源: ${cap.vcpu_capacity_source}）` : ''}。`}
                            />
                          </span>
                          <span className="font-mono tabular-nums">
                            {cap.allocated_vcpu} / {cap.total_vcpu} 核（余 {cap.available_vcpu}）
                          </span>
                        </div>
                        <Progress value={vcpuPct} className="h-1.5" />

                        {budgetPct !== null && summary && (
                          <div className="space-y-1 pt-0.5">
                            <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                              <span>平台预算占用 (受管开机)</span>
                              <span className="font-mono tabular-nums">
                                {summary.managed_used_vcpu} / {c.max_vcpu_budget} 核
                              </span>
                            </div>
                            <Progress value={budgetPct} className="h-1" />
                          </div>
                        )}

                        <div className="flex items-center justify-between pt-1">
                          <span className="text-muted-foreground">
                            物理内存（余 {(cap.available_memory_mb / 1024).toFixed(1)} GB）
                          </span>
                          <span className="font-mono tabular-nums">
                            {(cap.allocated_memory_mb / 1024).toFixed(1)} / {(cap.total_memory_mb / 1024).toFixed(1)} GB
                          </span>
                        </div>
                        <Progress value={memPct} className="h-1.5" />

                        <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[11px] text-muted-foreground">
                          <span>运行中 VM: {cap.running_vm_count} 台</span>
                          {(cap.physical_cpu_cores || 0) > 0 && (
                            <span>
                              物理/逻辑核: {cap.physical_cpu_cores}/{cap.logical_cpu_cores || cap.physical_cpu_cores}
                              {(cap.host_count || 0) > 0 ? ` (${cap.host_count}主机)` : ''}
                            </span>
                          )}
                          {cap.cpu_usage_percent !== undefined && (
                            <span>
                              物理 CPU: {cap.cpu_usage_percent.toFixed(1)}% / 熔断 {c.max_cpu_usage_percent}%
                            </span>
                          )}
                          <span>同步: {formatTime(c.last_synced_at)}</span>
                        </div>
                      </div>
                    ) : (
                      <div className="rounded-lg border border-dashed p-3 text-center text-xs text-muted-foreground">
                        尚未采集算力快照，点击下方「测试连接」或「同步绑定」获取实时容量
                      </div>
                    )}

                    <div className="flex flex-wrap gap-1.5 text-[11px] text-muted-foreground">
                      <Badge variant="outline">预留 ≥{c.min_free_vcpu_reserve}c</Badge>
                      <Badge variant="outline">并发开机 ≤{c.max_concurrent_booting}</Badge>
                      <Badge variant="outline">空闲回收 {c.idle_shutdown_minutes}m</Badge>
                      <Badge variant="outline">驻留保护 {c.min_boot_hold_minutes}m</Badge>
                      <Badge variant="outline">温备 {c.warm_standby_count} 台</Badge>
                    </div>

                    {c.last_error && (
                      <div className="rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
                        {c.last_error}
                      </div>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5 border-t pt-3">
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => testMutation.mutate(c.id)}
                      disabled={testMutation.isPending}
                    >
                      <Wifi className="mr-1 size-3.5" /> 测试连接
                    </Button>
                    <Button size="sm" variant="outline" onClick={() => openSyncDialog(c)}>
                      <CheckCircle2 className="mr-1 size-3.5" /> 同步绑定
                    </Button>
                    <Button size="sm" variant="outline" onClick={() => setCloneCluster(c)}>
                      <Layers className="mr-1 size-3.5" /> 动态克隆
                    </Button>
                    <Button size="sm" variant="outline" onClick={() => setVmsCluster(c)}>
                      <Server className="mr-1 size-3.5" /> VM 清单
                    </Button>
                    {c.provider_type !== 'generic_http' && (
                      <Button size="sm" variant="ghost" onClick={() => setGroupsCluster(c)}>
                        <FolderTree className="mr-1 size-3.5" /> 分组
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => previewMutation.mutate(c.id)}
                      disabled={previewMutation.isPending}
                    >
                      <Eye className="mr-1 size-3.5" /> 演练预览
                    </Button>
                    <Button size="sm" variant="ghost" onClick={() => setOpsCluster(c)}>
                      <History className="mr-1 size-3.5" /> 电源流水
                    </Button>
                  </div>
                </CardContent>
              </Card>
            )
          })}
        </div>
      )}

      {/* 新增 / 编辑集群 Dialog */}
      <Dialog open={editorOpen} onOpenChange={setEditorOpen}>
        <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑超融合集群 · ${editing.name}` : '新增超融合集群'}</DialogTitle>
          </DialogHeader>
          <Tabs defaultValue="connection" className="w-full">
            <TabsList className="grid w-full grid-cols-2">
              <TabsTrigger value="connection">接入与鉴权</TabsTrigger>
              <TabsTrigger value="policy">算力预算与护栏</TabsTrigger>
            </TabsList>

            <TabsContent value="connection" className="space-y-3 pt-3">
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>集群名称</Label>
                  <Input
                    value={form.name}
                    onChange={(e) => setForm({ ...form, name: e.target.value })}
                    placeholder="如：研发测试 SCP 集群"
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>南向驱动</Label>
                  <Select
                    value={form.provider_type}
                    onValueChange={(val) => {
                      const opts = AUTH_OPTIONS_BY_PROVIDER[val] || AUTH_OPTIONS_BY_PROVIDER.generic_http
                      setForm({
                        ...form,
                        provider_type: val,
                        auth_type: opts[0].value,
                        base_url: val === 'mock' && !form.base_url ? 'mock://demo-hci' : form.base_url,
                      })
                    }}
                  >
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="sangfor_scp">深信服 SCP 开放 API（原生直连）</SelectItem>
                      <SelectItem value="generic_http">标准 HTTP 适配器（generic_http）</SelectItem>
                      <SelectItem value="mock">内置 Mock 演练驱动</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>平台地址 (Base URL)</Label>
                  <Input
                    value={form.base_url}
                    onChange={(e) => setForm({ ...form, base_url: e.target.value })}
                    placeholder={form.provider_type === 'mock' ? 'mock://demo-hci' : 'https://10.0.x.x'}
                    className="font-mono text-xs"
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>鉴权方式</Label>
                  <Select value={form.auth_type} onValueChange={(v) => setForm({ ...form, auth_type: v })}>
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {authOptions.map((o) => (
                        <SelectItem key={o.value} value={o.value}>
                          {o.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>

              {form.provider_type !== 'mock' && form.auth_type !== 'none' && (
                <div className="grid gap-3 sm:grid-cols-2">
                  {(form.auth_type === 'sangfor_ec2' || form.auth_type === 'sangfor_token' || form.auth_type === 'basic') && (
                    <div className="space-y-1.5">
                      <Label>{form.auth_type === 'sangfor_ec2' ? 'Access Key (AK)' : '用户名'}</Label>
                      <Input
                        value={form.auth_username}
                        onChange={(e) => setForm({ ...form, auth_username: e.target.value })}
                        placeholder={form.auth_type === 'sangfor_ec2' ? 'SCP EC2 AK' : 'admin'}
                      />
                    </div>
                  )}
                  {form.auth_type === 'api_key' && (
                    <div className="space-y-1.5">
                      <Label>API Key 请求头</Label>
                      <Input
                        value={form.auth_header_name}
                        onChange={(e) => setForm({ ...form, auth_header_name: e.target.value })}
                        placeholder="X-API-Key"
                      />
                    </div>
                  )}
                  <div className="space-y-1.5">
                    <Label className="inline-flex items-center gap-1">
                      {form.auth_type === 'sangfor_ec2' ? 'Secret Key (SK)' : '密钥 / Token / 密码'}
                      <HelpTip content="使用 AES-256-GCM 加密存储且只写不读；编辑时留空将保留原已配置密钥。" />
                    </Label>
                    <Input
                      type="password"
                      value={form.auth_secret}
                      onChange={(e) => setForm({ ...form, auth_secret: e.target.value })}
                      placeholder={editing?.has_auth_secret ? '已配置（留空保留原值）' : '请输入密钥'}
                    />
                  </div>
                </div>
              )}

              {form.provider_type === 'sangfor_scp' && (
                <div className="grid gap-3 rounded-lg border bg-muted/20 p-3 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label className="inline-flex items-center gap-1">
                      测试 VM 分组名称
                      <HelpTip content="强烈建议填写测试机所在分组（如「自动化测试」），平台将严格隔离，绝不触碰生产业务机。" />
                    </Label>
                    <Input
                      value={form.group_name}
                      onChange={(e) => setForm({ ...form, group_name: e.target.value })}
                      placeholder="如：自动化测试"
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>分组 ID（可选）</Label>
                    <Input
                      value={form.group_id}
                      onChange={(e) => setForm({ ...form, group_id: e.target.value })}
                      placeholder="优先于分组名称"
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>可用区 ID (az_id，可选)</Label>
                    <Input
                      value={form.az_id}
                      onChange={(e) => setForm({ ...form, az_id: e.target.value })}
                      placeholder="留空自动从目标分组推导"
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>租户 / 项目 ID (project_id，可选)</Label>
                    <Input
                      value={form.project_id}
                      onChange={(e) => setForm({ ...form, project_id: e.target.value })}
                      placeholder="租户账号可按需指定"
                    />
                  </div>
                  {form.auth_type === 'sangfor_ec2' && (
                    <>
                      <div className="space-y-1.5">
                        <Label className="inline-flex items-center gap-1">
                          EC2 Region
                          <HelpTip content="深信服 SCP AWS4 签名域，默认 cn-south-1。" />
                        </Label>
                        <Input
                          value={form.region}
                          onChange={(e) => setForm({ ...form, region: e.target.value })}
                          placeholder="cn-south-1"
                        />
                      </div>
                      <div className="space-y-1.5">
                        <Label className="inline-flex items-center gap-1">
                          EC2 Service
                          <HelpTip content="深信服 SCP 开放 API 服务名，默认 open-api（驱动会自动探测兼容 sdk-api）。" />
                        </Label>
                        <Input
                          value={form.service}
                          onChange={(e) => setForm({ ...form, service: e.target.value })}
                          placeholder="open-api"
                        />
                      </div>
                    </>
                  )}
                  <div className="flex items-center justify-between pt-2 sm:col-span-2">
                    <Label>包含子分组虚拟机</Label>
                    <Switch
                      checked={form.include_child_groups}
                      onCheckedChange={(v) => setForm({ ...form, include_child_groups: v })}
                    />
                  </div>
                </div>
              )}

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="flex items-center justify-between rounded-md border px-3 py-2">
                  <Label>启用集群</Label>
                  <Switch checked={form.enabled} onCheckedChange={(v) => setForm({ ...form, enabled: v })} />
                </div>
                <div className="flex items-center justify-between rounded-md border px-3 py-2">
                  <Label className="inline-flex items-center gap-1">
                    自动弹性编排
                    <HelpTip content="建议先关闭，完成测试连接、同步绑定与演练预览后再开启。" />
                  </Label>
                  <Switch
                    checked={form.auto_schedule_enabled}
                    onCheckedChange={(v) => setForm({ ...form, auto_schedule_enabled: v })}
                  />
                </div>
                <div className="flex items-center justify-between rounded-md border px-3 py-2">
                  <Label>校验证书</Label>
                  <Switch checked={form.verify_ssl} onCheckedChange={(v) => setForm({ ...form, verify_ssl: v })} />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="flex items-center justify-between rounded-md border px-3 py-2">
                  <Label className="inline-flex items-center gap-1">
                    新机自动 MAC 绑定
                    <HelpTip content="开启后，后台周期同步时会自动将未托管且 MAC（或旧版 MAC-MD5）唯一匹配的测试机绑定到对应 VM。" />
                  </Label>
                  <Switch
                    checked={form.auto_bind_enabled}
                    onCheckedChange={(v) => setForm({ ...form, auto_bind_enabled: v })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>备注</Label>
                  <Input
                    value={form.description}
                    onChange={(e) => setForm({ ...form, description: e.target.value })}
                    placeholder="可选说明"
                  />
                </div>
              </div>
            </TabsContent>

            <TabsContent value="policy" className="space-y-3 pt-3">
              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label>平台 vCPU 预算上限</Label>
                  <Input
                    type="number"
                    value={form.max_vcpu_budget}
                    onChange={(e) => setForm({ ...form, max_vcpu_budget: e.target.value })}
                    placeholder="留空按集群余量"
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>平台内存预算 (MB)</Label>
                  <Input
                    type="number"
                    value={form.max_memory_mb_budget}
                    onChange={(e) => setForm({ ...form, max_memory_mb_budget: e.target.value })}
                    placeholder="留空按集群余量"
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>最大同时运行 VM 数</Label>
                  <Input
                    type="number"
                    value={form.max_running_vms}
                    onChange={(e) => setForm({ ...form, max_running_vms: e.target.value })}
                    placeholder="留空不限"
                  />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label>安全预留 vCPU</Label>
                  <Input
                    type="number"
                    value={form.min_free_vcpu_reserve}
                    onChange={(e) => setForm({ ...form, min_free_vcpu_reserve: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>安全预留内存 (MB)</Label>
                  <Input
                    type="number"
                    value={form.min_free_memory_mb_reserve}
                    onChange={(e) => setForm({ ...form, min_free_memory_mb_reserve: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>物理 CPU 熔断 (%)</Label>
                  <Input
                    type="number"
                    value={form.max_cpu_usage_percent}
                    onChange={(e) => setForm({ ...form, max_cpu_usage_percent: Number(e.target.value) })}
                  />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label>最大并发开机数</Label>
                  <Input
                    type="number"
                    value={form.max_concurrent_booting}
                    onChange={(e) => setForm({ ...form, max_concurrent_booting: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>空闲回收分钟数 (0禁用)</Label>
                  <Input
                    type="number"
                    value={form.idle_shutdown_minutes}
                    onChange={(e) => setForm({ ...form, idle_shutdown_minutes: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>最短开机驻留 (分)</Label>
                  <Input
                    type="number"
                    value={form.min_boot_hold_minutes}
                    onChange={(e) => setForm({ ...form, min_boot_hold_minutes: Number(e.target.value) })}
                  />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label>开机就绪超时 (秒)</Label>
                  <Input
                    type="number"
                    value={form.boot_timeout_seconds}
                    onChange={(e) => setForm({ ...form, boot_timeout_seconds: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>优雅关机超时 (秒)</Label>
                  <Input
                    type="number"
                    value={form.graceful_shutdown_timeout_seconds}
                    onChange={(e) => setForm({ ...form, graceful_shutdown_timeout_seconds: Number(e.target.value) })}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>温备常驻开机数</Label>
                  <Input
                    type="number"
                    value={form.warm_standby_count}
                    onChange={(e) => setForm({ ...form, warm_standby_count: Number(e.target.value) })}
                  />
                </div>
              </div>
            </TabsContent>
          </Tabs>

          <DialogFooter>
            <Button variant="outline" onClick={() => setEditorOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : '保存配置'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 同步与 MAC 自动绑定 Dialog */}
      <Dialog open={Boolean(syncTarget)} onOpenChange={(v) => !v && setSyncTarget(null)}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-xl">
          <DialogHeader>
            <DialogTitle>同步虚拟机与 MAC 自动绑定 · {syncTarget?.name}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 text-xs">
            <div className="flex items-center justify-between rounded-md border px-3 py-2.5">
              <div>
                <div className="font-medium">自动绑定未托管测试机</div>
                <div className="text-muted-foreground">
                  优先明文 MAC 精确 1:1 匹配；兼容旧版 Agent 的 4 格式 MAC-MD5 反推，严禁在集群提供 MAC 时按 IP 误绑。
                </div>
              </div>
              <Switch checked={syncAutoBind} onCheckedChange={setSyncAutoBind} />
            </div>
            {syncAutoBind && (
              <div className="space-y-1.5">
                <Label>自动绑定后默认电源策略</Label>
                <Select value={syncDefaultPolicy} onValueChange={setSyncDefaultPolicy}>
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
            )}

            {syncResult && (
              <div className="space-y-2 rounded-lg border bg-muted/20 p-3">
                <div className="font-medium">
                  同步完成：发现 {syncResult.synced_vms} 台 VM · 更新 {syncResult.updated_machines} 台 · 新绑定{' '}
                  {syncResult.auto_bound.length} 台 · 清理已删 {syncResult.deleted_machines?.length ?? 0} 台
                </div>
                {syncResult.auto_bound.length > 0 && (
                  <div className="space-y-1">
                    <div className="text-muted-foreground">自动绑定明细：</div>
                    {syncResult.auto_bound.map((b) => (
                      <div key={b.machine_code} className="flex items-center justify-between rounded border px-2 py-1">
                        <span>
                          {b.machine_name || b.machine_code} → {b.vm_name}
                        </span>
                        <Badge variant="outline" className="font-mono text-[10px]">
                          {b.match_by}
                        </Badge>
                      </div>
                    ))}
                  </div>
                )}
                {(syncResult.deleted_machines || []).length > 0 && (
                  <div className="space-y-1 text-amber-700 dark:text-amber-300">
                    <div>已确认远端删除并清理：</div>
                    {(syncResult.deleted_machines || []).map((d) => (
                      <div key={d.machine_code}>
                        • {d.machine_name} ({d.vm_name || d.vm_id})：{d.reason}
                      </div>
                    ))}
                  </div>
                )}
                {(syncResult.missing_vm_codes || []).length > 0 && (
                  <div className="text-amber-700 dark:text-amber-300">
                    未出现在受控分组（保守保留）：{syncResult.missing_vm_codes?.join(', ')}
                  </div>
                )}
                {syncResult.mac_mismatches.length > 0 && (
                  <div className="text-destructive">MAC 冲突告警：{syncResult.mac_mismatches.join(', ')}</div>
                )}
              </div>
            )}
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setSyncTarget(null)}>
              关闭
            </Button>
            <Button
              onClick={() =>
                syncTarget &&
                syncMutation.mutate({
                  id: syncTarget.id,
                  autoBind: syncAutoBind,
                  defaultPolicy: syncDefaultPolicy,
                })
              }
              disabled={syncMutation.isPending}
            >
              {syncMutation.isPending ? '同步中...' : '立即同步'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 动态克隆模板与流水 Drawer */}
      <HCICloneTemplatesDrawer cluster={cloneCluster} onClose={() => setCloneCluster(null)} />

      {/* VM 清单 Sheet */}
      <Sheet open={Boolean(vmsCluster)} onOpenChange={(v) => !v && setVmsCluster(null)}>
        <SheetContent className="flex w-full flex-col sm:max-w-3xl data-[side=right]:sm:max-w-3xl">
          <SheetHeader className="flex flex-row items-center justify-between gap-2 pr-10">
            <SheetTitle>虚拟机清单 · {vmsCluster?.name}</SheetTitle>
            <div className="flex items-center gap-2">
              <Button size="sm" variant="outline" onClick={() => refetchVMs()} disabled={loadingVMs}>
                <RefreshCw className={`mr-1 size-3.5 ${loadingVMs ? 'animate-spin' : ''}`} /> 刷新
              </Button>
              {vmsCluster && (
                <Button
                  size="sm"
                  onClick={() => syncMutation.mutate({ id: vmsCluster.id, autoBind: true })}
                  disabled={syncMutation.isPending}
                >
                  MAC 自动绑定
                </Button>
              )}
            </div>
          </SheetHeader>
          <div className="min-h-0 flex-1 overflow-auto rounded-lg border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>VM 名称 / ID</TableHead>
                  <TableHead>电源态</TableHead>
                  <TableHead>规格</TableHead>
                  <TableHead>MAC / IP</TableHead>
                  <TableHead>绑定机器</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {vms.map((vm) => (
                  <TableRow key={vm.vm_id}>
                    <TableCell>
                      <div className="font-medium">{vm.name}</div>
                      <div className="font-mono text-[11px] text-muted-foreground">{vm.vm_id}</div>
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={vm.power_state} />
                    </TableCell>
                    <TableCell className="text-xs tabular-nums">
                      {vm.vcpu}c / {(vm.memory_mb / 1024).toFixed(0)}G
                    </TableCell>
                    <TableCell className="font-mono text-[11px] text-muted-foreground">
                      <div>{(vm.mac_addresses || []).join(', ') || '-'}</div>
                      <div>{(vm.ip_addresses || []).join(', ') || '-'}</div>
                    </TableCell>
                    <TableCell className="text-xs">
                      {vm.bound_machine_code ? (
                        <div className="space-y-0.5">
                          <Badge variant="secondary">{vm.bound_machine_name || vm.bound_machine_code}</Badge>
                          {vm.bound_os_type && (
                            <div className="text-[10px] text-muted-foreground">
                              {vm.bound_os_type}
                              {vm.bound_power_policy ? ` · ${vm.bound_power_policy}` : ''}
                            </div>
                          )}
                        </div>
                      ) : (
                        <span className="text-muted-foreground">未绑定</span>
                      )}
                    </TableCell>
                  </TableRow>
                ))}
                {vms.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={5} className="py-8 text-center text-xs text-muted-foreground">
                      {loadingVMs ? '加载中...' : '未发现虚拟机'}
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </div>
        </SheetContent>
      </Sheet>

      {/* 资源分组 Sheet */}
      <Sheet open={Boolean(groupsCluster)} onOpenChange={(v) => !v && setGroupsCluster(null)}>
        <SheetContent className="flex w-full flex-col sm:max-w-lg data-[side=right]:sm:max-w-lg">
          <SheetHeader>
            <SheetTitle>云主机分组 · {groupsCluster?.name}</SheetTitle>
          </SheetHeader>
          <div className="min-h-0 flex-1 overflow-auto rounded-lg border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>路径</TableHead>
                  <TableHead>ID</TableHead>
                  <TableHead className="text-right">VM 数</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {groups.map((g) => (
                  <TableRow key={g.id}>
                    <TableCell className="text-xs font-medium">{g.path || g.name}</TableCell>
                    <TableCell className="font-mono text-[11px] text-muted-foreground">{g.id}</TableCell>
                    <TableCell className="text-right text-xs tabular-nums">{g.vm_count ?? '-'}</TableCell>
                  </TableRow>
                ))}
                {groups.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={3} className="py-8 text-center text-xs text-muted-foreground">
                      {loadingGroups ? '加载中...' : '暂无分组信息'}
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </div>
        </SheetContent>
      </Sheet>

      {/* 电源操作流水 Sheet */}
      <Sheet open={Boolean(opsCluster)} onOpenChange={(v) => !v && setOpsCluster(null)}>
        <SheetContent className="flex w-full flex-col sm:max-w-3xl data-[side=right]:sm:max-w-3xl">
          <SheetHeader className="flex flex-row items-center justify-between gap-2 pr-10">
            <SheetTitle>电源操作流水 · {opsCluster?.name}</SheetTitle>
            <Button size="sm" variant="outline" onClick={() => refetchOps()} disabled={loadingOps}>
              <RefreshCw className={`mr-1 size-3.5 ${loadingOps ? 'animate-spin' : ''}`} /> 刷新
            </Button>
          </SheetHeader>
          <div className="min-h-0 flex-1 overflow-auto rounded-lg border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>时间</TableHead>
                  <TableHead>机器 / VM</TableHead>
                  <TableHead>动作 / 来源</TableHead>
                  <TableHead>状态</TableHead>
                  <TableHead>说明</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {ops.map((op) => (
                  <TableRow key={op.id}>
                    <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                      {formatTime(op.created_at)}
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      <div>{op.machine_code}</div>
                      <div className="text-[11px] text-muted-foreground">{op.vm_id}</div>
                    </TableCell>
                    <TableCell className="text-xs">
                      <Badge variant="outline" className="mr-1">
                        {op.action}
                      </Badge>
                      <span className="text-muted-foreground">{op.trigger_source}</span>
                    </TableCell>
                    <TableCell>
                      <StatusBadge value={op.status} />
                    </TableCell>
                    <TableCell className="max-w-xs truncate text-xs text-muted-foreground" title={op.error_message || op.reason}>
                      {op.error_message || op.reason || '-'}
                    </TableCell>
                  </TableRow>
                ))}
                {ops.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={5} className="py-8 text-center text-xs text-muted-foreground">
                      暂无电源操作记录
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </div>
        </SheetContent>
      </Sheet>

      {/* Dry-Run 演练预览 / 执行结果 Dialog */}
      <Dialog open={Boolean(previewData)} onOpenChange={(v) => !v && setPreviewData(null)}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <Activity className="size-4" />
              {previewData?.dry_run ? '编排演练预览 (Dry-Run)' : '编排执行结果'} · {previewData?.cluster_name}
            </DialogTitle>
          </DialogHeader>
          {previewData && (
            <div className="space-y-4 text-xs">
              <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                <div className="rounded-md border p-2.5">
                  <div className="text-muted-foreground">有效余量 vCPU</div>
                  <div className="mt-1 text-base font-semibold tabular-nums">{previewData.effective_free_vcpu} 核</div>
                </div>
                <div className="rounded-md border p-2.5">
                  <div className="text-muted-foreground">有效余量内存</div>
                  <div className="mt-1 text-base font-semibold tabular-nums">
                    {(previewData.effective_free_memory_mb / 1024).toFixed(1)} GB
                  </div>
                </div>
                <div className="rounded-md border p-2.5">
                  <div className="text-muted-foreground">运行中托管机</div>
                  <div className="mt-1 text-base font-semibold tabular-nums">{previewData.running_managed_count} 台</div>
                </div>
                <div className="rounded-md border p-2.5">
                  <div className="text-muted-foreground">在途开机</div>
                  <div className="mt-1 text-base font-semibold tabular-nums">{previewData.booting_count} 台</div>
                </div>
              </div>

              {previewData.blocked_reasons.length > 0 && (
                <div className="space-y-1 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-amber-800 dark:text-amber-300">
                  {previewData.blocked_reasons.map((r, i) => (
                    <div key={i}>• {r}</div>
                  ))}
                </div>
              )}

              {[
                { title: '计划按需拉起', list: previewData.planned_boots },
                { title: '计划跨系统置换关机', list: previewData.planned_evictions },
                { title: '计划空闲冷却关机', list: previewData.planned_idle_shutdowns },
              ].map((sec) => (
                <div key={sec.title} className="space-y-1.5">
                  <div className="font-medium">
                    {sec.title}（{sec.list.length}）
                  </div>
                  {sec.list.length === 0 ? (
                    <div className="rounded border border-dashed px-3 py-2 text-muted-foreground">无</div>
                  ) : (
                    <div className="space-y-1">
                      {sec.list.map((it) => (
                        <div key={it.machine_code + it.action} className="flex items-center justify-between rounded border px-3 py-2">
                          <div>
                            <span className="font-medium">{it.machine_name}</span>{' '}
                            <span className="text-muted-foreground">({it.os_type} · {it.vcpu}c)</span>
                            <div className="text-[11px] text-muted-foreground">{it.reason}</div>
                          </div>
                          <Badge variant="outline">{it.action}</Badge>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              ))}

              {/* 计划自动动态克隆 */}
              <div className="space-y-1.5">
                <div className="font-medium">
                  计划自动动态克隆扩容（{(previewData.planned_clones || []).length}）
                </div>
                {(previewData.planned_clones || []).length === 0 ? (
                  <div className="rounded border border-dashed px-3 py-2 text-muted-foreground">无</div>
                ) : (
                  <div className="space-y-1">
                    {(previewData.planned_clones || []).map((c, idx) => (
                      <div key={c.target_vm_name + idx} className="flex items-center justify-between rounded border px-3 py-2">
                        <div>
                          <span className="font-medium">{c.target_vm_name}</span>{' '}
                          <span className="text-muted-foreground">
                            (模板 {c.template_name} · {c.os_type} · {c.vcpu}c/{(c.memory_mb / 1024).toFixed(0)}G)
                          </span>
                          <div className="text-[11px] text-muted-foreground">{c.reason}</div>
                        </div>
                        <Badge variant="secondary">{c.clone_type}</Badge>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {/* 计划克隆机第二阶段销毁回收 */}
              <div className="space-y-1.5">
                <div className="font-medium">
                  计划克隆机超期销毁回收（{(previewData.planned_reclaims || []).length}）
                </div>
                {(previewData.planned_reclaims || []).length === 0 ? (
                  <div className="rounded border border-dashed px-3 py-2 text-muted-foreground">无</div>
                ) : (
                  <div className="space-y-1">
                    {(previewData.planned_reclaims || []).map((r) => (
                      <div key={r.machine_code} className="flex items-center justify-between rounded border px-3 py-2">
                        <div>
                          <span className="font-medium">{r.machine_name}</span>{' '}
                          <span className="text-muted-foreground">(已停机 {r.stopped_hours}h)</span>
                          <div className="text-[11px] text-muted-foreground">{r.reason}</div>
                        </div>
                        <Badge variant="destructive">{r.force_delete ? '彻底删除' : '软删进回收站'}</Badge>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {(previewData.deleted_machines || []).length > 0 && (
                <div className="space-y-1.5">
                  <div className="font-medium">本次同步已清理的远端删机（{previewData.deleted_machines?.length}）</div>
                  <div className="space-y-1">
                    {(previewData.deleted_machines || []).map((d) => (
                      <div key={d.machine_code} className="rounded border px-3 py-2 text-muted-foreground">
                        {d.machine_name} ({d.vm_name || d.vm_id})：{d.reason}
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}
          <DialogFooter>
            <Button variant="outline" onClick={() => setPreviewData(null)}>
              关闭
            </Button>
            {previewData?.dry_run && (
              <Button
                onClick={() => reconcileMutation.mutate(previewData.cluster_id)}
                disabled={reconcileMutation.isPending}
              >
                <Play className="mr-1 size-3.5" /> 立即执行编排
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 删除确认 Dialog */}
      <Dialog open={Boolean(deletingCluster)} onOpenChange={(v) => !v && setDeletingCluster(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>删除超融合集群 · {deletingCluster?.name}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-2 text-sm">
            <label className="flex items-center gap-2 text-xs">
              <Checkbox checked={forceDelete} onCheckedChange={(v) => setForceDelete(Boolean(v))} />
              强制删除并自动解绑该集群下全部关联测试机（保留测试机与历史任务记录）
            </label>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDeletingCluster(null)}>
              取消
            </Button>
            <Button variant="destructive" onClick={() => deleteMutation.mutate()} disabled={deleteMutation.isPending}>
              确认删除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
