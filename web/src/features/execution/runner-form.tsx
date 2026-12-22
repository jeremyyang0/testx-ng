import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { BookmarkPlus, LoaderCircle, Plus, RefreshCw, X } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type {
  Framework,
  Machine,
  Project,
  ProjectBranchesResponse,
  TaskTemplate,
  TemplateScheduleType,
} from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import { ShellSelect, defaultShellForScope, inferShellScopeFromOS, type ShellMode } from '@/shared/shell-select'
import {
  countValidEnv,
  EnvPopupDialog,
  envEntriesToRecord,
  recordToEnvEntries,
  ScriptWithEnvField,
  type EnvEntry,
} from '@/features/frameworks/env-editor'
import {
  buildDefaultParamValues,
  compactFrameworkParams,
  FrameworkParamsForm,
  validateFrameworkParams,
} from '@/features/frameworks/params-form'

export interface RunnerFormSubmitPayload {
  name: string
  description: string
  template_id?: string
  project_id: string
  branch: string
  parallelism: number
  preferred_machine_code: string
  target_os_types: string[]
  require_screen: boolean
  timeout_seconds: number
  priority: number
  params: Record<string, unknown>
  extra_cli_args: string
  template_pre_clone_script: string
  template_pre_clone_shell: string
  setup_script: string
  setup_shell: string
  setup_env?: Record<string, string>
  teardown_script: string
  teardown_shell: string
  teardown_env?: Record<string, string>
  schedule_type: TemplateScheduleType
  interval_minutes: number
  cron_expr: string
  cron_enabled: boolean
}

type HookEnvTarget = 'setup' | 'teardown'

function isMachineIdle(m: Machine): boolean {
  return m.agent_status === 'online' && m.execution_status === 'idle'
}

function machineStatusLabel(m: Machine): string {
  if (m.execution_status === 'deleting') return '删除中'
  if (m.hci_cluster_id && m.hci_vm_id && m.hci_power_state === 'stopped' && m.agent_status !== 'online') {
    return '已关机待唤醒'
  }
  if (m.hci_cluster_id && m.hci_vm_id && m.hci_power_state === 'starting') return '开机中'
  if (m.agent_status !== 'online') return '离线'
  if (m.execution_status === 'idle') return '空闲'
  if (m.execution_status === 'maintenance') return '维护中'
  return m.execution_status || '忙碌'
}

function resolveInitialScheduleType(initial?: TaskTemplate | null): TemplateScheduleType {
  if (!initial) return 'none'
  if (initial.schedule_type === 'interval' || initial.schedule_type === 'cron' || initial.schedule_type === 'none') {
    return initial.schedule_type
  }
  if (initial.cron_expr?.trim()) return 'cron'
  if (initial.interval_minutes && initial.interval_minutes > 0) return 'interval'
  return 'none'
}

function resolveInitialParams(
  initial: TaskTemplate | null | undefined,
  projects: Project[],
  frameworks: Framework[],
): Record<string, unknown> {
  if (!initial) return {}
  const proj = projects.find((p) => p.id === initial.project_id)
  const fwName = (proj?.framework_name || '').trim().toLowerCase()
  const fw = frameworks.find((f) => f.name.toLowerCase() === fwName)
  const base = buildDefaultParamValues(fw?.params)
  for (const [k, v] of Object.entries(initial.params || {})) {
    if (k === 'require_screen') continue
    base[k] = v
  }
  return base
}

export function RunnerForm({
  mode,
  initial,
  projects,
  frameworks,
  machines,
  templates = [],
  submitting = false,
  canSaveTemplate = false,
  onSaveAsTemplate,
  onCancel,
  onSubmit,
}: {
  mode: 'task' | 'template'
  initial?: TaskTemplate | null
  projects: Project[]
  frameworks: Framework[]
  machines: Machine[]
  templates?: TaskTemplate[]
  submitting?: boolean
  canSaveTemplate?: boolean
  onSaveAsTemplate?: (payload: RunnerFormSubmitPayload) => Promise<TaskTemplate | void>
  onCancel: () => void
  onSubmit: (payload: RunnerFormSubmitPayload) => Promise<void> | void
}) {
  const isTemplate = mode === 'template'
  const queryClient = useQueryClient()
  const [activeTab, setActiveTab] = useState<'basic' | 'execution' | 'schedule'>('basic')

  const [selectedTemplateId, setSelectedTemplateId] = useState<string>('')
  const [saveTplOpen, setSaveTplOpen] = useState(false)
  const [saveTplName, setSaveTplName] = useState('')
  const [saveTplDesc, setSaveTplDesc] = useState('')
  const [saveTplScheduleType, setSaveTplScheduleType] = useState<TemplateScheduleType>('none')
  const [saveTplInterval, setSaveTplInterval] = useState(60)
  const [saveTplCronExpr, setSaveTplCronExpr] = useState('0 2 * * *')
  const [saveTplCronEnabled, setSaveTplCronEnabled] = useState(false)
  const [savingTpl, setSavingTpl] = useState(false)

  const [name, setName] = useState(initial?.name || '')
  const [description, setDescription] = useState(initial?.description || '')
  const [projectId, setProjectId] = useState(initial?.project_id || '')
  const [branch, setBranch] = useState(initial?.branch || '')
  const [refreshingBranches, setRefreshingBranches] = useState(false)
  const [branchRefreshError, setBranchRefreshError] = useState<string | null>(null)
  const [parallelism, setParallelism] = useState(initial?.parallelism || 1)
  const [preferredMachine, setPreferredMachine] = useState(initial?.preferred_machine_code || '')
  const [selectedOS, setSelectedOS] = useState<string[]>(initial?.target_os_types || [])
  const [customOSInput, setCustomOSInput] = useState('')
  const [requireScreen, setRequireScreen] = useState(
    Boolean(initial?.require_screen || initial?.params?.require_screen),
  )
  const [timeoutSeconds, setTimeoutSeconds] = useState(initial?.timeout_seconds ?? 3600)
  const [priority, setPriority] = useState(1)
  const [templatePreCloneScript, setTemplatePreCloneScript] = useState(initial?.template_pre_clone_script || '')
  const [templatePreCloneShell, setTemplatePreCloneShell] = useState<ShellMode>(
    (initial?.template_pre_clone_shell as ShellMode) || 'auto',
  )
  const [setupScript, setSetupScript] = useState(initial?.setup_script || '')
  const [setupShell, setSetupShell] = useState<ShellMode>((initial?.setup_shell as ShellMode) || 'auto')
  const [setupEnv, setSetupEnv] = useState<EnvEntry[]>(() => recordToEnvEntries(initial?.setup_env))
  const [teardownScript, setTeardownScript] = useState(initial?.teardown_script || '')
  const [teardownShell, setTeardownShell] = useState<ShellMode>((initial?.teardown_shell as ShellMode) || 'auto')
  const [teardownEnv, setTeardownEnv] = useState<EnvEntry[]>(() => recordToEnvEntries(initial?.teardown_env))
  const [envTarget, setEnvTarget] = useState<HookEnvTarget | null>(null)
  const [fwParams, setFwParams] = useState<Record<string, unknown>>(() =>
    resolveInitialParams(initial, projects, frameworks),
  )
  const [extraCLIArgs, setExtraCLIArgs] = useState(initial?.extra_cli_args || '')

  // 模板专属定时配置
  const [scheduleType, setScheduleType] = useState<TemplateScheduleType>(() => resolveInitialScheduleType(initial))
  const [intervalMinutes, setIntervalMinutes] = useState(initial?.interval_minutes || 60)
  const [cronExpr, setCronExpr] = useState(initial?.cron_expr || '0 2 * * *')
  const [cronEnabled, setCronEnabled] = useState(Boolean(initial?.cron_enabled))

  const selectedProject = useMemo(() => projects.find((p) => p.id === projectId), [projects, projectId])
  const hasRepository = Boolean(selectedProject?.repository?.trim())
  const selectedFramework = useMemo(() => {
    const fwName = (selectedProject?.framework_name || '').trim().toLowerCase()
    if (!fwName) return undefined
    return frameworks.find((f) => f.name.toLowerCase() === fwName)
  }, [frameworks, selectedProject])
  const canDistributed = Boolean(
    selectedProject?.support_distributed &&
      (selectedFramework?.capabilities.case_queue_distributed || selectedFramework?.capabilities.custom_coordinator),
  )

  const branchesQuery = useQuery<ProjectBranchesResponse>({
    queryKey: ['project-branches', projectId],
    queryFn: () => api.listProjectBranches(projectId, false),
    enabled: Boolean(projectId && hasRepository),
    staleTime: 30_000,
    retry: false,
  })

  const remoteBranches = useMemo(
    () => (hasRepository && branchesQuery.data?.configured ? branchesQuery.data.branches || [] : []),
    [hasRepository, branchesQuery.data],
  )
  const remoteDefaultBranch = hasRepository ? branchesQuery.data?.default_branch || '' : ''
  const branchesLoading = hasRepository && (branchesQuery.isLoading || refreshingBranches)
  const branchesErrorMsg = useMemo(() => {
    if (!hasRepository) return null
    if (branchRefreshError) return branchRefreshError
    if (branchesQuery.error) {
      return branchesQuery.error instanceof Error ? branchesQuery.error.message : String(branchesQuery.error)
    }
    return null
  }, [hasRepository, branchRefreshError, branchesQuery.error])

  const warnedMissingBranchRef = useRef<string>('')
  useEffect(() => {
    if (!hasRepository || !branchesQuery.data?.configured) return
    const available = branchesQuery.data.branches || []
    if (available.length === 0) return
    const current = branch.trim()
    if (!current) {
      const next = branchesQuery.data.default_branch || available[0] || ''
      if (next) setBranch(next)
      return
    }
    if (!available.includes(current)) {
      const warnKey = `${projectId}:${current}`
      if (warnedMissingBranchRef.current !== warnKey) {
        warnedMissingBranchRef.current = warnKey
        toast.warning(`原分支「${current}」已不在远端仓库中，请重新选择`)
      }
      setBranch('')
    }
  }, [hasRepository, projectId, branchesQuery.data, branch])

  const refreshBranches = async () => {
    if (!projectId || !hasRepository || refreshingBranches) return
    setRefreshingBranches(true)
    setBranchRefreshError(null)
    try {
      const fresh = await api.listProjectBranches(projectId, true)
      queryClient.setQueryData(['project-branches', projectId], fresh)
      toast.success(`已获取 ${fresh.branches.length} 个远端分支`)
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      setBranchRefreshError(msg)
      toast.error(`获取分支失败：${msg}`)
    } finally {
      setRefreshingBranches(false)
    }
  }

  // 框架列表异步加载或项目绑定的框架变化时，自动补齐该框架的参数默认值（不覆盖用户已填值）
  const prevFwNameRef = useRef<string>(selectedFramework?.name || '')
  useEffect(() => {
    if (!selectedFramework) return
    const defaults = buildDefaultParamValues(selectedFramework.params)
    const fwChanged = Boolean(prevFwNameRef.current && prevFwNameRef.current !== selectedFramework.name)
    setFwParams((prev) => (fwChanged ? defaults : { ...defaults, ...prev }))
    prevFwNameRef.current = selectedFramework.name
  }, [selectedFramework])

  const projectPoolMachines = useMemo(() => {
    const allowedCodes = selectedProject?.machine_codes || []
    if (allowedCodes.length === 0) return []
    const codeSet = new Set(allowedCodes)
    return machines.filter((m) => codeSet.has(m.machine_code))
  }, [machines, selectedProject])

  const osStats = useMemo(() => {
    const map = new Map<string, { os: string; total: number; idle: number }>()
    for (const m of projectPoolMachines) {
      const os = (m.os_type || '').trim()
      if (!os) continue
      const existing = map.get(os) || { os, total: 0, idle: 0 }
      existing.total += 1
      if (isMachineIdle(m)) existing.idle += 1
      map.set(os, existing)
    }
    for (const os of selectedOS) {
      if (!map.has(os)) map.set(os, { os, total: 0, idle: 0 })
    }
    return [...map.values()].sort((a, b) => a.os.localeCompare(b.os, 'zh-CN'))
  }, [projectPoolMachines, selectedOS])

  const matchingMachines = useMemo(() => {
    if (selectedOS.length === 0) return projectPoolMachines
    const allowed = new Set(selectedOS.map((s) => s.toLowerCase()))
    return projectPoolMachines.filter((m) => allowed.has((m.os_type || '').trim().toLowerCase()))
  }, [projectPoolMachines, selectedOS])

  const handleProjectChange = (nextProjectId: string) => {
    setProjectId(nextProjectId)
    setBranch('')
    setBranchRefreshError(null)
    warnedMissingBranchRef.current = ''
    const proj = projects.find((p) => p.id === nextProjectId)
    const fwName = (proj?.framework_name || '').trim().toLowerCase()
    const fw = frameworks.find((f) => f.name.toLowerCase() === fwName)
    setFwParams(buildDefaultParamValues(fw?.params))
    prevFwNameRef.current = fw?.name || ''
    setPreferredMachine('')
    if (!proj?.support_distributed) {
      setParallelism(1)
    }
  }

  const toggleOS = (os: string, checked: boolean) => {
    setSelectedOS((prev) => (checked ? Array.from(new Set([...prev, os])) : prev.filter((item) => item !== os)))
  }

  const addCustomOS = () => {
    const val = customOSInput.trim()
    if (!val) return
    setSelectedOS((prev) => Array.from(new Set([...prev, val])))
    setCustomOSInput('')
  }

  const applyTemplate = (tplId: string) => {
    if (tplId === '__none__') {
      setSelectedTemplateId('')
      return
    }
    const tpl = templates.find((t) => t.id === tplId)
    if (!tpl) return
    setSelectedTemplateId(tpl.id)
    setName(`${tpl.name} (${new Date().toLocaleTimeString('zh-CN', { hour12: false })})`)
    setDescription(tpl.description || '')
    setProjectId(tpl.project_id)
    setBranch(tpl.branch || '')
    setBranchRefreshError(null)
    warnedMissingBranchRef.current = ''
    setParallelism(tpl.parallelism || 1)
    setPreferredMachine(tpl.preferred_machine_code || '')
    setSelectedOS(tpl.target_os_types || [])
    setRequireScreen(Boolean(tpl.require_screen || tpl.params?.require_screen))
    setTimeoutSeconds(tpl.timeout_seconds ?? 3600)
    setTemplatePreCloneScript(tpl.template_pre_clone_script || '')
    setTemplatePreCloneShell((tpl.template_pre_clone_shell as ShellMode) || 'auto')
    setSetupScript(tpl.setup_script || '')
    setSetupShell((tpl.setup_shell as ShellMode) || 'auto')
    setSetupEnv(recordToEnvEntries(tpl.setup_env))
    setTeardownScript(tpl.teardown_script || '')
    setTeardownShell((tpl.teardown_shell as ShellMode) || 'auto')
    setTeardownEnv(recordToEnvEntries(tpl.teardown_env))
    setExtraCLIArgs(tpl.extra_cli_args || '')
    setFwParams(resolveInitialParams(tpl, projects, frameworks))
    toast.success(`已载入模板「${tpl.name}」`)
  }

  const buildPayload = (overrides?: Partial<RunnerFormSubmitPayload>): RunnerFormSubmitPayload => {
    const compactedParams = compactFrameworkParams(selectedFramework?.params, fwParams)
    if (requireScreen) {
      compactedParams.require_screen = true
    }
    return {
      name: name.trim(),
      description: description.trim(),
      template_id: !isTemplate && selectedTemplateId ? selectedTemplateId : undefined,
      project_id: projectId,
      branch: branch.trim(),
      parallelism: canDistributed ? Math.max(1, parallelism) : 1,
      preferred_machine_code: preferredMachine.trim(),
      target_os_types: selectedOS,
      require_screen: requireScreen,
      timeout_seconds: Math.max(0, Number(timeoutSeconds) || 0),
      priority: Math.min(10, Math.max(1, Math.trunc(Number(priority) || 1))),
      params: compactedParams,
      extra_cli_args: extraCLIArgs.trim(),
      template_pre_clone_script: templatePreCloneScript.trim(),
      template_pre_clone_shell: templatePreCloneShell === 'auto' ? '' : templatePreCloneShell,
      setup_script: setupScript.trim(),
      setup_shell: setupShell === 'auto' ? '' : setupShell,
      setup_env: envEntriesToRecord(setupEnv),
      teardown_script: teardownScript.trim(),
      teardown_shell: teardownShell === 'auto' ? '' : teardownShell,
      teardown_env: envEntriesToRecord(teardownEnv),
      schedule_type: isTemplate ? scheduleType : 'none',
      interval_minutes: isTemplate && scheduleType === 'interval' ? Math.max(1, intervalMinutes) : 0,
      cron_expr: isTemplate && scheduleType === 'cron' ? cronExpr.trim() : '',
      cron_enabled: isTemplate && scheduleType !== 'none' ? cronEnabled : false,
      ...overrides,
    }
  }

  const openSaveAsTemplate = () => {
    if (!projectId) {
      setActiveTab('basic')
      toast.error('请先选择所属项目再保存为模板')
      return
    }
    const missingErr = validateFrameworkParams(selectedFramework?.params, fwParams)
    if (missingErr) {
      setActiveTab('execution')
      toast.error(missingErr)
      return
    }
    const stripped = name.trim().replace(/\s*\(\d{2}:\d{2}(:\d{2})?\)\s*$/, '')
    setSaveTplName(stripped || `${selectedProject?.name || '测试'} 执行模板`)
    setSaveTplDesc(description.trim())
    setSaveTplScheduleType('none')
    setSaveTplInterval(60)
    setSaveTplCronExpr('0 2 * * *')
    setSaveTplCronEnabled(false)
    setSaveTplOpen(true)
  }

  const confirmSaveAsTemplate = async () => {
    if (!onSaveAsTemplate) return
    if (!saveTplName.trim()) {
      toast.error('请填写模板名称')
      return
    }
    if (saveTplCronEnabled && saveTplScheduleType === 'none') {
      toast.error('启用定时前请选择触发方式')
      return
    }
    if (saveTplScheduleType === 'interval' && (!Number.isInteger(saveTplInterval) || saveTplInterval < 1)) {
      toast.error('间隔分钟必须为 >= 1 的整数')
      return
    }
    if (saveTplScheduleType === 'cron' && saveTplCronExpr.trim().split(/\s+/).length !== 5) {
      toast.error('请输入标准 5 段 Cron 表达式（分 时 日 月 周）')
      return
    }
    setSavingTpl(true)
    try {
      const created = await onSaveAsTemplate(
        buildPayload({
          name: saveTplName.trim(),
          description: saveTplDesc.trim(),
          template_id: undefined,
          schedule_type: saveTplScheduleType,
          interval_minutes: saveTplScheduleType === 'interval' ? Math.max(1, saveTplInterval) : 0,
          cron_expr: saveTplScheduleType === 'cron' ? saveTplCronExpr.trim() : '',
          cron_enabled: saveTplScheduleType !== 'none' ? saveTplCronEnabled : false,
        }),
      )
      if (created?.id) {
        setSelectedTemplateId(created.id)
      }
      setSaveTplOpen(false)
    } finally {
      setSavingTpl(false)
    }
  }

  const handleSave = async () => {
    if (!name.trim()) {
      setActiveTab('basic')
      toast.error(isTemplate ? '请填写模板名称' : '请填写任务名称')
      return
    }
    if (!projectId) {
      setActiveTab('basic')
      toast.error('请选择所属项目')
      return
    }
    const missingErr = validateFrameworkParams(selectedFramework?.params, fwParams)
    if (missingErr) {
      setActiveTab('execution')
      toast.error(missingErr)
      return
    }
    if (isTemplate) {
      if (cronEnabled && scheduleType === 'none') {
        setActiveTab('schedule')
        toast.error('启用定时前请选择触发方式（固定间隔或 Cron）')
        return
      }
      if (scheduleType === 'interval' && (!Number.isInteger(intervalMinutes) || intervalMinutes < 1)) {
        setActiveTab('schedule')
        toast.error('间隔分钟必须为 >= 1 的整数')
        return
      }
      if (scheduleType === 'cron' && cronExpr.trim().split(/\s+/).length !== 5) {
        setActiveTab('schedule')
        toast.error('请输入标准 5 段 Cron 表达式（分 时 日 月 周）')
        return
      }
    }

    await onSubmit(buildPayload())
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v as 'basic' | 'execution' | 'schedule')}
        className="flex min-h-0 flex-1 flex-col"
      >
        <TabsList>
          <TabsTrigger value="basic">基本信息</TabsTrigger>
          <TabsTrigger value="execution">执行配置</TabsTrigger>
          {isTemplate && <TabsTrigger value="schedule">定时触发</TabsTrigger>}
        </TabsList>

        {/* Tab 1: 基本信息 */}
        <TabsContent value="basic" className="mt-3 flex-1 space-y-4 overflow-y-auto pr-1">
          {!isTemplate && (
            <div className="space-y-1.5 rounded-lg border bg-muted/25 p-3" data-testid="runner-template-picker">
              <div className="flex items-center justify-between gap-2">
                <Label className="inline-flex items-center gap-1.5 text-xs font-medium">
                  从模板加载（可选）
                  <HelpTip content="选择模板后会自动填充项目、机器、框架参数与脚本配置，并在创建任务时关联该模板，便于后续按模板筛选执行记录。" />
                </Label>
                {selectedTemplateId && (
                  <button
                    type="button"
                    onClick={() => setSelectedTemplateId('')}
                    className="text-[11px] text-muted-foreground hover:text-foreground hover:underline"
                  >
                    取消模板关联
                  </button>
                )}
              </div>
              {templates.length > 0 ? (
                <Select value={selectedTemplateId || '__none__'} onValueChange={applyTemplate}>
                  <SelectTrigger className="w-full bg-background" data-testid="runner-template-select">
                    <SelectValue placeholder="选择一个已有执行模板自动填充..." />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="__none__">不使用模板（空白配置）</SelectItem>
                    {templates.map((tpl) => (
                      <SelectItem key={tpl.id} value={tpl.id}>
                        {tpl.name}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              ) : (
                <p className="text-xs text-muted-foreground">
                  暂无已有模板，填写下方配置后可点击底部「保存为模板」以便复用。
                </p>
              )}
            </div>
          )}

          <div className="space-y-1.5">
            <Label>
              {isTemplate ? '模板名称' : '任务名称'} <span className="text-destructive">*</span>
            </Label>
            <Input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={isTemplate ? '例如：每日凌晨全量回归' : '例如：核心交易回归-主干'}
            />
          </div>

          <div className="space-y-1.5">
            <Label>描述（可选）</Label>
            <Textarea
              rows={2}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="补充本次执行目的、版本说明或回归范围"
              className="text-xs"
            />
          </div>

          <div className="space-y-1.5">
            <Label>
              所属项目 <span className="text-destructive">*</span>
            </Label>
            <Select value={projectId} onValueChange={handleProjectChange}>
              <SelectTrigger className="w-full">
                <SelectValue placeholder="选择项目" />
              </SelectTrigger>
              <SelectContent>
                {projects.map((p) => (
                  <SelectItem key={p.id} value={p.id}>
                    {p.name} ({p.framework_name})
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="flex items-center justify-between rounded-lg border bg-muted/40 px-3.5 py-2.5">
            <span className="text-xs font-medium text-muted-foreground">绑定测试框架</span>
            <div className="flex items-center gap-2 text-sm font-medium">
              {selectedFramework ? (
                <>
                  <span>{selectedFramework.display_name}</span>
                  <Badge variant="secondary" className="font-mono text-[11px]">
                    {selectedFramework.name}
                  </Badge>
                </>
              ) : (
                <span className="text-xs text-muted-foreground">请先选择项目</span>
              )}
            </div>
          </div>
        </TabsContent>

        {/* Tab 2: 执行配置 */}
        <TabsContent value="execution" className="mt-3 flex-1 space-y-4 overflow-y-auto pr-1 pb-1">
          {/* 目标系统多选（机器池聚合 + 空闲数） */}
          <div className="space-y-2 rounded-lg border p-3">
            <div className="flex items-center justify-between gap-2">
              <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
                目标系统
                <HelpTip content="从当前项目关联的机器池实时聚合操作系统与空闲数量；支持多选混用调度，留空表示不限制系统类型。" />
              </Label>
              <div className="flex items-center gap-1">
                <Input
                  value={customOSInput}
                  onChange={(e) => setCustomOSInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault()
                      addCustomOS()
                    }
                  }}
                  placeholder="添加系统如 Win10"
                  className="h-7 w-40 text-xs"
                />
                <Button type="button" size="sm" variant="outline" className="h-7 px-2 text-xs" onClick={addCustomOS}>
                  <Plus className="size-3" />
                </Button>
              </div>
            </div>
            {osStats.length > 0 ? (
              <div className="flex flex-wrap gap-2">
                {osStats.map((entry) => {
                  const checked = selectedOS.includes(entry.os)
                  return (
                    <label
                      key={entry.os}
                      className={`inline-flex cursor-pointer items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs transition-colors ${
                        checked ? 'border-primary bg-primary/10 text-primary' : 'bg-background hover:bg-muted/50'
                      }`}
                    >
                      <Checkbox checked={checked} onCheckedChange={(v) => toggleOS(entry.os, Boolean(v))} />
                      <span className="font-medium">{entry.os}</span>
                      <span className="text-[11px] text-muted-foreground">
                        ({entry.idle}/{entry.total} 空闲)
                      </span>
                    </label>
                  )
                })}
              </div>
            ) : (
              <div className="text-xs text-muted-foreground">
                {selectedProject
                  ? '该项目暂未关联测试机器，请先在「测试机器」中关联该项目'
                  : '请先选择项目'}
              </div>
            )}
            {selectedOS.length > 0 && (
              <div className="flex flex-wrap items-center gap-1 pt-0.5">
                {selectedOS.map((os) => (
                  <Badge key={os} variant="secondary" className="gap-1 text-[11px]">
                    {os}
                    <button
                      type="button"
                      onClick={() => toggleOS(os, false)}
                      className="rounded-full hover:text-destructive"
                      aria-label={`移除 ${os}`}
                    >
                      <X className="size-3" />
                    </button>
                  </Badge>
                ))}
              </div>
            )}
          </div>

          <div className="form-grid">
            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                并行数
                <HelpTip
                  content={
                    canDistributed
                      ? '当前项目已开启分布式，平台将按并行数自动分配多台在线空闲机器动态抢占分片。'
                      : '当前项目未开启分布式或框架未声明分布式能力，已锁定为单机执行。'
                  }
                />
              </Label>
              <Input
                type="number"
                min={1}
                max={32}
                disabled={!canDistributed}
                value={canDistributed ? parallelism : 1}
                onChange={(e) => setParallelism(Number(e.target.value) || 1)}
              />
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                {canDistributed && parallelism > 1 ? '指定主节点' : '指定执行机器'}
                <HelpTip content="留空将从匹配目标系统的空闲机器自动分配；单机模式指定后将等待该机器空闲，分布式模式优先由该机承担首机收集与执行。" />
              </Label>
              <Select
                value={preferredMachine || '__auto__'}
                onValueChange={(v) => setPreferredMachine(v === '__auto__' ? '' : v)}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="留空自动随机选择" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__auto__">留空自动随机选择</SelectItem>
                  {matchingMachines.map((m) => (
                    <SelectItem
                      key={m.machine_code}
                      value={m.machine_code}
                      disabled={m.execution_status === 'deleting'}
                    >
                      {m.hostname || m.machine_code} ({m.os_type} · {machineStatusLabel(m)})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                超时秒数（0 为不限）
                <HelpTip content="整次执行超时上限（秒），填 0 表示不限制超时。" />
              </Label>
              <Input
                type="number"
                min={0}
                value={timeoutSeconds}
                onChange={(e) => setTimeoutSeconds(Math.max(0, Number(e.target.value) || 0))}
              />
            </div>

            <div className="space-y-1.5">
              <Label>优先级</Label>
              <Input
                type="number"
                min={1}
                max={10}
                value={priority}
                onChange={(e) => setPriority(Math.min(10, Math.max(1, Number(e.target.value) || 1)))}
              />
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                代码分支
                <HelpTip
                  content={
                    hasRepository
                      ? '自动从项目配置的 Git 仓库获取远端可选分支（默认分支置顶）；点击右侧按钮可强制实时刷新。获取失败时可直接手动填写。'
                      : '当前项目未配置代码仓库地址，可留空或按需手动填写分支名。'
                  }
                />
              </Label>
              {hasRepository ? (
                <div className="space-y-1">
                  <div className="flex items-center gap-1.5">
                    {remoteBranches.length > 0 && !branchesErrorMsg ? (
                      <Select
                        value={branch || undefined}
                        onValueChange={setBranch}
                        disabled={branchesLoading}
                      >
                        <SelectTrigger className="w-full">
                          <SelectValue
                            placeholder={branchesLoading ? '正在获取远端分支...' : '请选择代码分支'}
                          />
                        </SelectTrigger>
                        <SelectContent>
                          {remoteBranches.map((b) => (
                            <SelectItem key={b} value={b}>
                              <span className="inline-flex items-center gap-1.5">
                                <span className="font-mono text-xs">{b}</span>
                                {b === remoteDefaultBranch && (
                                  <Badge variant="secondary" className="px-1 py-0 text-[10px]">
                                    默认
                                  </Badge>
                                )}
                              </span>
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    ) : branchesLoading ? (
                      <Select disabled>
                        <SelectTrigger className="w-full">
                          <SelectValue placeholder="正在获取远端分支..." />
                        </SelectTrigger>
                      </Select>
                    ) : (
                      <Input
                        value={branch}
                        onChange={(e) => setBranch(e.target.value)}
                        placeholder="可手动填写分支（留空使用默认分支）"
                      />
                    )}
                    <Button
                      type="button"
                      size="icon"
                      variant="outline"
                      className="shrink-0"
                      title="刷新远端分支"
                      aria-label="刷新远端分支"
                      disabled={!projectId || branchesLoading}
                      onClick={() => void refreshBranches()}
                    >
                      {branchesLoading ? (
                        <LoaderCircle className="size-4 animate-spin" />
                      ) : (
                        <RefreshCw className="size-4" />
                      )}
                    </Button>
                  </div>
                  {branchesErrorMsg && (
                    <p className="text-xs text-destructive break-all">
                      获取分支失败：{branchesErrorMsg}
                    </p>
                  )}
                </div>
              ) : (
                <Input
                  value={branch}
                  onChange={(e) => setBranch(e.target.value)}
                  placeholder="留空使用默认分支"
                />
              )}
            </div>

            <div className="flex h-9 items-center justify-between self-end rounded-md border px-3">
              <span className="inline-flex items-center gap-1.5 text-xs font-medium">
                要求交互桌面可用
                <HelpTip content="开启后仅调度到已检测到可用交互桌面的测试机（screen_available = true），适用于 UI 自动化任务。" />
              </span>
              <Switch checked={requireScreen} onCheckedChange={setRequireScreen} />
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
                模板机执行
                <HelpTip content="仅在任务需要从超融合模板自动克隆机器时生效：克隆前先拉起模板机执行该命令并关机后再克隆（同任务仅生效一次，支持 {{params.*}}）；不需要克隆机器时自动忽略。" />
              </Label>
              <ShellSelect
                value={
                  templatePreCloneShell === 'auto'
                    ? defaultShellForScope(inferShellScopeFromOS(selectedOS))
                    : templatePreCloneShell
                }
                scope={inferShellScopeFromOS(selectedOS)}
                onChange={setTemplatePreCloneShell}
              />
            </div>
            <Textarea
              rows={2}
              value={templatePreCloneScript}
              onChange={(e) => setTemplatePreCloneScript(e.target.value)}
              data-testid="runner-template-pre-clone-input"
              placeholder={'可选，仅克隆机器前在模板机执行 1 次并关机再克隆，例如：\ngit pull && update-env.bat'}
              className="font-mono text-xs"
            />
          </div>

          <ScriptWithEnvField
            label="任务前执行"
            tip="每台执行机拉取代码后、执行框架前运行 1 次（支持多行脚本与 {{params.*}}，走 pzagent 脚本执行器，默认工作目录为 pzagent 的 workspace/<项目名>）。右侧可选择命令行模式（Windows 支持 CMD/PowerShell，Linux 支持 Bash/sh）并点击 ... 配置本阶段环境变量。"
            value={setupScript}
            onChange={setSetupScript}
            envCount={countValidEnv(setupEnv)}
            onOpenEnv={() => setEnvTarget('setup')}
            shell={setupShell === 'auto' ? defaultShellForScope(inferShellScopeFromOS(selectedOS)) : setupShell}
            shellScope={inferShellScopeFromOS(selectedOS)}
            onShellChange={setSetupShell}
            placeholder={'可选，支持多行命令，例如：\npip install -r requirements.txt'}
          />

          <FrameworkParamsForm
            frameworkName={selectedFramework?.display_name || selectedProject?.framework_name}
            projectSelected={Boolean(projectId)}
            params={selectedFramework?.params}
            values={fwParams}
            onChange={setFwParams}
          />

          <div className="space-y-1.5">
            <Label className="inline-flex items-center gap-1">
              附加命令行参数（可选）
              <HelpTip content="可临时补充框架参数表中未收录的 CLI 选项（如 --tb=short -x），执行阶段自动拼接到 {{cli_args}} 末尾。" />
            </Label>
            <Input
              value={extraCLIArgs}
              onChange={(e) => setExtraCLIArgs(e.target.value)}
              placeholder="如：--tb=short -x"
              className="font-mono text-xs"
            />
          </div>

          <ScriptWithEnvField
            label="任务后执行"
            tip="每台执行机在任务完成、失败或取消后均会运行 1 次（支持多行脚本与 {{params.*}}，默认工作目录为 pzagent 的 workspace/<项目名>）。右侧可选择命令行模式并点击 ... 配置本阶段环境变量。"
            value={teardownScript}
            onChange={setTeardownScript}
            envCount={countValidEnv(teardownEnv)}
            onOpenEnv={() => setEnvTarget('teardown')}
            shell={teardownShell === 'auto' ? defaultShellForScope(inferShellScopeFromOS(selectedOS)) : teardownShell}
            shellScope={inferShellScopeFromOS(selectedOS)}
            onShellChange={setTeardownShell}
            placeholder={'可选，支持多行命令，例如：\n清理临时文件或归档测试机日志'}
          />
        </TabsContent>

        {/* Tab 3: 定时触发（仅模板） */}
        {isTemplate && (
          <TabsContent value="schedule" className="mt-3 flex-1 space-y-4 overflow-y-auto pr-1">
            <div className="space-y-1.5">
              <Label>触发方式</Label>
              <Select
                value={scheduleType}
                onValueChange={(v) => {
                  const next = v as TemplateScheduleType
                  setScheduleType(next)
                  if (next === 'none') setCronEnabled(false)
                }}
              >
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="none">手动触发</SelectItem>
                  <SelectItem value="interval">固定间隔（分钟）</SelectItem>
                  <SelectItem value="cron">Cron 表达式</SelectItem>
                </SelectContent>
              </Select>
            </div>

            {scheduleType === 'interval' && (
              <div className="space-y-1.5">
                <Label>
                  间隔分钟 <span className="text-destructive">*</span>
                </Label>
                <Input
                  type="number"
                  min={1}
                  value={intervalMinutes}
                  onChange={(e) => setIntervalMinutes(Math.max(1, Number(e.target.value) || 1))}
                />
              </div>
            )}

            {scheduleType === 'cron' && (
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  Cron 表达式 <span className="text-destructive">*</span>
                  <HelpTip content="标准 5 段表达式：分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-6)，支持 *、*/n、a-b、a,b。例如 0 2 * * * 表示每日 02:00。" />
                </Label>
                <Input
                  value={cronExpr}
                  onChange={(e) => setCronExpr(e.target.value)}
                  placeholder="0 2 * * *"
                  className="font-mono"
                />
              </div>
            )}

            <div className="flex items-center justify-between rounded-lg border px-3 py-2.5">
              <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                启用定时调度
                <HelpTip content="仅当触发方式选择「固定间隔」或「Cron 表达式」时可开启，保存后自动计算并展示下次触发时间。" />
              </span>
              <Switch
                checked={scheduleType !== 'none' && cronEnabled}
                disabled={scheduleType === 'none'}
                onCheckedChange={setCronEnabled}
              />
            </div>
          </TabsContent>
        )}
      </Tabs>

      <div className="mt-4 flex items-center justify-between gap-2 border-t pt-3">
        <div>
          {!isTemplate && canSaveTemplate && onSaveAsTemplate && (
            <Button
              type="button"
              variant="outline"
              data-testid="runner-save-as-template-btn"
              onClick={openSaveAsTemplate}
              disabled={submitting || savingTpl}
            >
              <BookmarkPlus className="mr-1.5 size-4" />
              保存为模板
            </Button>
          )}
        </div>
        <div className="flex items-center gap-2">
          <Button type="button" variant="outline" onClick={onCancel}>
            取消
          </Button>
          <Button type="button" onClick={() => void handleSave()} disabled={submitting}>
            {submitting ? '提交中...' : isTemplate ? '保存模板' : '创建任务'}
          </Button>
        </div>
      </div>

      <Dialog open={saveTplOpen} onOpenChange={setSaveTplOpen}>
        <DialogContent className="sm:max-w-md" data-testid="save-as-template-dialog">
          <DialogHeader>
            <DialogTitle>保存为任务模板</DialogTitle>
            <DialogDescription className="text-xs">
              将当前项目、机器拓扑、框架参数及前后置脚本保存为可复用模板，并自动关联本次执行。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3 py-1">
            <div className="space-y-1.5">
              <Label>
                模板名称 <span className="text-destructive">*</span>
              </Label>
              <Input
                value={saveTplName}
                onChange={(e) => setSaveTplName(e.target.value)}
                placeholder="例如：核心回归-每日凌晨"
                data-testid="save-tpl-name-input"
              />
            </div>
            <div className="space-y-1.5">
              <Label>模板描述（可选）</Label>
              <Textarea
                rows={2}
                value={saveTplDesc}
                onChange={(e) => setSaveTplDesc(e.target.value)}
                placeholder="补充模板适用场景或回归范围"
                className="text-xs"
              />
            </div>
            <div className="space-y-1.5">
              <Label>定时触发（可选）</Label>
              <Select
                value={saveTplScheduleType}
                onValueChange={(v) => {
                  const next = v as TemplateScheduleType
                  setSaveTplScheduleType(next)
                  if (next === 'none') setSaveTplCronEnabled(false)
                }}
              >
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="none">手动触发</SelectItem>
                  <SelectItem value="interval">固定间隔（分钟）</SelectItem>
                  <SelectItem value="cron">Cron 表达式（5 段）</SelectItem>
                </SelectContent>
              </Select>
            </div>
            {saveTplScheduleType === 'interval' && (
              <div className="space-y-1.5">
                <Label>间隔分钟</Label>
                <Input
                  type="number"
                  min={1}
                  value={saveTplInterval}
                  onChange={(e) => setSaveTplInterval(Math.max(1, Number(e.target.value) || 1))}
                />
              </div>
            )}
            {saveTplScheduleType === 'cron' && (
              <div className="space-y-1.5">
                <Label>Cron 表达式</Label>
                <Input
                  value={saveTplCronExpr}
                  onChange={(e) => setSaveTplCronExpr(e.target.value)}
                  placeholder="0 2 * * *"
                  className="font-mono"
                />
              </div>
            )}
            {saveTplScheduleType !== 'none' && (
              <div className="flex items-center justify-between rounded-lg border px-3 py-2">
                <span className="text-xs font-medium">保存后立即启用定时调度</span>
                <Switch checked={saveTplCronEnabled} onCheckedChange={setSaveTplCronEnabled} />
              </div>
            )}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => setSaveTplOpen(false)}>
              取消
            </Button>
            <Button
              type="button"
              data-testid="save-tpl-confirm-btn"
              disabled={savingTpl}
              onClick={() => void confirmSaveAsTemplate()}
            >
              {savingTpl ? '保存中...' : '确认保存模板'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <EnvPopupDialog
        open={Boolean(envTarget)}
        title={envTarget === 'setup' ? '任务前执行 (Setup)' : '任务后执行 (Teardown)'}
        entries={envTarget === 'setup' ? setupEnv : teardownEnv}
        onChange={(next) => (envTarget === 'setup' ? setSetupEnv(next) : setTeardownEnv(next))}
        onClose={() => setEnvTarget(null)}
      />
    </div>
  )
}
