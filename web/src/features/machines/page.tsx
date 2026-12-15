import { useMemo, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowUpCircle,
  Download,
  FolderOpen,
  LayoutGrid,
  LayoutList,
  MonitorCheck,
  MonitorOff,
  MonitorPlay,
  Power,
  PowerOff,
  RefreshCw,
  Search,
  Settings2,
  Star,
  Table2,
  Terminal,
  Trash2,
  Wrench,
  X,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime, streamMachineDebugCommand } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Machine } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import {
  ShellSelect,
  defaultShellForScope,
  inferShellScopeFromOS,
  shellBadgeLabel,
  type ShellMode,
} from '@/shared/shell-select'
import { StatusBadge } from '@/shared/status-badge'
import { AnsiLog } from '@/features/execution/ansi-log'
import { MachineSystem } from './system-icon'
import { ResourceSparklines } from './resource-sparkline'
import { MachineCard, type CardDensity } from './machine-card'
import { MachineDetailDrawer } from './machine-detail-drawer'
import { MachineFilesPanel } from './machine-files-panel'
import { BatchEditMachinesDialog } from './batch-edit-dialog'
import { BatchDebugSheet } from './batch-debug-sheet'
import { BatchUpgradeSheet } from './batch-upgrade-sheet'
import { MachineUpgradeDialog } from './machine-upgrade-dialog'
import { MachineRegistrationDialog } from './registration-dialog'
import {
  HCI_POWER_POLICY_LABELS,
  computeMachineSummary,
  isHCIManaged,
  isMachineAttention,
  isMachineAvailable,
  isMachineBusy,
  isMachineUpdatable,
  isManagedPoweringOn,
  isManagedStopped,
  machineDisplayName,
  machinePrimaryStatusKey,
  machineStatusRank,
} from './machine-utils'

type ViewMode = CardDensity | 'list'
type QuickFilter =
  | 'all'
  | 'favorites'
  | 'available'
  | 'busy'
  | 'updatable'
  | 'powered_off_managed'
  | 'attention'
  | 'offline'
  | 'hci_managed'
type SortKey = 'default' | 'favorite_first' | 'cpu_desc' | 'mem_desc' | 'disk_desc' | 'name_asc'

const VIEW_STORAGE_KEY = 'testx:machines-view-mode'

function loadSavedView(): ViewMode {
  try {
    const v = localStorage.getItem(VIEW_STORAGE_KEY)
    if (v === 'standard' || v === 'compact' || v === 'list') return v
  } catch {
    // ignore
  }
  return 'standard'
}

export default function MachinesPage() {
  const qc = useQueryClient()
  const { me, can } = useAuth()
  const perms = {
    maint: can('post/api/v1/machines/{machine_code}/maintenance'),
    debug: can('post/api/v1/machines/{machine_code}/debug/commands'),
    files: can('get/api/v1/machines/{machine_code}/files/list'),
    update:
      can('post/api/v1/machines/{machine_code}/upgrade') ||
      can('post/api/v1/machines/{machine_code}/self-update'),
    powerOn: can('post/api/v1/machines/{machine_code}/power-on'),
    powerOff: can('post/api/v1/machines/{machine_code}/power-off'),
    console: can('post/api/v1/machines/{machine_code}/console'),
    batchEdit: can('post/api/v1/machines/batch-edit'),
    del: can('delete/api/v1/machines/{machine_code}'),
    canFavorite: !me.guest,
  }

  const { data: machines = [], isFetching, refetch } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    refetchInterval: 5000,
  })

  const { data: projects = [] } = useQuery({
    queryKey: ['projects'],
    queryFn: api.listProjects,
  })

  const projectNameMap = useMemo(() => {
    const m = new Map<string, string>()
    for (const p of projects) m.set(p.id, p.name)
    return m
  }, [projects])

  // 视图、筛选、排序与分页状态
  const [viewMode, setViewMode] = useState<ViewMode>(loadSavedView)
  const [quickFilter, setQuickFilter] = useState<QuickFilter>('all')
  const [keyword, setKeyword] = useState('')
  const [osFilter, setOsFilter] = useState('__all__')
  const [projectFilter, setProjectFilter] = useState('__all__')
  const [sortBy, setSortBy] = useState<SortKey>('default')
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(12)
  const [selectedCodes, setSelectedCodes] = useState<string[]>([])

  // 各类抽屉与弹窗
  const [detailMachine, setDetailMachine] = useState<Machine | null>(null)
  const [filesMachine, setFilesMachine] = useState<Machine | null>(null)
  const [regOpen, setRegOpen] = useState(false)
  const [batchEditOpen, setBatchEditOpen] = useState(false)
  const [batchDebugOpen, setBatchDebugOpen] = useState(false)
  const [batchUpgradeOpen, setBatchUpgradeOpen] = useState(false)
  const [batchUpgradeMode, setBatchUpgradeMode] = useState<'updatable' | 'selected'>('updatable')
  const [powerOffTarget, setPowerOffTarget] = useState<Machine | null>(null)

  // 单机远程调试状态
  const [terminalMachine, setTerminalMachine] = useState<Machine | null>(null)
  const [cmdInput, setCmdInput] = useState('')
  const [cmdCwd, setCmdCwd] = useState('')
  const [cmdShell, setCmdShell] = useState<ShellMode>('auto')
  const [terminalOut, setTerminalOut] = useState('')
  const [runningCmdId, setRunningCmdId] = useState('')
  const abortRef = useRef<AbortController | null>(null)

  // 单机原子升级目标
  const [updateMachine, setUpdateMachine] = useState<Machine | null>(null)

  const setAndSaveView = (mode: ViewMode) => {
    setViewMode(mode)
    try {
      localStorage.setItem(VIEW_STORAGE_KEY, mode)
    } catch {
      // ignore
    }
  }

  const summary = useMemo(() => computeMachineSummary(machines), [machines])
  const osOptions = useMemo(() => {
    const set = new Set<string>()
    for (const m of machines) {
      if (m.os_type?.trim()) set.add(m.os_type.trim())
    }
    return Array.from(set).sort()
  }, [machines])

  const filtered = useMemo(() => {
    const kw = keyword.trim().toLowerCase()
    const list = machines.filter((m) => {
      if (quickFilter === 'favorites' && !m.is_favorite) return false
      if (quickFilter === 'available' && !isMachineAvailable(m)) return false
      if (quickFilter === 'busy' && !isMachineBusy(m)) return false
      if (quickFilter === 'updatable' && !isMachineUpdatable(m)) return false
      if (quickFilter === 'powered_off_managed' && !isManagedStopped(m)) return false
      if (quickFilter === 'attention' && !isMachineAttention(m)) return false
      if (quickFilter === 'offline' && (m.agent_status === 'online' || isManagedStopped(m) || isManagedPoweringOn(m))) return false
      if (quickFilter === 'hci_managed' && !isHCIManaged(m)) return false

      if (osFilter !== '__all__' && m.os_type !== osFilter) return false
      if (projectFilter !== '__all__' && !(m.project_ids || []).includes(projectFilter)) return false

      if (kw) {
        const hay = `${machineDisplayName(m)} ${m.hostname} ${m.machine_code} ${m.advertise_host} ${m.mac_address || ''} ${m.hci_vm_name || ''}`.toLowerCase()
        if (!hay.includes(kw)) return false
      }
      return true
    })

    list.sort((a, b) => {
      switch (sortBy) {
        case 'favorite_first':
          if (Boolean(a.is_favorite) !== Boolean(b.is_favorite)) return a.is_favorite ? -1 : 1
          return machineStatusRank(a) - machineStatusRank(b)
        case 'cpu_desc':
          return (b.resources?.cpu_percent ?? -1) - (a.resources?.cpu_percent ?? -1)
        case 'mem_desc':
          return (b.resources?.memory_percent ?? -1) - (a.resources?.memory_percent ?? -1)
        case 'disk_desc':
          return (b.resources?.disk_percent ?? -1) - (a.resources?.disk_percent ?? -1)
        case 'name_asc':
          return machineDisplayName(a).localeCompare(machineDisplayName(b))
        default: {
          const rankDiff = machineStatusRank(a) - machineStatusRank(b)
          if (rankDiff !== 0) return rankDiff
          return machineDisplayName(a).localeCompare(machineDisplayName(b))
        }
      }
    })
    return list
  }, [machines, quickFilter, osFilter, projectFilter, keyword, sortBy])

  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize))
  const safePage = Math.min(page, totalPages)
  const paged = filtered.slice((safePage - 1) * pageSize, safePage * pageSize)

  const selectedMachines = useMemo(
    () => machines.filter((m) => selectedCodes.includes(m.machine_code)),
    [machines, selectedCodes],
  )

  const toggleSelect = (code: string) => {
    setSelectedCodes((prev) => (prev.includes(code) ? prev.filter((c) => c !== code) : [...prev, code]))
  }

  const toggleSelectPage = () => {
    const pageCodes = paged.map((m) => m.machine_code)
    const allSelected = pageCodes.length > 0 && pageCodes.every((c) => selectedCodes.includes(c))
    if (allSelected) {
      setSelectedCodes((prev) => prev.filter((c) => !pageCodes.includes(c)))
    } else {
      setSelectedCodes((prev) => Array.from(new Set([...prev, ...pageCodes])))
    }
  }

  // Mutations
  const favoriteMutation = useMutation({
    mutationFn: ({ code, fav }: { code: string; fav: boolean }) =>
      fav ? api.removeFavoriteMachine(code) : api.addFavoriteMachine(code),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ['machines'] }),
    onError: (e: Error) => toast.error(e.message),
  })

  const maintMutation = useMutation({
    mutationFn: ({ code, enabled }: { code: string; enabled: boolean }) =>
      api.setMachineMaintenance(code, enabled, enabled ? '管理员在控制台开启维护模式' : undefined),
    onSuccess: (_, vars) => {
      toast.success(vars.enabled ? '已开启维护模式（防派发与自动关机）' : '已退出维护模式')
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const powerOnMutation = useMutation({
    mutationFn: (code: string) => api.powerOnMachine(code),
    onSuccess: () => {
      toast.success('已发送超融合开机指令')
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const powerOffMutation = useMutation({
    mutationFn: ({ code, force }: { code: string; force: boolean }) => api.powerOffMachine(code, force),
    onSuccess: () => {
      toast.success('已发送超融合关机指令')
      setPowerOffTarget(null)
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (code: string) => api.deleteMachine(code),
    onSuccess: (_, code) => {
      toast.success(`已删除机器 ${code}`)
      setSelectedCodes((prev) => prev.filter((c) => c !== code))
      void qc.invalidateQueries({ queryKey: ['machines'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const checkUpdatesMutation = useMutation({
    mutationFn: () => api.checkAgentUpdates(),
    onSuccess: (res) => {
      void qc.invalidateQueries({ queryKey: ['machines'] })
      if (!res.active_version) {
        toast.info('平台尚未配置推荐 Agent 版本，请先在「平台配置 → Agent 版本」上传')
        return
      }
      if (res.updatable_count === 0) {
        toast.success(`检测完成：全部兼容机器均为最新推荐版 v${res.active_version}`)
      } else {
        setQuickFilter('updatable')
        setPage(1)
        toast.warning(
          `检测完成：共 ${res.updatable_count} 台待更新至 v${res.active_version}（其中 ${res.updatable_online_count} 台在线可立即升级）`,
        )
      }
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const updatableMachines = useMemo(() => machines.filter(isMachineUpdatable), [machines])
  const batchUpgradeTargets = batchUpgradeMode === 'selected' ? selectedMachines : updatableMachines

  const runBatchAction = async (kind: 'power_on' | 'power_off' | 'maint_on' | 'maint_off' | 'delete') => {
    if (selectedMachines.length === 0) return
    if (kind === 'delete' && !window.confirm(`确认删除选中的 ${selectedMachines.length} 台测试机？`)) return
    let ok = 0
    let fail = 0
    for (const m of selectedMachines) {
      try {
        if (kind === 'power_on') await api.powerOnMachine(m.machine_code)
        else if (kind === 'power_off') await api.powerOffMachine(m.machine_code, false)
        else if (kind === 'maint_on') await api.setMachineMaintenance(m.machine_code, true, '批量维护模式')
        else if (kind === 'maint_off') await api.setMachineMaintenance(m.machine_code, false)
        else if (kind === 'delete') await api.deleteMachine(m.machine_code)
        ok++
      } catch {
        fail++
      }
    }
    toast.success(`批量操作完成：成功 ${ok} 台${fail > 0 ? `，失败/跳过 ${fail} 台` : ''}`)
    if (kind === 'delete') setSelectedCodes([])
    void qc.invalidateQueries({ queryKey: ['machines'] })
  }

  const runDebugCommand = async () => {
    if (!terminalMachine || !cmdInput.trim()) return
    const ctrl = new AbortController()
    abortRef.current = ctrl
    setRunningCmdId('pending')
    setTerminalOut((prev) => `${prev}[${shellBadgeLabel(cmdShell)}]$ ${cmdInput}\n`)
    try {
      await streamMachineDebugCommand(
        terminalMachine.machine_code,
        { command: cmdInput, cwd: cmdCwd.trim() || undefined, shell: cmdShell, timeout_seconds: 120 },
        (ev) => {
          if (ev.type === 'started' && typeof ev.execution_id === 'string') setRunningCmdId(ev.execution_id)
          else if (ev.type === 'stdout' || ev.type === 'stderr') setTerminalOut((prev) => prev + String(ev.data || ''))
          else if (ev.type === 'error') setTerminalOut((prev) => prev + `[ERROR] ${String(ev.message || '')}\n`)
          else if (ev.type === 'exit') setTerminalOut((prev) => prev + `[EXIT code=${String(ev.return_code)}]\n`)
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

  const kpiItems: Array<{ key: QuickFilter; label: string; count: number; accent?: string }> = [
    { key: 'all', label: '全部机器', count: summary.total },
    { key: 'favorites', label: '我的收藏', count: summary.favorites, accent: 'text-amber-600 dark:text-amber-400' },
    { key: 'available', label: '在线空闲', count: summary.available, accent: 'text-emerald-600 dark:text-emerald-400' },
    { key: 'busy', label: '执行中', count: summary.busy, accent: 'text-blue-600 dark:text-blue-400' },
    {
      key: 'updatable',
      label: 'Agent 待更新',
      count: summary.updatable,
      accent: summary.updatable > 0 ? 'text-amber-600 dark:text-amber-400' : 'text-muted-foreground',
    },
    { key: 'powered_off_managed', label: '已关机待唤醒', count: summary.poweredOffManaged, accent: 'text-sky-600 dark:text-sky-400' },
    { key: 'attention', label: '维护 / 关注', count: summary.attention, accent: 'text-amber-600 dark:text-amber-400' },
    { key: 'offline', label: '真实离线', count: summary.offline, accent: 'text-destructive' },
  ]

  return (
    <div className="mx-auto max-w-7xl space-y-4">
      {/* 顶栏 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <h1 className="text-2xl font-semibold tracking-tight">测试机池</h1>
          <HelpTip content="三维度状态：Agent 在线态、任务执行态与超融合电源态独立展示；支持直接按系统/架构下载托管 PZAgent、自动检测落后版本并执行单机或批量滚动升级。" />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" onClick={() => setRegOpen(true)}>
            <Download className="mr-1.5 size-4" /> 下载 Agent 与接入
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => checkUpdatesMutation.mutate()}
            disabled={checkUpdatesMutation.isPending}
          >
            <RefreshCw className={`mr-1.5 size-4 ${checkUpdatesMutation.isPending ? 'animate-spin' : ''}`} /> 检测更新
          </Button>
          {perms.update && (
            <Button
              variant="outline"
              size="sm"
              disabled={summary.updatable === 0}
              onClick={() => {
                setBatchUpgradeMode('updatable')
                setBatchUpgradeOpen(true)
              }}
            >
              <ArrowUpCircle className="mr-1.5 size-4" />
              {summary.updatable > 0 ? `批量升级 (${summary.updatable})` : '批量升级'}
            </Button>
          )}
          <Button variant="outline" size="sm" onClick={() => refetch()} disabled={isFetching}>
            <RefreshCw className={`mr-1.5 size-4 ${isFetching ? 'animate-spin' : ''}`} /> 刷新
          </Button>
        </div>
      </div>

      {/* KPI 状态快捷筛选条 */}
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4 lg:grid-cols-8">
        {kpiItems.map((it) => {
          const active = quickFilter === it.key
          return (
            <button
              key={it.key}
              type="button"
              onClick={() => {
                setQuickFilter(it.key)
                setPage(1)
              }}
              className={`rounded-lg border px-3 py-2 text-left transition-colors ${
                active ? 'border-primary bg-primary/5 ring-1 ring-primary/30' : 'bg-card hover:bg-muted/40'
              }`}
            >
              <div className="text-[11px] text-muted-foreground">{it.label}</div>
              <div className={`mt-0.5 text-lg font-semibold tabular-nums ${it.accent || ''}`}>{it.count}</div>
            </button>
          )
        })}
      </div>

      {/* 筛选、排序与视图切换工具栏 */}
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-[200px] flex-1 sm:max-w-xs">
          <Search className="pointer-events-none absolute left-2.5 top-2.5 size-4 text-muted-foreground" />
          <Input
            value={keyword}
            onChange={(e) => {
              setKeyword(e.target.value)
              setPage(1)
            }}
            placeholder="搜索名称 / IP / MAC / 机器码..."
            className="h-9 pl-8 text-xs"
          />
        </div>
        <Select
          value={osFilter}
          onValueChange={(v) => {
            setOsFilter(v)
            setPage(1)
          }}
        >
          <SelectTrigger className="h-9 w-36 text-xs">
            <SelectValue placeholder="全部系统" />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">全部系统</SelectItem>
            {osOptions.map((os) => (
              <SelectItem key={os} value={os}>
                {os}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select
          value={projectFilter}
          onValueChange={(v) => {
            setProjectFilter(v)
            setPage(1)
          }}
        >
          <SelectTrigger className="h-9 w-40 text-xs">
            <SelectValue placeholder="全部项目" />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">全部项目</SelectItem>
            {projects.map((p) => (
              <SelectItem key={p.id} value={p.id}>
                {p.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select value={sortBy} onValueChange={(v) => setSortBy(v as SortKey)}>
          <SelectTrigger className="h-9 w-40 text-xs">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="default">在线空闲优先</SelectItem>
            <SelectItem value="favorite_first">收藏优先</SelectItem>
            <SelectItem value="cpu_desc">CPU 使用率 ↓</SelectItem>
            <SelectItem value="mem_desc">内存使用率 ↓</SelectItem>
            <SelectItem value="disk_desc">磁盘使用率 ↓</SelectItem>
            <SelectItem value="name_asc">名称 A → Z</SelectItem>
          </SelectContent>
        </Select>

        <div className="ml-auto flex items-center gap-1 rounded-md border p-0.5">
          <Button
            size="icon"
            variant={viewMode === 'standard' ? 'secondary' : 'ghost'}
            className="size-8"
            title="标准卡片"
            onClick={() => setAndSaveView('standard')}
          >
            <LayoutGrid className="size-4" />
          </Button>
          <Button
            size="icon"
            variant={viewMode === 'compact' ? 'secondary' : 'ghost'}
            className="size-8"
            title="紧凑卡片"
            onClick={() => setAndSaveView('compact')}
          >
            <LayoutList className="size-4" />
          </Button>
          <Button
            size="icon"
            variant={viewMode === 'list' ? 'secondary' : 'ghost'}
            className="size-8"
            title="高密度列表"
            onClick={() => setAndSaveView('list')}
          >
            <Table2 className="size-4" />
          </Button>
        </div>
      </div>

      {/* 批量操作条 */}
      {selectedCodes.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border bg-primary/5 px-3 py-2 text-xs">
          <span className="font-medium">已选 {selectedCodes.length} 台</span>
          {perms.batchEdit && (
            <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => setBatchEditOpen(true)}>
              批量编辑
            </Button>
          )}
          {perms.debug && (
            <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => setBatchDebugOpen(true)}>
              <Terminal className="mr-1 size-3.5" /> 批量调试
            </Button>
          )}
          {perms.update && (
            <Button
              size="sm"
              variant="outline"
              className="h-7 text-xs"
              onClick={() => {
                setBatchUpgradeMode('selected')
                setBatchUpgradeOpen(true)
              }}
            >
              <ArrowUpCircle className="mr-1 size-3.5" /> 批量升级
            </Button>
          )}
          {perms.powerOn && (
            <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => void runBatchAction('power_on')}>
              <Power className="mr-1 size-3.5" /> 批量开机
            </Button>
          )}
          {perms.powerOff && (
            <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => void runBatchAction('power_off')}>
              <PowerOff className="mr-1 size-3.5" /> 批量关机
            </Button>
          )}
          {perms.maint && (
            <>
              <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => void runBatchAction('maint_on')}>
                开启维护
              </Button>
              <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => void runBatchAction('maint_off')}>
                退出维护
              </Button>
            </>
          )}
          {perms.del && (
            <Button size="sm" variant="destructive" className="h-7 text-xs" onClick={() => void runBatchAction('delete')}>
              批量删除
            </Button>
          )}
          <Button size="sm" variant="ghost" className="ml-auto h-7 px-2 text-xs" onClick={() => setSelectedCodes([])}>
            <X className="mr-1 size-3.5" /> 清除选择
          </Button>
        </div>
      )}

      {/* 主视图：卡片视图 vs 高密度列表 */}
      {viewMode === 'list' ? (
        <Card>
          <CardContent className="p-0">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead className="w-10">
                    <Checkbox
                      checked={paged.length > 0 && paged.every((m) => selectedCodes.includes(m.machine_code))}
                      onCheckedChange={toggleSelectPage}
                    />
                  </TableHead>
                  <TableHead>机器 / 地址</TableHead>
                  <TableHead>系统架构</TableHead>
                  <TableHead>三维度状态</TableHead>
                  <TableHead>资源趋势 (10次)</TableHead>
                  <TableHead>最近心跳</TableHead>
                  <TableHead className="text-right">运维操作</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {paged.map((m) => {
                  const online = m.agent_status === 'online'
                  const inMaint = m.execution_status === 'maintenance'
                  const managed = isHCIManaged(m)
                  const stopped = isManagedStopped(m)
                  return (
                    <TableRow key={m.machine_code}>
                      <TableCell>
                        <Checkbox
                          checked={selectedCodes.includes(m.machine_code)}
                          onCheckedChange={() => toggleSelect(m.machine_code)}
                        />
                      </TableCell>
                      <TableCell>
                        <div className="flex items-center gap-1.5">
                          {perms.canFavorite && (
                            <button
                              type="button"
                              onClick={() => favoriteMutation.mutate({ code: m.machine_code, fav: Boolean(m.is_favorite) })}
                              className="text-muted-foreground hover:text-amber-500"
                            >
                              <Star className={`size-3.5 ${m.is_favorite ? 'fill-amber-400 text-amber-500' : ''}`} />
                            </button>
                          )}
                          <button
                            type="button"
                            className="font-medium hover:text-primary hover:underline"
                            onClick={() => setDetailMachine(m)}
                          >
                            {machineDisplayName(m)}
                          </button>
                        </div>
                        <div className="flex flex-wrap items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                          <span>
                            {m.advertise_host}:{m.api_port} · v{m.agent_version || '0.1.0'}
                            {m.mac_address ? ` · ${m.mac_address}` : ''}
                          </span>
                          {m.agent_update_status === 'update_available' && m.latest_agent_version && (
                            <Badge
                              variant="outline"
                              className="border-amber-500/50 bg-amber-500/10 px-1.5 py-0 font-mono text-[10px] text-amber-700 dark:text-amber-300"
                            >
                              可更新 v{m.latest_agent_version}
                            </Badge>
                          )}
                        </div>
                      </TableCell>
                      <TableCell>
                        <MachineSystem machine={m} badge />
                      </TableCell>
                      <TableCell>
                        <div className="flex flex-wrap items-center gap-1">
                          <StatusBadge value={machinePrimaryStatusKey(m)} />
                          {managed && (
                            <Badge variant="secondary" className="text-[10px]">
                              {HCI_POWER_POLICY_LABELS[m.hci_power_policy || 'elastic']}
                            </Badge>
                          )}
                          {online &&
                            (m.screen_available ? (
                              <Badge variant="outline" className="gap-1 text-[10px] text-emerald-700 dark:text-emerald-300">
                                <MonitorCheck className="size-3" /> 桌面
                              </Badge>
                            ) : (
                              <Badge variant="outline" className="gap-1 text-[10px] text-amber-700 dark:text-amber-300">
                                <MonitorOff className="size-3" /> 无桌面
                              </Badge>
                            ))}
                        </div>
                      </TableCell>
                      <TableCell className="w-44">
                        {online ? (
                          <ResourceSparklines resources={m.resources} history={m.resource_history} />
                        ) : (
                          <span className="text-xs text-muted-foreground">{stopped ? '已关机节能' : '-'}</span>
                        )}
                      </TableCell>
                      <TableCell className="text-xs text-muted-foreground">{formatTime(m.last_heartbeat_at)}</TableCell>
                      <TableCell className="text-right">
                        <div className="flex items-center justify-end gap-0.5">
                          {managed && perms.console && (
                            <Button size="icon" variant="ghost" className="size-7" asChild title="远程控制台">
                              <a
                                href={`/test/machines/${encodeURIComponent(m.machine_code)}/console`}
                                target="_blank"
                                rel="noreferrer"
                              >
                                <MonitorPlay className="size-4 text-primary" />
                              </a>
                            </Button>
                          )}
                          {managed && stopped && perms.powerOn && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7"
                              title="开机"
                              onClick={() => powerOnMutation.mutate(m.machine_code)}
                            >
                              <Power className="size-4 text-emerald-600" />
                            </Button>
                          )}
                          {managed && !stopped && perms.powerOff && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7"
                              title="关机"
                              onClick={() => setPowerOffTarget(m)}
                            >
                              <PowerOff className="size-4 text-amber-600" />
                            </Button>
                          )}
                          {perms.maint && (
                            <Button
                              size="icon"
                              variant={inMaint ? 'secondary' : 'ghost'}
                              className="size-7"
                              disabled={!online}
                              title={inMaint ? '退出维护' : '维护模式'}
                              onClick={() => maintMutation.mutate({ code: m.machine_code, enabled: !inMaint })}
                            >
                              <Wrench className="size-3.5" />
                            </Button>
                          )}
                          {perms.debug && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7"
                              disabled={!online}
                              title="远程调试"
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
                          {perms.files && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7"
                              disabled={!online}
                              title="远程文件"
                              onClick={() => setFilesMachine(m)}
                            >
                              <FolderOpen className="size-4" />
                            </Button>
                          )}
                          {perms.update && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7"
                              disabled={!online}
                              title={
                                m.agent_update_status === 'update_available' && m.latest_agent_version
                                  ? `升级到 v${m.latest_agent_version}`
                                  : 'Agent 原子升级'
                              }
                              onClick={() => setUpdateMachine(m)}
                            >
                              <ArrowUpCircle
                                className={`size-4 ${m.agent_update_status === 'update_available' ? 'text-amber-600 dark:text-amber-400' : ''}`}
                              />
                            </Button>
                          )}
                          <Button
                            size="icon"
                            variant="ghost"
                            className="size-7"
                            title="详情与配置"
                            onClick={() => setDetailMachine(m)}
                          >
                            <Settings2 className="size-4" />
                          </Button>
                          {perms.del && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="size-7 text-destructive hover:text-destructive"
                              title="删除"
                              onClick={() => {
                                if (window.confirm(`确认删除机器 ${machineDisplayName(m)}？`)) {
                                  deleteMutation.mutate(m.machine_code)
                                }
                              }}
                            >
                              <Trash2 className="size-4" />
                            </Button>
                          )}
                        </div>
                      </TableCell>
                    </TableRow>
                  )
                })}
                {paged.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={7} className="py-12 text-center text-sm text-muted-foreground">
                      暂无符合条件的测试机
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
          </CardContent>
        </Card>
      ) : (
        <div
          className={
            viewMode === 'compact'
              ? 'grid gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4'
              : 'grid gap-4 sm:grid-cols-2 lg:grid-cols-3'
          }
        >
          {paged.map((m) => (
            <MachineCard
              key={m.machine_code}
              machine={m}
              density={viewMode}
              projectNames={(m.project_ids || []).map((id) => projectNameMap.get(id) || id)}
              actions={{
                selected: selectedCodes.includes(m.machine_code),
                onToggleSelect: () => toggleSelect(m.machine_code),
                onToggleFavorite: () => favoriteMutation.mutate({ code: m.machine_code, fav: Boolean(m.is_favorite) }),
                onOpenDetail: () => setDetailMachine(m),
                onToggleMaint: () => maintMutation.mutate({ code: m.machine_code, enabled: m.execution_status !== 'maintenance' }),
                onOpenDebug: () => {
                  setTerminalMachine(m)
                  setCmdShell(defaultShellForScope(inferShellScopeFromOS(m.os_type)))
                  setTerminalOut('')
                  setCmdInput('')
                },
                onOpenFiles: () => setFilesMachine(m),
                onOpenUpdate: () => setUpdateMachine(m),
                onPowerOn: () => powerOnMutation.mutate(m.machine_code),
                onPowerOff: () => setPowerOffTarget(m),
                onDelete: () => {
                  if (window.confirm(`确认删除机器 ${machineDisplayName(m)}？`)) {
                    deleteMutation.mutate(m.machine_code)
                  }
                },
                perms,
              }}
            />
          ))}
          {paged.length === 0 && (
            <Card className="col-span-full">
              <CardContent className="py-14 text-center text-sm text-muted-foreground">暂无符合条件的测试机</CardContent>
            </Card>
          )}
        </div>
      )}

      {/* 分页条 */}
      {filtered.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          <div>
            共 {filtered.length} 台 · 第 {safePage} / {totalPages} 页
          </div>
          <div className="flex items-center gap-2">
            <Select
              value={String(pageSize)}
              onValueChange={(v) => {
                setPageSize(Number(v))
                setPage(1)
              }}
            >
              <SelectTrigger className="h-8 w-24 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {[8, 12, 24, 48].map((n) => (
                  <SelectItem key={n} value={String(n)}>
                    {n} 台/页
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button size="sm" variant="outline" className="h-8" disabled={safePage <= 1} onClick={() => setPage((p) => p - 1)}>
              上一页
            </Button>
            <Button
              size="sm"
              variant="outline"
              className="h-8"
              disabled={safePage >= totalPages}
              onClick={() => setPage((p) => p + 1)}
            >
              下一页
            </Button>
          </div>
        </div>
      )}

      {/* 机器详情与超融合绑定抽屉 */}
      <MachineDetailDrawer machine={detailMachine} projects={projects} onClose={() => setDetailMachine(null)} />

      {/* 远程命令调试 Sheet */}
      <Sheet open={Boolean(terminalMachine)} onOpenChange={(v) => !v && setTerminalMachine(null)}>
        <SheetContent className="flex w-full flex-col sm:max-w-2xl data-[side=right]:sm:max-w-2xl">
          <SheetHeader>
            <SheetTitle className="flex items-center gap-1.5">
              远程命令调试 · {terminalMachine ? machineDisplayName(terminalMachine) : ''}
              <HelpTip content="直连测试机流式 NDJSON 调试接口，与测试执行槽位相互独立，互不阻塞。" />
            </SheetTitle>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-hidden">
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
              placeholder="输入命令（Enter 执行，Shift+Enter 换行）"
              className="min-h-[56px] font-mono text-xs"
            />
            <div className="log-viewer flex-1 overflow-auto rounded-lg border bg-zinc-950 p-3 font-mono text-xs text-zinc-100">
              {terminalOut ? <AnsiLog content={terminalOut} /> : <span className="text-zinc-500">等待输入命令...</span>}
            </div>
          </div>
        </SheetContent>
      </Sheet>

      {/* 远程文件服务 Sheet */}
      <Sheet open={Boolean(filesMachine)} onOpenChange={(v) => !v && setFilesMachine(null)}>
        <SheetContent className="flex w-full flex-col sm:max-w-2xl data-[side=right]:sm:max-w-2xl">
          <SheetHeader>
            <SheetTitle className="flex items-center gap-1.5">
              远程文件管理 · {filesMachine ? machineDisplayName(filesMachine) : ''}
              <HelpTip content="支持盘符/工作区浏览、新建目录、重命名、上传与流式下载，自动保护系统核心路径。" />
            </SheetTitle>
          </SheetHeader>
          <div className="min-h-0 flex-1 overflow-hidden">
            {filesMachine && <MachineFilesPanel machineCode={filesMachine.machine_code} />}
          </div>
        </SheetContent>
      </Sheet>

      {/* 关机方式选择弹窗 */}
      <Dialog open={Boolean(powerOffTarget)} onOpenChange={(v) => !v && setPowerOffTarget(null)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>关闭虚拟机 · {powerOffTarget ? machineDisplayName(powerOffTarget) : ''}</DialogTitle>
          </DialogHeader>
          <div className="flex flex-col gap-2 py-2">
            <Button
              variant="outline"
              onClick={() => powerOffTarget && powerOffMutation.mutate({ code: powerOffTarget.machine_code, force: false })}
              disabled={powerOffMutation.isPending}
            >
              ACPI 优雅关机（推荐）
            </Button>
            <Button
              variant="destructive"
              onClick={() => powerOffTarget && powerOffMutation.mutate({ code: powerOffTarget.machine_code, force: true })}
              disabled={powerOffMutation.isPending}
            >
              强制断电（立即断电）
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      {/* 单机托管版本原子升级 Dialog */}
      <MachineUpgradeDialog machine={updateMachine} onClose={() => setUpdateMachine(null)} />

      {/* 批量编辑、批量调试、批量滚动升级与下载接入 */}
      <BatchEditMachinesDialog
        machines={selectedMachines}
        projects={projects}
        open={batchEditOpen}
        onOpenChange={setBatchEditOpen}
        onDone={() => setSelectedCodes([])}
      />
      <BatchDebugSheet machines={selectedMachines} open={batchDebugOpen} onOpenChange={setBatchDebugOpen} />
      <BatchUpgradeSheet
        machines={batchUpgradeTargets}
        open={batchUpgradeOpen}
        onOpenChange={setBatchUpgradeOpen}
      />
      <MachineRegistrationDialog open={regOpen} onOpenChange={setRegOpen} />
    </div>
  )
}
