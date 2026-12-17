import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { MoreHorizontal, Pencil, Plus, SlidersHorizontal, Sparkles, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { AggregateMode, ExecutionSpec, Framework, OSCommandSet } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { ShellSelect, type ShellMode } from '@/shared/shell-select'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import {
  countValidEnv,
  EnvPopupDialog,
  envEntriesToRecord,
  recordToEnvEntries,
  type EnvEntry,
} from './env-editor'
import {
  draftsToParams,
  FrameworkParamsTable,
  paramsToDrafts,
  type ParamRowDraft,
} from './params-table'
import { MARKRUNNER_PRESET, PYTEST_PRESET } from './presets'

interface StageDraft {
  defaultCmd: string
  windowsCmd: string
  linuxCmd: string
  defaultShell: ShellMode
  windowsShell: ShellMode
  linuxShell: ShellMode
  env: EnvEntry[]
}

type EnvTargetKey = 'global' | 'collect' | 'run' | 'aggregate'
type FrameworkDialogTab = 'basic' | 'stages' | 'params'

const ENV_TARGET_LABELS: Record<EnvTargetKey, string> = {
  global: '全局公共环境变量',
  collect: 'Collect（用例收集）',
  run: 'Run（核心执行）',
  aggregate: 'Aggregate（报告聚合命令）',
}

function hasStageCommand(set?: OSCommandSet): boolean {
  return Boolean(set?.default?.trim() || set?.windows?.trim() || set?.linux?.trim())
}

function resolveAggregateDraft(spec?: ExecutionSpec): {
  mode: AggregateMode
  serverUrl: string
  stage: StageDraft
} {
  const cfg = spec?.aggregate_config
  const rawMode = (cfg?.mode || '').trim().toLowerCase()
  const stage = stageFromSpec(spec?.commands?.aggregate)

  if (rawMode === 'allure_server' || rawMode === 'allure-server' || rawMode === 'server') {
    return {
      mode: 'allure_server',
      serverUrl: (cfg?.allure_server_url || '').trim(),
      stage,
    }
  }
  if (rawMode === 'command' || rawMode === 'cmd') {
    return {
      mode: 'command',
      serverUrl: (cfg?.allure_server_url || '').trim(),
      stage,
    }
  }

  // 兼容历史未显式设置 aggregate_config.mode 的框架配置
  const explicitUrl = (cfg?.allure_server_url || '').trim()
  if (explicitUrl) {
    return { mode: 'allure_server', serverUrl: explicitUrl, stage }
  }
  const legacyEnv = spec?.commands?.aggregate?.env
  if ((legacyEnv?.TESTX_REPORT_BACKEND || '').trim().toLowerCase() === 'allure-server') {
    return {
      mode: 'allure_server',
      serverUrl: (legacyEnv?.TESTX_ALLURE_SERVER_URL || '').trim(),
      stage,
    }
  }
  if (hasStageCommand(spec?.commands?.aggregate)) {
    return { mode: 'command', serverUrl: '', stage }
  }
  return { mode: 'allure_server', serverUrl: '', stage }
}

function getAggregateBadge(spec?: ExecutionSpec): { label: string; title?: string } | null {
  const draft = resolveAggregateDraft(spec)
  if (draft.mode === 'allure_server') {
    if (!draft.serverUrl) return null
    return { label: 'aggregate · Allure Server', title: draft.serverUrl }
  }
  if (hasStageCommand(spec?.commands?.aggregate)) {
    return { label: 'aggregate · 命令' }
  }
  return null
}

const emptyStage = (): StageDraft => ({
  defaultCmd: '',
  windowsCmd: '',
  linuxCmd: '',
  defaultShell: 'auto',
  windowsShell: 'cmd',
  linuxShell: 'bash',
  env: [],
})

function stageFromSpec(set?: OSCommandSet): StageDraft {
  return {
    defaultCmd: set?.default || '',
    windowsCmd: set?.windows || '',
    linuxCmd: set?.linux || '',
    defaultShell: (set?.default_shell as ShellMode) || 'auto',
    windowsShell: (set?.windows_shell as ShellMode) || 'cmd',
    linuxShell: (set?.linux_shell as ShellMode) || 'bash',
    env: recordToEnvEntries(set?.env),
  }
}

function stageToSpec(d: StageDraft): OSCommandSet | undefined {
  const env = envEntriesToRecord(d.env)
  const def = d.defaultCmd.trim()
  const win = d.windowsCmd.trim()
  const lin = d.linuxCmd.trim()
  if (!def && !win && !lin && !env) return undefined
  return {
    default: def || undefined,
    windows: win || undefined,
    linux: lin || undefined,
    default_shell: d.defaultShell && d.defaultShell !== 'auto' ? d.defaultShell : undefined,
    windows_shell: win ? d.windowsShell || 'cmd' : undefined,
    linux_shell: lin ? d.linuxShell || 'bash' : undefined,
    env,
  }
}

function StageCommandRow({
  title,
  tip,
  required,
  draft,
  onChange,
  onOpenEnv,
  placeholder,
}: {
  title: string
  tip: string
  required?: boolean
  draft: StageDraft
  onChange: (next: StageDraft) => void
  onOpenEnv: () => void
  placeholder: string
}) {
  const [showOS, setShowOS] = useState(Boolean(draft.windowsCmd || draft.linuxCmd))
  const envCount = countValidEnv(draft.env)

  return (
    <div className="space-y-2 rounded-lg border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
          {title}
          {required && <span className="text-destructive">*</span>}
          <HelpTip content={tip} />
        </Label>
        <div className="flex items-center gap-1.5">
          <ShellSelect
            scope="any"
            value={draft.defaultShell}
            onChange={(next) => onChange({ ...draft, defaultShell: next })}
            ariaLabel={`${title}默认命令行模式`}
          />
          <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs" onClick={() => setShowOS((v) => !v)}>
            {showOS ? '收起分 OS' : 'Windows / Linux'}
          </Button>
        </div>
      </div>
      <div className="flex items-start gap-1.5">
        <Textarea
          rows={2}
          value={draft.defaultCmd}
          onChange={(e) => onChange({ ...draft, defaultCmd: e.target.value })}
          placeholder={placeholder}
          className="min-h-[60px] flex-1 font-mono text-xs leading-relaxed"
        />
        <Button
          type="button"
          variant={envCount > 0 ? 'secondary' : 'outline'}
          size="icon"
          className="relative size-9 shrink-0"
          title={envCount > 0 ? `配置该阶段环境变量（已配置 ${envCount} 项）` : '配置该阶段环境变量'}
          aria-label={`配置${title}环境变量`}
          onClick={onOpenEnv}
        >
          <MoreHorizontal className="size-4" />
          {envCount > 0 && (
            <span className="absolute -top-1.5 -right-1.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[10px] font-medium text-primary-foreground">
              {envCount}
            </span>
          )}
        </Button>
      </div>
      {showOS && (
        <div className="grid gap-2.5 sm:grid-cols-2">
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-medium text-muted-foreground">Windows 专属</span>
              <ShellSelect
                scope="windows"
                value={draft.windowsShell}
                onChange={(next) => onChange({ ...draft, windowsShell: next })}
                ariaLabel={`${title}Windows命令行模式`}
              />
            </div>
            <Textarea
              rows={2}
              value={draft.windowsCmd}
              onChange={(e) => onChange({ ...draft, windowsCmd: e.target.value })}
              placeholder="Windows 专属脚本（可选，支持多行）"
              className="min-h-[56px] font-mono text-xs leading-relaxed"
            />
          </div>
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-medium text-muted-foreground">Linux / 麒麟 / 统信专属</span>
              <ShellSelect
                scope="linux"
                value={draft.linuxShell}
                onChange={(next) => onChange({ ...draft, linuxShell: next })}
                ariaLabel={`${title}Linux命令行模式`}
              />
            </div>
            <Textarea
              rows={2}
              value={draft.linuxCmd}
              onChange={(e) => onChange({ ...draft, linuxCmd: e.target.value })}
              placeholder="Linux / 麒麟 / 统信专属脚本（可选，支持多行）"
              className="min-h-[56px] font-mono text-xs leading-relaxed"
            />
          </div>
        </div>
      )}
    </div>
  )
}

function AggregateStageSection({
  mode,
  onModeChange,
  serverUrl,
  onServerUrlChange,
  draft,
  onDraftChange,
  onOpenEnv,
}: {
  mode: AggregateMode
  onModeChange: (next: AggregateMode) => void
  serverUrl: string
  onServerUrlChange: (next: string) => void
  draft: StageDraft
  onDraftChange: (next: StageDraft) => void
  onOpenEnv: () => void
}) {
  const [showOS, setShowOS] = useState(Boolean(draft.windowsCmd || draft.linuxCmd))
  const envCount = countValidEnv(draft.env)

  return (
    <div className="space-y-2.5 rounded-lg border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
          Aggregate（报告聚合与发布）
          <HelpTip
            content={
              mode === 'allure_server'
                ? '可选。全部用例结束后，平台将直接合并各执行机上传的 allure_results 分片并推送至该 Allure 3 报告服务器（内置 Sidecar 填 http://allure-server:8000，留空跳过）；报告合并失败不算任务失败。'
                : '可选。全部用例结束后，由平台派发 1 台空闲执行机运行此命令完成报告聚合（默认工作目录为 workspace/<项目名>），点击右侧 ... 配置本阶段环境变量；报告合并失败不算任务失败。'
            }
          />
        </Label>
        <div
          role="radiogroup"
          aria-label="报告聚合方式"
          className="inline-flex rounded-md border bg-muted/40 p-0.5 text-xs"
        >
          <button
            type="button"
            role="radio"
            aria-checked={mode === 'allure_server'}
            onClick={() => onModeChange('allure_server')}
            className={`rounded-sm px-2.5 py-1 font-medium transition-colors ${
              mode === 'allure_server'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            Allure 报告 Server
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={mode === 'command'}
            onClick={() => onModeChange('command')}
            className={`rounded-sm px-2.5 py-1 font-medium transition-colors ${
              mode === 'command'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            命令执行合并
          </button>
        </div>
      </div>

      {mode === 'allure_server' ? (
        <div className="flex flex-col gap-1.5 sm:flex-row sm:items-center sm:gap-2.5">
          <Label htmlFor="agg-allure-server-url" className="shrink-0 text-xs text-muted-foreground">
            报告服务器地址
          </Label>
          <Input
            id="agg-allure-server-url"
            value={serverUrl}
            onChange={(e) => onServerUrlChange(e.target.value)}
            placeholder="http://allure-server:8000 或 http://10.0.10.121:8000"
            className="flex-1 font-mono text-xs"
          />
        </div>
      ) : (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center justify-end gap-1.5">
            <ShellSelect
              scope="any"
              value={draft.defaultShell}
              onChange={(next) => onDraftChange({ ...draft, defaultShell: next })}
              ariaLabel="Aggregate默认命令行模式"
            />
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs"
              onClick={() => setShowOS((v) => !v)}
            >
              {showOS ? '收起分 OS' : 'Windows / Linux'}
            </Button>
          </div>
          <div className="flex items-start gap-1.5">
            <Textarea
              rows={2}
              value={draft.defaultCmd}
              onChange={(e) => onDraftChange({ ...draft, defaultCmd: e.target.value })}
              placeholder="pytest-testx-aggregate-allure"
              className="min-h-[60px] flex-1 font-mono text-xs leading-relaxed"
            />
            <Button
              type="button"
              variant={envCount > 0 ? 'secondary' : 'outline'}
              size="icon"
              className="relative size-9 shrink-0"
              title={envCount > 0 ? `配置该阶段环境变量（已配置 ${envCount} 项）` : '配置该阶段环境变量'}
              aria-label="配置Aggregate环境变量"
              onClick={onOpenEnv}
            >
              <MoreHorizontal className="size-4" />
              {envCount > 0 && (
                <span className="absolute -top-1.5 -right-1.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[10px] font-medium text-primary-foreground">
                  {envCount}
                </span>
              )}
            </Button>
          </div>
          {showOS && (
            <div className="grid gap-2.5 sm:grid-cols-2">
              <div className="space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-muted-foreground">Windows 专属</span>
                  <ShellSelect
                    scope="windows"
                    value={draft.windowsShell}
                    onChange={(next) => onDraftChange({ ...draft, windowsShell: next })}
                    ariaLabel="AggregateWindows命令行模式"
                  />
                </div>
                <Textarea
                  rows={2}
                  value={draft.windowsCmd}
                  onChange={(e) => onDraftChange({ ...draft, windowsCmd: e.target.value })}
                  placeholder="Windows 专属脚本（可选，支持多行）"
                  className="min-h-[56px] font-mono text-xs leading-relaxed"
                />
              </div>
              <div className="space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-muted-foreground">Linux / 麒麟 / 统信专属</span>
                  <ShellSelect
                    scope="linux"
                    value={draft.linuxShell}
                    onChange={(next) => onDraftChange({ ...draft, linuxShell: next })}
                    ariaLabel="AggregateLinux命令行模式"
                  />
                </div>
                <Textarea
                  rows={2}
                  value={draft.linuxCmd}
                  onChange={(e) => onDraftChange({ ...draft, linuxCmd: e.target.value })}
                  placeholder="Linux / 麒麟 / 统信专属脚本（可选，支持多行）"
                  className="min-h-[56px] font-mono text-xs leading-relaxed"
                />
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  )
}

export default function FrameworksPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/frameworks')
  const canUpdate = can('put/api/v1/frameworks/{name}')
  const canDelete = can('delete/api/v1/frameworks/{name}')

  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })

  const [dialogOpen, setDialogOpen] = useState(false)
  const [activeTab, setActiveTab] = useState<FrameworkDialogTab>('basic')
  const [editing, setEditing] = useState<Framework | null>(null)
  const [envTarget, setEnvTarget] = useState<EnvTargetKey | null>(null)

  const [name, setName] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [description, setDescription] = useState('')
  const [caseResults, setCaseResults] = useState(true)
  const [caseRetry, setCaseRetry] = useState(true)
  const [distributed, setDistributed] = useState(true)
  const [shardArtifacts, setShardArtifacts] = useState(true)
  const [reportLink, setReportLink] = useState(true)
  const [globalEnv, setGlobalEnv] = useState<EnvEntry[]>([])
  const [collectStage, setCollectStage] = useState<StageDraft>(emptyStage())
  const [runStage, setRunStage] = useState<StageDraft>(emptyStage())
  const [aggMode, setAggMode] = useState<AggregateMode>('allure_server')
  const [aggServerUrl, setAggServerUrl] = useState('')
  const [aggStage, setAggStage] = useState<StageDraft>(emptyStage())
  const [paramRows, setParamRows] = useState<ParamRowDraft[]>([])

  const applyPreset = (preset: Framework, label: string) => {
    if (!editing) {
      setName(preset.name)
      setDisplayName(preset.display_name)
      setDescription(preset.description || '')
    }
    setCaseResults(Boolean(preset.capabilities.case_results))
    setCaseRetry(Boolean(preset.capabilities.case_retry))
    setDistributed(Boolean(preset.capabilities.case_queue_distributed))
    setShardArtifacts(Boolean(preset.capabilities.shard_artifacts))
    setReportLink(Boolean(preset.capabilities.report_link))
    setGlobalEnv(recordToEnvEntries(preset.execution_spec.env))
    setCollectStage(stageFromSpec(preset.execution_spec.commands?.collect))
    setRunStage(stageFromSpec(preset.execution_spec.commands?.run))
    const aggDraft = resolveAggregateDraft(preset.execution_spec)
    setAggMode(aggDraft.mode)
    setAggServerUrl(aggDraft.serverUrl)
    setAggStage(aggDraft.stage)
    setParamRows(paramsToDrafts(preset.params))
    toast.success(`已载入 ${label} 预设配方与参数表`)
  }

  const openCreate = () => {
    setEditing(null)
    setActiveTab('basic')
    setName('')
    setDisplayName('')
    setDescription('')
    setCaseResults(true)
    setCaseRetry(true)
    setDistributed(true)
    setShardArtifacts(true)
    setReportLink(true)
    setGlobalEnv([{ key: 'PYTHONUNBUFFERED', value: '1' }])
    setCollectStage(stageFromSpec(PYTEST_PRESET.execution_spec.commands?.collect))
    setRunStage(stageFromSpec(PYTEST_PRESET.execution_spec.commands?.run))
    setAggMode('allure_server')
    setAggServerUrl('')
    setAggStage(emptyStage())
    setParamRows([])
    setDialogOpen(true)
  }

  const openEdit = (fw: Framework, tab: FrameworkDialogTab = 'basic') => {
    setEditing(fw)
    setActiveTab(tab)
    setName(fw.name)
    setDisplayName(fw.display_name)
    setDescription(fw.description || '')
    setCaseResults(Boolean(fw.capabilities.case_results))
    setCaseRetry(Boolean(fw.capabilities.case_retry))
    setDistributed(Boolean(fw.capabilities.case_queue_distributed))
    setShardArtifacts(Boolean(fw.capabilities.shard_artifacts))
    setReportLink(Boolean(fw.capabilities.report_link))
    setGlobalEnv(recordToEnvEntries(fw.execution_spec?.env))
    setCollectStage(stageFromSpec(fw.execution_spec?.commands?.collect))
    setRunStage(stageFromSpec(fw.execution_spec?.commands?.run))
    const aggDraft = resolveAggregateDraft(fw.execution_spec)
    setAggMode(aggDraft.mode)
    setAggServerUrl(aggDraft.serverUrl)
    setAggStage(aggDraft.stage)
    setParamRows(paramsToDrafts(fw.params))
    setDialogOpen(true)
  }

  const getEnvEntries = (target: EnvTargetKey): EnvEntry[] => {
    switch (target) {
      case 'global':
        return globalEnv
      case 'collect':
        return collectStage.env
      case 'run':
        return runStage.env
      case 'aggregate':
        return aggStage.env
    }
  }

  const setEnvEntries = (target: EnvTargetKey, next: EnvEntry[]) => {
    switch (target) {
      case 'global':
        setGlobalEnv(next)
        break
      case 'collect':
        setCollectStage((s) => ({ ...s, env: next }))
        break
      case 'run':
        setRunStage((s) => ({ ...s, env: next }))
        break
      case 'aggregate':
        setAggStage((s) => ({ ...s, env: next }))
        break
    }
  }

  const saveMutation = useMutation({
    mutationFn: async () => {
      const { params, error } = draftsToParams(paramRows)
      if (error) {
        setActiveTab('params')
        throw new Error(error)
      }
      const trimmedAggUrl = aggServerUrl.trim().replace(/\/+$/, '')
      if (aggMode === 'allure_server' && trimmedAggUrl && !/^https?:\/\//i.test(trimmedAggUrl)) {
        setActiveTab('stages')
        throw new Error('Allure 报告服务器地址必须以 http:// 或 https:// 开头')
      }
      const clearParamKeys = (params || []).filter((p) => p.clear_on_retry).map((p) => p.key)
      const payload: Framework = {
        name: (editing ? editing.name : name).trim(),
        display_name: displayName.trim() || name.trim(),
        description: description.trim(),
        is_active: true,
        capabilities: {
          case_results: caseResults,
          case_retry: caseResults && caseRetry,
          report_link: reportLink,
          case_queue_distributed: caseResults && distributed,
          shard_artifacts: shardArtifacts,
          custom_coordinator: Boolean(editing?.capabilities.custom_coordinator),
        },
        execution_spec: {
          shell: editing?.execution_spec?.shell || 'auto',
          workdir: editing?.execution_spec?.workdir || '.',
          env: envEntriesToRecord(globalEnv),
          batch_mode: editing?.execution_spec?.batch_mode,
          batch_config: editing?.execution_spec?.batch_config,
          setup: editing?.execution_spec?.setup,
          teardown: editing?.execution_spec?.teardown,
          aggregate_config:
            aggMode === 'allure_server'
              ? {
                  mode: 'allure_server',
                  allure_server_url: trimmedAggUrl || undefined,
                  allure_server_version: editing?.execution_spec?.aggregate_config?.allure_server_version || undefined,
                }
              : {
                  mode: 'command',
                },
          commands: {
            collect: stageToSpec(collectStage),
            run: stageToSpec(runStage),
            aggregate: aggMode === 'command' ? stageToSpec(aggStage) : undefined,
            master: editing?.execution_spec?.commands?.master,
            worker: editing?.execution_spec?.commands?.worker,
          },
        },
        retry_config: {
          ...editing?.retry_config,
          clear_params: clearParamKeys,
        },
        params,
      }
      return editing ? api.updateFramework(editing.name, payload) : api.createFramework(payload)
    },
    onSuccess: () => {
      toast.success(editing ? '框架配置已更新' : '框架注册成功')
      setDialogOpen(false)
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (fwName: string) => api.deleteFramework(fwName),
    onSuccess: () => {
      toast.success('框架已删除')
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const globalEnvCount = countValidEnv(globalEnv)

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-1.5">
          <h1 className="text-2xl font-semibold tracking-tight">框架管理</h1>
          <HelpTip content="框架管理负责维护框架 CLI 参数表、收集/执行/聚合脚本；任务级前置/后置脚本（Setup/Teardown）在新建测试任务或执行模板时配置。" />
        </div>
        {canCreate && (
          <Button onClick={openCreate}>
            <Plus className="mr-1.5 size-4" /> 注册框架
          </Button>
        )}
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">已注册框架（{frameworks.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>框架</TableHead>
                <TableHead>已声明能力</TableHead>
                <TableHead>阶段脚本</TableHead>
                <TableHead>框架参数</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {frameworks.map((fw) => (
                <TableRow key={fw.name}>
                  <TableCell>
                    <div className="font-medium">{fw.display_name}</div>
                    <div className="font-mono text-xs text-muted-foreground">{fw.name}</div>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {fw.capabilities.case_results && <Badge variant="secondary">case_results</Badge>}
                      {fw.capabilities.case_retry && <Badge variant="secondary">case_retry</Badge>}
                      {fw.capabilities.case_queue_distributed && <Badge variant="secondary">xrun_queue</Badge>}
                      {fw.capabilities.shard_artifacts && <Badge variant="secondary">shards</Badge>}
                      {fw.capabilities.report_link && <Badge variant="secondary">report_link</Badge>}
                      {!fw.capabilities.case_results &&
                        !fw.capabilities.case_retry &&
                        !fw.capabilities.case_queue_distributed &&
                        !fw.capabilities.shard_artifacts &&
                        !fw.capabilities.report_link && (
                          <Badge variant="outline" className="text-muted-foreground">
                            基础进程模式
                          </Badge>
                        )}
                    </div>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {hasStageCommand(fw.execution_spec?.commands?.collect) && <Badge variant="outline">collect</Badge>}
                      {hasStageCommand(fw.execution_spec?.commands?.run) && <Badge variant="outline">run</Badge>}
                      {(() => {
                        const aggBadge = getAggregateBadge(fw.execution_spec)
                        return aggBadge ? (
                          <Badge variant="outline" title={aggBadge.title}>
                            {aggBadge.label}
                          </Badge>
                        ) : null
                      })()}
                    </div>
                  </TableCell>
                  <TableCell>
                    <Button size="sm" variant="outline" onClick={() => openEdit(fw, 'params')}>
                      <SlidersHorizontal className="mr-1 size-3.5" />
                      参数 ({fw.params?.length || 0})
                    </Button>
                  </TableCell>
                  <TableCell className="text-right">
                    <div className="flex items-center justify-end gap-1">
                      {canUpdate && (
                        <Button size="icon" variant="ghost" title="编辑框架" onClick={() => openEdit(fw, 'basic')}>
                          <Pencil className="size-4" />
                        </Button>
                      )}
                      {canDelete && (
                        <Button
                          size="icon"
                          variant="ghost"
                          className="text-destructive hover:text-destructive"
                          title="删除框架"
                          onClick={() => deleteMutation.mutate(fw.name)}
                        >
                          <Trash2 className="size-4" />
                        </Button>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))}
              {frameworks.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="py-10 text-center text-sm text-muted-foreground">
                    暂无已注册框架，点击右上角「注册框架」创建
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      {/* 宽版居中框架创建 / 编辑 3 Tab 对话框 */}
      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="flex max-h-[88vh] w-full flex-col sm:max-w-5xl">
          <DialogHeader>
            <div className="flex flex-wrap items-center justify-between gap-2 pr-6">
              <DialogTitle>{editing ? `编辑框架 · ${editing.display_name}` : '注册测试框架'}</DialogTitle>
              <div className="flex flex-wrap items-center gap-1.5">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => applyPreset(MARKRUNNER_PRESET, 'MarkRunner')}
                >
                  <Sparkles className="mr-1 size-3.5" /> 载入 MarkRunner 预设
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => applyPreset(PYTEST_PRESET, 'Pytest')}
                >
                  <Sparkles className="mr-1 size-3.5" /> 载入 Pytest 预设
                </Button>
              </div>
            </div>
          </DialogHeader>

          <Tabs
            value={activeTab}
            onValueChange={(v) => setActiveTab(v as FrameworkDialogTab)}
            className="flex min-h-0 flex-1 flex-col"
          >
            <TabsList className="grid w-full grid-cols-3">
              <TabsTrigger value="basic">基础信息与能力</TabsTrigger>
              <TabsTrigger value="stages">收集与执行脚本</TabsTrigger>
              <TabsTrigger value="params">框架参数 ({paramRows.length})</TabsTrigger>
            </TabsList>

            <TabsContent value="basic" className="mt-3 flex-1 space-y-4 overflow-y-auto pr-1">
              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1.5">
                  <Label>唯一标识 (name)</Label>
                  <Input
                    value={name}
                    disabled={Boolean(editing)}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="markrunner"
                    className="font-mono text-xs"
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>展示名称</Label>
                  <Input value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder="MarkRunner" />
                </div>
              </div>

              <div className="space-y-1.5">
                <Label>简介</Label>
                <Input value={description} onChange={(e) => setDescription(e.target.value)} />
              </div>

              <div className="grid grid-cols-2 gap-2 rounded-lg border p-3 text-sm sm:grid-cols-3">
                <label className="flex items-center justify-between gap-2">
                  <span>用例明细 (case_results)</span>
                  <Switch checked={caseResults} onCheckedChange={setCaseResults} />
                </label>
                <label className="flex items-center justify-between gap-2">
                  <span>选中重跑 (case_retry)</span>
                  <Switch checked={caseResults && caseRetry} disabled={!caseResults} onCheckedChange={setCaseRetry} />
                </label>
                <label className="flex items-center justify-between gap-2">
                  <span>原生分片队列 (xrun)</span>
                  <Switch checked={caseResults && distributed} disabled={!caseResults} onCheckedChange={setDistributed} />
                </label>
                <label className="flex items-center justify-between gap-2">
                  <span>分片产物 (shards)</span>
                  <Switch checked={shardArtifacts} onCheckedChange={setShardArtifacts} />
                </label>
                <label className="flex items-center justify-between gap-2">
                  <span>报告链接 (report_link)</span>
                  <Switch checked={reportLink} onCheckedChange={setReportLink} />
                </label>
              </div>

              <div className="flex items-center justify-between rounded-lg border px-3 py-2.5">
                <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                  全局环境变量
                  <HelpTip content="默认继承执行机系统环境变量，仅当变量名重名时使用此处配置覆盖；同名变量可再被各阶段专属环境变量覆写。" />
                </span>
                <Button
                  type="button"
                  size="sm"
                  variant={globalEnvCount > 0 ? 'secondary' : 'outline'}
                  onClick={() => setEnvTarget('global')}
                >
                  <MoreHorizontal className="mr-1.5 size-4" />
                  {globalEnvCount > 0 ? `已配置 ${globalEnvCount} 项` : '配置'}
                </Button>
              </div>
            </TabsContent>

            <TabsContent value="stages" className="mt-3 flex-1 space-y-2.5 overflow-y-auto pr-1 pb-1">
              <StageCommandRow
                title="Collect（用例收集）"
                tip="支持多行脚本（默认工作目录为 pzagent 的 workspace/<项目名>）。可用 {{cli_args}} 插入适用收集阶段的 CLI 参数，单行命令省略时自动追加末尾。点击右侧 ... 配置本阶段环境变量。"
                required={distributed}
                draft={collectStage}
                onChange={setCollectStage}
                onOpenEnv={() => setEnvTarget('collect')}
                placeholder="markrunner run --no-report --ignore-job-start --testx-collect {{cli_args}}"
              />
              <StageCommandRow
                title="Run（核心执行）"
                tip="支持多行脚本（默认工作目录为 pzagent 的 workspace/<项目名>）。可用 {{cli_args}} 插入适用执行阶段的 CLI 参数及任务附加命令行参数，单行命令省略时自动追加末尾。点击右侧 ... 配置本阶段环境变量。"
                required
                draft={runStage}
                onChange={setRunStage}
                onOpenEnv={() => setEnvTarget('run')}
                placeholder="markrunner run --no-report --no-clean-alluredir --testx-allure-shard {{cli_args}}"
              />
              <AggregateStageSection
                mode={aggMode}
                onModeChange={setAggMode}
                serverUrl={aggServerUrl}
                onServerUrlChange={setAggServerUrl}
                draft={aggStage}
                onDraftChange={setAggStage}
                onOpenEnv={() => setEnvTarget('aggregate')}
              />
            </TabsContent>

            <TabsContent value="params" className="mt-3 flex-1 overflow-y-auto pr-1 pb-1">
              <FrameworkParamsTable rows={paramRows} onChange={setParamRows} />
            </TabsContent>
          </Tabs>

          <DialogFooter className="border-t pt-3">
            <Button variant="outline" onClick={() => setDialogOpen(false)}>
              取消
            </Button>
            {(editing ? canUpdate : canCreate) && (
              <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
                {saveMutation.isPending ? '保存中...' : editing ? '保存修改' : '确认注册'}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 阶段 / 全局环境变量独立居中弹窗 */}
      <EnvPopupDialog
        open={Boolean(envTarget)}
        title={envTarget ? ENV_TARGET_LABELS[envTarget] : ''}
        entries={envTarget ? getEnvEntries(envTarget) : []}
        onChange={(next) => envTarget && setEnvEntries(envTarget, next)}
        onClose={() => setEnvTarget(null)}
      />
    </div>
  )
}
