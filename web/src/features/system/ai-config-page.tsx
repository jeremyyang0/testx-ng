import { useMemo, useRef, useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus, Search } from 'lucide-react'
import { toast } from 'sonner'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Skeleton } from '@/components/ui/skeleton'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { aiApi } from '@/features/ai/api'
import { AiVersionNotice } from '@/features/ai/status'
import type { AiModelRecord } from '@/features/ai/types'
import { AiMarkIcon } from '@/shared/ai-icons'
import { AddModelCard, ModelCard } from './ai-config/model-card'
import {
  STATUS_FILTERS,
  TYPE_FILTERS,
  matchesModel,
  modelTypeOf,
  type ProbeResult,
  type StatusFilter,
  type TypeFilter,
} from './ai-config/model-config'
import { ModelEditor, type EditorTarget } from './ai-config/model-editor'
import { KnowledgeConfigSection } from './ai-config/knowledge-section'
import { AgentSection, McpSection, SkillsSection, UsageSection } from './ai-config/sections'

type SectionKey = 'models' | 'agent' | 'knowledge' | 'skills' | 'mcp' | 'usage'

const SECTION_LABELS: Record<SectionKey, string> = {
  models: '模型服务',
  agent: 'Agent',
  knowledge: '知识库',
  skills: '技能',
  mcp: 'MCP',
  usage: '用量统计',
}

const SECTION_HINTS: Record<SectionKey, string> = {
  models: '平台统一维护的模型：支持 11 家服务商预设、多端点故障切换/负载均衡与流式思考归一化。',
  agent: '智测工作台与伴随小测默认使用的 Agent 参数、系统提示词与安全开关。',
  knowledge: '原生 Rust RAG 知识库平台默认配置：模型角色绑定、父子分块/检索参数与可选外部 OCR 服务。',
  skills: '平台共享 Markdown 技能目录，内置技能对所有用户默认开启。',
  mcp: '平台共享远程 Streamable HTTP MCP 工具服务，凭据头只写不读。',
  usage: '经由内置 Rust Model Gateway 的全宽活跃热力图、模型分布与成员使用统计。',
}

function isSection(val: string | null): val is SectionKey {
  return (
    val === 'models' ||
    val === 'agent' ||
    val === 'knowledge' ||
    val === 'skills' ||
    val === 'mcp' ||
    val === 'usage'
  )
}

export default function AiConfigPage() {
  const qc = useQueryClient()
  const [params, setParams] = useSearchParams()
  const active: SectionKey = isSection(params.get('section')) ? (params.get('section') as SectionKey) : 'models'

  const [usageDays, setUsageDays] = useState<number>(90)
  const [selectedUsageUserId, setSelectedUsageUserId] = useState<string | null>(null)

  const presetsQ = useQuery({ queryKey: ['ai-admin-presets'], queryFn: aiApi.listProviderPresets })
  const modelsQ = useQuery({ queryKey: ['ai-admin-models'], queryFn: aiApi.listModels })
  const agentQ = useQuery({ queryKey: ['ai-admin-agent'], queryFn: aiApi.getAgentConfig })
  const skillsQ = useQuery({ queryKey: ['ai-admin-skills'], queryFn: aiApi.listGlobalSkills })
  const mcpQ = useQuery({ queryKey: ['ai-admin-mcp'], queryFn: aiApi.listGlobalMcp })
  const usageQ = useQuery({
    queryKey: ['ai-admin-usage', usageDays, 'all'],
    queryFn: () => aiApi.usageSummary(usageDays, { limit: 0 }),
  })
  const userUsageQ = useQuery({
    queryKey: ['ai-admin-usage', usageDays, selectedUsageUserId],
    queryFn: () => aiApi.usageSummary(usageDays, { userId: selectedUsageUserId, limit: 0 }),
    enabled: Boolean(selectedUsageUserId),
  })

  const presets = presetsQ.data || []
  const models = modelsQ.data || []
  const skills = skillsQ.data || []
  const mcps = mcpQ.data || []

  // 模型筛选状态
  const [search, setSearch] = useState('')
  const [typeFilter, setTypeFilter] = useState<TypeFilter>('all')
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all')
  const [providerFilter, setProviderFilter] = useState<string>('__all__')

  // 编辑器 / 弹窗状态
  const editorSeq = useRef(0)
  const [modelEditor, setModelEditor] = useState<{ target: EditorTarget; open: boolean; session: number } | null>(null)
  const [deletingModel, setDeletingModel] = useState<AiModelRecord | null>(null)
  const [skillEditorOpen, setSkillEditorOpen] = useState(false)
  const [mcpEditorOpen, setMcpEditorOpen] = useState(false)
  const [cardProbes, setCardProbes] = useState<Record<string, ProbeResult>>({})
  const [probingModelId, setProbingModelId] = useState<string | null>(null)

  const openModelEditor = (target: EditorTarget) => {
    editorSeq.current += 1
    setModelEditor({ target, open: true, session: editorSeq.current })
  }
  const closeModelEditor = () => setModelEditor((cur) => (cur ? { ...cur, open: false } : null))

  const providerName = (key: string) => presets.find((p) => p.key === key)?.label || key
  const providerOptions = useMemo(
    () =>
      [...new Set(models.map((m) => m.provider).filter(Boolean))].map((key) => ({
        value: key,
        label: presets.find((p) => p.key === key)?.label || key,
      })),
    [models, presets],
  )

  const typeCounts = useMemo(
    () => ({
      all: models.length,
      chat: models.filter((m) => modelTypeOf(m) === 'chat').length,
      embedding: models.filter((m) => modelTypeOf(m) === 'embedding').length,
      rerank: models.filter((m) => modelTypeOf(m) === 'rerank').length,
    }),
    [models],
  )
  const statusCounts = useMemo(
    () => ({
      all: models.length,
      enabled: models.filter((m) => m.is_enabled).length,
      disabled: models.filter((m) => !m.is_enabled).length,
    }),
    [models],
  )

  const visibleModels = useMemo(
    () =>
      models.filter((m) =>
        matchesModel(m, search, statusFilter, providerFilter === '__all__' ? '' : providerFilter, typeFilter),
      ),
    [models, search, statusFilter, providerFilter, typeFilter],
  )
  const isFiltered = Boolean(search.trim() || typeFilter !== 'all' || statusFilter !== 'all' || providerFilter !== '__all__')

  const handleCardProbe = async (row: AiModelRecord) => {
    setProbingModelId(row.id)
    try {
      const res = await aiApi.probeModelDraft({
        existing_model_id: row.id,
        provider: row.provider,
        model_type: row.model_type,
        wire_api: row.wire_api,
        base_url: row.base_url,
        model_id: row.model_id,
        compat: row.compat,
      })
      setCardProbes((prev) => ({ ...prev, [row.id]: { ...res, checked_at: new Date().toISOString() } }))
      if (res.ok) toast.success(`${row.name} 连接正常（${res.latency_ms} ms）`)
      else toast.error(`${row.name}：${res.message}`)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setProbingModelId(null)
    }
  }

  const selectSection = (next: SectionKey) => {
    setParams(next === 'models' ? {} : { section: next }, { replace: true })
  }

  const enabledModels = models.filter((m) => m.is_enabled).length
  const defaultChatModel = models.find((m) => m.is_default && m.model_type === 'chat') || models.find((m) => m.model_type === 'chat' && m.is_enabled)

  return (
    <div className="page !p-0">
      {/* 顶部标题 + 右侧主操作按钮 */}
      <div className="page-heading">
        <h1>AI 配置</h1>
        <div className="flex flex-wrap items-center gap-2">
          {active === 'models' && (
            <Button onClick={() => openModelEditor({ mode: 'create' })}>
              <Plus data-icon="inline-start" />
              新增模型
            </Button>
          )}
          {active === 'skills' && (
            <Button onClick={() => setSkillEditorOpen(true)}>
              <Plus data-icon="inline-start" />
              新增技能
            </Button>
          )}
          {active === 'mcp' && (
            <Button onClick={() => setMcpEditorOpen(true)}>
              <Plus data-icon="inline-start" />
              新增 MCP
            </Button>
          )}
        </div>
      </div>

      <AiVersionNotice />

      {/* 顶部配置概览 KPI 条 */}
      <div className="ai-overview" aria-label="配置概览">
        <Card size="sm">
          <CardContent className="flex min-w-0 flex-col gap-1">
            <span className="ai-overview-label">模型服务</span>
            <div className="ai-overview-value">
              <span className="whitespace-nowrap">{`${enabledModels} / ${models.length}`}</span>
              <small>个模型已启用</small>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex min-w-0 flex-col gap-1">
            <span className="ai-overview-label">默认对话模型</span>
            <p className="truncate text-base leading-8 font-semibold" title={defaultChatModel?.name}>
              {defaultChatModel?.name || '未设置'}
            </p>
            <p className="truncate font-mono text-xs text-muted-foreground">
              {defaultChatModel?.model_id || '请在模型服务中新增对话模型'}
            </p>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex min-w-0 flex-col gap-1">
            <span className="ai-overview-label">默认 Agent</span>
            <p className="truncate text-base leading-8 font-semibold">{agentQ.data?.name || '小测'}</p>
            <p className="text-xs text-muted-foreground">
              单轮最多 {agentQ.data?.max_tool_turns ?? 500} 次工具调用 · 技能 {skills.length} · MCP {mcps.length}
            </p>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex min-w-0 flex-col gap-1">
            <span className="ai-overview-label">
              {usageDays === 1 ? '近 24 小时调用' : `近 ${usageDays} 天调用`}
            </span>
            <div className="ai-overview-value">
              <span>{usageQ.data?.total_requests ?? 0}</span>
              <small>
                次 · ${(usageQ.data?.total_cost_usd ?? 0).toFixed(4)}
              </small>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* 左右分栏：200px 粘性分区导航 + 主内容区 */}
      <div className="ai-config">
        <nav aria-label="AI配置分区" className="ai-config-nav">
          <p className="ai-nav-group">模型</p>
          <ul>
            <li>
              <button
                type="button"
                className="ai-nav-item w-full text-left"
                aria-current={active === 'models' ? 'page' : undefined}
                onClick={() => selectSection('models')}
              >
                模型服务
                <span className="ai-nav-count">{models.length}</span>
              </button>
            </li>
          </ul>
          <p className="ai-nav-group">智测工作台</p>
          <ul>
            {(
              [
                ['agent', undefined],
                ['knowledge', undefined],
                ['skills', skills.length],
                ['mcp', mcps.length],
                ['usage', undefined],
              ] as Array<[SectionKey, number | undefined]>
            ).map(([key, count]) => (
              <li key={key}>
                <button
                  type="button"
                  className="ai-nav-item w-full text-left"
                  aria-current={active === key ? 'page' : undefined}
                  onClick={() => selectSection(key)}
                >
                  {SECTION_LABELS[key]}
                  {count !== undefined && <span className="ai-nav-count">{count}</span>}
                </button>
              </li>
            ))}
          </ul>
          <p className="ai-nav-note">密钥、请求头与 MCP 凭据只写不读，AES-256-GCM 加密存储。</p>
        </nav>

        <section aria-label={SECTION_LABELS[active]} className="ai-config-main">
          <header key={active} className="ai-section-head">
            <h2>{SECTION_LABELS[active]}</h2>
            <p>{SECTION_HINTS[active]}</p>
          </header>

          {active === 'models' && (
            <div className="flex flex-col gap-4">
              {modelsQ.isPending ? (
                <div className="ai-model-grid">
                  {[0, 1, 2].map((i) => (
                    <Skeleton key={i} className="h-64 rounded-xl" />
                  ))}
                </div>
              ) : (
                <>
                  {models.length > 0 && (
                    <div className="filters">
                      <ToggleGroup
                        type="single"
                        variant="outline"
                        spacing={0}
                        aria-label="类型筛选"
                        value={typeFilter}
                        onValueChange={(v) => v && setTypeFilter(v as TypeFilter)}
                      >
                        {TYPE_FILTERS.map((item) => (
                          <ToggleGroupItem key={item.value} value={item.value}>
                            {item.label} {typeCounts[item.value]}
                          </ToggleGroupItem>
                        ))}
                      </ToggleGroup>

                      <div className="relative w-64">
                        <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                        <Input
                          className="pl-8"
                          placeholder="搜索名称、模型标识或地址"
                          value={search}
                          onChange={(e) => setSearch(e.target.value)}
                        />
                      </div>

                      <ToggleGroup
                        type="single"
                        variant="outline"
                        spacing={0}
                        aria-label="状态筛选"
                        value={statusFilter}
                        onValueChange={(v) => v && setStatusFilter(v as StatusFilter)}
                      >
                        {STATUS_FILTERS.map((item) => (
                          <ToggleGroupItem key={item.value} value={item.value}>
                            {item.label} {statusCounts[item.value]}
                          </ToggleGroupItem>
                        ))}
                      </ToggleGroup>

                      {providerOptions.length > 1 && (
                        <div className="filter-control">
                          <Select value={providerFilter} onValueChange={setProviderFilter}>
                            <SelectTrigger className="w-full">
                              <SelectValue placeholder="全部服务商" />
                            </SelectTrigger>
                            <SelectContent>
                              <SelectItem value="__all__">全部服务商</SelectItem>
                              {providerOptions.map((p) => (
                                <SelectItem key={p.value} value={p.value}>
                                  {p.label}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                        </div>
                      )}
                    </div>
                  )}

                  {models.length === 0 ? (
                    <Empty className="min-h-48">
                      <EmptyHeader>
                        <EmptyMedia variant="icon">
                          <AiMarkIcon />
                        </EmptyMedia>
                        <EmptyTitle>还没有模型配置</EmptyTitle>
                        <EmptyDescription>新增一个对话模型后，智测助手与伴随小测即可开始工作。</EmptyDescription>
                      </EmptyHeader>
                    </Empty>
                  ) : visibleModels.length === 0 ? (
                    <Empty className="min-h-48">
                      <EmptyHeader>
                        <EmptyTitle>没有匹配的模型</EmptyTitle>
                        <EmptyDescription>调整搜索词或筛选条件后再试。</EmptyDescription>
                      </EmptyHeader>
                    </Empty>
                  ) : null}

                  {(visibleModels.length > 0 || !isFiltered) && (
                    <div className="ai-model-grid">
                      {visibleModels.map((row) => (
                        <ModelCard
                          key={row.id}
                          row={row}
                          providerName={providerName(row.provider)}
                          probe={cardProbes[row.id]}
                          probing={probingModelId === row.id}
                          onProbe={(r) => void handleCardProbe(r)}
                          onEdit={(r) => openModelEditor({ mode: 'edit', row: r })}
                          onCopy={(r) => openModelEditor({ mode: 'copy', row: r })}
                          onDelete={setDeletingModel}
                        />
                      ))}
                      {!isFiltered && <AddModelCard onClick={() => openModelEditor({ mode: 'create' })} />}
                    </div>
                  )}
                </>
              )}
            </div>
          )}

          {active === 'agent' && (
            <AgentSection
              config={agentQ.data}
              models={models}
              onSaved={() => {
                void qc.invalidateQueries({ queryKey: ['ai-admin-agent'] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
              }}
            />
          )}

          {active === 'knowledge' && <KnowledgeConfigSection models={models} />}

          {active === 'skills' && (
            <SkillsSection
              skills={skills}
              editorOpen={skillEditorOpen}
              onEditorOpenChange={setSkillEditorOpen}
              onChanged={() => {
                void qc.invalidateQueries({ queryKey: ['ai-admin-skills'] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
              }}
            />
          )}

          {active === 'mcp' && (
            <McpSection
              servers={mcps}
              editorOpen={mcpEditorOpen}
              onEditorOpenChange={setMcpEditorOpen}
              onChanged={() => {
                void qc.invalidateQueries({ queryKey: ['ai-admin-mcp'] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
              }}
            />
          )}

          {active === 'usage' && (
            <UsageSection
              teamUsage={usageQ.data}
              activeUsage={selectedUsageUserId ? userUsageQ.data : usageQ.data}
              days={usageDays}
              selectedUserId={selectedUsageUserId}
              refreshing={usageQ.isFetching || userUsageQ.isFetching}
              onDaysChange={(nextDays) => setUsageDays(nextDays)}
              onSelectUserId={setSelectedUsageUserId}
              onRefresh={() => void qc.invalidateQueries({ queryKey: ['ai-admin-usage'] })}
            />
          )}
        </section>
      </div>

      {modelEditor && (
        <ModelEditor
          key={modelEditor.session}
          target={modelEditor.target}
          open={modelEditor.open}
          presets={presets}
          takenNames={models.map((m) => m.name)}
          onClose={closeModelEditor}
          onSaved={() => {
            closeModelEditor()
            void qc.invalidateQueries({ queryKey: ['ai-admin-models'] })
            void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
          }}
        />
      )}

      <AlertDialog open={Boolean(deletingModel)} onOpenChange={(o) => !o && setDeletingModel(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除 AI 模型</AlertDialogTitle>
            <AlertDialogDescription>
              确认删除“{deletingModel?.name}”？删除后该模型将无法被新对话调用。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <Button
              variant="destructive"
              onClick={async () => {
                if (!deletingModel) return
                try {
                  await aiApi.deleteModel(deletingModel.id)
                  toast.success('模型已删除')
                  setDeletingModel(null)
                  void qc.invalidateQueries({ queryKey: ['ai-admin-models'] })
                  void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
                } catch (e) {
                  toast.error((e as Error).message)
                }
              }}
            >
              确认删除
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
