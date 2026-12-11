import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { MoreHorizontal, Pencil, Plus, SlidersHorizontal, Sparkles, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Framework, FrameworkParamDef, OSCommandSet } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { EnvMapEditor, envEntriesToRecord, recordToEnvEntries, type EnvEntry } from './env-editor'
import { FrameworkParamsDrawer } from './params-drawer'

interface StageDraft {
  defaultCmd: string
  windowsCmd: string
  linuxCmd: string
  env: EnvEntry[]
}

type EnvTargetKey = 'global' | 'setup' | 'collect' | 'run' | 'aggregate' | 'teardown'

const ENV_TARGET_LABELS: Record<EnvTargetKey, string> = {
  global: '全局公共环境变量',
  setup: 'Setup（任务级环境准备）',
  collect: 'Collect（用例收集）',
  run: 'Run（核心执行）',
  aggregate: 'Aggregate（Allure 聚合与报告发布）',
  teardown: 'Teardown（任务级后置清理）',
}

const emptyStage = (): StageDraft => ({ defaultCmd: '', windowsCmd: '', linuxCmd: '', env: [] })

function stageFromSpec(set?: OSCommandSet): StageDraft {
  return {
    defaultCmd: set?.default || '',
    windowsCmd: set?.windows || '',
    linuxCmd: set?.linux || '',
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
    env,
  }
}

function countValidEnv(entries: EnvEntry[]): number {
  return entries.filter((e) => e.key.trim() !== '').length
}

const MARKRUNNER_PRESET_PARAMS: FrameworkParamDef[] = [
  { key: 'keywords', label: '关键字 (-k)', field_type: 'string', sort_order: 1, description: 'pytest -k 逻辑表达式' },
  { key: 'path', label: '用例路径 (-p)', field_type: 'string', sort_order: 2, description: '指定用例文件或目录路径' },
  { key: 'tags', label: '用例标签 (-m)', field_type: 'string', sort_order: 3, description: '支持 and/or/not 标签表达式' },
  { key: 'reruns', label: '重跑次数', field_type: 'int', default_value: 0, sort_order: 4 },
  { key: 'timeout', label: '单用例超时(秒)', field_type: 'int', default_value: 300, sort_order: 5 },
  {
    key: 'job_start',
    label: '会话前钩子 (job_start)',
    field_type: 'string',
    sort_order: 6,
    description: 'MarkRunner 会话级前置命令，与平台任务级 setup 独立',
  },
  {
    key: 'job_end',
    label: '会话后钩子 (job_end)',
    field_type: 'string',
    sort_order: 7,
    description: 'MarkRunner 会话级后置命令，与平台任务级 teardown 独立',
  },
  { key: 'record_failed_num', label: '录屏起始次', field_type: 'int', sort_order: 8 },
  { key: 'zentao_testtask_id', label: '禅道测试单 ID', field_type: 'string', sort_order: 9 },
  {
    key: 'backfill_mode',
    label: '测试单回填模式',
    field_type: 'string',
    options: ['passed-only', 'failed-only', 'all'],
    sort_order: 10,
  },
  { key: 'cmd_only', label: '仅执行命令 (cmd_only)', field_type: 'string', sort_order: 11 },
]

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
      <div className="flex items-center justify-between gap-2">
        <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
          {title}
          {required && <span className="text-destructive">*</span>}
          <HelpTip content={tip} />
        </Label>
        <Button type="button" size="sm" variant="ghost" className="h-6 px-2 text-xs" onClick={() => setShowOS((v) => !v)}>
          {showOS ? '收起分 OS' : 'Windows / Linux'}
        </Button>
      </div>
      <div className="flex items-center gap-1.5">
        <Input
          value={draft.defaultCmd}
          onChange={(e) => onChange({ ...draft, defaultCmd: e.target.value })}
          placeholder={placeholder}
          className="flex-1 font-mono text-xs"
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
        <div className="grid gap-2 sm:grid-cols-2">
          <Input
            value={draft.windowsCmd}
            onChange={(e) => onChange({ ...draft, windowsCmd: e.target.value })}
            placeholder="Windows 专属命令（可选）"
            className="font-mono text-xs"
          />
          <Input
            value={draft.linuxCmd}
            onChange={(e) => onChange({ ...draft, linuxCmd: e.target.value })}
            placeholder="Linux / 麒麟 / 统信专属命令（可选）"
            className="font-mono text-xs"
          />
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
  const [editing, setEditing] = useState<Framework | null>(null)
  const [paramsFramework, setParamsFramework] = useState<Framework | null>(null)
  const [envTarget, setEnvTarget] = useState<EnvTargetKey | null>(null)

  const [name, setName] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [description, setDescription] = useState('')
  const [caseResults, setCaseResults] = useState(true)
  const [caseRetry, setCaseRetry] = useState(true)
  const [distributed, setDistributed] = useState(true)
  const [shardArtifacts, setShardArtifacts] = useState(true)
  const [reportLink, setReportLink] = useState(true)
  const [clearParamsText, setClearParamsText] = useState('')
  const [globalEnv, setGlobalEnv] = useState<EnvEntry[]>([])
  const [setupStage, setSetupStage] = useState<StageDraft>(emptyStage())
  const [collectStage, setCollectStage] = useState<StageDraft>(emptyStage())
  const [runStage, setRunStage] = useState<StageDraft>(emptyStage())
  const [aggStage, setAggStage] = useState<StageDraft>(emptyStage())
  const [teardownStage, setTeardownStage] = useState<StageDraft>(emptyStage())
  const [presetParams, setPresetParams] = useState<FrameworkParamDef[] | undefined>(undefined)

  const openCreate = () => {
    setEditing(null)
    setName('')
    setDisplayName('')
    setDescription('')
    setCaseResults(true)
    setCaseRetry(true)
    setDistributed(true)
    setShardArtifacts(true)
    setReportLink(true)
    setClearParamsText('keywords, tags, path')
    setGlobalEnv([])
    setSetupStage(emptyStage())
    setCollectStage({ defaultCmd: 'pytest --collect-only --testx-collect', windowsCmd: '', linuxCmd: '', env: [] })
    setRunStage({
      defaultCmd: 'pytest -q --alluredir=.testx-allure-shard --testx-allure-shard',
      windowsCmd: '',
      linuxCmd: '',
      env: [],
    })
    setAggStage({
      defaultCmd: 'pytest-testx-aggregate-allure',
      windowsCmd: '',
      linuxCmd: '',
      env: [
        { key: 'TESTX_REPORT_BACKEND', value: 'hosted' },
        { key: 'TESTX_REPORT_TYPE', value: 'allure' },
      ],
    })
    setTeardownStage(emptyStage())
    setPresetParams(undefined)
    setDialogOpen(true)
  }

  const applyMarkRunnerPreset = () => {
    setName('markrunner')
    setDisplayName('MarkRunner (Allure)')
    setDescription('基于 MarkRunner + pytest-testx 的分布式 Allure 测试框架')
    setCaseResults(true)
    setCaseRetry(true)
    setDistributed(true)
    setShardArtifacts(true)
    setReportLink(true)
    setClearParamsText('keywords, tags, path, zentao_testtask_id')
    setGlobalEnv([{ key: 'PYTHONUNBUFFERED', value: '1' }])
    setSetupStage(emptyStage())
    setCollectStage({
      defaultCmd: 'markrunner run --from-testx-spec --no-report --ignore-job-start --testx-collect',
      windowsCmd: '',
      linuxCmd: '',
      env: [],
    })
    setRunStage({
      defaultCmd: 'markrunner run --from-testx-spec --no-report --no-clean-alluredir --testx-allure-shard',
      windowsCmd: '',
      linuxCmd: '',
      env: [{ key: 'TESTX_ENABLE_SHARDS', value: '1' }],
    })
    setAggStage({
      defaultCmd: 'pytest-testx-aggregate-allure',
      windowsCmd: '',
      linuxCmd: '',
      env: [
        { key: 'TESTX_REPORT_BACKEND', value: 'hosted' },
        { key: 'TESTX_REPORT_TYPE', value: 'allure' },
        { key: 'TESTX_ALLURE_SERVER_URL', value: '' },
        { key: 'TESTX_ALLURE_SERVER_VERSION', value: '3' },
      ],
    })
    setTeardownStage(emptyStage())
    setPresetParams(MARKRUNNER_PRESET_PARAMS)
    toast.success('已载入 MarkRunner (Allure) 标准配方与参数')
  }

  const openEdit = (fw: Framework) => {
    setEditing(fw)
    setName(fw.name)
    setDisplayName(fw.display_name)
    setDescription(fw.description || '')
    setCaseResults(Boolean(fw.capabilities.case_results))
    setCaseRetry(Boolean(fw.capabilities.case_retry))
    setDistributed(Boolean(fw.capabilities.case_queue_distributed))
    setShardArtifacts(Boolean(fw.capabilities.shard_artifacts))
    setReportLink(Boolean(fw.capabilities.report_link))
    setClearParamsText((fw.retry_config?.clear_params || []).join(', '))
    setGlobalEnv(recordToEnvEntries(fw.execution_spec?.env))
    setSetupStage(stageFromSpec(fw.execution_spec?.setup))
    setCollectStage(stageFromSpec(fw.execution_spec?.commands?.collect))
    setRunStage(stageFromSpec(fw.execution_spec?.commands?.run))
    setAggStage(stageFromSpec(fw.execution_spec?.commands?.aggregate))
    setTeardownStage(stageFromSpec(fw.execution_spec?.teardown))
    setPresetParams(fw.params)
    setDialogOpen(true)
  }

  const getEnvEntries = (target: EnvTargetKey): EnvEntry[] => {
    switch (target) {
      case 'global':
        return globalEnv
      case 'setup':
        return setupStage.env
      case 'collect':
        return collectStage.env
      case 'run':
        return runStage.env
      case 'aggregate':
        return aggStage.env
      case 'teardown':
        return teardownStage.env
    }
  }

  const setEnvEntries = (target: EnvTargetKey, next: EnvEntry[]) => {
    switch (target) {
      case 'global':
        setGlobalEnv(next)
        break
      case 'setup':
        setSetupStage((s) => ({ ...s, env: next }))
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
      case 'teardown':
        setTeardownStage((s) => ({ ...s, env: next }))
        break
    }
  }

  const saveMutation = useMutation({
    mutationFn: () => {
      const clearParams = clearParamsText
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean)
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
          setup: stageToSpec(setupStage),
          teardown: stageToSpec(teardownStage),
          commands: {
            collect: stageToSpec(collectStage),
            run: stageToSpec(runStage),
            aggregate: stageToSpec(aggStage),
            master: editing?.execution_spec?.commands?.master,
            worker: editing?.execution_spec?.commands?.worker,
          },
        },
        retry_config: clearParams.length > 0 ? { clear_params: clearParams } : editing?.retry_config,
        params: editing ? editing.params : presetParams,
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
        <h1 className="text-2xl font-semibold tracking-tight">框架管理</h1>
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
                <TableHead>阶段配方</TableHead>
                <TableHead>参数</TableHead>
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
                    </div>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {fw.execution_spec?.setup?.default && <Badge variant="outline">setup</Badge>}
                      {fw.execution_spec?.commands?.collect?.default && <Badge variant="outline">collect</Badge>}
                      {fw.execution_spec?.commands?.run?.default && <Badge variant="outline">run</Badge>}
                      {fw.execution_spec?.commands?.aggregate?.default && <Badge variant="outline">aggregate</Badge>}
                      {fw.execution_spec?.teardown?.default && <Badge variant="outline">teardown</Badge>}
                    </div>
                  </TableCell>
                  <TableCell>
                    <Button size="sm" variant="outline" onClick={() => setParamsFramework(fw)}>
                      <SlidersHorizontal className="mr-1 size-3.5" />
                      参数 ({fw.params?.length || 0})
                    </Button>
                  </TableCell>
                  <TableCell className="text-right">
                    <div className="flex items-center justify-end gap-1">
                      {canUpdate && (
                        <Button size="icon" variant="ghost" title="编辑框架配方与环境变量" onClick={() => openEdit(fw)}>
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

      {/* 居中框架创建 / 编辑对话框 */}
      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="flex max-h-[85vh] w-full flex-col sm:max-w-2xl">
          <DialogHeader>
            <div className="flex flex-wrap items-center justify-between gap-2 pr-6">
              <DialogTitle>{editing ? `编辑框架 · ${editing.display_name}` : '注册测试框架'}</DialogTitle>
              {!editing && (
                <Button type="button" size="sm" variant="outline" onClick={applyMarkRunnerPreset}>
                  <Sparkles className="mr-1.5 size-3.5" /> 载入 MarkRunner (Allure) 模板
                </Button>
              )}
            </div>
          </DialogHeader>

          <Tabs defaultValue="basic" className="flex min-h-0 flex-1 flex-col">
            <TabsList className="grid w-full grid-cols-2">
              <TabsTrigger value="basic">基础信息与能力</TabsTrigger>
              <TabsTrigger value="stages">阶段命令与环境变量</TabsTrigger>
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
                  <Input value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder="MarkRunner (Allure)" />
                </div>
              </div>

              <div className="space-y-1.5">
                <Label>简介</Label>
                <Input value={description} onChange={(e) => setDescription(e.target.value)} />
              </div>

              <div className="grid grid-cols-2 gap-2 rounded-lg border p-3 text-sm">
                <label className="flex items-center justify-between">
                  <span>用例明细 (case_results)</span>
                  <Switch checked={caseResults} onCheckedChange={setCaseResults} />
                </label>
                <label className="flex items-center justify-between">
                  <span>选中重跑 (case_retry)</span>
                  <Switch checked={caseResults && caseRetry} disabled={!caseResults} onCheckedChange={setCaseRetry} />
                </label>
                <label className="flex items-center justify-between">
                  <span>原生分片队列 (xrun)</span>
                  <Switch checked={caseResults && distributed} disabled={!caseResults} onCheckedChange={setDistributed} />
                </label>
                <label className="flex items-center justify-between">
                  <span>分片产物 (shards)</span>
                  <Switch checked={shardArtifacts} onCheckedChange={setShardArtifacts} />
                </label>
                <label className="flex items-center justify-between">
                  <span>报告链接 (report_link)</span>
                  <Switch checked={reportLink} onCheckedChange={setReportLink} />
                </label>
              </div>

              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  重跑自动清理参数键
                  <HelpTip content="失败用例免收集重跑时自动清空的过滤参数（英文逗号分隔，如 keywords, tags, path），避免与选中重跑目标冲突。" />
                </Label>
                <Input
                  value={clearParamsText}
                  onChange={(e) => setClearParamsText(e.target.value)}
                  placeholder="keywords, tags, path"
                  className="font-mono text-xs"
                />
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
                title="Setup（任务级环境准备）"
                tip="每台机器拉取代码后执行 1 次（如依赖安装、环境预热），与框架自身会话级钩子（如 MarkRunner 的 job_start）完全解耦。点击右侧 ... 配置本阶段环境变量。"
                draft={setupStage}
                onChange={setSetupStage}
                onOpenEnv={() => setEnvTarget('setup')}
                placeholder="可选，如：pip install -r requirements.txt"
              />
              <StageCommandRow
                title="Collect（用例收集）"
                tip="平台原生分布式模式下由首机执行 1 次，将收集到的用例注册到平台队列。点击右侧 ... 配置本阶段环境变量。"
                required={distributed}
                draft={collectStage}
                onChange={setCollectStage}
                onOpenEnv={() => setEnvTarget('collect')}
                placeholder="markrunner run --from-testx-spec --no-report --ignore-job-start --testx-collect"
              />
              <StageCommandRow
                title="Run（核心执行）"
                tip="单机直接执行；分布式模式下由各 Worker 按批次循环执行（自动注入 TESTX_BATCH_CASES_FILE）。点击右侧 ... 配置本阶段环境变量。"
                required
                draft={runStage}
                onChange={setRunStage}
                onOpenEnv={() => setEnvTarget('run')}
                placeholder="markrunner run --from-testx-spec --no-report --no-clean-alluredir --testx-allure-shard"
              />
              <StageCommandRow
                title="Aggregate（Allure 聚合与报告发布）"
                tip="多机完成后由平台自动派发执行 1 次；点击右侧 ... 可配置 TESTX_REPORT_BACKEND=hosted|allure-server|both、TESTX_ALLURE_SERVER_URL 与 TESTX_REPORT_TYPE。"
                draft={aggStage}
                onChange={setAggStage}
                onOpenEnv={() => setEnvTarget('aggregate')}
                placeholder="pytest-testx-aggregate-allure"
              />
              <StageCommandRow
                title="Teardown（任务级后置清理）"
                tip="每台机器在执行完成、失败或被取消后均会执行 1 次（释放机器级临时资源），与框架自身会话级钩子（如 job_end）完全解耦。点击右侧 ... 配置本阶段环境变量。"
                draft={teardownStage}
                onChange={setTeardownStage}
                onOpenEnv={() => setEnvTarget('teardown')}
                placeholder="可选，如：清理临时容器或归档日志"
              />
            </TabsContent>
          </Tabs>

          <DialogFooter className="border-t pt-3">
            <Button variant="outline" onClick={() => setDialogOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : editing ? '保存修改' : '确认注册'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 阶段 / 全局环境变量独立居中弹窗 */}
      <Dialog open={Boolean(envTarget)} onOpenChange={(o) => !o && setEnvTarget(null)}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-1.5">
              环境变量 · {envTarget ? ENV_TARGET_LABELS[envTarget] : ''}
              <HelpTip content="运行时默认继承测试机系统环境变量，仅当变量名重名时使用此处配置覆盖（优先级：系统 < 全局 < 阶段专属）；值支持 {{params.*}} 模板占位符。" />
            </DialogTitle>
          </DialogHeader>
          <div className="max-h-[55vh] overflow-y-auto py-2 pr-1">
            {envTarget && (
              <EnvMapEditor
                entries={getEnvEntries(envTarget)}
                onChange={(next) => setEnvEntries(envTarget, next)}
              />
            )}
          </div>
          <DialogFooter>
            <Button onClick={() => setEnvTarget(null)}>完成</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <FrameworkParamsDrawer framework={paramsFramework} onClose={() => setParamsFramework(null)} />
    </div>
  )
}
